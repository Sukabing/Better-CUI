"""在原版设置页编辑快捷键。全部请求离线拦截，重开只带入内存保存的两个设置项。"""
from importlib.metadata import version
import json
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from delete_nodes import catalog
from ultratex import offline, SITE


LOCK = "Comfy.Canvas.Lock"
UNLOCK = "Comfy.Canvas.Unlock"
PIN = "Comfy.Canvas.ToggleSelected.Pin"
NEW = "Comfy.Keybinding.NewBindings"
UNSET = "Comfy.Keybinding.UnsetBindings"


def binding(command, key, *, alt=False, shift=False, canvas=False):
    entry = {"commandId": command, "combo": {"key": key, "ctrl": False, "alt": alt, "shift": shift}}
    if canvas:
        entry["targetElementId"] = "graph-canvas-container"
    return entry


def launch(browser, info, saved, writes, prompts):
    """新的浏览器上下文不共用 localStorage，确保重开后有效的按键来自保存的数据。"""
    ctx = browser.new_context(service_workers="block", locale="zh-CN", viewport={"width": 1400, "height": 940})
    offline(ctx, info)

    def settings(route):
        if route.request.method == "GET":
            route.fulfill(json=saved)
            return
        body = route.request.post_data_json
        if isinstance(body, dict) and (NEW in body or UNSET in body):
            writes.append(body)
            saved.update({name: body[name] for name in (NEW, UNSET) if name in body})
        route.fulfill(json={})

    # 后注册的本地设置路径优先于通用离线路由。其它请求照常由 offline 拦截。
    ctx.route(SITE + "/api/settings", settings)
    page = ctx.new_page()
    page.on("request", lambda req: prompts.append(req.url) if req.url == SITE + "/api/prompt" else None)
    page.goto(SITE + "/", wait_until="domcontentloaded")
    page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.MaskView")
    page.wait_for_timeout(1300)
    if page.locator('[role="dialog"]').count():
        page.keyboard.press("Escape")
        expect(page.locator('[role="dialog"]')).to_have_count(0)
    page.evaluate("()=>app.canvas.canvas.focus()")
    return page


def row(page, command):
    # 根据命令 ID 定位，不能混淆“固定选中项”和仅针对节点的另一个命令。
    return page.locator(f'[title="{command}"]').locator("xpath=ancestor::tr[1]")


def button(root, name):
    return root.get_by_role("button", name=name, exact=True)


def open_settings(page):
    page.keyboard.press("Control+,")
    page.get_by_role("dialog").get_by_text("快捷键", exact=True).first.click()
    expect(row(page, LOCK)).to_be_attached()
    return page.get_by_role("dialog").last


def hit(page, key, locked):
    page.keyboard.press(key)
    # 等到事件已处理再单独读原版画布状态，避免仅验证按键标签。
    page.evaluate("() => new Promise(resolve => requestAnimationFrame(() => resolve()))")
    assert page.evaluate("app.canvas.read_only") is locked, key


def exercise(browser, info):
    saved, writes, prompts = {}, [], []
    page = launch(browser, info, saved, writes, prompts)
    dialog = open_settings(page)
    lock, unlock = row(page, LOCK), row(page, UNLOCK)
    box = dialog.get_by_role("textbox", name="输入你的快捷键")
    h, v, z = binding(LOCK, "h"), binding(UNLOCK, "v"), binding(LOCK, "z")

    def check(new, unset):
        # 两个数组都必须精确匹配，包括命令、顺序、布尔值和元素范围。
        expected = {NEW: new, UNSET: unset}
        assert writes and writes[-1] == expected and saved == expected, (writes, expected)

    def save(label="保存"):
        before = len(writes)
        with page.expect_request(lambda r: r.url == SITE + "/api/settings" and r.method == "POST"):
            button(dialog, label).click()
        expect(page.get_by_role("dialog")).to_have_count(1)
        assert len(writes) == before + 1

    def reset(target):
        with page.expect_request(lambda r: r.url == SITE + "/api/settings" and r.method == "POST"):
            button(target, "重置").click()
        expect(button(target, "重置")).to_be_disabled()

    expect(button(lock, "重置")).to_be_disabled()
    lock.dblclick()
    expect(box).to_have_value("h")
    box.press("Escape")
    expect(box).to_have_value("h")
    box.press("Alt")
    expect(box).to_have_value("Alt")
    box.press("Control+w")
    expect(button(dialog, "仍然保存")).to_be_visible()
    button(dialog, "取消").click()
    expect(page.get_by_role("dialog")).to_have_count(1)
    assert not writes
    print("capture escape=unchanged alt=visible ctrl_w=warning cancel=no_write", flush=True)

    button(lock, "编辑").click()
    box.press("v")
    expect(dialog).to_contain_text(UNLOCK)
    save("覆盖")
    check([binding(LOCK, "v")], [h, v])
    expect(button(unlock, "删除")).to_be_disabled()
    reset(lock)
    check([], [v])
    reset(unlock)
    check([], [])
    print("conflict unlock=overwritten lock_reset=independent unlock_reset=restored", flush=True)

    pin = row(page, PIN)
    button(pin, "编辑").click()
    box.press("Alt+Shift+x")
    expect(box).to_have_value("Alt + Shift + x")
    save()
    check([binding(PIN, "x", alt=True, shift=True)], [binding(PIN, "p", canvas=True)])
    reset(pin)
    check([], [])
    print("scope default=graph-canvas-container replacement=global", flush=True)

    button(lock, "编辑").click()
    box.press("z")
    save()
    check([z], [h])
    button(lock, "添加新快捷键").click()
    expect(box).to_have_value("")
    expect(button(dialog, "保存")).to_be_disabled()
    box.press("Alt+Shift+x")
    save()
    check([z, binding(LOCK, "x", alt=True, shift=True)], [h])
    page.context.close()

    # 销毁整个上下文再读设置。旧键必须失效，两种新键都应改变画布，输入框保留普通文本。
    page = launch(browser, info, saved, writes, prompts)
    for key, locked in [("h", False), ("z", True), ("v", False), ("Alt+Shift+x", True), ("v", False)]:
        hit(page, key, locked)
    page.evaluate("()=>{const el=document.createElement('input');el.id='typing';document.body.append(el);el.focus()}")
    hit(page, "z", False)
    expect(page.locator("#typing")).to_have_value("z")
    page.evaluate("()=>{document.querySelector('#typing').remove();app.canvas.canvas.focus()}")
    print("reopen context=new previous=inactive aliases=2 typing=preserved", flush=True)

    dialog = open_settings(page)
    lock = row(page, LOCK)
    reset(lock)
    check([], [])
    with page.expect_request(lambda r: r.url == SITE + "/api/settings" and r.method == "POST"):
        button(lock, "删除").click()
    expect(button(lock, "删除")).to_be_disabled()
    check([], [h])
    button(dialog, "重置所有").click()
    expect(dialog).to_contain_text("重置所有快捷键")
    save("重置所有")
    check([], [])
    button(dialog, "关闭对话框").click()
    expect(page.get_by_role("dialog")).to_have_count(0)
    page.evaluate("()=>app.canvas.canvas.focus()")
    hit(page, "z", False)
    hit(page, "h", True)
    hit(page, "v", False)
    assert not prompts and len(writes) == 10
    print("delete=unset reset_all=confirmed defaults=active settings_writes=10 submitted=0")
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
