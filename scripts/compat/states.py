"""对照原版的实际选区命令，并重新载入 Rust 通过键盘操作保存的文件。
只读取两个内置示例和 state_controls_bridge 的输出。不提交任务，不读取本机工作流。
"""
import json
import tempfile
from pathlib import Path
from playwright.sync_api import sync_playwright
from compare import ROOT, BASE, compare


def states(doc):
    # 原版在序列化时会补全缺省标记，比较实际语义并按 id 配对，不依赖画布前后顺序。
    result = {}
    for g in [doc, *doc.get("definitions", {}).get("subgraphs", [])]:
        for n in g["nodes"]:
            key = ("root" if g is doc else g["id"], str(n["id"]))
            flags = n.get("flags", {})
            result[key] = (n.get("mode", 0), bool(flags.get("pinned")), bool(flags.get("collapsed")))
    return result


def compare_commands(page, name, commands):
    doc = json.loads((ROOT / f"examples/{name}.json").read_text("utf8"))
    if name == "gradient":
        doc["nodes"][0]["flags"]["pinned"] = True
        doc["nodes"][1]["mode"] = 4
    snapshots = page.evaluate("""async ([doc, keys, ids]) => {
        await app.loadGraphData(doc, true, true)
        const result = []
        const suffixes = {p:'.Pin', c:'Nodes.Collapse', b:'Nodes.Bypass', m:'Nodes.Mute'}
        app.canvas.selectNodes(ids.map(id=>app.graph.getNodeById(id)))
        for(const k of keys) {
            await app.extensionManager.command.execute('Comfy.Canvas.ToggleSelected'+suffixes[k])
            result.push(JSON.parse(JSON.stringify(app.graph.serialize())))
        }
        return result
    }""", [doc, commands, [1, 2] if name == "gradient" else [2]])
    for i, ref in enumerate(snapshots):
        saved = json.loads((ROOT / f"target/state-{name}-{i}.json").read_text("utf8"))
        reopened = page.evaluate("""async doc => {
            await app.loadGraphData(doc, true, true)
            return JSON.parse(JSON.stringify(app.graph.serialize()))
        }""", saved)
        for stage, data in (("rust", saved), ("reopen", reopened)):
            if states(ref) != states(data):
                raise ValueError((name, i, stage, states(ref), states(data)))
    print(f"{name} commands={len(commands)} nodes={len(states(doc))} state=match reopened=match")


def shared_instances(page):
    # 共享实例必须逐条路径翻转。仅比较一个选中实例不足以发现去重导致的偏差。
    doc = json.loads((ROOT / "target/state-shared-source.json").read_text("utf8"))
    ref = page.evaluate("""async doc => {
        await app.loadGraphData(doc,true,true)
        const nodes=app.graph._nodes.filter(n=>n.subgraph)
        if(nodes.length!==2 || nodes[0].subgraph!==nodes[1].subgraph) throw Error("missing shared instance")
        app.canvas.selectNodes(nodes)
        app.graph.getNodeById(2).collapse()
        await app.extensionManager.command.execute("Comfy.Canvas.ToggleSelectedNodes.Mute")
        await app.extensionManager.command.execute("Comfy.Canvas.ToggleSelectedNodes.Collapse")
        return JSON.parse(JSON.stringify(app.graph.serialize()))
    }""", doc)
    rust = json.loads((ROOT / "target/state-shared-result.json").read_text("utf8"))
    reopened = page.evaluate("""async doc => {
        await app.loadGraphData(doc,true,true)
        return JSON.parse(JSON.stringify(app.graph.serialize()))
    }""", rust)
    if states(ref) != states(rust) or states(ref) != states(reopened):
        raise ValueError(("shared", states(ref), states(rust), states(reopened)))
    print("shared instances=2 internal_toggles=2 state=match reopened=match")


def keyboard(page):
    # 用原生键盘事件复查快捷键绑定。在画布上点击标题获得焦点，否则浏览器会拦截按键。
    doc = json.loads((ROOT / "examples/gradient.json").read_text("utf8"))
    page.evaluate("""async doc => {
        await app.loadGraphData(doc,true,true)
        const c=app.canvas
        c.ds.scale=1
        c.ds.offset[0]=200
        c.ds.offset[1]=240
        c.setDirty(true,true)
    }""", doc)
    page.wait_for_timeout(600)
    # 初次打开会显示欢迎对话框，且新布局的画布可能从工具栏下方开始。
    # 使用当前画布的 CSS 坐标点击节点标题，保留真实点击和选中断言。
    if page.get_by_role("dialog").count():
        page.keyboard.press("Escape")
        page.wait_for_function("() => !document.querySelector('[role=dialog]')")
    x, y = page.evaluate("""() => {
        const c = app.canvas, node = app.graph.getNodeById(1)
        const rect = c.canvas.getBoundingClientRect()
        return [rect.left + (node.pos[0]+75+c.ds.offset[0])*c.ds.scale,
                rect.top + (node.pos[1]-15+c.ds.offset[1])*c.ds.scale]
    }""")
    page.mouse.click(x, y)
    page.wait_for_function("() => [...app.canvas.selectedItems].some(n=>Number(n.id)===1)")
    for combo, pinned, collapsed, mode in [
        ("p",True,False,0), ("Alt+c",True,False,0), ("p",False,False,0),
        ("Alt+c",False,True,0), ("Control+m",False,True,2), ("Control+b",False,True,4)
    ]:
        page.keyboard.press(combo)
        page.wait_for_timeout(120)
        actual = page.evaluate("""() => {
            const n=app.graph.getNodeById(1)
            return [!!n.flags.pinned,!!n.flags.collapsed,n.mode]
        }""")
        if actual != [pinned, collapsed, mode]:
            raise ValueError((combo, actual))
    print("keyboard commands=6 pinned_collapse=ignored state=match")


def main():
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        page = browser.new_page(viewport={"width": 1440, "height": 900})
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BASE + "/") else r.abort())
        page.goto(BASE + "/", wait_until="domcontentloaded")
        page.wait_for_function("""() => Boolean(window.app?.graph && window.app?.canvas
            && window.app?.loadGraphData && window.LiteGraph?.registered_node_types?.EmptyImage)""")
        keyboard(page)
        compare_commands(page, "gradient", "cbbmpcpm")
        compare_commands(page, "subgraph", "cpbm")
        shared_instances(page)
        with tempfile.TemporaryDirectory(dir=ROOT / "target") as td:
            for name, path in [("states", "examples/states.json"), ("enabled", "target/state-enabled.json")]:
                doc = json.loads((ROOT / path).read_text("utf8"))
                compare(page, Path(td), name, doc)
        browser.close()


if __name__ == "__main__":
    main()
