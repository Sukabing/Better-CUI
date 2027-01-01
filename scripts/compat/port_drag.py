"""在隔离的 CPU ComfyUI 上检查端口按下位置、起拖前修饰键切换和松手结果。

与 Rust 共用 port_drag.json。每行依次是用例、起点、落点、按下偏移 x/y、
按下时键、移动时键和预期动作。选择操作额外给出节点编号。AfterControl
表示移动一段距离后才按 Ctrl。可选传入测试程序，在原版重开 Rust 保存的图。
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


def topology(doc, parked=None):
    # 原版重新分配迁移边的编号，Rust 保留已有编号。比较完整端口、方向与类型。
    if parked:
        # Ctrl 松手保留线头是 Rust 的扩展。只在回读 Rust 保存结果时检查额外的浮线。
        wire, = doc["floatingLinks"]
        point, = doc["extra"]["reroutes"]
        assert point["id"] == wire["parentId"] and point["pos"] == [495, -80]
        side = "output" if parked == "out" else "input"
        assert point["floating"]["slotType"] == side
        expected = (1, 0, -1, -1, "IMAGE") if parked == "out" else (-1, -1, 1, 0, "INT")
        actual = tuple(wire[k] for k in ("origin_id", "origin_slot", "target_id", "target_slot", "type"))
        assert actual == expected, actual
    else:
        assert not doc.get("floatingLinks")
    nodes = {int(n["id"]): n for n in doc["nodes"]}
    assert len(nodes) == len(doc["nodes"]) and set(nodes) in (set(range(1, 7)), set(range(1, 8)))
    clone = None
    if 7 in nodes:
        copy = nodes[7]
        assert all(s.get("link") is None for s in copy.get("inputs", []))
        assert not any(s.get("links") for s in copy.get("outputs", []))
        clone = (copy["type"], copy["pos"], copy.get("widgets_values"))
    return sorted(tuple(link[1:6]) for link in doc["links"]), clone


def gesture(page, original, case):
    name, start, end, dx, dy, first, second, kind = case[:8]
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
    endpoint = {
        "click": point, "nudge": [point[0] + 45, point[1] + 30],
        "zoom": [point[0] + 24, point[1] + 38],
    }.get(end, pts.get(end))
    for p in (point, endpoint):
        assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", p), name
    before = capture(page)
    page.mouse.move(*point)
    held = first.split("+") if first else []
    for key in held:
        page.keyboard.down(key)
    page.mouse.down()
    if kind == "clone":
        # 必须在起拖前看到副本，才能证明不是松手时才复制的。
        assert len(capture(page)["nodes"]) == 7, name
    if second == "AfterControl":
        page.mouse.move(point[0] + 60, point[1] + 10, steps=3)
        assert page.evaluate("() => app.canvas.linkConnector.isConnecting"), name
        second = "Control"
    moving = second.split("+") if second else []
    for key in reversed(held):
        if key not in moving:
            page.keyboard.up(key)
    for key in moving:
        if key not in held:
            page.keyboard.down(key)
    if end != "click":
        page.mouse.move(*endpoint, steps=9)
    connecting = page.evaluate("() => app.canvas.linkConnector.isConnecting")
    assert connecting == (kind not in ("control", "node", "clone", "select", "zoom")), name
    if kind in ("select", "zoom"):
        rect, scale = page.evaluate("() => [!!app.canvas.dragging_rectangle, app.canvas.ds.scale]")
        assert rect == (kind == "select" and end != "click"), name
        assert abs(scale - (0.62 if "Shift" in moving else 1)) < .001, (name, scale)
    page.mouse.up()
    for key in reversed(moving):
        page.keyboard.up(key)
    page.wait_for_timeout(200)
    after = capture(page)
    if kind in ("clone", "select", "zoom"):
        selected = page.evaluate("() => Array.from(app.canvas.selectedItems, n => Number(n.id))")
        expected = case[8] if kind == "select" else ([7] if kind == "clone" else [])
        assert sorted(selected) == expected, (name, selected)
    page.keyboard.press("Escape")
    # 除被拖的端口外，所有其他连接也必须完好。负对照要求确实移动了节点或数值。
    remove, add = {
        "transfer": ([2], (2, 0, 5, 0, "IMAGE")),
        "append": ([5], (1, 0, 6, 0, "IMAGE")),
        "move_first": ([2, 5], (1, 0, 6, 0, "IMAGE")),
        "move_second": ([3, 5], (2, 0, 6, 0, "IMAGE")),
        "node": ([], None), "control": ([], None), "search": ([], None), "clone": ([], None),
        "select": ([], None), "zoom": ([], None), "park": ([], None),
    }[kind]
    expected = [tuple(l[1:6]) for l in before["links"] if l[0] not in remove]
    if add:
        expected.append(add)
    links, clone = topology(after)
    assert links == sorted(expected), name
    old = {n["id"]: n for n in before["nodes"]}
    if kind == "clone":
        src = old[5 if start == "in" else 1]
        x, y = src["pos"]
        pos = [x + 5, y + 5] if end == "click" else [x + 50, y + 35]
        assert clone == (src["type"], pos, src.get("widgets_values")), (name, clone)
    else:
        assert clone is None, name
    originals = [n for n in after["nodes"] if n["id"] in old]
    moved = [n["id"] for n in originals if n["pos"] != old[n["id"]]["pos"]]
    changed = [n["id"] for n in originals
               if n.get("widgets_values") != old[n["id"]].get("widgets_values")]
    assert moved == ([1 if start == "out" else 5] if kind == "node" else []), (name, moved)
    assert changed == ([1] if kind == "control" else []), (name, changed)
    print(name, kind, "links", len(expected), flush=True)
    return links, clone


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
        assert len(graphs) == 29
        reopened = 0
        if tests:
            test = "app::link_tests::port_drag::export_for_browser"
            subprocess.run([tests, "--ignored", "--exact", test], check=True, cwd=folder,
                           env=dict(os.environ, BETTER_CUI_PORT_DRAG=str(folder)), timeout=90)
            for case in CASES:
                name = case[0]
                rust = json.loads((folder / f"{name}-rust.json").read_bytes())
                parked = case[1] if case[7] == "park" else None
                assert topology(rust, parked) == graphs[name], name
                page.evaluate("async d => { await app.loadGraphData(d, true, true) }", rust)
                assert topology(capture(page), parked) == graphs[name], name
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
