"""原版 BranchNode 选择与动态输入实验。默认不提交任务。

仅 --test-exe 和 --pixels 同时指定时，在隔离 CPU 后端执行两次内置纯色图。
"""
import argparse
from importlib.metadata import version
from io import BytesIO
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from urllib.parse import urlencode
from urllib.request import Request

from playwright.sync_api import sync_playwright

from port_disconnect import LOCAL, ROOT, backend, capture, get


def check_state(name, state, initial, *, reopened_size=None):
    """按输入次序独立验证动态槽、下拉选项和提交值，防止拖线未命中也算通过。"""
    sources = {"blank": [], "1": [1], "2": [1, 2], "select2": [1, 2],
               "drop0": [2], "reopen": [2], "drop1": []}[name]
    # 第一条断开后会收缩并重编号。选择框仍显示 branch1，即使已不在候选列表。
    selected = "" if name in ("blank", "1", "2") else "branch1"
    names = [f"branch{i}" for i in range(len(sources))]
    extra = [[5 + src, src, 0, 7, i, "IMAGE"] for i, src in enumerate(sources)]
    assert sorted(state["links"]) == sorted(initial["links"] + extra), name
    n = state["serialized"]
    assert n["type"] == "BranchNode" and n["id"] == 7
    expected_size = reopened_size if reopened_size is not None else [270, 98 if len(sources) == 2 else 78]
    assert n["size"] == expected_size, (name, n["size"], expected_size)
    # 单条连线时原版保留已接入插座的 *，其余槽和输出继承上游类型。
    types = [["*", "*"], ["*", "IMAGE"], ["IMAGE"] * 3][len(sources)]
    slots = [(f"autogrow.branch{i}", kind, extra[i][0] if i < len(extra) else None)
             for i, kind in enumerate(types)] + [("branch", "STRING", None)]
    assert [(p["name"], p["type"], p["link"]) for p in n["inputs"]] == slots, name
    assert [p["type"] for p in n["outputs"]] == ["IMAGE" if sources else "*"]
    selector, hidden = state["widgets"]
    assert (selector["name"], selector["type"], selector["values"]) == ("branch", "combo", names)
    assert hidden["name"] == "branch_names" and hidden["type"] == "hidden" and hidden["socketless"]
    assert [selector["value"], hidden["value"]] == n["widgets_values"] == [selected, names]
    expected = {"branch": selected, "branch_names": {"__value__": names}}
    expected.update({f"autogrow.branch{i}": [str(src), 0] for i, src in enumerate(sources)})
    assert state["output"]["class_type"] == "BranchNode" and state["output"]["inputs"] == expected, name


def snapshot(page, name):
    """保留控件显示、工作流与实际执行输入。单看连线无法判断分支选择或隐藏数组。"""
    page.wait_for_timeout(530)
    state = page.evaluate("""async () => {
        const n = app.graph.getNodeById(7)
        const doc = app.graph.serialize()
        const widgets = n.widgets.map(w => ({
            name: w.name, type: w.type, value: w.value,
            values: typeof w.options?.values === 'function' ? w.options.values() : w.options?.values,
            options: Object.keys(w.options || {}), socketless: !!w.options?.socketless
        }))
        const inputs = n.inputs.map(s => ({name:s.name, link:s.link, type:s.type, label:s.label}))
        const output = (await app.graphToPrompt()).output[7]
        return JSON.parse(JSON.stringify({doc, serialized:n.serialize(), widgets, inputs, links:doc.links, output}))
    }""")
    print(name, state["serialized"]["size"], state["inputs"], state["output"]["inputs"], flush=True)
    return state


def drag(page, src, dest):
    """从真实 IMAGE 圆点拖线，让原版处理类型匹配与追加输入。"""
    start, end = page.evaluate("""([src, dest]) => {
        const a = app.graph.getNodeById(src).getOutputPos(0)
        const b = app.graph.getNodeById(7).getInputPos(dest)
        return [a,b].map(p => Array.from(p, (x,i) => x + app.canvas.ds.offset[i]))
    }""", [src, dest])
    for point in (start, end):
        assert page.evaluate("([x,y]) => document.elementFromPoint(x,y) === app.canvas.canvas", point)
    page.mouse.move(*start)
    page.mouse.down()
    page.mouse.move(*end, steps=12)
    page.mouse.up()


