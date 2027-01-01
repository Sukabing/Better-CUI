"""在 LiteGraph 画布实测数字行越过箭头与上下限后折返。使用仓库样例和隔离 CPU 服务。"""
import argparse
from copy import deepcopy
from importlib.metadata import version
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import sync_playwright

from port_disconnect import ROOT, backend, capture, get, signature


def gesture(page, doc, zoom, mode, expected):
    page.evaluate("""async ([doc,z]) => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = z
        c.ds.offset[0] = 200 / z
        c.ds.offset[1] = 250 / z
        c.deselectAll()
        c.setDirty(true,true)
    }""", [doc, zoom])
    page.wait_for_timeout(200)
    before = capture(page)
    x, y = 200 + (20 if mode == "arrow" else 110) * zoom, 250 + 36 * zoom
    assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", [x, y])
    page.mouse.move(x, y)
    page.mouse.down()
    # 逐次移动 10 个逻辑像素。原版按每一步落点判断，不可一次跳至终点。
    page.mouse.move(x + (-100 if mode == "left" else 100), y, steps=10)
    if mode == "return":
        page.mouse.move(x + 60, y, steps=4)
    page.mouse.up()
    page.wait_for_timeout(150)
    after = capture(page)
    assert signature(before) == signature(after)
    old = {n["id"]: n for n in before["nodes"]}
    assert old[1]["widgets_values"][0] == 768
    old[1]["widgets_values"][0] = expected
    assert set(old) == {n["id"] for n in after["nodes"]}
    for node in after["nodes"]:
        for field in ("pos", "size", "widgets_values"):
            assert node.get(field) == old[node["id"]].get(field), (mode, zoom, field, node.get(field))
    print("number_zoom", mode, "scale", zoom, "width", expected, flush=True)


def reverse(page, original, case):
    """保留每个移动事件的观测值，避免只看松手值而漏掉越界期间的差异。"""
    node, start, moves, expected = case
    doc = deepcopy(original)
    doc["nodes"][node - 1]["widgets_values"][0] = start
    page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = 1
        c.ds.offset[0] = 200
        c.ds.offset[1] = 170
        c.deselectAll()
        c.setDirty(true,true)
    }""", doc)
    page.wait_for_timeout(200)
    before = capture(page)
    x, y = 310, 640 if node == 3 else 206
    assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", [x, y])
    page.mouse.move(x, y)
    page.mouse.down()
    got = []
    for dx in moves:
        x += dx
        page.mouse.move(x, y, steps=1)
        got.append(page.evaluate("id => app.graph.getNodeById(id).widgets[0].value", node))
    page.mouse.up()
    assert got == expected, (case, got)
    after = capture(page)
    assert signature(before) == signature(after)
    old = {n["id"]: n for n in before["nodes"]}
    assert old[node]["widgets_values"][0] == start
    old[node]["widgets_values"][0] = expected[-1]
    assert set(old) == {n["id"] for n in after["nodes"]}
    for n in after["nodes"]:
        for field in ("pos", "size", "widgets_values"):
            assert n.get(field) == old[n["id"]].get(field), (case, field, n.get(field))
    print("number_limits", node, start, moves, got, flush=True)


def verify(base):
    cases = json.loads(Path(__file__).with_suffix(".json").read_bytes())
    doc = json.loads((ROOT / "examples/reroute-branches.json").read_bytes())
    assert len(cases) == 4
    limits = json.loads(Path(__file__).with_name("number_limits.json").read_bytes())
    assert len(limits) == 8
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page(viewport={"width": 1440, "height": 900})
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(base + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(base + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.EmptyImage")
        page.wait_for_timeout(1800)
        if page.locator("[role=dialog]").count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(550)
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        for zoom, *values in cases:
            for mode, expected in zip(("right", "left", "arrow", "return"), values, strict=True):
                gesture(page, doc, zoom, mode, expected)
        for case in limits:
            reverse(page, doc, case)
        browser.close()
    assert not get("/history", base)
    print("number_zoom browser=16 submitted=0")
    print("number_limits browser=8 submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="better-number-zoom-") as folder:
        with backend(Path(folder), args.no_wmi, port=18221) as url:
            verify(url)
