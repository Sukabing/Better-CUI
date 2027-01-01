"""核对原版底部快捷键面板。全部资源来自本机前端包，沿用画布测试的离线路由。"""
from importlib.metadata import version
import json
from pathlib import Path

from playwright.sync_api import sync_playwright

from delete_nodes import catalog
from ultratex import offline, SITE


def sections(page, count):
    """等待 Vue 切换页签后再取列，避免拿到前一页的键名。"""
    columns = page.get_by_test_id("shortcuts-columns")
    columns.wait_for(state="visible")
    page.wait_for_function("""n => document.querySelector(
        '[data-testid=shortcuts-columns]')?.children.length === n""", arg=count)
    return columns.evaluate("e => [...e.children].map(c => c.innerText.split('\\n'))")


def check(page):
    panel = page.locator("#bottom-panel")
    keys = "Control+Shift+k"
    page.goto(SITE + "/", wait_until="domcontentloaded")
    page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.MaskView")
    page.wait_for_timeout(1300)
    if page.locator('[role="dialog"]').count():
        page.keyboard.press("Escape")
        page.wait_for_timeout(500)
    page.evaluate("()=>app.canvas.canvas.focus()")
    assert not panel.is_visible()
    page.keyboard.press(keys)
    common = sections(page, 3)
    assert [s[0] for s in common] == ["工作流", "节点", "队列"]
    assert common[0][-3:] == ["Ctrl", "Shift", "e"]
    assert common[1][-2:] == ["Ctrl", "b"] and common[2][-3:] == ["Ctrl", "Shift", "↵"]
    page.keyboard.press("Escape")
    page.wait_for_timeout(250)
    assert sections(page, 3) == common
    panel.get_by_text("视图控制", exact=True).click()
    views = sections(page, 2)
    assert [s[0] for s in views] == ["视图", "面板控制"]
    assert views[1][2:5] == ["Ctrl", "Shift", "k"]
    page.keyboard.press(keys)
    panel.wait_for(state="hidden")
    page.keyboard.press(keys)
    assert sections(page, 2) == views
    panel.get_by_role("button", name="关闭", exact=True).click()
    panel.wait_for(state="hidden")
    print("shortcut_panel groups=3,2 escape=retained reopen=view close=ok")
    for width, height, expected in [(1440, 900, 3), (850, 650, 3), (680, 540, 1), (1920, 1080, 3)]:
        page.set_viewport_size({"width": width, "height": height})
        page.keyboard.press(keys)
        panel.wait_for(state="visible")
        page.wait_for_timeout(400)
        columns = page.get_by_test_id("shortcuts-columns")
        tracks = columns.evaluate("e=>getComputedStyle(e).gridTemplateColumns.split(' ').length")
        bounds = panel.bounding_box()
        assert tracks == expected and abs(bounds["height"] - (height - 97) / 2) <= 1
        print(f"viewport={width}x{height} columns={tracks} panel_height={bounds['height']}")
        page.keyboard.press(keys)
        panel.wait_for(state="hidden")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    data = json.loads(Path(__file__).with_name("delete_nodes.json").read_bytes())
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        ctx = browser.new_context(service_workers="block", locale="zh-CN")
        offline(ctx, catalog(data["types"]))
        check(ctx.new_page())
        browser.close()
