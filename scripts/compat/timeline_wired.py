"""用原版浏览器和真实兼容节点比较接线时间线。只使用合成控件值，不提交任务。"""
import argparse
from copy import deepcopy
from importlib.metadata import version
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from playwright.sync_api import sync_playwright

from recovery_live import BASE, ROOT, backend, request

CLASS = "MMAudioTimelineSampler"
SOURCE = "TimelineFixture"
VALUES = ["0-8: rain", "0-8: wind", 25, 4.5, 25, 4.5]
KEYS = ["fps", "timeline", "seed", "control_after_generate", "steps", "cfg"]


def stage(folder, module):
    """复用仓库的兼容采样器。模型等四类来源只提供端口，禁止误执行。"""
    package = folder / "custom_nodes" / module
    package.mkdir(parents=True)
    shutil.copyfile(ROOT / "integrations/better_cui_compat/mmaudio.py", package / "mmaudio.py")
    (package / "__init__.py").write_text("""
from .mmaudio import MMAudioTimelineSampler

class TimelineFixture:
    CATEGORY = "test"
    RETURN_TYPES = ("MMAUDIO_MODEL", "MMAUDIO_FEATUREUTILS", "IMAGE", "FLOAT", "STRING")
    FUNCTION = "fail"

    @classmethod
    def INPUT_TYPES(cls):
        return {"required": {}}

    def fail(self):
        raise RuntimeError("只读图不可执行")

NODE_CLASS_MAPPINGS = {"MMAudioTimelineSampler": MMAudioTimelineSampler, "TimelineFixture": TimelineFixture}
""", "utf8")


def fixture(page):
    """端口顺序从原版实例获取，避免手写槽号与采样器实际的 11 个选填口错位。"""
    doc = page.evaluate("""() => {
        const g = app.graph
        g.clear()
        const [node, src, out] = ['MMAudioTimelineSampler', 'TimelineFixture', 'PreviewAudio'].map(c => {
            const n = LiteGraph.createNode(c)
            n.title = 'case-' + c
            g.add(n)
            return n
        })
        for (const [i, name] of ['mmaudio_model', 'feature_utils', 'images', 'fps'].entries())
            src.connect(i, node, node.findInputSlot(name))
        node.connect(0, out, 0)
        return JSON.parse(JSON.stringify(g.serialize()))
    }""")
    node = next(n for n in doc["nodes"] if n["type"] == CLASS)
    assert node["inputs"][14]["name"] == "fps" and node["inputs"][15]["name"] == "timeline"
    assert list(node["widgets_values_named"]) == KEYS
    node["widgets_values"] = VALUES.copy()
    node["widgets_values_named"] = dict(zip(KEYS, VALUES))
    return doc


def observe(page, doc, case):
    """直接操作加载后的 widget 并保存，再重开一次，验证编辑后的布局仍可执行。
    控制钩子单独调用以避免提交，增量策略对照可以识别未触发的钩子。
    """
    return page.evaluate("""async ([doc, which]) => {
        await app.loadGraphData(doc, true, true)
        let node = app.graph._nodes.find(n => n.type === 'MMAudioTimelineSampler')
        if (which === 'edited') {
            node.widgets.find(w => w.name === 'timeline').value = '0-8: snow'
            node.widgets.find(w => w.name === 'cfg').value = 7
        }
        if (which === 'linked') {
            const source = app.graph._nodes.find(n => n.type === 'TimelineFixture')
            source.connect(4, node, node.findInputSlot('timeline'))
        }
        const save = () => JSON.parse(JSON.stringify(app.graph.serialize()))
        const serialized = save()
        await app.loadGraphData(JSON.parse(JSON.stringify(serialized)), true, true)
        node = app.graph._nodes.find(n => n.type === 'MMAudioTimelineSampler')
        const mode = node.widgets.find(w => w.name === 'control_after_generate')
        await mode.beforeQueued()
        const { output, workflow } = await app.graphToPrompt()
        await mode.afterQueued()
        return JSON.parse(JSON.stringify({serialized, workflow, output, after:node.widgets.map(w => w.value)}))
    }""", [doc, case])


def compare(folder, exe, catalog, case, doc, expected):
    """比较所有上游、端口和字面值。原图和重存版分别走 CLI，失败不得留下 API。"""
    path = folder / (case + ".json")
    target = folder / (case + "-api.json")
    raw = json.dumps(doc).encode()
    path.write_bytes(raw)
    run = subprocess.run([exe, path, "--catalog", catalog, "--check", "--export-api", target],
                         capture_output=True, timeout=40)
    assert path.read_bytes() == raw
    if expected is None:
        assert run.returncode and not target.exists(), case
    else:
        assert not run.returncode, (case, run.stderr.decode(errors="replace"))
        actual = json.loads(target.read_bytes())
        assert actual == expected, (case, actual, expected)


def replay(page, folder, catalog, exe):
    original = fixture(page)
    for case in ("clean", "stale", "edited", "linked", "increment", "disconnected"):
        doc = deepcopy(original)
        node = next(n for n in doc["nodes"] if n["type"] == CLASS)
        src = next(n for n in doc["nodes"] if n["type"] == SOURCE)
        fps = node["inputs"][14]
        if case != "clean":
            src["outputs"][3]["links"] = []
        if case == "disconnected":
            doc["links"] = [l for l in doc["links"] if l[0] != fps["link"]]
            fps["link"] = None
        if case == "increment":
            node["widgets_values"][3] = node["widgets_values_named"]["control_after_generate"] = "increment"
        state = observe(page, doc, case)
        expected = node["widgets_values"].copy()
        if case == "edited":
            expected[1], expected[5] = "0-8: snow", 7
        for g in (state["serialized"], state["workflow"]):
            actual = next(n for n in g["nodes"] if n["type"] == CLASS)
            assert actual["widgets_values"] == expected, (case, actual["widgets_values"])
            assert actual["widgets_values_named"] == dict(zip(KEYS, expected))
        sid = str(src["id"])
        inputs = state["output"][str(node["id"])]["inputs"]
        assert inputs == dict(mmaudio_model=[sid, 0], feature_utils=[sid, 1], images=[sid, 2],
                              fps=expected[0] if case == "disconnected" else [sid, 3],
                              timeline=[sid, 4] if case == "linked" else expected[1],
                              seed=25, steps=25, cfg=expected[5]), (case, inputs)
        if case == "increment":
            expected[2] += 1
        assert state["after"] == expected, (case, state["after"])
        api = None if case == "disconnected" else state["output"]
        compare(folder, exe, catalog, case, state["serialized"], api)
        if case not in ("edited", "linked"):
            compare(folder, exe, catalog, case + "-raw", doc, api)
        print(case, "seed", state["after"][2], "api", "match" if api else "rust_rejected", flush=True)


def main():
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--no-wmi", action="store_true")
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="wired-") as temp:
        folder = Path(temp)
        with backend(folder, args.no_wmi, prepare=stage, expected=(CLASS, SOURCE)) as catalog:
            with sync_playwright() as pw:
                browser = pw.chromium.launch(channel="msedge", headless=True,
                                             args=["--disable-gpu", "--disable-background-networking"])
                print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
                page = browser.new_page()
                page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BASE + "/")
                           and "/prompt" not in r.request.url else r.abort())
                page.goto(BASE + "/", wait_until="domcontentloaded")
                page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.MMAudioTimelineSampler")
                page.wait_for_timeout(1200)
                replay(page, folder, catalog, exe)
                browser.close()
            assert not request("/history")
    print("wired_timeline submitted=0")


if __name__ == "__main__":
    main()
