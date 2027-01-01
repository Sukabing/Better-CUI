"""独立检查 1.58.5 的按键顺序与松线，使用临时 CPU 后端，不提交任务。

只加载仓库示例及其双支副本。每次按下鼠标前、拖动期间、弹窗打开时和
关闭后均核对边表与插槽，避免只看终态漏掉提前断线、复制或菜单方向错误。
传入 --test-exe 时，Rust 通过 egui 回放同一操作表，原版重开每份导出图。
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

SHIFT = ("Shift",)
TRIPLE = ("Control", "Alt", "Shift")
COMMON = ["Add Node", "Add Reroute", "Search", "Reroute"]
DOWNSTREAM = ["IMAGE | IMAGE", *COMMON, "VAEEncode", "VAEEncodeForInpaint", "SaveImage", "PreviewImage"]
UPSTREAM = ["destination | IMAGE", *COMMON, "VAEDecode", "SaveImage", "PreviewImage", "LoadImage"]


def sample(double):
    doc = json.loads((ROOT / "examples/gradient.json").read_bytes())
    if double:
        # 让背景色同时连到 destination 和 source，保留边号以区分换源、断线和重建。
        doc["links"][2][1] = 1
        doc["nodes"][0]["outputs"][0]["links"].append(3)
        doc["nodes"][1]["outputs"][0]["links"] = []
    return doc


def state(page):
    return page.evaluate("""() => ({
        drop: window.drops,
        connecting: app.canvas.linkConnector.isConnecting,
        menus: [...document.querySelectorAll('.litecontextmenu')].map(e => e.innerText.split('\\n')),
        input: document.activeElement.tagName === 'INPUT'
    })""")


def check(doc, original, name, *, remove=(), add=(), insert=None, park=None):
    """检查边号和双向索引。空列表和 null 视为无连接，忽略视图及绘制顺序。"""
    want = [link for link in original["links"] if link[0] not in remove] + list(add)
    assert sorted(doc["links"]) == want, (name, doc["links"], want)
    nodes = {node["id"]: node for node in doc["nodes"]}
    assert sorted(nodes) == list(range(1, 8 if insert else 7)), (name, sorted(nodes))
    for node in original["nodes"]:
        actual = nodes[node["id"]]
        assert actual["type"] == node["type"] and actual["pos"] == node["pos"], name
    if insert:
        assert nodes[7]["type"] == insert and nodes[7]["pos"] == [495, -80], (name, nodes[7])
    expected_inputs, expected_outputs = {}, {}
    for key, source, output, target, slot, ty in want:
        assert (target, slot) not in expected_inputs, name
        expected_inputs[target, slot] = key
        expected_outputs.setdefault((source, output), []).append(key)
    ins = {(n["id"], i): s["link"] for n in doc["nodes"]
           for i, s in enumerate(n.get("inputs", [])) if s.get("link") is not None}
    outs = {(n["id"], i): sorted(s["links"]) for n in doc["nodes"]
            for i, s in enumerate(n.get("outputs", [])) if s.get("links")}
    assert ins == expected_inputs and outs == expected_outputs, (name, ins, outs)
    if not park:
        assert not doc.get("floatingLinks") and not doc["extra"].get("reroutes"), name
        return
    wire, = doc["floatingLinks"]
    point, = doc["extra"]["reroutes"]
    assert point["pos"] == [495, -80] and point["id"] == wire["parentId"] == 1, name
    assert point["floating"]["slotType"] == park, (name, point)
    endpoints = [wire[k] for k in ("id", "origin_id", "origin_slot", "target_id", "target_slot", "type")]
    assert endpoints == ([6, -1, -1, 5, 0, "IMAGE"] if park == "input" else [6, 1, 0, -1, -1, "IMAGE"]), name


def result(doc, original, name, change, double):
    """独立于事件序列声明预期。特殊情况下多条旧边只产生一条悬空输入线。"""
    old = (2, 3) if double else (2,)
    if change == "keep":
        check(doc, original, name)
    elif change == "disconnect":
        check(doc, original, name, remove=old)
    elif change == "occupied":
        check(doc, original, name, remove=(2, 5), add=[[6, 1, 0, 6, 0, "IMAGE"]])
    elif change in ("input", "output"):
        check(doc, original, name, remove=old, park=change)
    else:
        assert change in ("replace", "LoadImage", "PreviewImage", "Reroute"), name
        insert = None if change == "replace" else change
        source = 7 if insert else 2
        links = [[6 + i, source, 0, 5, i, "IMAGE"] for i in range(len(old))]
        check(doc, original, name, remove=old, add=links, insert=insert)


def gesture(page, start, double, first, last, action, change, end="blank", early=False):
    original = sample(double)
    # early 会改变移动阶段的修饰键，导出时仍要传给 Rust 鼠标按下那一刻的原始组合。
    down = "+".join(first)
    name = (start, 2 if double else 1, "+".join(first), "+".join(last), action, end, early)
    page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = 1; c.ds.offset[0] = 145; c.ds.offset[1] = 180
        c.deselectAll(); c.setDirty(true, true)
        window.drops.length = 0
    }""", original)
    page.wait_for_timeout(280)
    pts = page.evaluate("""() => {
        const n = i => app.graph.getNodeById(i), at = ([x,y]) => [x+145, y+180]
        const [x,y] = n(5).getInputPos(0)
        return {out: at(n(1).getOutputPos(0)), move: at([x,y]), near: at([x-25,y]),
                other: at(n(2).getOutputPos(0)), dest: at(n(6).getInputPos(0)), blank: [640,100]}
    }""")
    for point in (pts[start], pts[end]):
        assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", point), name
    check(capture(page), original, name)
    page.mouse.move(*pts[start])
    for key in first:
        page.keyboard.down(key)
    page.mouse.down()
    # early 只改变按键释放的时点，便于区分起拖手势和松线动作。
    if early:
        for key in reversed(first):
            page.keyboard.up(key)
        first = ()
    page.mouse.move(*pts["blank" if end == "near" else end], steps=10)
    page.wait_for_timeout(185)
    # 让原版先绘制断线圆外的一帧，再回到圆内，不能直接拖到近点。
    if end == "near":
        page.mouse.move(*pts["near"], steps=10)
        page.wait_for_timeout(170)
    assert state(page)["connecting"], name
    check(capture(page), original, name)
    for key in reversed(first):
        if key not in last:
            page.keyboard.up(key)
    for key in last:
        if key not in first:
            page.keyboard.down(key)
    page.mouse.up()
    for key in reversed(last):
        page.keyboard.up(key)
    page.wait_for_timeout(400)
    opened = state(page)
    direct = action == "direct"
    menu = UPSTREAM if start == "out" and first == SHIFT else DOWNSTREAM
    expected = [menu] if last and not direct else []
    assert opened["drop"] == ([] if direct else [bool(last), True]), (name, opened)
    assert opened["connecting"] == (not direct), (name, opened)
    assert opened["input"] == (not last and not direct), (name, opened)
    assert opened["menus"] == expected, (name, opened)
    if not direct:
        check(capture(page), original, name)
    if action not in ("direct", "outside", "esc"):
        page.locator(".litecontextmenu").get_by_text(action, exact=True).click(timeout=3000)
        page.wait_for_timeout(360)
        if action == "Search":
            search = state(page)
            assert search["connecting"] and search["input"] and not search["menus"], (name, search)
            check(capture(page), original, name)
    if action in ("esc", "Search"):
        page.keyboard.press("Escape")
        page.wait_for_timeout(220)
        closed = state(page)
        assert not closed["connecting"] and not closed["input"], (name, closed)
        if action == "esc" and expected:
            # 菜单仍在，但 Esc 已取消原手势，之后点外部不应再断线。
            assert closed["menus"] == expected, (name, closed)
            check(capture(page), original, name)
    if action == "outside" or (action == "esc" and expected):
        page.mouse.click(1200, 700)
        page.wait_for_timeout(230)
    final = state(page)
    assert not final["connecting"] and not final["input"] and not final["menus"], (name, final)
    doc = capture(page)
    result(doc, original, name, change, double)
    print(name, change, "links", [link[0] for link in doc["links"]], flush=True)
    # PreviewImage 在当前后端有图像输出。另查原版自身重开，捕获缺少端口时
    # 浏览器在序列化或重开阶段悄悄清理边的差异，不能将清理后的结果作为预期。
    if change == "PreviewImage":
        load(page, doc)
        result(capture(page), original, name, change, double)
    return dict(start=start, double=double, first=down, last="+".join(last), action=action,
                change=change, end=end, early=early, links=sorted(doc["links"]))


