"""用原版设置对话框验证画布偏好。只在浏览器内存和合成画布操作。"""
from importlib.metadata import version
import json
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from delete_nodes import catalog
from keybindings import LOCK, launch, row
from ultratex import SITE


LINK = "Comfy.LinkRenderMode"
SPEED = "Comfy.Graph.ZoomSpeed"
FAST = "Comfy.Graph.CtrlShiftZoom"
SIZE = "Comfy.SnapToGrid.GridSize"
SNAP = "pysssss.SnapToGrid"
PAN = "Comfy.Graph.AutoPanSpeed"
PADDING = "Comfy.GroupSelectedNodes.Padding"
MINIMAP = "Comfy.Minimap.Visible"
DIMENSIONS = "Comfy.Node.AllowImageSizeDraw"
MIDDLE = "Comfy.Node.MiddleClickRerouteNode"
MAP_OPTIONS = {
    "Comfy.Minimap.NodeColors": ("节点颜色", False),
    "Comfy.Minimap.ShowLinks": ("显示连接", True),
    "Comfy.Minimap.ShowGroups": ("显示框架/分组", True),
    "Comfy.Minimap.RenderBypassState": ("渲染绕过状态", True),
    "Comfy.Minimap.RenderErrorState": ("渲染错误状态", True),
}
DEFAULTS = {
    LINK: 2, SPEED: 1.1, FAST: True, SIZE: 10, SNAP: False, PADDING: 10, MINIMAP: True,
    PAN: 15, DIMENSIONS: True, MIDDLE: True, **{k: value for k, (_, value) in MAP_OPTIONS.items()},
}


def runtime(page, values):
    """除读取设置项外，还检查 LiteGraph 已实际更新的字段和小地图元素。"""
    page.wait_for_function("""expected => {
        const c = app.canvas
        return c.links_render_mode === expected["Comfy.LinkRenderMode"]
            && c.zoom_speed === expected["Comfy.Graph.ZoomSpeed"]
            && c.dragZoomEnabled === expected["Comfy.Graph.CtrlShiftZoom"]
            && c.auto_pan_speed === expected["Comfy.Graph.AutoPanSpeed"]
            && LiteGraph.middle_click_slot_add_default_node === expected["Comfy.Node.MiddleClickRerouteNode"]
            && LiteGraph.CANVAS_GRID_SIZE === expected["Comfy.SnapToGrid.GridSize"]
            && LiteGraph.alwaysSnapToGrid === expected["pysssss.SnapToGrid"]
            && Object.entries(expected).every(([k,v]) => app.ui.settings.getSettingValue(k) === v)
    }""", arg=values)
    minimap = page.get_by_test_id("minimap-canvas")
    if values[MINIMAP]:
        expect(minimap).to_be_visible()
    else:
        expect(minimap).not_to_be_visible()


def zoom(page, factor):
    """从单位缩放测试滚轮，与仅回显数值或缓存旧的缩放速度区分。"""
    page.evaluate("""() => {
        app.graph.clear()
        app.canvas.ds.scale = 1
        app.canvas.canvas.focus()
    }""")
    page.mouse.move(660, 460)
    page.mouse.wheel(0, -120)
    page.wait_for_function("z => Math.abs(app.canvas.ds.scale - z) < 1e-5", arg=factor)
    page.mouse.wheel(0, 120)
    page.wait_for_function("() => Math.abs(app.canvas.ds.scale - 1) < 1e-5")


