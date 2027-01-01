"""离线运行原版 LiteGraph 的 UltraTex 多视角开关。浏览器请求全部由内存和本地静态资源响应。"""
import argparse
from importlib.metadata import version
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
STATIC = (ROOT / "target/test-venv/Lib/site-packages/comfyui_frontend_package/static").resolve()
SITE = "http://127.0.0.1:18221"
CLASS = "UltraTexConditioning"
VIEWS = ["extra_views." + key for key in ("right", "back", "left", "top", "bottom")]


def catalog():
    """从原版核心类直接取目录结构，不加载自定义节点。输入输出桩只提供带类型的接线口。"""
    sys.path.insert(0, str(ROOT / "target/comfy-test"))
    sys.modules["_wmi"] = None
    from comfy.cli_args import args
    args.cpu = True
    from comfy_extras.nodes_ultratex import UltraTexConditioning
    meta = UltraTexConditioning.GET_NODE_INFO_V1()
    meta["python_module"] = "comfy_extras.nodes_ultratex"
    source = ["CONDITIONING", "VAE", "IMAGE", "MASK", "IMAGE"] + ["IMAGE"] * 5

    def stub(name, required, outputs):
        return dict(name=name, display_name=name, category="fixture", description="",
                    input={"required": required}, input_order={"required": list(required)},
                    output=outputs, output_name=[f"out{i}" for i in range(len(outputs))],
                    output_node=not outputs, output_is_list=[False] * len(outputs),
                    python_module="comfy_extras.fixture")

    return {CLASS: {k: v for k, v in meta.items() if v is not None},
            "ViewSource": stub("ViewSource", {}, source),
            "ViewSink": stub("ViewSink", {"value": ["CONDITIONING", {}]}, [])}


def offline(ctx, info):
    """不监听端口，也不转发请求。未知路由返回空表，目录和用户状态只活在此浏览器上下文。"""
    replies = {
        "/api/object_info": info, "/api/users": {"storage": "server", "migrated": True},
        "/api/settings": {}, "/api/features": {}, "/api/history": {},
        "/api/system_stats": {"system": {"comfyui_version": "0.45.0", "argv": []}, "devices": []},
        "/api/queue": {"queue_running": [], "queue_pending": []},
    }

    def reply(route):
        if not route.request.url.startswith(SITE + "/"):
            return route.abort()
        path = urlsplit(route.request.url).path
        if path.startswith("/api/"):
            return route.fulfill(json=replies.get(path, []))
        file = (STATIC / (path.lstrip("/") or "index.html")).resolve()
        if file.is_relative_to(STATIC) and file.is_file():
            return route.fulfill(path=file)
        route.fulfill(status=404, body="")

    ctx.route_web_socket("**/*", lambda ws: ws.close())
    ctx.route("**/*", reply)


def exercise(page):
    result = page.evaluate("""async () => {
        const g = app.graph
        g.clear()
        function add(type) {
            const n = LiteGraph.createNode(type)
            g.add(n)
            return n
        }
        const src = add("ViewSource")
        const n = add("UltraTexConditioning")
        const dst = add("ViewSink")
        for (const [i,out] of [0,1,2,3,4,3].entries()) src.connect(out,n,i)
        n.connect(0,dst,0)
        const w = n.widgets.find(x=>x.name==='extra_views')
        const state = () => [n.inputs.map(p=>p.name),n.widgets.map(x=>x.value)]
        const history = [state()]
        for(const mode of ['on','off','on']) {
            w.value = mode
            w.callback(mode)
            history.push(state())
        }
        const types = n.inputs.slice(7).map(p=>[p.type,!!p.widget])
        for(let i=0;i<5;i++) src.connect(5+i,n,7+i)
        return {history,types,api:(await app.graphToPrompt()).output,id:n.id,src:src.id}
    }""")
    base = ["conditioning", "vae", "normals", "masks", "reference", "reference_mask", "extra_views"]
    assert result["history"] == [[base, ["off"]], [base + VIEWS, ["on"]]] * 2
    assert result["types"] == [["IMAGE", False]] * 5
    inputs = result["api"][str(result["id"])]["inputs"]
    for i, name in enumerate(VIEWS):
        assert inputs[name] == [str(result["src"]), 5 + i]
    print("ports=7/12/7/12 widgets=1 views=5 submitted=0", flush=True)
    return result["api"]


def roundtrip(page, exe, info, api):
    """特意按字母排序目录。原版的视角顺序不等于 JSON 对象字段的排序结果。"""
    with TemporaryDirectory(prefix="ultratex-") as tmp:
        meta, src, canvas, out = (Path(tmp) / k for k in ("catalog.json", "api.json", "ui.json", "out.json"))
        meta.write_text(json.dumps(info, sort_keys=True), encoding="utf8")
        src.write_text(json.dumps(api), encoding="utf8")
        for path, flag, dest in [(src, "--import-api", canvas), (canvas, "--export-api", out)]:
            subprocess.run([exe, path, flag, dest, "--catalog", meta], timeout=90, check=True)
        doc = json.loads(canvas.read_bytes())
        n, = [n for n in doc["nodes"] if n["type"] == CLASS]
        assert [p["name"] for p in n["inputs"][7:]] == VIEWS
        restored = page.evaluate("""async doc => {
            await app.loadGraphData(doc,true,true)
            return (await app.graphToPrompt()).output
        }""", doc)

        def signature(graph):
            return {k: (n["class_type"], n["inputs"]) for k, n in graph.items()}

        assert signature(api) == signature(json.loads(out.read_bytes())) == signature(restored)
        print("reopened nodes", len(doc["nodes"]), "links", len(doc["links"]))


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, help="同时检查 Rust API 还原和原版重开")
    args = parser.parse_args()
    info = catalog()
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        context = browser.new_context(service_workers="block")
        offline(context, info)
        page = context.new_page()
        page.goto(SITE + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.UltraTexConditioning", timeout=45000)
        page.wait_for_timeout(1300)
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        api = exercise(page)
        if args.exe:
            roundtrip(page, args.exe.resolve(strict=True), info, api)
        browser.close()