def cases():
    # 按下时带 Shift 才移动旧输出组，松手时带 Shift 只决定是否出现菜单。
    for double in (False, True):
        yield "out", double, (), SHIFT, "outside", "keep"
        yield "out", double, SHIFT, (), "esc", "disconnect"
        yield "out", double, SHIFT, SHIFT, "esc", "keep"
        yield "out", double, SHIFT, SHIFT, "outside", "disconnect"
        yield "out", double, SHIFT, (), "direct", "replace", "other"
        yield "out", double, SHIFT, SHIFT, "Add Reroute", "input"
        for node in ("LoadImage", "Reroute", "PreviewImage"):
            yield "out", double, SHIFT, SHIFT, node, node

    # 1.58.5 从已接输入起拖时，Ctrl+Alt+Shift 同样不会反向更换上游。
    # 覆盖鼠标按下后立即松开、拖完才松开，以及全程保持按键。
    for first in (TRIPLE, SHIFT):
        yield "move", False, first, (), "direct", "keep", "other", True
        yield "move", False, first, first, "direct", "keep", "other"
        yield "move", False, first, first, "esc", "keep"
        yield "move", False, first, SHIFT, "esc", "keep", "blank", True
    yield "move", False, TRIPLE, (), "direct", "keep", "other"
    yield "move", False, TRIPLE, (), "esc", "disconnect"
    yield "move", False, TRIPLE, SHIFT, "esc", "keep"
    yield "move", False, TRIPLE, SHIFT, "outside", "disconnect"
    yield "move", False, (), SHIFT, "direct", "occupied", "dest"
    yield "move", False, (), SHIFT, "Search", "disconnect"
    yield "move", False, (), SHIFT, "Add Reroute", "output"
    yield "move", False, (), SHIFT, "esc", "keep", "near"