def edge_drag(page, speed):
    """按住节点标题拖到边缘，按浏览器帧取样，避免把机器负载计入平移速度。"""
    x, y, right = page.evaluate("""() => {
        const c = app.canvas, node = LiteGraph.createNode("Start")
        app.graph.clear()
        app.graph.add(node)
        node.pos = [500, 400]
        c.ds.scale = 1
        c.ds.offset[0] = c.ds.offset[1] = 0
        c.canvas.focus()
        c.setDirty(true, true)
        const rect = c.canvas.getBoundingClientRect()
        return [rect.left + node.pos[0] + 70, rect.top + node.pos[1] - 15, rect.right]
    }""")

    def sample():
        # 先等一次绘制，再取连续四帧的视口与节点位置。只比较相邻帧，
        # 不依赖浏览器在两条 Playwright 指令之间已提交了多少帧。
        return page.evaluate("""async () => {
            const c = app.canvas, node = app.graph._nodes[0], result = []
            for (let i = 0; i < 5; i++) {
                await new Promise(resolve => requestAnimationFrame(resolve))
                if (i) result.push([c.ds.offset[0], node.pos[0], c.ds.offset[1]])
            }
            return result
        }""")

    page.mouse.move(x, y)
    page.mouse.down()
    try:
        page.mouse.move(right - 50, y, steps=6)
        margin = sample()
        assert margin[0][1] > 1000 and len({tuple(p) for p in margin}) == 1, margin
        page.mouse.move(right - 10, y)
        edge = sample()
        step = speed * 0.8
        for (x1, n1, y1), (x2, n2, y2) in zip(edge, edge[1:]):
            assert abs(x1 - x2 - step) < 1e-4 and abs(n2 - n1 - step) < 1e-4 and y1 == y2, edge
    finally:
        page.mouse.up()
    idle = sample()
    assert len({tuple(p) for p in idle}) == 1, idle
    print(f"edge_drag speed={speed} margin=0 step={step:g} release=stable", flush=True)


