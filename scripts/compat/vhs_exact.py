"""从已校验的上游 VHS 生成独立副本。保留原版节点名称与 UI，不修改现有安装。"""
import argparse
from hashlib import sha256
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
# 4ee72c065db22c9d96c2427954dc69e7b908444b。前者包含 Web 扩展和许可证，
# 后者用于仅有 Python 及 JSON 的隔离联测。验证完成前不创建目标目录。
RELEASE = "e7286d8c1b02a4774aa0809f9ec14fe2900b9d4a7c9bdd9385f416eedb735171"
NODES = "videohelpersuite/nodes.py"
PROFILE = "video_formats/h264-mp4.json"


def transform(files):
    """只改固定实现的最后一次封装参数。主动裁画面及其它格式继续走原命令。"""
    if (sha256(files[NODES]).hexdigest() != "801f957f559c28d55caae9d981b6a5540b2743d8864e5fc49110792f67395713"
            or sha256(files[PROFILE]).hexdigest() != "4c15a42816ccbb06cb8a2fb02f8d1831d622c8531b26e432959ec80e50f7b8bc"):
        raise ValueError("VHS 节点或编码配置不匹配，未修改")
    original = files[NODES]
    marker = b"                merge_filter_args(mux_args, '-af')"
    if original.count(marker) != 1:
        raise ValueError("无法唯一定位混流调用")
    # apad 由上游 trim_to_audio 的实际解释结果产生，不在此处重新解析布尔值。
    insert = b"""                # Better-CUI modification 2027-01-01: preserve the final AAC samples.
                if format == "video/h264-mp4" and apad:
                    from .better_cui_mux import audio_pass
                    if mux_args[-4:-2] != apad or mux_args[-2] != "-shortest":
                        raise ValueError("Unexpected VHS audio arguments")
                    mux_args[-4:-1] = audio_pass(file_path, audio["sample_rate"], env)
"""
    updated = original.replace(marker, insert + marker)
    compile(updated, NODES, "exec")
    return {**files, NODES: updated,
            "videohelpersuite/better_cui_mux.py": (ROOT / "integrations/vhs_exact/mux.py").read_bytes()}


def build(source, dest):
    source = source.resolve(strict=True)
    if dest.exists() or dest.is_symlink() or dest.resolve().is_relative_to(source):
        raise ValueError("请使用原插件之外不存在的新目录")
    files = {}
    for item in source.rglob("*"):
        rel = item.relative_to(source)
        if "__pycache__" in rel.parts or ".git" in rel.parts or item.name == ".gitignore":
            continue
        if item.is_file() and (len(rel.parts) == 1 or rel.parts[0] in ("videohelpersuite", "video_formats", "web")):
            files[rel.as_posix()] = item.read_bytes()
    digest = sha256(b"".join(k.encode() + b"\0" + sha256(files[k]).digest() for k in sorted(files)))
    if digest.hexdigest() != RELEASE:
        raise ValueError("需要未修改的固定版 VHS，请核对 scripts/compat/stage_vhs.py")
    patched = transform(files)
    dest.mkdir()
    for key, body in patched.items():
        target = dest / key
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("xb") as out:
            out.write(body)
    print(f"vhs_exact files={len(patched)} source_unchanged=true")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--destination", required=True, type=Path)
    args = parser.parse_args()
    build(args.source, args.destination)
