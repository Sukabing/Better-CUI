"""用真实鼠标验证 Ctrl 先后次序、框选边界和既有选择。仅使用仓库分线样例。

共享数据各列为名称、起点、终点、Ctrl 时机、动作、选中的节点和分线点。
early 在鼠标按下之前按 Ctrl，移动之前松开。late 在按下之后、移动之前加 Ctrl。
"""
import argparse
from importlib.metadata import version
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import sync_playwright

from port_disconnect import BASE, ROOT, backend, capture, get, signature


def gesture(page, doc, row):
    name, start, end, timing, action, nodes, points = row
    page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = 1
        c.ds.offset[0] = 145
        c.ds.offset[1] = 245
        c.deselectAll()
        c.selectNodes([app.graph.getNodeById(6)])
        c.setDirty(true, true)
    }""", doc)
    page.wait_for_timeout(300)
    before = capture(page)
    x, y = start
    dx, dy = end[0] - x, end[1] - y
    x += 145
    y += 245
    assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", [x, y]), name
    assert page.evaluate("() => app.canvas.selectedItems.has(app.graph.getNodeById(6))"), name
    page.mouse.move(x, y)
    if timing == "early":
        page.keyboard.down("Control")
    page.mouse.down()
    if timing == "early":
        page.keyboard.up("Control")
    elif timing == "late":
        page.keyboard.down("Control")
    page.mouse.move(x + dx, y + dy, steps=9)
    rect = page.evaluate("() => app.canvas.dragging_rectangle && [...app.canvas.dragging_rectangle]")
    assert rect == ([*start, dx, dy] if action == "select" else None), (name, rect)
    page.mouse.up()
    if timing == "late":
        page.keyboard.up("Control")
    page.wait_for_timeout(160)
    after = capture(page)
    # 节点编号和分线点编号各自独立，不能只比较选中 ID 的并集。
    selected, marks, offset = page.evaluate("""() => {
        const c = app.canvas, g = app.graph, selected = [...c.selectedItems]
        const ids = a => a.map(x => Number(x.id)).sort((a,b) => a-b)
        return [ids(selected.filter(x => g._nodes.includes(x))),
                ids(selected.filter(x => g.reroutes.get(x.id) === x)), [...c.ds.offset]]
    }""")
    assert (selected, marks) == (nodes, points), (name, selected, marks)
    assert offset == ([145 + dx, 245 + dy] if action == "pan" else [145, 245]), (name, offset)
    # 复核所有节点和原来的七条边。分线点移动只能改变第一个点的坐标。
    if action == "point":
        before["extra"]["reroutes"][0]["pos"] = end
    assert signature(before) == signature(after), name
    old = {n["id"]: n for n in before["nodes"]}
    if action in ("node", "resize"):
        old[1]["pos"] = [dx, dy]
    if action == "resize":
        old[1]["size"] = [260, 162]
    if action == "number":
        old[1]["widgets_values"][0] = 813
    assert set(old) == {n["id"] for n in after["nodes"]}
    for node in after["nodes"]:
        for field in ("pos", "size", "widgets_values"):
            assert node.get(field) == old[node["id"]].get(field), (name, node["id"], field)
    print(name, action, "nodes", selected, "points", marks, flush=True)


def verify():
    cases = json.loads(Path(__file__).with_suffix(".json").read_bytes())
    assert len({row[0] for row in cases}) == len(cases) == 16
    doc = json.loads((ROOT / "examples/reroute-branches.json").read_bytes())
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
        for row in cases:
            gesture(page, doc, row)
        browser.close()
    assert not get("/history")
    print(f"drag_order browser={len(cases)} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="better-drag-order-") as tmp:
        with backend(Path(tmp), args.no_wmi):
            verify()
