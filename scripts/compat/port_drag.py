"""在隔离的 CPU ComfyUI 上检查端口按下位置、起拖前修饰键切换和松手结果。

与 Rust 共用 port_drag.json。每行依次是用例、起点、落点、按下偏移 x/y、
按下时键、移动时键和预期动作。可选传入测试程序，在原版重开 Rust 保存的图。
"""
import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import sync_playwright

from port_disconnect import BASE, ROOT, backend, capture, get

CASES = json.loads(Path(__file__).with_suffix(".json").read_bytes())


def topology(doc):
    # 原版重新分配迁移边的编号，Rust 保留已有编号。比较完整端口、方向与类型。
    assert len(doc["nodes"]) == 6 and not doc.get("floatingLinks")
    return sorted(tuple(link[1:6]) for link in doc["links"])


def gesture(page, original, case):
    name, start, end, dx, dy, first, second, kind = case
    page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = 1; c.ds.offset[0] = 145; c.ds.offset[1] = 180
        c.setDirty(true, true); c.deselectAll()
    }""", original)
    # 等待控件布局，避免把尚未完成测量的输入当作普通端口。
    page.wait_for_timeout(300)
    pts = page.evaluate("""() => {
        const n = i => app.graph.getNodeById(i), at = ([x, y]) => [x+145, y+180]
        return {
            out: at(n(1).getOutputPos(0)), out2: at(n(2).getOutputPos(0)),
            in: at(n(5).getInputPos(0)), in2: at(n(6).getInputPos(0)),
            widget: at(n(1).getInputPos(0)), blank: [640, 100],
            inputRect: [...n(5).inputs[0].boundingRect],
            widgetRect: [...n(1).inputs[0].boundingRect]
        }
    }""")
    assert pts["inputRect"][2:] == [20, 20] and pts["widgetRect"][2:] == [15, 20]
    point = [pts[start][0] + dx, pts[start][1] + dy]
    for p in (point, pts[end]):
        assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", p), name
    before = capture(page)
    page.mouse.move(*point)
    if first:
        page.keyboard.down(first)
    page.mouse.down()
    if first:
        page.keyboard.up(first)
    if second:
        page.keyboard.down(second)
    page.mouse.move(*pts[end], steps=9)
    connecting = page.evaluate("() => app.canvas.linkConnector.isConnecting")
    assert connecting == (kind not in ("control", "node")), name
    page.mouse.up()
    if second:
        page.keyboard.up(second)
    page.wait_for_timeout(200)
    after = capture(page)
    page.keyboard.press("Escape")
    # 除被拖的端口外，所有其他连接也必须完好。负对照要求确实移动了节点或数值。
    remove, add = {
        "transfer": ([2], (2, 0, 5, 0, "IMAGE")),
        "append": ([5], (1, 0, 6, 0, "IMAGE")),
        "move_first": ([2, 5], (1, 0, 6, 0, "IMAGE")),
        "move_second": ([3, 5], (2, 0, 6, 0, "IMAGE")),
        "node": ([], None), "control": ([], None), "search": ([], None),
    }[kind]
    expected = [tuple(l[1:6]) for l in before["links"] if l[0] not in remove]
    if add:
        expected.append(add)
    assert topology(after) == sorted(expected), name
    old = {n["id"]: n for n in before["nodes"]}
    moved = [n["id"] for n in after["nodes"] if n["pos"] != old[n["id"]]["pos"]]
    changed = [n["id"] for n in after["nodes"]
               if n.get("widgets_values") != old[n["id"]].get("widgets_values")]
    assert moved == ([1 if start == "out" else 5] if kind == "node" else []), (name, moved)
    assert changed == ([1] if kind == "control" else []), (name, changed)
    print(name, kind, "links", len(expected), flush=True)
    return topology(after)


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
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        original = json.loads((ROOT / "examples/gradient.json").read_bytes())
        graphs = {case[0]: gesture(page, original, case) for case in CASES}
        assert len(graphs) == 11
        reopened = 0
        if tests:
            test = "app::link_tests::port_drag::export_for_browser"
            subprocess.run([tests, "--ignored", "--exact", test], check=True, cwd=folder,
                           env=dict(os.environ, BETTER_CUI_PORT_DRAG=str(folder)), timeout=90)
            for name, expected in graphs.items():
                rust = json.loads((folder / f"{name}-rust.json").read_bytes())
                page.evaluate("async d => { await app.loadGraphData(d, true, true) }", rust)
                assert topology(capture(page)) == expected, name
                reopened += 1
        browser.close()
    assert not get("/history")
    print(f"port_drag browser={len(graphs)} reopened={reopened} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    args = parser.parse_args()
    tests = args.test_exe.resolve(strict=True) if args.test_exe else None
    with tempfile.TemporaryDirectory(prefix="better-drag-") as tmp:
        with backend(Path(tmp), args.no_wmi):
            verify(Path(tmp), tests)
