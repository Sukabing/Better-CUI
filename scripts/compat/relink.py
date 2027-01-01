"""用原版鼠标手势核对八种拖放。浏览器从不提交任务。
指定 --test-exe 会在隔离 CPU 服务中另行提交一次内置纯色图，核对全部预览像素。
"""
import argparse
import json
import os
import subprocess
import compare as compiler
import tempfile
from pathlib import Path

from compare import BASE, ROOT, compare
from picker import edges
from playwright.sync_api import sync_playwright


def main(exports, base):
    with sync_playwright() as pw, tempfile.TemporaryDirectory(dir=exports) as td:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        page = browser.new_page(service_workers="block")
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(base + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(base + "/", wait_until="domcontentloaded")
        page.wait_for_function("""() => Boolean(window.app?.graph && window.app?.graphToPrompt
            && window.LiteGraph?.registered_node_types?.EmptyImage)""")
        page.wait_for_timeout(1600)
        if page.locator("[role=dialog]").count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(450)
        doc = json.loads((ROOT / "examples/gradient.json").read_text("utf8"))
        # 每个三元组表示节点编号、目标种类和槽号。0 输入，1 输出，2 标题。
        for name, src, dst, free, shift in [
            ("occupied", (2, 1, 0), (5, 2, 0), [], False),
            ("free", (1, 1, 0), (5, 2, 0), [1], False),
            ("input", (5, 0, 0), (6, 0, 0), [], False),
            ("to-out", (5, 0, 0), (2, 1, 0), [], False),
            ("reverse", (5, 0, 0), (2, 2, 0), [0], False),
            ("shift", (1, 1, 0), (2, 1, 0), [], True),
            ("shiftbody", (1, 1, 0), (2, 2, 0), [], True),
            ("fanout", (1, 1, 0), (2, 1, 0), [], True),
        ]:
            pts = page.evaluate("""async ([d,start,end,free,fanout])=>{
                await app.loadGraphData(d,true,true)
                await new Promise(r=>setTimeout(r,150))
                const c=app.canvas,g=app.graph
                free.forEach(i=>g.getNodeById(5).disconnectInput(i))
                if(fanout) g.getNodeById(1).connect(0,g.getNodeById(6),0)
                c.ds.scale=0.85;c.ds.offset[0]=126;c.ds.offset[1]=185;c.setDirty(true,true)
                return [start,end].map(([id,kind,i])=>{
                    const n=g.getNodeById(id);
                    let [x,y]=kind==2?[n.pos[0]+72,n.pos[1]-14]:kind?n.getOutputPos(i):n.getInputPos(i)
                    return [(x+126)*0.85,(y+185)*0.85]
                })
            }""", [doc, src, dst, free, name == "fanout"])
            page.wait_for_timeout(230)
            if shift:
                page.keyboard.down("Shift")
            page.mouse.move(*pts[0])
            page.mouse.down()
            page.mouse.move(*pts[1], steps=12)
            page.mouse.up()
            if shift:
                page.keyboard.up("Shift")
            page.wait_for_timeout(160)
            ref = page.evaluate("()=>JSON.parse(JSON.stringify(app.graph.serialize()))")
            rust = json.loads((exports / f"relink-{name}.json").read_text("utf8"))
            reopened = page.evaluate("""async d=>{
                await app.loadGraphData(d,true,true)
                return JSON.parse(JSON.stringify(app.graph.serialize()))
            }""", rust)
            if not edges(ref) == edges(rust) == edges(reopened):
                raise ValueError((name, edges(ref), edges(rust), edges(reopened)))
            # 重接应与原版使用相同的边号。端口拓扑匹配仍不足以证明样式对应正确。
            assert ref["links"] == rust["links"] == reopened["links"], (name, ref["links"], rust["links"])
            print(f"gesture={name} edges={len(ref['links'])} topology=match ids=match reopened=match")
            # 移动 destination 到预览后合成节点缺少必要输入，只核对编辑状态。
            if name == "input":
                continue
            expected = page.evaluate("""async d=>{
                await app.loadGraphData(d,true,true)
                return JSON.parse(JSON.stringify((await app.graphToPrompt()).output))
            }""", ref)
            if compare(page, Path(td), f"relink-{name}", rust, base) != expected:
                raise ValueError(f"{name} 的执行图不符")
        browser.close()


def isolated(args):
    from port_disconnect import backend, get

    with tempfile.TemporaryDirectory(prefix="better-relink-") as tmp:
        folder = Path(tmp)
        exports = folder / "target"
        exports.mkdir()
        with backend(folder, args.no_wmi, port=18230) as base:
            test = "app::tests::relink_browser_and_fanout_preview"
            run = subprocess.run([args.test_exe.resolve(strict=True), "--ignored", "--exact", test,
                                  "--nocapture"], cwd=folder, timeout=150, check=True,
                                 env=dict(os.environ, BETTER_CUI_TEST_SERVER=base),
                                 stdout=subprocess.PIPE)
            output = run.stdout.decode("utf8", errors="replace")
            print(output, flush=True)
            assert "relink_fanout_pixels=393216 max_channel_error=0" in output
            main(exports, base)
            queue = get("/queue", base)
            assert len(get("/history", base)) == 1
            assert queue["queue_running"] == queue["queue_pending"] == []
            print("relink gestures=8 reopened=8 api=7 submitted=1")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path, help="启动临时后端并用内置纯色图检查预览")
    parser.add_argument("--exe", type=Path, help="用于核对执行图的 Better-CUI 程序")
    parser.add_argument("--no-wmi", action="store_true", help="仅在临时后端禁用 WMI")
    args = parser.parse_args()
    if args.exe:
        compiler.EXE = args.exe.resolve(strict=True)
    if args.test_exe:
        isolated(args)
    else:
        main(ROOT / "target", BASE)
