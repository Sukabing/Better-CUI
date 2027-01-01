"""在独立 CPU 实例比较移动选区与相机手势。只用合成图，拒绝外站和工作流提交。"""
import argparse
from importlib.metadata import version
import json
from pathlib import Path
import tempfile

from playwright.sync_api import sync_playwright
from mixed_selection import POINTS, START, READ
from port_disconnect import BASE, backend, get

# 前缀 + 为 Shift，^ 为 Ctrl，* 为两键。< 表示按下后松开 Shift，> 表示按下后才补 Shift。
# 节点与框的编码沿用 mixed_selection，新增两个竖直拖动终点，缩放均为该场景的最后一步。
POINTS = dict(POINTS, u=[669, 160], d=[142, 242], w=[262, 142], j=[639, 310])
CASES = [
    "a +b!", "a +b +b!", "a +B!", "A +b!", "A +a!", "C +B!",
    "a <b!", "a >b!", "a <B!", "A +b B!", "a ^b!",
    "c +rs", "c ^rs", "c +r", "c ^r", "c r",
    "a *rd", "a *bu", "a *bj", "a *rw", "a *b", "a h *bu",
]


def capture(page, actions):
    """按下和松开分开发送，使起拖选区与松手吸附可独立核对。"""
    page.evaluate("() => { app.canvas.read_only = false }")
    x, y = page.evaluate(START)
    page.wait_for_timeout(400)
    frames = []
    for token in actions.split():
        if token == "h":
            page.keyboard.press("h")
        else:
            op = token.lstrip("+^*<>")
            px, py = POINTS[op[0]]
            page.wait_for_function("([x,y])=>document.elementFromPoint(x,y)===app.canvas.canvas",
                                   arg=[x+px, y+py], timeout=3500)
            page.mouse.move(x+px, y+py)
            if token[0] in "^*":
                page.keyboard.down("Control")
            if token[0] in "+*<":
                page.keyboard.down("Shift")
            page.mouse.down()
            if token.startswith("<"):
                page.keyboard.up("Shift")
            if token.startswith(">"):
                page.keyboard.down("Shift")
            if len(op) == 2:
                tx, ty = (px+40, py+32) if op[1] == "!" else POINTS[op[1]]
                page.mouse.move(x+tx, y+ty, steps=4)
                # 前端按渲染帧处理 move，不要让 up 抢在最后一个 move 之前。
                page.evaluate("() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => r(1))))")
            page.mouse.up()
            if token[0] in "+*>":
                page.keyboard.up("Shift")
            if token[0] in "^*":
                page.keyboard.up("Control")
        page.wait_for_timeout(160)
        frame = page.evaluate(READ)
        hand, zoom, dx, dy = page.evaluate(
            "() => [app.canvas.read_only, app.canvas.ds.scale, ...app.canvas.ds.offset]")
        # LiteGraph 用世界单位记录偏移，Rust 画布用屏幕单位。
        frame.update(hand=hand, zoom=round(zoom, 5), offset=[round(dx*zoom, 4), round(dy*zoom, 4)])
        frames.append(frame)
    return frames


def verify(write):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page(viewport={"width": 1600, "height": 1050})
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BASE+"/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(BASE+"/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.StringConcatenate")
        page.wait_for_timeout(1800)
        if page.locator("[role=dialog]").count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(550)
        assert page.evaluate("()=>app.canvas.dragZoomEnabled && !LiteGraph.vueNodesMode")
        rows = []
        for name in CASES:
            frames = capture(page, name)
            rows.append(dict(actions=name, frames=frames))
            print(name, frames[-1]["zoom"], frames[-1]["offset"], frames[-1]["copy"], flush=True)
        browser.close()
    assert not get("/history")
    path = Path(__file__).with_suffix(".json")
    if write:
        path.write_bytes(('{"points":'+json.dumps(POINTS)+',"cases":[\n'
                          +',\n'.join(json.dumps(row) for row in rows)+'\n]}\n').encode("utf8"))
    expected = json.loads(path.read_bytes())
    assert expected["points"] == POINTS
    for row, old in zip(rows, expected["cases"], strict=True):
        assert row == old, row["actions"]
    print("modifier_drag", "cases", len(rows), "frames", sum(len(row["frames"]) for row in rows),
          "submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="重新生成原版对照数据")
    parser.add_argument("--no-wmi", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="better-drag-") as tmp:
        with backend(Path(tmp), args.no_wmi):
            verify(args.write)
