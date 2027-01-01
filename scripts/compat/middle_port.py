"""用原版画布核对中键点端口的虚拟 Reroute、占用的输入和拖动画布。

只读仓库渐变示例。复用端口拖线的隔离 CPU 后端和网络白名单，不提交任务。
"""
import argparse
from importlib.metadata import version
import json
from pathlib import Path
import tempfile

from playwright.sync_api import sync_playwright

from port_disconnect import BASE, ROOT, backend, capture, get

# 名称、节点、方向、槽索引、相对槽中心的画布偏移。边缘用例还会受节点外框约束。
CASES = [
    ("out", 1, True, 0, 0, 0), ("in", 5, False, 0, 0, 0),
    ("last", 6, False, 0, 0, 0), ("mask", 5, False, 2, 0, 0),
    ("widget", 1, False, 0, 8, 0), ("out_left", 1, True, 0, -15, -9),
    ("out_miss", 1, True, 0, -16, 0), ("out_edge", 1, True, 0, 10, 0),
    ("in_right", 5, False, 0, 14, 0), ("in_miss", 5, False, 0, 15, 0),
    ("next", 5, False, 0, 0, 10), ("drag", 1, True, 0, 0, 0),
    ("off", 1, True, 0, 0, 0), ("lock", 1, True, 0, 0, 0),
    ("fold", 1, True, 0, -5, 0), ("zoom", 1, True, 0, -14, 8),
]


def inspect(page, original, case):
    name, idx, out, slot, dx, dy = case
    page.evaluate("""async ([doc, name, id]) => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = name === 'zoom' ? 2 : 1; c.ds.offset[0] = 145; c.ds.offset[1] = 180
        c.read_only = name === 'lock'
        LiteGraph.middle_click_slot_add_default_node = name !== 'off'
        if (name === 'fold') app.graph.getNodeById(id).collapse()
        c.setDirty(true, true); c.deselectAll()
    }""", [original, name, idx])
    page.wait_for_timeout(300)
    # 使用布局稳定后的端口位置，避免将控件尚未排好时的坐标当作命中依据。
    sx, sy, bounds, count = page.evaluate("""([id, out, slot]) => {
        const n = app.graph.getNodeById(id)
        const p = out ? n.getOutputPos(slot) : n.getInputPos(slot)
        return [...p, [...n.getBounding()], (out ? n.outputs : n.inputs).length]
    }""", [idx, out, slot])
    scale = 2 if name == "zoom" else 1
    x, y = (sx + dx + 145) * scale, (sy + dy + 180) * scale
    assert page.evaluate("([x,y])=>document.elementFromPoint(x,y)===app.canvas.canvas", [x, y]), name
    before = capture(page)
    page.mouse.move(x, y)
    page.mouse.down(button="middle")
    down = capture(page)
    assert down["links"] == before["links"] and len(down["nodes"]) == len(before["nodes"]), name
    if name == "drag":
        page.mouse.move(x + 42, y + 26, steps=6)
    page.mouse.up(button="middle")
    page.wait_for_timeout(175)
    after = capture(page)
    offset = page.evaluate("() => [...app.canvas.ds.offset]")
    new = [n for n in after["nodes"] if n["type"] == "Reroute"]
    removed = [l for l in before["links"] if l not in after["links"]]
    added = [l for l in after["links"] if l not in before["links"]]
    assert offset == ([187, 206] if name == "drag" else [145, 180]), (name, offset)
    if name in {"out_miss", "out_edge", "in_miss", "drag", "off", "lock", "fold"}:
        assert not new and not removed and not added, name
        assert len(after["nodes"]) == len(before["nodes"]), name
    else:
        # 输入第 0 行的 y+10 已属于下一槽。定位公式使用同侧全部槽数，含控件。
        hit = 1 if name == "next" else slot
        expected_x = bounds[0] + (bounds[2] + 30 if out else -170)
        expected_y = sy + dy - 80 - 130 * (0.5 - (hit + 1) / count)
        node, = new
        assert len(after["nodes"]) == len(before["nodes"]) + 1, name
        assert node["id"] == 7 and node["size"] == [75, 26], (name, node)
        assert abs(node["pos"][0] - expected_x) < 1e-5, (name, node["pos"])
        assert abs(node["pos"][1] - expected_y) < 1e-5, (name, node["pos"])
        # 占用输入会被新输出直接替换，原来的源没有连到新节点上。
        prior = [] if out else [link for link in before["links"] if link[3:5] == [idx, hit]]
        assert removed == prior, (name, removed)
        kind = {"mask": "MASK", "widget": "INT"}.get(name, "IMAGE")
        expected = [6, idx, hit, 7, 0, kind] if out else [6, 7, 0, idx, hit, kind]
        assert added == [expected], (name, added)
    print(name, "at", sx + dx, sy + dy, "box", bounds, "count", count,
          "new", [(n["id"], n["pos"], n["size"]) for n in new],
          "removed", removed, "added", added, "offset", offset, flush=True)


def verify():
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
        assert page.evaluate("() => LiteGraph.middle_click_slot_add_default_node")
        original = json.loads((ROOT / "examples/gradient.json").read_bytes())
        for case in CASES:
            inspect(page, original, case)
        browser.close()
    assert not get("/history")
    print(f"middle_port browser={len(CASES)} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="better-middle-") as tmp:
        with backend(Path(tmp), args.no_wmi):
            verify()
