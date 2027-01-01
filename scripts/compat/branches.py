"""原版完整图与 Rust 分支对照。隔离后端只执行仓库内的两份合成示例。"""
import argparse
import json
import subprocess
import tempfile
import time
from io import BytesIO
from pathlib import Path
from urllib.parse import urlencode
from urllib.request import urlopen

from PIL import Image
from playwright.sync_api import sync_playwright

from compare import BASE, ROOT, EXE


def execute(graph, targets):
    # 所有实际上传的图都须通过类型约束。禁止加载文件、权重或写入输出目录。
    allowed = {"EmptyImage", "SolidMask", "FeatherMask", "ImageCompositeMasked",
               "ImageInvert", "ImageFlip", "PreviewImage"}
    if any(n["class_type"] not in allowed for n in graph.values()):
        raise ValueError("Unexpected graph")
    body = json.dumps({"prompt": graph, "partial_execution_targets": targets}).encode()
    with urlopen(BASE + "/prompt", data=body, timeout=15) as response:
        uid = json.load(response)["prompt_id"]
    deadline = time.monotonic() + 40
    while time.monotonic() < deadline:
        with urlopen(BASE + "/history/" + uid, timeout=10) as response:
            entry = json.load(response).get(uid)
        if not entry:
            time.sleep(.1)
            continue
        outputs = entry["outputs"]
        assert set(outputs) == set(entry["prompt"][4]) == set(targets)
        pixels = {}
        for node, output in outputs.items():
            with urlopen(BASE + "/view?" + urlencode(output["images"][0]), timeout=10) as response:
                rgb = Image.open(BytesIO(response.read())).convert("RGB")
                assert rgb.size == (768, 512)
                pixels[node] = rgb.tobytes()
        return pixels
    raise TimeoutError("Missing branch result")


def export(folder, source, tag, targets):
    src = folder / (tag + ".json")
    out = folder / (tag + ".api.json")
    src.write_text(json.dumps(source, ensure_ascii=False), "utf8")
    args = [EXE, src, "--server", BASE, "--export-api", out]
    for node in targets:
        args += ["--only-output", node]
    subprocess.run(args, stdout=subprocess.DEVNULL, check=True)
    return json.loads(out.read_text("utf8"))


def check_case(page, folder, name, count, cases):
    """目标路径与应裁掉的节点由样例接线独立指定，不从被测编译器推导。"""
    doc = json.loads((ROOT / f"examples/{name}.json").read_text("utf8"))
    ref = page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        return JSON.parse(JSON.stringify(await app.graphToPrompt()))
    }""", doc)
    api = ref["output"]
    assert len(api) == count
    for targets, excluded in cases:
        assert excluded.issubset(api)
        wanted = {key: value for key, value in api.items() if key not in excluded}
        for tag, src in [("source", doc), ("resaved", ref["workflow"])]:
            # 实例 ID 的冒号只用于执行路径，Windows 文件名不能直接包含它。
            suffix = "-".join(targets).replace(":", "_")
            rust = export(folder, src, f"{name}-{tag}-{suffix}", targets)
            assert rust == wanted
        # 原版完整图由后端按目标调度，Rust 先删除无关节点。再比较各自的实际预览。
        expected = execute(api, targets)
        actual = execute(rust, targets)
        assert expected == actual
        if len(targets) == 2:
            assert actual[targets[0]] != actual[targets[1]]
        print(f"partial_browser targets={','.join(targets)} nodes={len(wanted)} source=match "
              f"resaved=match rgb_pixels={len(targets)*768*512} changed=0")


def verify():
    with sync_playwright() as pw, tempfile.TemporaryDirectory() as tmp:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        page = browser.new_page()
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BASE + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(BASE + "/", wait_until="domcontentloaded")
        page.wait_for_function("() => !!window.app?.graph && !!LiteGraph?.registered_node_types?.ImageFlip")
        check_case(page, Path(tmp), "branches", 9, [
            (["6"], {"8", "9"}), (["9"], {"6", "7"}), (["6", "9"], set()),
        ])
        # 两个实例的局部 ID 相同。交叉选择可同时检出漏掉路径前缀和串用上游的问题。
        check_case(page, Path(tmp), "instances", 13, [
            (["10:6", "11:9"], {"10:8", "10:9", "11:6", "11:7"}),
            (["10:9", "11:6"], {"10:6", "10:7", "11:8", "11:9"}),
            (["10:6", "10:9", "11:6", "11:9"], set()),
        ])
        browser.close()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("需要启用断言进行逐像素比较")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--isolated", action="store_true", help="新建临时 CPU 实例并核对队列和历史")
    parser.add_argument("--no-wmi", action="store_true")
    parser.add_argument("--exe", type=Path, help="指定参与导出对照的 Better-CUI")
    args = parser.parse_args()
    if args.exe:
        EXE = args.exe.resolve(strict=True)
    if args.isolated:
        from progress_reference import isolated, require

        # 只替换本次命令的回环端口。6 种选择各执行两次，分别提交原版与 Rust 执行图。
        with tempfile.TemporaryDirectory(dir=ROOT / "target") as folder:
            with isolated(Path(folder), args.no_wmi) as server:
                BASE = f"http://127.0.0.1:{server.port}"
                verify()
                entries = server.request("/history")
                require(server.snapshot() == ([], []) and len(entries) == 12
                        and all(e["status"]["status_str"] == "success" for e in entries.values()),
                        "分支对照未获得 12 份成功回执")
                print("partial=12 success=12 idle=1")
    else:
        verify()