def disconnect(page, source):
    """通过仍连接的源节点定位槽号。重开和自动缩槽可能改变数组下标。"""
    page.evaluate("""src => {
        const n = app.graph.getNodeById(7)
        const link = app.graph.serialize().links.find(edge => edge[1] === src && edge[3] === 7)
        const i = n.inputs.findIndex(input => link && input.link === link[0])
        if (i < 0) throw new Error('Missing connection for source ' + src)
        n.disconnectInput(i)
    }""", source)


def select(page, name):
    """使用选择器的候选值和回调，避免直接写入工作流而绕开联动。"""
    page.evaluate("""name => {
        const n = app.graph.getNodeById(7), w = n.widgets.find(w => w.name === 'branch')
        const choices = typeof w.options.values === 'function' ? w.options.values() : w.options.values
        if (!choices.includes(name)) throw new Error('Missing branch ' + name)
        w.value = name
        w.callback?.(w.value, app.canvas, n)
    }""", name)


def collect(page, base):
    initial = json.loads((ROOT / "examples/gradient.json").read_bytes())
    data = {"catalog": get("/object_info", base), "initial": initial}
    page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = 1; c.ds.offset[0] = 145; c.ds.offset[1] = 180
        const n = LiteGraph.createNode("BranchNode")
        n.pos = [850,395]
        app.graph.add(n); c.deselectAll(); c.setDirty(true,true)
    }""", initial)
    data["blank"] = snapshot(page, "blank")
    for src in (1, 2):
        drag(page, src, src - 1)
        data[str(src)] = snapshot(page, str(src))
    select(page, "branch1")
    data["select2"] = snapshot(page, "select2")
    disconnect(page, 1)
    data["drop0"] = snapshot(page, "drop0")
    page.evaluate("async d => { await app.loadGraphData(d, true, true) }", data["drop0"]["doc"])
    data["reopen"] = snapshot(page, "reopen")
    disconnect(page, 2)
    data["drop1"] = snapshot(page, "drop1")
    for name in ("blank", "1", "2", "select2", "drop0", "reopen", "drop1"):
        check_state(name, data[name], initial)
    return data


def compare(page, tests, folder, data):
    """Rust 回放必须在新目录生成导出，防止未匹配到测试时误读旧文件。"""
    test = "app::tests::branch_reference"
    subprocess.run([tests, "--ignored", "--exact", test, "--nocapture"], check=True, cwd=folder,
                   env=dict(os.environ, BETTER_CUI_BRANCH_DIR=str(folder)), timeout=180)
    edited = json.loads((folder / "edited.json").read_bytes())
    # 核对原始工作流，防止自动修复掩盖漏写控件、边号或错位的端口引用。
    n, = [n for n in edited["nodes"] if n["id"] == 7]
    assert n["widgets_values"] == ["branch1", ["branch0", "branch1"]]
    assert [(p["name"], p["link"]) for p in n["inputs"]] == [
        ("autogrow.branch0", 6), ("autogrow.branch1", 7), ("autogrow.branch2", None), ("branch", None)]
    assert sorted(edited["links"]) == sorted(data["select2"]["links"])
    # 新建和反序列化会走不同的动态端口更新步骤。分别验证文件中的原始尺寸
    # 及经同一浏览器重开后的尺寸，不用刚连线时的高度代替重开后的实测基线。
    assert n["size"] == data["select2"]["serialized"]["size"] == [270, 98]
    load = "async d => { await app.loadGraphData(d, true, true) }"
    page.evaluate(load, data["select2"]["doc"])
    reference = snapshot(page, "original-reopened")
    original_size = reference["serialized"]["size"]
    page.evaluate(load, edited)
    after = snapshot(page, "rust-reopened")
    check_state("select2", after, data["initial"], reopened_size=original_size)
    assert after["output"]["inputs"] == reference["output"]["inputs"]


def render(base, api, color):
    """调用者已核对目标链。按刚提交的任务 ID 取唯一的预览，避免复用上次结果。"""
    from PIL import Image

    request = Request(base + "/prompt", data=json.dumps({"prompt": api}).encode(),
                      headers={"Content-Type": "application/json"})
    with LOCAL.open(request, timeout=15) as response:
        job = json.load(response)["prompt_id"]
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        item = get("/history/" + job, base).get(job)
        if item:
            break
        time.sleep(.1)
    else:
        raise TimeoutError("隔离后端未返回分支预览")
    assert item["status"]["status_str"] == "success", item["status"]
    info, = item["outputs"]["6"]["images"]
    assert info["type"] == "temp"
    with LOCAL.open(base + "/view?" + urlencode(info), timeout=15) as response:
        with Image.open(BytesIO(response.read())) as image:
            assert image.size == (768, 512)
            rgb = image.convert("RGB")
            assert rgb.tobytes() == color.to_bytes(3, "big") * (768 * 512), (color, rgb.getextrema())
    return job


def pixels(page, base, folder, exe):
    """在重开的 Rust 图中替换预览来源，仅提交 Rust 编译的四节点依赖链。"""
    page.evaluate("() => { app.graph.getNodeById(7).connect(0, app.graph.getNodeById(6), 0) }")
    # 固定示例的两个 EmptyImage 值，避免执行图和对照图同时选错颜色时仍通过。
    colors = (1645127, 3925195)
    jobs = set()
    for index, color in enumerate(colors):
        name = f"branch{index}"
        select(page, name)
        page.wait_for_timeout(350)
        workflow = folder / f"{name}.json"
        output = folder / f"{name}.api.json"
        workflow.write_text(json.dumps(capture(page), ensure_ascii=False), encoding="utf8")
        original = page.evaluate("async () => JSON.parse(JSON.stringify((await app.graphToPrompt()).output))")
        subprocess.run([exe, workflow, "--server", base, "--export-api", output, "--check"],
                       check=True, timeout=90, cwd=folder)
        compiled = json.loads(output.read_bytes())
        # 浏览器导出中仍有失去下游的旧合成节点。只比较所选预览的全部上游，
        # 包括本次不会被惰性求值的另一个输入。忽略与运算无关的本地化标题。
        expected = {
            "1": ("EmptyImage", dict(width=768, height=512, batch_size=1, color=colors[0])),
            "2": ("EmptyImage", dict(width=768, height=512, batch_size=1, color=colors[1])),
            "6": ("PreviewImage", {"images": ["7", 0]}),
            "7": ("BranchNode", {"branch": name, "branch_names": {"__value__": ["branch0", "branch1"]},
                                 "autogrow.branch0": ["1", 0], "autogrow.branch1": ["2", 0]}),
        }
        for key, pair in expected.items():
            for graph in (original, compiled):
                assert (graph[key]["class_type"], graph[key]["inputs"]) == pair, (name, key, graph[key])
        api = {key: compiled[key] for key in expected}
        jobs.add(render(base, api, color))
        print(f"branch_pixels name={name} nodes={len(api)} rgb=#{color:06x} pixels=393216 diff=0", flush=True)
    assert len(jobs) == 2
    return jobs


def verify(base, folder, tests, output, exe):
    jobs = set()
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page(viewport={"width": 1440, "height": 900}, service_workers="block")
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(base + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(base + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.BranchNode")
        page.wait_for_timeout(1700)
        if page.locator("[role=dialog]").count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(400)
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        data = collect(page, base)
        raw = json.dumps(data, ensure_ascii=False).encode("utf8")
        if output:
            output.parent.mkdir(parents=True, exist_ok=True)
            output.write_bytes(raw)
        if tests:
            (folder / "branch-ref.json").write_bytes(raw)
            compare(page, tests, folder, data)
            if exe:
                jobs = pixels(page, base, folder, exe)
        browser.close()
    assert set(get("/history", base)) == jobs
    queue = get("/queue", base)
    assert queue["queue_running"] == queue["queue_pending"] == []
    print(f"branch_reference browser=7 reopened={int(tests is not None)} submitted={len(jobs)}")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    parser.add_argument("--test-exe", type=Path, help="启用 Rust 回放与原版重开检查")
    parser.add_argument("--pixels", type=Path, help="指定 metrics 程序，在隔离后端实跑两张分支预览")
    parser.add_argument("--output", type=Path, help="保存原版分支操作表和内置节点目录")
    args = parser.parse_args()
    if args.pixels and not args.test_exe:
        parser.error("--pixels 需要同时指定 --test-exe")
    tests = args.test_exe.resolve(strict=True) if args.test_exe else None
    exe = args.pixels.resolve(strict=True) if args.pixels else None
    with tempfile.TemporaryDirectory(prefix="better-branch-") as tmp:
        with backend(Path(tmp), args.no_wmi, port=18233) as base:
            verify(base, Path(tmp), tests, args.output, exe)
