"""用本地 Rust 程序核对离线声明增量。只输出数量，禁止把工作流内容写入日志。

仅适用于输入保持不变且执行图确定的语料。两个目录都必须来自本地。带时间戳、
随机提示词的执行图可能有差异，此时检查会失败，应人工核对，不能忽略字段。
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


def inventory(folder):
    paths = sorted(p for p in folder.iterdir()
                   if p.is_file() and p.suffix.lower() == ".json" and not p.is_symlink())
    if not paths:
        raise ValueError("需要一个包含工作流 JSON 的目录")
    return {p: hashlib.sha256(p.read_bytes()).digest() for p in paths}


def compare(exe, folder, old, new, tmp):
    def invoke(*args):
        # 即便编译失败，错误报告也可能含私人路径或控件值。
        return subprocess.run([exe, *args], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL, timeout=120).returncode == 0

    def export(source, catalog, dest):
        if not invoke(source, "--catalog", catalog, "--check", "--export-api", dest):
            return None
        api = json.loads(dest.read_bytes())
        if not isinstance(api, dict) or not api:
            raise ValueError("导出结果为空")
        return api

    def compile_graph(source, catalog, root):
        api = export(source, catalog, root / "direct.json")
        if api is not None:
            return True, api, None
        # 对没有输出的草稿也要求兼容副本严格编译通过。不可只比较两次失败状态。
        copy = root / "copy.json"
        if not invoke("--compat-copy", source, "--catalog", catalog, "--write-copy", copy):
            return False, None, None
        return False, export(copy, catalog, root / "compiled.json"), json.loads(copy.read_bytes())

    files = inventory(folder)
    direct = nodes = 0
    for index, source in enumerate(files, 1):
        # 工作流和提示词仅短暂保存在本机隔离目录中，不改写原件，不连接后端。
        with TemporaryDirectory(dir=tmp, prefix="catalog-check-") as directory:
            roots = [Path(directory) / name for name in ("old", "new")]
            for root in roots:
                root.mkdir()
            before = compile_graph(source, old, roots[0])
            after = compile_graph(source, new, roots[1])
            if before[1] is None or after[1] is None:
                raise RuntimeError(f"第 {index} 项无法严格编译原件或兼容副本")
            if before != after:
                raise RuntimeError(f"第 {index} 项编译路径、执行图或副本出现差异")
            direct += int(after[0])
            nodes += len(after[1])
    if files != inventory(folder):
        raise RuntimeError("测试期间源目录发生变化")
    print(f"catalog_delta files={len(files)} direct={direct} copies={len(files)-direct} "
          f"nodes={nodes} api=exact documents=exact originals=unchanged submitted=0")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("exe", "workflows", "before", "after"):
        parser.add_argument("--" + flag, type=Path, required=True)
    parser.add_argument("--temp-root", type=Path)
    args = parser.parse_args()
    old, new = [json.loads(p.read_bytes()) for p in (args.before, args.after)]
    if not old or not isinstance(old, dict) or not isinstance(new, dict):
        parser.error("需要有效的本地节点目录")
    if any(new.get(key) != value or key not in new for key, value in old.items()):
        parser.error("已有节点的声明变化，无法按增量核对")
    added = new.keys() - old.keys()
    if not added or not all(new[k].get("better_cui_static_only") is True for k in added):
        parser.error("仅允许新增标明为静态来源的节点声明")
    print(f"catalog_declarations old={len(old)} new={len(new)} static_added={len(added)}")
    compare(args.exe.resolve(strict=True), args.workflows.resolve(strict=True),
            args.before.resolve(strict=True), args.after.resolve(strict=True), args.temp_root)


if __name__ == "__main__":
    main()
