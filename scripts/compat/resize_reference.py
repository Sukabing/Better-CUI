"""用原版动态菜单和真实 API 核对图像、遮罩两种参考缩放。仅在隔离 CPU 服务上运行。"""
import argparse
from importlib.metadata import version
from io import BytesIO
import json
from pathlib import Path
import subprocess
import tempfile
import time
from urllib.parse import urlencode

from PIL import Image
from playwright.sync_api import sync_playwright

from port_disconnect import LOCAL, ROOT, backend, get


def resize(page, mask):
    """主输入与参考图类型相反。缩放结果必须跟随主输入，尺寸取自参考图。"""
    data = page.evaluate("""async mask => {
        const g = app.graph
        g.clear()
        function add(type) {
            const n = LiteGraph.createNode(type)
            g.add(n)
            return n
        }
        const a = add(mask ? 'SolidMask' : 'EmptyImage')
        const b = add(mask ? 'EmptyImage' : 'SolidMask')
        if (!mask) a.widgets.find(x=>x.name==='color').value = 1645127
        for (const [n,w,h] of [[a,96,64],[b,48,32]]) {
            n.widgets.find(x=>x.name==='width').value = w
            n.widgets.find(x=>x.name==='height').value = h
        }
        const n = add('ResizeImageMaskNode')
        const mode = n.widgets.find(x=>x.name==='resize_type')
        const history = []
        for (const v of ['match size','scale dimensions','match size']) {
            mode.value = v
            mode.callback(v)
            history.push(n.inputs.map(p=>p.name))
        }
        a.connect(0,n,0)
        b.connect(0,n,2)
        const dest = add('PreviewImage')
        if (mask) {
            const convert = add('MaskToImage')
            n.connect(0,convert,0)
            convert.connect(0,dest,0)
        } else {
            n.connect(0,dest,0)
        }
        const result = await app.graphToPrompt()
        return {history, source:a.id, reference:b.id, id:n.id, dest:dest.id,
                api:result.output, output:n.outputs[0].type, type:n.inputs[2].type,
                widget:!!n.inputs[2].widget}
    }""", mask)
    ports = ["input", "resize_type", "resize_type.match", "resize_type.crop", "scale_method"]
    assert data["history"][0] == data["history"][2] == ports, data["history"]
    assert "resize_type.match" not in data["history"][1]
    assert data["output"] == ("MASK" if mask else "IMAGE"), data["output"]
    assert data["type"] == "IMAGE,MASK" and not data["widget"]
    params = data["api"][str(data["id"])]["inputs"]
    assert params["input"] == [str(data["source"]), 0]
    assert params["resize_type.match"] == [str(data["reference"]), 0]
    return data


def signature(api):
    return {key: (n["class_type"], n["inputs"]) for key, n in api.items()}


def roundtrip(page, exe, url, folder, data):
    """经 Rust 还原和再次导出后，原版重开再次核对 API，忽略界面标题。"""
    folder.mkdir()
    src, canvas, export = (folder / name for name in ("src.json", "canvas.json", "out.json"))
    src.write_text(json.dumps(data["api"]), encoding="utf8")
    for path, flag, dest in [(src, "--import-api", canvas), (canvas, "--export-api", export)]:
        subprocess.run([exe, path, flag, dest, "--server", url], check=True, timeout=90)
    api = json.loads(export.read_bytes())
    assert signature(api) == signature(data["api"]), api
    reopened = page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        return (await app.graphToPrompt()).output
    }""", json.loads(canvas.read_bytes()))
    assert signature(reopened) == signature(api), reopened
    return api


def check_size(url, api, dest):
    """仅提交本脚本生成并通过白名单的无模型图。输出应采用参考图的 48×32。"""
    allowed = {"ResizeImageMaskNode", "SolidMask", "EmptyImage", "PreviewImage", "MaskToImage"}
    assert {n["class_type"] for n in api.values()} <= allowed
    with LOCAL.open(url + "/prompt", data=json.dumps({"prompt": api}).encode(), timeout=15) as r:
        uid = json.load(r)["prompt_id"]
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        entry = get("/history/" + uid, url).get(uid)
        if entry:
            assert entry["status"]["status_str"] == "success", entry["status"]
            info, = entry["outputs"][str(dest)]["images"]
            with LOCAL.open(url + "/view?" + urlencode(info), timeout=10) as r:
                with Image.open(BytesIO(r.read())) as im:
                    assert im.size == (48, 32), im.size
            return
        time.sleep(.1)
    raise TimeoutError("等待缩放预览超时")


def verify(url, folder, exe):
    meta = get("/object_info/ResizeImageMaskNode", url)["ResizeImageMaskNode"]
    options = meta["input"]["required"]["resize_type"][1]["options"]
    branch, = [o for o in options if o["key"] == "match size"]
    assert branch["inputs"]["required"]["match"][0] == "IMAGE,MASK"
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page()
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(url + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(url + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.ResizeImageMaskNode")
        page.wait_for_timeout(1700)
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        for mask in (False, True):
            data = resize(page, mask)
            if not mask:
                example = json.loads((ROOT / "examples/api/resize-reference.json").read_bytes())
                assert signature(data["api"]) == signature(example), data["api"]
            api = roundtrip(page, exe, url, folder / data["output"], data) if exe else data["api"]
            check_size(url, api, data["dest"])
            print("match size", data["output"], "48x32", "rust_reopen", bool(exe), flush=True)
        browser.close()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true")
    parser.add_argument("--exe", type=Path, help="同时核对 Rust 导入、导出及在原版重开")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="resize-cpu-") as tmp:
        with backend(Path(tmp), args.no_wmi, port=18221) as base:
            verify(base, Path(tmp), args.exe.resolve(strict=True) if args.exe else None)
