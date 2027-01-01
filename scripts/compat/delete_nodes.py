"""用离线原版 LiteGraph 的键盘事件核对删除中间节点后的所有连线端点。"""
from importlib.metadata import version
import json
from pathlib import Path

from playwright.sync_api import sync_playwright

from ultratex import offline, SITE


def catalog(types):
    """为不同插槽组合创建类型声明。删除、重接及选择命令全部由原版前端执行。"""
    info = {}
    for name, (inputs, outputs) in types.items():
        required = {f"in{i}": [kind, {}] for i, kind in enumerate(inputs)}
        info[name] = dict(name=name, display_name=name, description="", category="fixture",
                          python_module="comfy_extras.fixture", input={"required": required},
                          input_order={"required": list(required)}, output=outputs,
                          output_name=[f"out{i}" for i in range(len(outputs))],
                          output_node=not outputs, output_is_list=[False] * len(outputs))
    return info


def exercise(page, case, key):
    name, types, edges, selection, expected, *_ = case
    selected = page.evaluate("""async ([name,types,edges,selection,expected,all]) => {
        const g=app.graph, c=app.canvas
        g.clear()
        const nodes = types.map((type,i)=>{
            const n=LiteGraph.createNode(type)
            n.id=i+1
            n.pos=[80+i*240,250]
            g.add(n)
            return n
        })
        if (all === false) nodes[1].flags.keepAllLinksOnBypass=false
        for(const [a,o,b,i] of edges) {
            if(!nodes[a-1].connect(o,nodes[b-1],i)) throw new Error('connect')
        }
        if (name === 'fanout') {
            const [first,second]=[...g.links.values()]
            g.createReroute([244,220],first)
            g.createReroute([530,220],second)
        }
        if (name === 'siblings') {
            const doc=g.serialize()
            doc.extra.linkPresentation=Object.fromEntries(doc.links.map(e=>
                [e[0], {hidden:true,label:'line'+e[0]}]))
            await app.loadGraphData(doc,true,true)
            window.tagsBefore=app.graph.serialize().extra.linkPresentation
        }
        c.deselectAll()
        c.selectNodes(selection.map(id=>app.graph.getNodeById(id)))
        c.canvas.focus()
        return [...c.selectedItems].map(n=>Number(n.id))
    }""", case)
    assert sorted(selected) == sorted(selection), (name, selected)
    page.keyboard.press(key)
    page.wait_for_timeout(200 if key == "Control+x" else 100)
    remaining, links = page.evaluate("""()=>{
        const graph = app.graph.serialize()
        return [graph.nodes.map(n=>Number(n.id)),graph.links.map(e=>e.slice(1,5).map(Number))]
    }""")
    if key == "Control+x":
        # 原版收到浏览器的剪切事件后，未按 Delete 的语义删除节点。
        assert page.evaluate("()=>window.cutEvents") == 1
        assert sorted(remaining) == list(range(1, len(types)+1)) and sorted(links) == sorted(edges)
        return
    assert sorted(remaining) == sorted(set(range(1, len(types)+1)) - set(selection)), (name, remaining)
    assert sorted(links) == sorted(expected), (key, name, links, expected)
    if name == "siblings":
        # 只保留未受影响的边的显隐和名称。不把已删除的两条边的标签移到新边。
        before, graph = page.evaluate("()=>[window.tagsBefore,app.graph.serialize()]")
        assert len(before) == 4
        unchanged = {str(e[0]) for e in graph["links"] if str(e[0]) in before}
        assert len(unchanged) == 2
        assert graph["extra"]["linkPresentation"] == {k: before[k] for k in unchanged}
    if name == "fanout":
        # 重接后新边的编号可变化。两个分支都必须保留输入点，输出点不应留下。
        graph = page.evaluate("()=>app.graph.serialize()")
        point, = graph["extra"]["reroutes"]
        assert point["pos"] == [244, 220]
        assert sorted(point["linkIds"]) == sorted(e[0] for e in graph["links"])
        assert len(graph["extra"]["linkExtensions"]) == 2
        assert all(e["parentId"] == point["id"] for e in graph["extra"]["linkExtensions"])


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    data = json.loads(Path(__file__).with_suffix(".json").read_bytes())
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        ctx = browser.new_context(service_workers="block")
        offline(ctx, catalog(data["types"]))
        page = ctx.new_page()
        page.goto(SITE + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.MaskView")
        page.wait_for_timeout(1300)
        if page.locator("[role=dialog]").count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(500)
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        page.evaluate("""()=>{
            window.cutEvents=0
            document.addEventListener("cut",()=>{ window.cutEvents++ },{capture:true})
        }""")
        exercise(page, next(c for c in data["cases"] if c[0] == "fanout"), "Control+x")
        print("Control+x 1 graph unchanged", flush=True)
        for key in ("Delete", "Backspace"):
            for case in data["cases"]:
                exercise(page, case, key)
            print(key, len(data["cases"]), "submitted=0", flush=True)
        browser.close()