def exercise(browser, info):
    saved, writes, prompts = {}, [], []
    current = DEFAULTS.copy()

    def start():
        # 共用键位测试的离线资源、空白用户与只读 GET。普通设置逐个 POST，
        # 仅记录已知画布字段，排除版本提示等初始化写入。
        page = launch(browser, info, saved, [], prompts)
        page.set_default_timeout(8000)

        def store(route):
            name = route.request.url.removeprefix(SITE + "/api/settings/")
            if route.request.method == "POST" and name in current:
                value = route.request.post_data_json
                saved[name] = value
                writes.append((name, value))
            route.fulfill(json={})

        page.route(SITE + "/api/settings/*", store)
        runtime(page, current)
        return page

    page = start()
    edge_drag(page, current[PAN])
    zoom(page, current[SPEED])
    page.keyboard.press("Control+,")
    dialog = page.get_by_role("dialog").last
    search = dialog.get_by_placeholder("搜索设置...")

    def field(key):
        return dialog.locator(f'[id="{key}"]')

    def set_value(key, value, action):
        # 用页面发出的真实请求作为同步点。关闭弹窗前就应触发持久化与画布更新。
        count = len(writes)
        url = SITE + "/api/settings/" + key
        with page.expect_response(lambda r: r.url == url and r.request.method == "POST"):
            action()
        assert writes[count:] == [(key, value)], writes
        current[key] = value
        runtime(page, current)

    expect(search).to_have_value("")
    expect(field(LINK)).to_have_count(0)
    search.fill("连线")
    expect(field(LINK)).to_have_text("曲线")
    expect(field(SIZE)).to_have_count(0)
    search.fill("网格")
    expect(field(SIZE)).to_have_count(1)
    expect(field(SNAP)).to_have_count(1)
    expect(field(LINK)).to_have_count(0)
    dialog.get_by_text("快捷键", exact=True).first.click()
    expect(row(page, LOCK)).to_be_attached()
    dialog.get_by_text("画面", exact=True).first.click()
    expect(search).to_have_value("网格")
    expect(field(SIZE)).to_have_count(1)
    expect(field(LINK)).to_have_count(0)
    search.fill(LINK)
    expect(field(LINK)).to_have_count(1)
    expect(field(SIZE)).to_have_count(0)
    print("search=label,id tab=keybindings,canvas retained=网格", flush=True)
    for label, value in [("直角线", 0), ("直线", 1), ("曲线", 2), ("隐藏", -1)]:
        field(LINK).click()
        set_value(LINK, value, page.get_by_role("option", name=label, exact=True).click)
        expect(field(LINK)).to_have_text(label)

    search.fill("")
    dialog.get_by_text("画面", exact=True).first.click()
    expect(field(FAST)).to_be_attached()
    set_value(FAST, False, field(FAST).click)
    set_value(SNAP, True, field(SNAP).click)
    set_value(DIMENSIONS, False, field(DIMENSIONS).click)
    expect(field(MIDDLE)).to_have_attribute("aria-checked", "true")
    set_value(MIDDLE, False, field(MIDDLE).click)
    for key, low, high, value in [
        (SPEED, 1.01, 2.5, 1.35), (SIZE, 1, 500, 27), (PADDING, 0, 100, 19), (PAN, 0, 30, 0)
    ]:
        slider = field(key).get_by_role("slider")
        expect(slider).to_have_attribute("aria-valuemin", str(low))
        expect(slider).to_have_attribute("aria-valuemax", str(high))
        entry = field(key).locator("..").locator("input")

        def edit():
            entry.fill(str(value))
            entry.press("Enter")

        set_value(key, value, edit)
        expect(slider).to_have_attribute("aria-valuenow", str(value))

    page.keyboard.press("Escape")
    expect(page.get_by_role("dialog")).to_have_count(0)
    edge_drag(page, current[PAN])
    zoom(page, current[SPEED])

    def map_options(change):
        # 小地图选项属于独立浮层，需验证它与普通设置共用同一份持久化数据。
        minimap = page.get_by_test_id("minimap-container")
        minimap.hover()
        minimap.get_by_role("button", name="设置").click()
        for key, (label, default) in MAP_OPTIONS.items():
            checkbox = page.get_by_role("checkbox", name=label, exact=True)
            if change:
                expect(checkbox).to_have_attribute("aria-checked", str(default).lower())
                set_value(key, not default, checkbox.click)
            expect(checkbox).to_have_attribute("aria-checked", str(not default).lower())
        page.mouse.click(660, 460)
        page.evaluate("app.canvas.canvas.focus()")

    map_options(True)
    set_value(MINIMAP, False, lambda: page.keyboard.press("Alt+Shift+m"))
    assert saved == current, saved
    print("links=0,1,2,-1 grid=27 snap=true fast=false padding=19 wheel=1.1,1.35 minimap=false", flush=True)
    page.context.close()

    # 第二次启动不复用 localStorage、画布或设置对象，只通过 GET /api/settings 恢复。
    page = start()
    edge_drag(page, current[PAN])
    zoom(page, current[SPEED])
    page.keyboard.press("Control+,")
    dialog = page.get_by_role("dialog").last
    search = dialog.get_by_placeholder("搜索设置...")
    expect(search).to_have_value("")
    dialog.get_by_text("画面", exact=True).first.click()
    expect(field(LINK)).to_have_text("隐藏")
    expect(field(SIZE).get_by_role("slider")).to_have_attribute("aria-valuenow", "27")
    expect(field(DIMENSIONS)).to_have_attribute("aria-checked", "false")
    expect(field(MIDDLE)).to_have_attribute("aria-checked", "false")
    # 重开后再恢复默认，确认开关两个方向都能立即更新 LiteGraph。
    set_value(MIDDLE, True, field(MIDDLE).click)
    page.keyboard.press("Escape")
    expect(page.get_by_role("dialog")).to_have_count(0)
    page.evaluate("app.canvas.canvas.focus()")
    set_value(MINIMAP, True, lambda: page.keyboard.press("Alt+Shift+m"))
    map_options(False)
    assert len(writes) == 20 and not prompts, (writes, prompts)
    print("reopen=fresh restored=15 minimap_options=5 dimensions=false "
          "middle=true,false,reopen_false,true settings_writes=20 submitted=0")
    page.context.close()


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
