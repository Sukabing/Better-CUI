"""原版 ShowText 写回 PNG 后的离线验证。只用合成文字，不请求站点或提交工作流。"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from PIL import Image, PngImagePlugin
from recovery_live import ROOT, SHOW, BODY, gallery


def original():
    """只执行校验过的源码字节，不重新打开可被替换的路径。"""
    path = ROOT / "target/reference/show_text.py"
    code = path.read_bytes()
    if hashlib.sha256(code).hexdigest() != "fb4182f541caed98621fd30cf4ad87d7a7deb2680cfafbcfbeb769355570cc8e":
        raise RuntimeError("需要固定提交 609f3af 的 ShowText 源码")
    ctx = {"__name__": "fixture_show"}
    exec(compile(code, str(path), "exec"), ctx)
    return ctx["NODE_CLASS_MAPPINGS"][SHOW]()


def verify(exe, folder):
    """逐个构造本次输出，核对用户选择前的接受范围。显式选择与撤销另由 Rust UI 测试覆盖。"""
    plugin = original()
    nodes = json.loads((ROOT / "scripts/compat/board-branch-catalog.json").read_bytes())
    nodes[SHOW] = {"input": plugin.INPUT_TYPES(), "output": plugin.RETURN_TYPES,
                   "output_node": plugin.OUTPUT_NODE}
    catalog = folder / "catalog.json"
    catalog.write_text(json.dumps(nodes), "utf8")
    for label, lines in (("same", [BODY]), ("conflict", ["a different line"]),
                         ("batch", [BODY, BODY]), ("blank", [""])):
        doc = gallery()
        result = plugin.notify(lines, ["2"], [{"workflow": doc}])
        show = doc["nodes"][1]
        assert result["ui"]["text"] == lines and show["widgets_values"] == [lines]
        assert show["widgets_values_named"] == {"text_0": BODY}
        # 让 Rust 走 PNG 入口。图像只是承载工作流的单像素夹具。
        meta = PngImagePlugin.PngInfo()
        meta.add_text("workflow", json.dumps(doc))
        path = folder / f"{label}.png"
        Image.new("RGB", (1, 1)).save(path, pnginfo=meta)
        before = path.read_bytes()
        out = folder / f"{label}.json"
        result = subprocess.run([exe, "--compat-copy", path, "--catalog", catalog, "--write-copy", out],
                                cwd=folder, capture_output=True, timeout=30)
        assert before == path.read_bytes()
        if label == "same":
            result.check_returncode()
            assert json.loads(out.read_bytes())["nodes"][1] == show
        else:
            assert result.returncode and not out.exists()
        print(f"original_show kind={label} accepted={int(not result.returncode)} png=unchanged")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("需要启用 Python 断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/Better-CUI.exe")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="show-cache-") as root:
        verify(args.exe.resolve(strict=True), Path(root))
