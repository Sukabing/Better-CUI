"""原版画布导航设置、迁移和鼠标输入的离线回放。仅使用本地静态资源与合成节点。"""
from importlib.metadata import version
import json
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from delete_nodes import catalog
from keybindings import launch
from ultratex import SITE


MODE = "Comfy.Canvas.NavigationMode"
LEFT = "Comfy.Canvas.LeftMouseClickBehavior"
WHEEL = "Comfy.Canvas.MouseWheelScroll"
IDS = (MODE, LEFT, WHEEL)
LABELS = {"legacy": "拖动画布", "standard": "标准（新）", "custom": "自定义"}
LEGACY = ("legacy", "panning", "zoom")
STANDARD = ("standard", "select", "panning")


def runtime(page, expected):
    # 设置对象和 LiteGraph 应在关闭对话框前同时更新，不能只看控件回显。
    page.wait_for_function("""([keys, expected]) => {
        const actual = [LiteGraph.canvasNavigationMode, LiteGraph.leftMouseClickBehavior,
                        LiteGraph.mouseWheelScroll]
        return keys.every((k, i) => app.ui.settings.getSettingValue(k) === expected[i]
                          && actual[i] === expected[i])
    }""", arg=[IDS, expected])


def change(page, key, value, expected):
    page.keyboard.press("Control+,")
    dialog = page.get_by_role("dialog").last
    dialog.get_by_placeholder("搜索设置...").fill(key)
    if key == MODE:
        field = dialog.locator(f'[id="{MODE}"]')
        field.click()
        page.get_by_role("option", name=LABELS[value], exact=True).click()
    else:
        radio = dialog.locator(f'[id="{key}-{value}"]')
        radio.click()
        expect(radio).to_have_attribute("aria-checked", "true")
        dialog.get_by_placeholder("搜索设置...").fill(MODE)
    expect(dialog.locator(f'[id="{MODE}"]')).to_have_text(LABELS[expected[0]])
    runtime(page, expected)
    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    print("change", key, value, *expected, flush=True)


def reset(page, scale=1):
    # 仅一个合成节点，空白拖动能完整包围它。所有手势都从同一相机状态起步。
    page.evaluate("""scale => {
        const c = app.canvas
        c.deselectAll()
        app.graph.clear()
        const n = LiteGraph.createNode("Start")
        app.graph.add(n)
        n.pos = [500, 420]
        c.ds.scale = scale
        c.ds.offset[0] = c.ds.offset[1] = 0
        c.canvas.focus()
        c.setDirty(true, true)
    }""", scale)
    settle(page)


def settle(page):
    page.evaluate("() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))")


def state(page):
    return page.evaluate("""() => {
        const c = app.canvas, n = app.graph._nodes[0]
        return [...c.ds.offset, c.ds.scale, n.pos[0], n.pos[1], c.selectedItems.has(n)]
    }""")


def ctrl_port(page, left):
    # 同一手势在旧版模式下优先框选，在选择模式下为端口正常建线。
    reset(page)
    src, dst, x1, y1, x2, y2 = page.evaluate("""() => {
        const source = app.graph._nodes[0], sink = LiteGraph.createNode("View")
        app.graph.add(sink)
        sink.pos = [880, 480]
        app.canvas.setDirty(true, true)
        return [Number(source.id), Number(sink.id), ...source.getOutputPos(0), ...sink.getInputPos(0)]
    }""")
    settle(page)
    page.mouse.move(x1, y1)
    page.keyboard.down("Control")
    page.mouse.down()
    page.mouse.move(x2, y2, steps=9)
    rect = page.evaluate("() => !!app.canvas.dragging_rectangle")
    page.mouse.up()
    page.keyboard.up("Control")
    settle(page)
    # 拖线可能把源节点提升到绘制列表顶层，端点用按下前的编号核对。
    edges = page.evaluate("app.graph.serialize().links.map(l => l.slice(1,6))")
    expected = [[src, 0, dst, 0, "IMAGE"]] if left == "select" else []
    assert rect == (left == "panning") and edges == expected, (left, rect, edges, expected)