def load(page, doc):
    page.evaluate("async doc => { await app.loadGraphData(doc, true, true) }", doc)


def reopen(page, base, tests, folder, records):
    """导出目录和操作表只存在本次临时服务内。先查 Rust 原文件，再查前端重开结果。"""
    folder.mkdir()
    # 建议次序依赖原版目录的插入顺序，保留原始对象次序。
    catalog = get("/object_info", base)
    assert catalog["PreviewImage"]["output"][0] == "IMAGE", catalog["PreviewImage"]["output"]
    for filename, data in (("object_info", catalog), ("cases", records)):
        (folder / f"{filename}.json").write_text(json.dumps(data, ensure_ascii=False), encoding="utf8")
    subprocess.run([tests, "--ignored", "--exact", "app::release_tests::order::release_order_browser_export",
                    "--nocapture"], check=True, cwd=folder, timeout=300,
                   env=dict(os.environ, BETTER_CUI_RELEASE_ORDER_DIR=str(folder)))
    for index, case in enumerate(records):
        original = sample(case["double"])
        doc = json.loads((folder / f"{index}.json").read_bytes())
        result(doc, original, case, case["change"], case["double"])
        load(page, doc)
        reopened = capture(page)
        result(reopened, original, case, case["change"], case["double"])
        assert sorted(doc["links"]) == sorted(reopened["links"]) == case["links"], case
        print("reopened", index, case["action"], case["change"], flush=True)
    return len(records)


def verify(base, tests, folder):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page(viewport={"width": 1440, "height": 900}, service_workers="block")
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(base + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(base + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.EmptyImage")
        page.wait_for_timeout(1700)
        if page.locator("[role=dialog]").count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(400)
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        page.evaluate("""() => {
            window.drops = []
            app.canvas.linkConnector.events.addEventListener('dropped-on-canvas', e => {
                window.drops.push(e.detail.shiftKey)
                setTimeout(() => window.drops.push(e.defaultPrevented), 0)
            })
        }""")
        sequence = list(cases())
        assert len(sequence) == 34
        records = [gesture(page, *case) for case in sequence]
        reopened = reopen(page, base, tests, folder, records) if tests else 0
        browser.close()
    assert not get("/history", base)
    queue = get("/queue", base)
    assert queue["queue_running"] == queue["queue_pending"] == []
    print(f"release_order_reference passed={len(sequence)} reopened={reopened} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    parser.add_argument("--test-exe", type=Path, help="启用 Rust 事件回放及原版重开检查")
    args = parser.parse_args()
    tests = args.test_exe.resolve(strict=True) if args.test_exe else None
    with tempfile.TemporaryDirectory(prefix="better-release-order-") as tmp:
        with backend(Path(tmp), args.no_wmi, port=18229) as base:
            verify(base, tests, Path(tmp) / "rust-order")
