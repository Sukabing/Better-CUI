"""将经过 SHA-256 核对的固定 Director 和只对新终稿生效的拼接节点装到新目录。"""
import argparse
from pathlib import Path

from stage_director import checked_zip, ROOT

BRIDGE = ROOT.parent / "integrations/better_cui_compat"


def instrument(body):
    """只在成功创建新目录和写完视频时记录身份。上游结构变化必须重新审计。"""
    for before, extra in (
        ("        root.mkdir(parents=True, exist_ok=False)",
         "        from ..paired import created\n        created(root)"),
        ("            audio=audio,\n        )",
         "        from ..paired import written\n        written(path)"),
    ):
        if body.count(before) != 1:
            raise ValueError("Director 写入路径与固定版本不符")
        body = body.replace(before, before + "\n" + extra)
    body = "# Modified by Better-CUI to track new segment exports for verified cleanup.\n" + body
    compile(body, "segment_mp4_export.py", "exec")
    return body


ENTRY = """
# Better-CUI 配对安装，仅更换本包导出的节点。不要与另一份导演或拼接节点并装。
from .paired import pair, PairedConcat
NODE_CLASS_MAPPINGS["ComfyMiniMaxH3Director"] = pair(NODE_CLASS_MAPPINGS["ComfyMiniMaxH3Director"])
NODE_CLASS_MAPPINGS["H3ConcatManifest"] = PairedConcat
NODE_DISPLAY_NAME_MAPPINGS["H3ConcatManifest"] = "H3ConcatManifest · Better-CUI"
"""


def install(dest):
    dest = dest.absolute()
    if dest.resolve() != dest or dest.exists() or not dest.parent.is_dir():
        raise ValueError("请指定已有父目录内不存在的新插件目录")
    with checked_zip() as archive:
        files = {k.split("/", 1)[1]: archive.read(k) for k in archive.namelist() if not k.endswith("/")}
    export = "director/segment_mp4_export.py"
    files[export] = instrument(files[export].decode("utf8").replace("\r\n", "\n")).encode("utf8")
    files["__init__.py"] += ENTRY.encode("utf8")
    for name in ("paired.py", "h3.py"):
        if name in files:
            raise ValueError(name)
        files[name] = (BRIDGE / name).read_bytes()
    # 保留上游的 Apache-2.0 文件，并附上本项目新增代码的许可。
    files["LICENSE.Better-CUI"] = (ROOT.parent / "LICENSE").read_bytes()
    dest.mkdir()
    for name, data in files.items():
        path = dest / name
        if not path.resolve().is_relative_to(dest):
            raise ValueError(name)
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as stream:
            stream.write(data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    install(parser.parse_args().destination)
