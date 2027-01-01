"""原版双击添加和拖线搜索插入。只使用仓库示例，不提交任务。

记录回车、鼠标跟随、确认或取消后的三个独立状态。传入 --test-exe 时
在 egui 回放同一操作表，逐份检查 Rust 的保存文件及原版重开结果。
用 --output-dir 保留两份输入，后续可复制到空目录反复回放。
"""
import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import sync_playwright

from port_disconnect import backend, capture, get
from release_order_reference import sample

AT = [500, -40]
# 原版把平移存成世界坐标。给 egui 输出的是屏幕偏移，避免换倍率时平移两次。
OFFSET = [132, 174]
CONFIRM = [1176, 690]
FOLLOW = "Comfy.NodeSearchBoxImpl.FollowCursor"
ORIGINS = {"blank": None, "out": [1, 0], "move": [5, 0], "widget": [1, 0], "multi": [1, 0]}


def status(page):
    return page.evaluate("""() => {
        const c = app.canvas
        const n = app.graph.getNodeById(7)
        return {pos: n && Array.from(n.pos), size: n && Array.from(n.size),
                name: n?.type, selected: Array.from(c.selectedItems, x => Number(x.id)),
                connecting: c.linkConnector.isConnecting, input: document.activeElement.tagName}
    }""")


def expected_edges(doc, start, cancelled):
    """取消只移除新节点及它的线。从原输入或多支输出移走的旧边仍断开。"""
    remove = {"move": (2,), "multi": (2, 3)}.get(start, ())
    edges = [link for link in doc["links"] if link[0] not in remove]
    if not cancelled:
        if start == "multi":
            edges.extend([[6, 7, 0, 5, 0, "IMAGE"], [7, 7, 0, 5, 1, "IMAGE"]])
        elif start == "widget":
            edges.append([6, 7, 0, 1, 0, "INT"])
        elif start in ("out", "move"):
            edges.append([6, 1, 0, 7, 0, "IMAGE"])
    return edges


def check(doc, original, edges, query, pos):
    """边号与槽内索引独立检查，避免重开时自动修复孤立的端口引用。"""
    nodes = {n["id"]: n for n in doc["nodes"]}
    assert sorted(nodes) == list(range(1, 8 if pos else 7)) and len(nodes) == len(doc["nodes"])
    for n in original["nodes"]:
        actual = nodes[n["id"]]
        assert actual["pos"] == n["pos"] and actual["type"] == n["type"]
    if pos:
        assert nodes[7]["type"] == query and nodes[7]["pos"] == pos, (nodes[7], pos)
    assert sorted(doc["links"]) == edges, (doc["links"], edges)
    assert not doc.get("floatingLinks") and not doc.get("extra", {}).get("reroutes")
    inputs, outputs = {}, {}
    for key, src, out_slot, dest, in_slot, kind in edges:
        assert (dest, in_slot) not in inputs
        assert nodes[src]["outputs"][out_slot]["type"] == kind == nodes[dest]["inputs"][in_slot]["type"]
        inputs[dest, in_slot] = key
        outputs.setdefault((src, out_slot), []).append(key)
    assert inputs == {(n["id"], i): port["link"] for n in doc["nodes"]
                      for i, port in enumerate(n.get("inputs", [])) if port.get("link") is not None}
    assert outputs == {(n["id"], i): sorted(port["links"]) for n in doc["nodes"]
                       for i, port in enumerate(n.get("outputs", [])) if port.get("links")}


def snapshot(page, doc, start, query, pos, follow):
    state = status(page)
    assert not state["connecting"] and state["input"] != "INPUT", state
    assert state["selected"] == ([7] if follow and pos else []), state
    assert state["pos"] == pos, (state, pos)
    if pos:
        assert state["name"] == query and state["size"][0] == 140, state
    graph = capture(page)
    edges = expected_edges(doc, start, pos is None)
    check(graph, doc, edges, query, pos)
    return state["pos"], state["selected"], sorted(graph["links"])


