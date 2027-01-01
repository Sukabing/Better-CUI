"""用原版画布核对中键点端口的虚拟 Reroute、占用的输入和拖动画布。

只读仓库渐变示例。复用端口拖线的隔离 CPU 后端和网络白名单，不提交任务。
"""
import argparse
from importlib.metadata import version
import json
import os
import subprocess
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


def inspect(page, original, case, selection=()):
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
    if selection:
        page.evaluate("ids => app.canvas.selectNodes(ids.map(id => app.graph.getNodeById(id)))", selection)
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
    selected = page.evaluate("() => Array.from(app.canvas.selectedItems, n => Number(n.id))")
    assert sorted(selected) == sorted(selection), (name, selected, selection)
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
    return after


def check_saved(name, actual, expected):
    """检查图的两端，不能只比较边表。重开时 LiteGraph 会自行修复部分悬空引用。"""
    assert sorted(actual["links"]) == sorted(expected["links"]), name
    assert [n["id"] for n in actual["nodes"]] == [n["id"] for n in expected["nodes"]], name
    for a, b in zip(actual["nodes"], expected["nodes"], strict=True):
        assert a["type"] == b["type"], name
        assert all(abs(x - y) < 0.0001 for x, y in zip(a["pos"], b["pos"], strict=True)), name
        assert bool(a["flags"].get("collapsed")) == bool(b["flags"].get("collapsed")), name
        # 旧示例可省略未接线控件，原版加载后会自动补全。逐个核对实际引用的槽号。
        for side, field in (("inputs", "link"), ("outputs", "links")):
            def wired(node):
                return [(i, s[field]) for i, s in enumerate(node.get(side, [])) if s.get(field)]
            assert wired(a) == wired(b), (name, side, wired(a), wired(b))
        if a["type"] == "Reroute":
            assert a["size"] == b["size"], name
            for side in ("inputs", "outputs"):
                x, = a[side]
                y, = b[side]
                assert x["type"] == y["type"], (name, side, x, y)
                assert x.get("widget") == y.get("widget"), (name, side, x, y)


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
        assert page.evaluate("() => LiteGraph.middle_click_slot_add_default_node")
        original = json.loads((ROOT / "examples/gradient.json").read_bytes())
        graphs = {case[0]: inspect(page, original, case) for case in CASES}
        assert len(graphs) == 16
        # 直接添加节点不会清除已有选区。一起覆盖点选中节点和未选中节点两种情况。
        for case in CASES[:2]:
            for selection in ([case[1]], [2], [2, case[1]]):
                inspect(page, original, case, selection)
        reopened = 0
        if tests:
            subprocess.run([tests, "--ignored", "--exact", "app::middle_port_tests::middle_port_export"],
                           check=True, cwd=folder, timeout=90,
                           env=dict(os.environ, BETTER_CUI_MIDDLE_PORT_DIR=str(folder)))
            for name, expected in graphs.items():
                rust = json.loads((folder / f"{name}.json").read_bytes())
                check_saved(name, rust, expected)
                page.evaluate("async d => { await app.loadGraphData(d, true, true) }", rust)
                check_saved(name, capture(page), expected)
                reopened += 1
        browser.close()
    assert not get("/history")
    print(f"middle_port browser={len(graphs)} selections=6 reopened={reopened} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    parser.add_argument("--test-exe", type=Path, help="在原版重开 Rust 对照测试保存的工作流")
    args = parser.parse_args()
    tests = args.test_exe.resolve(strict=True) if args.test_exe else None
    with tempfile.TemporaryDirectory(prefix="better-middle-") as tmp:
        with backend(Path(tmp), args.no_wmi):
            verify(Path(tmp), tests)
