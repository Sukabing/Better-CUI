"""原版画布松线基准。使用仓库渐变示例、临时 CPU 后端和一次性 Edge 上下文。

仅在鼠标松开前改变 Shift，避免把拖线开始时的换源手势混入松线动作。
记录菜单和搜索框关闭前后的连线，区分真正断线、暂存线头和打开搜索。
传入 --test-exe 时，Rust 共用本次操作表及节点目录，导出后再逐份在原版重开。
"""
import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import sync_playwright

from port_disconnect import ROOT, backend, capture, get

SEARCH, MENU, NONE = "search box", "context menu", "no action"
# LiteGraph 按声明顺序取前五项，首个 Reroute 与上方的 Add Reroute 是两个不同操作。
COMMON = ["Add Node", "Add Reroute", "Search", "Reroute"]
IMAGE = ["IMAGE | IMAGE", *COMMON, "VAEEncode", "VAEEncodeForInpaint", "SaveImage", "PreviewImage"]
WIDTH = ["width | INT", *COMMON, "GetImageSize", "GetLatentSize", "TrainLoraNode", "GetAudioLatentSize"]
BLANK = [495, -80]


def state(page):
    return page.evaluate("""() => ({
        release: window.releases,
        connecting: app.canvas.linkConnector.isConnecting,
        menus: [...document.querySelectorAll('.litecontextmenu')].map(el => el.innerText.split('\\n')),
        input: document.activeElement.tagName === 'INPUT',
    })""")