def gesture(page, start, zoom, pointer, action):
    follow = action != "none"
    assert page.evaluate("key => app.ui.settings.getSettingValue(key)", FOLLOW) == follow
    print("insert", start, zoom, action, flush=True)
    doc = sample(start == "multi")
    origin = ORIGINS[start]
    query = "GetImageSize" if start == "widget" else "ImageInvert"
    endpoint = [p * zoom + o for p, o in zip(AT, OFFSET)]
    page.evaluate("""async ([doc, zoom, offset]) => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = zoom
        c.ds.offset[0] = offset[0] / zoom; c.ds.offset[1] = offset[1] / zoom
        c.deselectAll(); c.setDirty(true, true)
    }""", [doc, zoom, OFFSET])
    page.wait_for_timeout(300)
    assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", endpoint)
    if origin is None:
        page.mouse.move(*endpoint)
        page.mouse.dblclick(*endpoint, delay=55)
    else:
        point = page.evaluate("""([origin, out]) => {
            const node = app.graph.getNodeById(origin[0])
            const at = out ? node.getOutputPos(origin[1]) : node.getInputPos(origin[1])
            const ds = app.canvas.ds
            return Array.from(at, (x, i) => (x + ds.offset[i]) * ds.scale)
        }""", [origin, start in ("out", "multi")])
        assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", point)
        page.mouse.move(*point)
        if start == "multi":
            page.keyboard.down("Shift")
        page.mouse.down()
        page.mouse.move(*endpoint, steps=10)
        assert status(page)["connecting"]
        if start == "multi":
            page.keyboard.up("Shift")
        page.mouse.up()
    page.wait_for_function("""() => document.activeElement.matches('input[role=combobox]')""", timeout=5000)
    assert status(page)["connecting"] == (origin is not None)
    check(capture(page), doc, doc["links"], query, None)
    page.keyboard.insert_text(query)
    page.wait_for_timeout(420)
    if pointer:
        page.mouse.move(*pointer)
        page.wait_for_timeout(100)
    page.keyboard.press("Enter")
    page.wait_for_timeout(420)
    # 两个样例节点的原版宽度均为 140。跟随偏移以世界坐标计算。
    # 搜索时移动光标不改变初始落点，第一次真正跟随发生在回车后的移动事件。
    initial = [AT[0] - 70, AT[1] + 10] if follow else AT
    entered, entered_selection, entered_edges = snapshot(page, doc, start, query, initial, follow)
    page.mouse.move(*CONFIRM)
    page.wait_for_timeout(180)
    world = [(pixel - origin_px) / zoom for pixel, origin_px in zip(CONFIRM, OFFSET)]
    target = [world[0] - 70, world[1] + 10] if follow else AT
    moved, _, _ = snapshot(page, doc, start, query, target, follow)
    if action in ("click", "right"):
        page.mouse.click(*CONFIRM, button="right" if action == "right" else "left")
    elif follow:
        page.keyboard.press(action)
    page.wait_for_timeout(320)
    # 确认后继续移动，确保节点没有继续跟随。关闭跟随偏好时不再点击。
    page.mouse.move(1092, 738)
    page.wait_for_timeout(100)
    cancelled = action not in ("click", "none")
    pos, selected, links = snapshot(page, doc, start, query, None if cancelled else target, follow)
    if action == "Escape" and start in ("move", "multi"):
        page.keyboard.press("Control+z")
        page.wait_for_timeout(400)
        check(capture(page), doc, doc["links"], query, None)
    return {"input": doc, "start": start, "origin": origin, "zoom": zoom, "offset": OFFSET,
            "at": AT, "pointer": pointer, "query": query, "class": query, "follow": follow,
            "entered": entered, "entered_selected": entered_selection, "entered_links": entered_edges,
            "action": action, "confirm": CONFIRM, "moved": moved, "id": None if cancelled else 7,
            "pos": pos, "links": links, "selected": selected}


def write_inputs(folder, catalog, records):
    """先写目录，最后写操作表。每次创建新目录，避免混入旧版工作流。"""
    folder.mkdir(parents=True)
    for stem, data in (("object_info", catalog), ("cases", records)):
        (folder / f"{stem}.json").write_text(json.dumps(data, ensure_ascii=False), encoding="utf8")


def reopen(page, tests, folder, records):
    subprocess.run([tests, "--ignored", "--exact", "app::picker::tests::insert_reference::search_insert_reference",
                    "--nocapture"], check=True, cwd=folder, timeout=300,
                   env=dict(os.environ, BETTER_CUI_SEARCH_INSERT_DIR=str(folder)))
    for i, record in enumerate(records):
        doc = json.loads((folder / f"{i}.json").read_bytes())
        expected = (record["input"], record["links"], record["class"], record["pos"])
        check(doc, *expected)
        page.evaluate("async data => { await app.loadGraphData(data, true, true) }", doc)
        check(capture(page), *expected)
        print("reopened", i, record["start"], record["action"], flush=True)
    return len(records)


def verify(base, tests, folder, output=None):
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
        # 首先检测新用户的默认值，不能在首组手势之前先写入设置。
        assert page.evaluate("key => app.ui.settings.getSettingValue(key)", FOLLOW) is True
        records = [gesture(page, start, zoom, [1220, 744] if zoom == 1 else None, "click")
                   for zoom in (1, .75, 1.5) for start in ORIGINS]
        records.extend(gesture(page, start, 1, None, "Escape") for start in ORIGINS)
        records.extend(gesture(page, "move", 1, None, key) for key in ("Delete", "Backspace", "right"))
        page.evaluate("async key => { await app.ui.settings.setSettingValue(key, false) }", FOLLOW)
        records.extend(gesture(page, start, 1, [1220, 744], "none") for start in ORIGINS)
        assert len(records) == 28
        reopened = 0
        if output or tests:
            # 导出和本次回放共用同一份目录。Rust 用 create_new 写编号文件，
            # 因此只让它写临时副本，以便重开失败后仍可复用干净的基准。
            catalog = get("/object_info", base)
            if output:
                write_inputs(output, catalog, records)
            if tests:
                write_inputs(folder, catalog, records)
                reopened = reopen(page, tests, folder, records)
        browser.close()
    assert not get("/history", base)
    queue = get("/queue", base)
    assert queue["queue_running"] == queue["queue_pending"] == []
    print(f"search_insert_reference browser={len(records)} reopened={reopened} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    parser.add_argument("--test-exe", type=Path, help="启用 Rust 事件回放及原版重开检查")
    parser.add_argument("--output-dir", type=Path, help="新建目录保存 cases.json 和 object_info.json")
    args = parser.parse_args()
    if args.output_dir and args.output_dir.exists():
        parser.error("--output-dir 必须指向尚不存在的目录")
    tests = args.test_exe.resolve(strict=True) if args.test_exe else None
    with tempfile.TemporaryDirectory(prefix="better-search-insert-") as tmp:
        with backend(Path(tmp), args.no_wmi, port=18231) as base:
            verify(base, tests, Path(tmp) / "rust-insert", args.output_dir)
