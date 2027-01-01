"""用原前端的真实鼠标事件检查 Ctrl+Alt 断线和接回悬空输入树。

仅载入仓库示例。启动隔离的 CPU ComfyUI，禁止自定义节点、外部网页和提交。
浏览器输出交给 Rust 测试程序逐条比对，随后在原版重新载入 Rust 保存的工作流。
"""
import argparse
from contextlib import contextmanager
from copy import deepcopy
from importlib.metadata import version
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
from urllib.request import build_opener, ProxyHandler

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
BASE = "http://127.0.0.1:18226"
LOCAL = build_opener(ProxyHandler({}))
# 先在原版侧确认真实触发了手势，再由 Rust 对照端点、编号和整条分线点路径。
# 防止因画布被弹窗遮住、点击未命中而只比较两份未改动的工作流。
CASES = {
    "output": (4, 2, 3), "input": (6, 1, 3), "leaf": (5, 1, 3),
    "root": (6, 0, 3), "shared": (6, 0, 1), "clear": (4, 1, 2),
    "move": (4, 2, 3), "continued": (5, 2, 3),
}


def get(route, base=BASE):
    with LOCAL.open(base + route, timeout=5) as response:
        return json.load(response)


@contextmanager
def backend(folder, no_wmi, port=18226):
    """只管理本次创建的子进程。并行对照使用不同端口，探测和回放必须指向同一实例。"""
    base = f"http://127.0.0.1:{port}"
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", port))
    for name in ("input", "output", "temp", "user", "custom_nodes"):
        (folder / name).mkdir()
    env = dict(os.environ, PYTHONPATH=str(ROOT / "target/test-venv/Lib/site-packages"),
               CUDA_VISIBLE_DEVICES="-1", TORCH_HOME=str(folder), HF_HOME=str(folder),
               PYTHONDONTWRITEBYTECODE="1", TEMP=str(folder), TMP=str(folder))
    cmd = [sys._base_executable, "-B", "-s", "-X", "utf8"]
    if no_wmi:
        cmd += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd += [str(ROOT / "target/comfy-test/main.py"), "--offline", "--cpu", "--cache-none",
            "--listen", "127.0.0.1", "--port", str(port), "--disable-all-custom-nodes",
            "--disable-auto-launch", "--database-url", "sqlite:///:memory:",
            "--base-directory", str(folder)]
    for name in ("input", "output", "temp", "user"):
        cmd += [f"--{name}-directory", str(folder / name)]
    log = folder / "backend.log"
    with log.open("xb") as stream:
        proc = subprocess.Popen(cmd, cwd=folder, env=env, stdout=stream, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            deadline = time.monotonic() + 180
            while proc.poll() is None and time.monotonic() < deadline:
                try:
                    stats = get("/system_stats", base)
                except OSError:
                    time.sleep(.25)
                    continue
                assert [d["type"] for d in stats["devices"]] == ["cpu"]
                print("CPU ComfyUI", stats["system"]["comfyui_version"], flush=True)
                yield base
                return
            raise RuntimeError(log.read_text("utf8", errors="replace")[-1000:])
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=30)


def capture(page):
    # 浏览器序列化的临时对象含 Proxy，先通过 JSON 固定当下状态，避免手势改变旧快照。
    return page.evaluate("() => JSON.parse(JSON.stringify(app.graph.serialize()))")


def signature(doc):
    """忽略画布视口、选择和绘制顺序。比较普通边、浮线方向、点坐标及 parentId 关系。"""
    def points(p):
        return (p["id"], p.get("parentId"), tuple(round(v, 3) for v in p["pos"]),
                sorted(p.get("linkIds") or []), (p.get("floating") or {}).get("slotType"))

    extra = doc.get("extra") or {}
    return (sorted(doc["links"]),
            sorted((x["id"], x["origin_id"], x["origin_slot"], x["target_id"], x["target_slot"],
                    x["type"], x["parentId"]) for x in doc.get("floatingLinks") or []),
            sorted(points(p) for p in extra.get("reroutes") or []),
            sorted((x["id"], x["parentId"]) for x in extra.get("linkExtensions") or []))