def inputs(page, profile):
    # 仅重置画布不会重置 LiteGraph 对上一击的记忆。同一位置短时间
    # 连续按下可能被视为双击，因此特意分隔两次按下相同位置的用例。
    _, left, wheel = profile
    previous = None
    count = 0
    for name, button, key, node in [
        ("blank", "left", "", False), ("ctrl_blank", "left", "Control", False),
        ("node", "left", "", True), ("ctrl_node", "left", "Control", True),
        ("middle", "middle", "", False), ("middle_node", "middle", "", True),
        ("space", "left", "Space", False),
    ]:
        reset(page)
        x, y = (560, 405) if node else (390, 310)
        dx, dy = (72, 48) if node else (400, 270)
        if previous == (x, y):
            page.wait_for_timeout(580)
        previous = (x, y)
        page.mouse.move(x, y)
        if key:
            page.keyboard.down(key)
        page.mouse.down(button=button)
        page.mouse.move(x + dx, y + dy, steps=6)
        settle(page)
        rect = page.evaluate("() => !!app.canvas.dragging_rectangle")
        page.mouse.up(button=button)
        if key:
            page.keyboard.up(key)
        settle(page)
        actual = state(page)
        if button == "middle" or key == "Space" or (name == "blank" and left == "panning"):
            expected = [dx, dy, 1, 500, 420, False]
            marquee = False
        elif not node or (key == "Control" and left == "panning"):
            # 起点在标题上时拖框只与节点部分相交，也应选中该节点。
            expected = [0, 0, 1, 500, 420, True]
            marquee = True
        else:
            expected = [0, 0, 1, 500 + dx, 420 + dy, True]
            marquee = False
        assert rect == marquee and actual == expected, (name, profile, rect, actual)
        count += 1
    ctrl_port(page, left)
    count += 1
    print("drag", *profile, "cases", count, "ctrl_port", "link" if left == "select" else "select", flush=True)

    # 记录浏览器实际交给画布的像素滚动量，确保修饰键与倍率是这次滚轮产生的。
    page.evaluate("""() => {
        window.navigationEvents = []
        if (window.navigationRecorder) return
        window.navigationRecorder = true
        app.canvas.canvas.addEventListener("wheel", e => {
            window.navigationEvents.push([e.deltaX, e.deltaY, e.ctrlKey, e.shiftKey, e.altKey, e.deltaMode])
        }, true)
    }""")
    records = []

    for name, key, dx, dy, scale in [
        ("up", "", 0, -120, 1), ("down", "", 0, 120, 1),
        ("horizontal", "", -120, 0, 1), ("shift", "Shift", 0, -120, 1),
        ("ctrl", "Control", 0, -120, 1), ("zoomed", "", 0, -120, 2),
        ("ctrl_shift", "Control Shift", 0, -120, 1), ("ctrl_alt", "Control Alt", 0, -120, 1),
    ]:
        reset(page, scale)
        page.mouse.move(700, 470)
        keys = key.split()
        for modifier in keys:
            page.keyboard.down(modifier)
        page.mouse.wheel(dx, dy)
        page.wait_for_function("n => window.navigationEvents.length > n", arg=len(records))
        settle(page)
        for modifier in reversed(keys):
            page.keyboard.up(modifier)
        event = page.evaluate("window.navigationEvents.at(-1)")
        assert event == [dx, dy, "Control" in keys, "Shift" in keys, "Alt" in keys, 0], (name, event)
        if wheel == "zoom" or key == "Control":
            # 缩放锚点固定在屏幕坐标 (700,470)，offset 按世界单位存储。
            zoom = scale * (1.1 if dy < 0 else 1 / 1.1 if dy > 0 else 1)
            delta = 1 / zoom - 1 / scale
            expected = [700 * delta, 470 * delta, zoom]
        else:
            # 普通鼠标的步长乘以 1.008333，不能把 120 直接取整成 121。
            if "Shift" in keys and dx == 0:
                dx, dy = dy, 0
            expected = [-dx * 1.008333 / scale, -dy * 1.008333 / scale, scale]
        actual = state(page)
        assert all(abs(a - b) < 1e-5 for a, b in zip(actual, expected)), (name, actual, expected)
        assert actual[3:] == [500, 420, False], (name, actual)
        records.append((name, *[round(v, 6) for v in actual[:3]]))
    print("wheel", *profile, records, flush=True)
    return count + len(records)


def exercise(browser, info):
    prompts = []
    saved = {}

    def start(settings, expected):
        page = launch(browser, info, settings, [], prompts)
        page.set_default_timeout(4500)
        runtime(page, expected)
        print("load", settings, *expected, flush=True)

        def track(req):
            if req.method != "POST":
                return
            url = SITE + "/api/settings"
            if req.url == url:
                updates = req.post_data_json
            elif req.url.startswith(url + "/"):
                updates = {req.url[len(url) + 1:]: req.post_data_json}
            else:
                return
            saved.update({k: v for k, v in updates.items() if k in IDS})

        page.on("request", track)
        return page

    page = start({}, LEGACY)
    total = inputs(page, LEGACY)
    change(page, MODE, "standard", STANDARD)
    total += inputs(page, STANDARD)
    custom = ("custom", "select", "zoom")
    change(page, WHEEL, "zoom", custom)
    assert saved == dict(zip(IDS, custom)), saved
    page.context.close()
    page = start(saved.copy(), custom)
    total += inputs(page, custom)
    # 恢复到某个预设的两项值后，模式仍保持自定义，直至显式切换。
    change(page, LEFT, "panning", ("custom", "panning", "zoom"))
    change(page, MODE, "legacy", LEGACY)
    change(page, LEFT, "select", custom)
    change(page, MODE, "standard", STANDARD)
    change(page, MODE, "custom", ("custom", "select", "panning"))
    flip = ("custom", "panning", "panning")
    change(page, LEFT, "panning", flip)
    total += inputs(page, flip)
    change(page, MODE, "legacy", LEGACY)
    assert saved == dict(zip(IDS, LEGACY)), saved
    page.context.close()

    for saved_values, expected in [
        ({"Comfy.InstalledVersion": "1.24.0"}, LEGACY),
        ({MODE: "legacy"}, LEGACY), ({MODE: "standard"}, STANDARD),
        ({MODE: "custom"}, ("custom", "panning", "zoom")),
        # 已存子项与预设冲突时，只补齐缺失项，并自动切到自定义。
        ({MODE: "standard", WHEEL: "zoom"}, custom),
        ({MODE: "legacy", LEFT: "select"}, custom),
        ({LEFT: "select"}, custom),
    ]:
        start(saved_values, expected).context.close()
    assert not prompts
    print(f"navigation_inputs={total} changes=9 loads=9 submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    data = json.loads(Path(__file__).with_name("delete_nodes.json").read_bytes())
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        exercise(browser, catalog(data["types"]))
        browser.close()