def release(page, original, start, end, shift):
    page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = 1; c.ds.offset[0] = 145; c.ds.offset[1] = 180
        c.setDirty(true, true); c.deselectAll()
        window.releases.length = 0
    }""", original)
    page.wait_for_timeout(300)
    points = page.evaluate("""blank => {
        const n = i => app.graph.getNodeById(i)
        const at = ([x, y]) => [x + 145, y + 180]
        const [x, y] = n(5).getInputPos(0)
        return {
            out: at(n(1).getOutputPos(0)), widget: at(n(1).getInputPos(0)),
            move: at([x, y]), dest: at(n(6).getInputPos(0)), blank: at(blank),
            near: at([x - 25, y]), edge: at([x - 35, y])
        }
    }""", BLANK)
    for p in (points[start], points[end]):
        assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", p), p
    page.mouse.move(*points[start])
    page.mouse.down()
    page.mouse.move(*points[end], steps=12)
    # 原版在绘制时检查 35 个世界单位的断线圆。确保已绘制拖动终点再释放。
    page.wait_for_timeout(250)
    assert page.evaluate("() => app.canvas.linkConnector.isConnecting")
    if shift:
        page.keyboard.down("Shift")
    page.mouse.up()
    if shift:
        page.keyboard.up("Shift")
    page.wait_for_timeout(500)
    return state(page)


def check_graph(doc, original, start, end, action, step):
    """比较全部边，尤其检查迁移时旧 2 号边是否移除，不能仅按边数判断。"""
    created = step in ("Reroute", "PreviewImage")
    disconnect = start == "move" and (action != MENU or step == "outside" or created)
    skip = {2} if disconnect else {5} if end == "dest" else set()
    edges = [edge for edge in original["links"] if edge[0] not in skip]
    if created or end == "dest":
        edges.append([6, 1, 0, 7 if created else 6, 0, "IMAGE"])
    assert sorted(doc["links"]) == edges, doc["links"]
    nodes = {n["id"]: n for n in doc["nodes"]}
    assert sorted(nodes) == list(range(1, 8 if created else 7))
    assert nodes[5]["inputs"][0]["link"] == (None if disconnect else 2)
    if created:
        node = nodes[7]
        assert node["pos"] == BLANK and node["type"] == step and node["inputs"][0]["link"] == 6
        if step == "Reroute":
            assert node["size"] == [75, 26] and node["outputs"][0]["type"] == "IMAGE"
    if step == "Add Reroute":
        # “添加分线点”产生悬空边而不是建议列表里的旧版 Reroute 节点。
        wire, = doc["floatingLinks"]
        point, = doc["extra"]["reroutes"]
        assert point["pos"] == BLANK and point["id"] == wire["parentId"] == 1
        assert point["floating"]["slotType"] == ("input" if start == "widget" else "output")
        actual = [wire[k] for k in ("id", "origin_id", "origin_slot", "target_id", "target_slot", "type")]
        assert actual == ([6, -1, -1, 1, 0, "INT"] if start == "widget" else [6, 1, 0, -1, -1, "IMAGE"])
    else:
        assert not doc.get("floatingLinks") and not doc["extra"].get("reroutes")


def run_case(page, original, start, end, shift, action, step):
    # 只有空白松线才派发 dropped-on-canvas。近处断开旧线和命中节点都不派发。
    current = release(page, original, start, end, shift)
    expected = [shift, action != NONE] if action is not None else []
    assert current["release"] == expected, current
    assert current["connecting"] == (action in (MENU, SEARCH)), current
    assert current["input"] == (action == SEARCH), current
    menu = WIDTH if start == "widget" else IMAGE
    assert current["menus"] == ([menu] if action == MENU else []), current
    if action == MENU:
        assert capture(page)["links"] == original["links"]
        if step == "outside":
            page.mouse.click(1030, 601)
        elif step == "esc":
            # 画布收到 Esc 先重置连接。菜单还在，点外部再关菜单，旧边应保留。
            page.keyboard.press("Escape")
            assert not state(page)["connecting"]
            page.mouse.click(1030, 601)
        else:
            page.locator(".litecontextmenu").get_by_text(step, exact=True).click(timeout=3000)
            page.wait_for_timeout(380)
            if step == "Add Node":
                menus = state(page)["menus"]
                assert len(menus) == 2 and menus[0] == menu and len(menus[1]) >= 2, menus
                page.mouse.click(1200, 700)
            if step == "Search":
                search = state(page)
                assert search["connecting"] and search["input"] and not search["menus"], search
                page.keyboard.press("Escape")
    elif action == SEARCH:
        # 搜索有文本焦点，Esc 走弹窗关闭路径，移动中的旧边在关闭时才断开。
        assert capture(page)["links"] == original["links"]
        page.keyboard.press("Escape")
    page.wait_for_timeout(320)
    final = state(page)
    assert not final["connecting"] and not final["input"] and not final["menus"], final
    doc = capture(page)
    check_graph(doc, original, start, end, action, step)
    print(start, end, "shift" if shift else "plain", action, step, "links", len(doc["links"]), flush=True)


def check_saved(doc, original, case):
    start, end, _, action, step = case
    check_graph(doc, original, start, end, action, step)
    # 边表正确时仍可能残留孤立的端口引用。原版重开可能自行修复，必须先查原文件。
    inputs = {}
    outputs = {}
    for node in doc["nodes"]:
        for index, slot in enumerate(node.get("inputs", [])):
            if slot.get("link") is not None:
                inputs[node["id"], index] = slot["link"]
        for index, slot in enumerate(node.get("outputs", [])):
            if slot.get("links"):
                outputs[node["id"], index] = sorted(slot["links"])
    expected_in = {}
    expected_out = {}
    for edge, source, out_slot, target, in_slot, _ in doc["links"]:
        expected_in[target, in_slot] = edge
        expected_out.setdefault((source, out_slot), []).append(edge)
    assert inputs == expected_in, (case, inputs, expected_in)
    assert outputs == {k: sorted(v) for k, v in expected_out.items()}, (case, outputs, expected_out)


def reopen(page, base, tests, folder, original, cases):
    # 脚本按本次隔离后端的声明顺序提供 object_info。不能排序，前五项建议受它影响。
    folder.mkdir()
    for filename, data in (("cases", cases), ("object_info", get("/object_info", base))):
        (folder / f"{filename}.json").write_text(json.dumps(data, ensure_ascii=False), encoding="utf8")
    subprocess.run([tests, "--ignored", "--exact", "app::release_tests::release_browser_export",
                    "--nocapture"], check=True, cwd=folder, timeout=150,
                   env=dict(os.environ, BETTER_CUI_RELEASE_DIR=str(folder)))
    for i, case in enumerate(cases):
        doc = json.loads((folder / f"{i}.json").read_bytes())
        check_saved(doc, original, case)
        page.evaluate("async doc => { await app.loadGraphData(doc, true, true) }", doc)
        check_saved(capture(page), original, case)
        print("reopened", i, *case, flush=True)
    return len(cases)


def verify(base, tests, folder):
    cases = [
        ("out", "blank", False, SEARCH, "esc"),
        ("out", "blank", True, MENU, "Add Node"),
        ("out", "blank", True, MENU, "Add Reroute"),
        ("widget", "blank", True, MENU, "Add Reroute"),
        ("out", "blank", True, MENU, "Search"),
        ("out", "blank", True, MENU, "Reroute"),
        ("out", "blank", True, MENU, "PreviewImage"),
        ("out", "dest", True, None, "connect"),
        ("out", "widget", True, None, "reject"),
        ("move", "near", True, None, "disconnect"),
        ("move", "edge", True, MENU, "esc"),
        ("move", "blank", True, MENU, "outside"),
        ("move", "blank", True, MENU, "PreviewImage"),
        ("move", "blank", False, SEARCH, "esc"),
    ]
    # 使用当前端口地址，包括历史与队列检查。不得回退到共用脚本的默认端口。
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page(viewport={"width": 1440, "height": 900}, service_workers="block")
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(base + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(base + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.EmptyImage")
        page.wait_for_timeout(1800)
        if page.locator("[role=dialog]").count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(550)
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        defaults = page.evaluate("""() => {
            window.releases = []
            app.canvas.linkConnector.events.addEventListener('dropped-on-canvas', e => {
                window.releases.push(e.detail.shiftKey)
                setTimeout(() => window.releases.push(e.defaultPrevented), 0)
            })
            return ['Comfy.LinkRelease.Action','Comfy.LinkRelease.ActionShift','Comfy.NodeSuggestions.number']
                .map(k => app.ui.settings.getSettingValue(k))
        }""")
        assert defaults == [SEARCH, MENU, 5], defaults
        original = json.loads((ROOT / "examples/gradient.json").read_bytes())
        for case in cases:
            run_case(page, original, *case)
        # 单独改两个设置，确认选择依据是释放时 Shift，且无动作仍会清除移动旧边。
        overrides = [("out", False, NONE, "noop"), ("move", True, NONE, "disconnect"),
                     ("out", False, MENU, "outside"), ("out", True, SEARCH, "esc")]
        for start, shift, action, step in overrides:
            page.evaluate("""([shift, action]) => app.ui.settings.setSettingValue(
                'Comfy.LinkRelease.Action' + (shift ? 'Shift' : ''), action)""", [shift, action])
            run_case(page, original, start, "blank", shift, action, step)
        all_cases = cases + [(start, "blank", shift, action, step)
                             for start, shift, action, step in overrides]
        assert len(all_cases) == 18
        reopened = reopen(page, base, tests, folder, original, all_cases) if tests else 0
        browser.close()
    assert not get("/history", base)
    queue = get("/queue", base)
    assert queue["queue_running"] == queue["queue_pending"] == []
    print(f"release_reference defaults={len(cases)} overrides={len(overrides)} reopened={reopened} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    parser.add_argument("--test-exe", type=Path, help="启用 Rust 事件回放并在原版重开其结果")
    args = parser.parse_args()
    tests = args.test_exe.resolve(strict=True) if args.test_exe else None
    with tempfile.TemporaryDirectory(prefix="better-release-") as tmp:
        with backend(Path(tmp), args.no_wmi, port=18227) as base:
            verify(base, tests, Path(tmp) / 'rust-release')