def gesture(page, name, original, folder):
    doc = deepcopy(original)
    if name == "shared":
        # 第 2、6 条边不仅共用起点，还要共用末点。
        doc["extra"]["reroutes"].pop()
        doc["extra"]["reroutes"][-1]["linkIds"] = [2, 6]
        doc["extra"]["linkExtensions"][-1]["parentId"] = 2
    src, dst = page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas, g = app.graph
        c.ds.scale = 1; c.ds.offset[0] = 145; c.ds.offset[1] = 285
        c.setDirty(true,true); c.deselectAll()
        const at = ([x,y]) => [x+145,y+285]
        return [at(g.getNodeById(1).getOutputPos(0)), at(g.getNodeById(5).getInputPos(0))]
    }""", doc)
    page.wait_for_timeout(350)
    # 不能把落在首启模板弹窗中的点击算作阴性对照。
    point = dst if name == "input" else src
    assert page.evaluate("([x,y])=>document.elementFromPoint(x,y)===app.canvas.canvas", point)
    before = capture(page)
    mods = ["Control"]
    if name != "ctrl":
        mods.append("Alt")
    if name == "shift":
        mods.append("Shift")
    page.mouse.move(*point)
    for key in mods:
        page.keyboard.down(key)
    page.mouse.down()
    page.wait_for_timeout(80)
    down = capture(page)
    for key in reversed(mods):
        page.keyboard.up(key)
    if name == "continued":
        page.mouse.move(*dst, steps=8)
    page.mouse.up()
    page.wait_for_timeout(160)
    if name in ("ctrl", "shift"):
        assert signature(before) == signature(down) == signature(capture(page))
        return
    assert len(down["links"]) == (6 if name == "input" else 4)
    assert len(down["floatingLinks"]) == (1 if name == "input" else 2)
    if name in ("root", "leaf", "shared", "move"):
        root = (145 + 325, 285 + 110)
        tip = (145 + 484, 285 + 120)
        start = root if name == "move" else src
        end = {"root": root, "move": (root[0] + 20, root[1] + 10)}.get(name, tip)
        page.mouse.move(*start)
        page.mouse.down()
        page.mouse.move(*end, steps=10)
        page.mouse.up()
    elif name == "clear":
        page.mouse.move(*dst)
        page.keyboard.down("Control")
        page.keyboard.down("Alt")
        page.mouse.click(*dst)
        page.keyboard.up("Alt")
        page.keyboard.up("Control")
    page.wait_for_timeout(220)
    after = capture(page)
    counts = (len(after["links"]), len(after.get("floatingLinks") or []),
              len(after["extra"]["reroutes"]))
    assert counts == CASES[name], (name, counts)
    for tag, graph in (("before", before), ("down", down), ("after", after)):
        (folder / f"{name}-{tag}.json").write_text(json.dumps(graph), encoding="utf8")
    print(name, "links", counts[0], "floating", counts[1], "points", counts[2], flush=True)


def verify(folder, tests):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page(viewport={"width": 1440, "height": 900})
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BASE + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(BASE + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.EmptyImage")
        page.wait_for_timeout(1800)
        if page.locator("[role=dialog]").count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(550)
        assert page.evaluate("()=>LiteGraph.ctrl_alt_click_do_break_link && !LiteGraph.vueNodesMode")
        original = json.loads((ROOT / "examples/reroute-branches.json").read_bytes())
        for name in (*CASES, "ctrl", "shift"):
            gesture(page, name, original, folder)
        case = "canvas::disconnect_port::tests::browser_port_tree"
        result = subprocess.run([tests, "--ignored", "--exact", case, "--nocapture"],
                                cwd=folder, env=dict(os.environ, BETTER_CUI_PORT_CASES=str(folder)),
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
        print(result.stdout.decode("utf8", errors="replace"), flush=True)
        result.check_returncode()
        assert b"browser_port_tree cases=8 down=8 after=8" in result.stdout
        for name in CASES:
            rust = json.loads((folder / f"{name}-rust.json").read_bytes())
            original = json.loads((folder / f"{name}-after.json").read_bytes())
            page.evaluate("async d => { await app.loadGraphData(d, true, true) }", rust)
            reopened = capture(page)
            assert signature(original) == signature(reopened), (name, signature(original), signature(reopened))
        browser.close()
    assert not get("/history")
    print("port_disconnect browser_reopen=8 negative=2 submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", required=True, type=Path)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    args = parser.parse_args()
    tests = args.test_exe.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="better-port-") as tmp:
        folder = Path(tmp)
        with backend(folder, args.no_wmi):
            verify(folder, tests)
