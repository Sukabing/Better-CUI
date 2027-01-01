"""MossJSONPage 兼容模板的契约测试。

默认只用标准库。--cpu 在独立临时目录启动 CPU ComfyUI，固定使用随库示例，
不接受外部工作流路径、服务地址或用户模型。运行前请先构建普通发行版。
"""
import argparse
from contextlib import contextmanager
from copy import deepcopy
import importlib.util
import json
import math
import os
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import unittest
from urllib.parse import urlencode
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[2]
FILE = ROOT / "integrations/better_cui_compat/story.py"
EXAMPLE = ROOT / "examples/storyboard-copy.json"
URL = "http://127.0.0.1:18221"
NAME = "MossJSONPage"
# 单独载入本模块，不导入 ComfyUI 或同包的其他可选插件。
spec = importlib.util.spec_from_file_location("story_contract", FILE)
story = importlib.util.module_from_spec(spec)
spec.loader.exec_module(story)
Page = story.NODE_CLASS_MAPPINGS[NAME]


def sample():
    return {
        "characters": [{"name": "A", "appearance": "blue"}, {"name": "B", "appearance": "red"}],
        "panels": [
            {"scene_en": "雨\n街角", "actors": ["B", "A"], "composition": "wide",
             "lines": [{"speaker": "B", "text": "早上好！"}]},
            {"scene_en": "night", "actors": [], "composition": "close"},
        ],
        "layout": {"layout_id": "auto:2", "style": "ink", "seed": 7, "steps": 24,
                   "cfg": 4.5, "width": 128, "height": 64},
    }


class Contract(unittest.TestCase):
    def setUp(self):
        self.data = sample()

    def compose(self, **kwargs):
        return Page().compose(json.dumps(self.data), **kwargs)

    def test_output_and_template(self):
        self.assertEqual(list(Page.INPUT_TYPES()["required"]), ["json_text", "layout_override", "seed_override"])
        self.assertEqual(Page.CATEGORY, "Better-CUI/compat")
        self.assertTrue(math.isnan(Page.IS_CHANGED()))
        result = self.compose()
        self.assertEqual(result[0], "A single comic page with 2 panels in reading order.\n"
                         "Layout: auto:2\nStyle: ink\n\nCharacters:\n- A: blue\n- B: red\n\n"
                         "Panel 1\nScene: 雨\n街角\nComposition: wide\nCharacters: B, A\nB: “早上好！”\n\n"
                         "Panel 2\nScene: night\nComposition: close\n")
        self.assertEqual(result[1:6], (128, 64, 7, 24, 4.5))
        self.assertIn("size_source=layout", result[6])
        self.assertEqual(result[7], "")

    def test_overrides_and_negative(self):
        # 浏览器无法精确处理的大种子只有被显式覆盖时才能通过。
        self.data["layout"]["seed"] = 2**53 + 1
        with self.assertRaisesRegex(ValueError, "seed"):
            self.compose()
        args = dict(uid="3", graph={"9": {"inputs": {"text": ["3", 7]}}},
                    seed_override=0, layout_override="page_2")
        with self.assertRaisesRegex(ValueError, "NEGATIVE"):
            self.compose(**args)
        self.data["layout"]["negative"] = "sample"
        result = self.compose(**args)
        self.assertIn("Layout: page_2\n", result[0])
        self.assertEqual((result[3], result[7]), (0, "sample"))

    def test_reject_ambiguous_values(self):
        with self.assertRaisesRegex(ValueError, "重名"):
            Page().compose('{"layout":{}, "layout":{}}')
        for key, value in [("width", True), ("height", 0), ("steps", 4.5), ("cfg", float("nan")),
                           ("layout_id", "auto:1"), ("mode", "unknown"), ("seed", -2)]:
            self.data = sample()
            self.data["layout"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.compose()
        for override in ["auto:3", "sideways", "page_002"]:
            self.data = sample()
            with self.subTest(override=override), self.assertRaisesRegex(ValueError, "版式"):
                self.compose(layout_override=override)
        self.data["characters"][1]["name"] = "A"
        with self.assertRaisesRegex(ValueError, "角色名"):
            self.compose()
        with self.assertRaisesRegex(ValueError, "256 KiB"):
            Page().compose("x" * (256 * 1024 + 1))

    def test_workflow_links(self):
        workflow = json.loads(EXAMPLE.read_bytes())
        values = workflow["nodes"][0]["widgets_values"]
        graph = {"7": {"class_type": "EmptyImage", "inputs": {"width": ["1", 1], "height": ["1", 2]}}}
        def evaluate():
            return Page().compose(*values, uid="1", graph=graph, extra={"workflow": workflow})
        original = deepcopy(workflow)
        self.assertEqual(evaluate()[1:6], (128, 64, 42, 24, 4.5))
        self.assertEqual(workflow, original)
        fields = ("id", "origin_id", "origin_slot", "target_id", "target_slot", "type")
        workflow["links"] = [dict(zip(fields, row)) for row in workflow["links"]]
        self.assertIn("size_source=workflow", evaluate()[6])
        workflow["links"][5]["origin_slot"] = 2
        with self.assertRaises(ValueError):
            evaluate()
        with self.assertRaisesRegex(ValueError, "width"):
            Page().compose(*values)

    def test_report_only_reads_checked_workflow_without_running_generation(self):
        doc = json.loads(EXAMPLE.read_bytes())
        graph = {"6": {"class_type": "PreviewAny", "inputs": {"source": ["1", 6]}}}

        def run():
            return Page().compose(*doc["nodes"][0]["widgets_values"], uid="1",
                                  graph=graph, extra={"workflow": doc})

        self.assertIn("128×64", run()[6])
        self.assertIn("size_source=report_workflow", run()[6])
        graph["6"]["inputs"]["source"][1] = 0
        with self.assertRaises(ValueError):
            run()
        graph["6"]["inputs"]["source"][1] = 6
        doc["nodes"][6]["inputs"][0]["link"] = 999
        with self.assertRaises(ValueError):
            run()

    def test_conflicting_dimensions(self):
        workflow = json.loads(EXAMPLE.read_bytes())
        target = deepcopy(workflow["nodes"][6])
        target["id"] = 9
        target["widgets_values_named"]["width"] = 256
        target["inputs"][0]["link"] = 9
        workflow["nodes"].append(target)
        workflow["links"].append([9, 1, 1, 9, 0, "INT"])
        graph = {key: {"class_type": "EmptyImage", "inputs": {"width": ["1", 1]}} for key in ("7", "9")}
        graph["7"]["inputs"]["height"] = ["1", 2]
        with self.assertRaisesRegex(ValueError, "冲突"):
            Page().compose(*workflow["nodes"][0]["widgets_values"], uid="1",
                           graph=graph, extra={"workflow": workflow})


def fetch(route, data=None):
    request = Request(URL + route, data=None if data is None else json.dumps(data).encode(),
                      headers={"Content-Type": "application/json"})
    with urlopen(request, timeout=10) as response:
        return response.read()


@contextmanager
def isolated(folder):
    # 使用唯一模块名核对端点归属。只启用临时目录中的这一份插件。
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", 18221))
    module = "story_" + os.urandom(8).hex()
    plugin = folder/"stage"/"custom_nodes"/module
    plugin.mkdir(parents=True)
    (plugin/"__init__.py").write_bytes(FILE.read_bytes())
    (folder/"user").mkdir()
    env = {**os.environ, "TEMP": str(folder), "TMP": str(folder), "PYTHONUTF8": "1",
           "PYTHONDONTWRITEBYTECODE": "1", "PYTHONPATH": str(ROOT/"target/test-venv/Lib/site-packages")}
    args = [sys._base_executable, "-B", "-s", "target/comfy-test/main.py", "--cpu",
            "--listen", "127.0.0.1", "--port", "18221", "--disable-all-custom-nodes",
            "--whitelist-custom-nodes", module, "--disable-auto-launch", "--database-url", "sqlite:///:memory:",
            "--base-directory", str(folder/"stage"), "--input-directory", str(folder/"input"),
            "--output-directory", str(folder/"output"), "--temp-directory", str(folder/"tmp"),
            "--user-directory", str(folder/"user")]
    with (folder/"service.log").open("xb") as log:
        process = subprocess.Popen(args, env=env, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT,
                                   creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            for _ in range(240):
                if process.poll() is not None:
                    raise RuntimeError((folder/"service.log").read_text("utf8")[-1000:])
                try:
                    catalog = json.loads(fetch("/object_info"))
                except OSError:
                    time.sleep(.5)
                    continue
                if catalog[NAME]["python_module"] != "custom_nodes." + module:
                    raise RuntimeError("本机端口未连接到本轮测试服务")
                yield catalog
                return
            raise TimeoutError("分镜测试服务未启动")
        finally:
            if process.poll() is None:
                process.terminate()
            process.wait(timeout=30)


def cpu(folder, catalog):
    executable = ROOT / "target/release" / ("Better-CUI.exe" if os.name == "nt" else "Better-CUI")
    meta = catalog[NAME]
    assert meta["category"] == Page.CATEGORY
    assert meta["output"] == list(Page.RETURN_TYPES) and meta["output_name"] == list(Page.RETURN_NAMES)
    file = folder/"catalog.json"
    file.write_text(json.dumps(catalog), "utf8")
    out = folder/"sample.api.json"
    subprocess.run([executable, EXAMPLE, "--catalog", file, "--export-api", out], cwd=ROOT, check=True)
    graph = json.loads(out.read_bytes())
    doc = json.loads(EXAMPLE.read_bytes())
    kinds = [NAME, *["PreviewAny"] * 5, "EmptyImage", "PreviewImage"]
    # 执行前检查所有节点类型与尺寸，防止误将其他工作流或模型提交给测试服务。
    if len(graph) != len(kinds) or any(graph[str(i)]["class_type"] != k for i, k in enumerate(kinds, 1)):
        raise ValueError("示例执行图已改变")
    values = graph["1"]["inputs"]
    assert list(values) == ["json_text", "layout_override", "seed_override"]
    assert graph["7"]["inputs"]["width"] == ["1", 1] and graph["7"]["inputs"]["height"] == ["1", 2]
    assert graph["7"]["inputs"]["batch_size"] == 1
    results = []
    # 两次 API 参数完全相同，只有画布隐藏尺寸不同。若被 ComfyUI 错误缓存，第二张仍是 128。
    for w in [128, 160]:
        target = doc["nodes"][6]
        target["widgets_values_named"]["width"] = target["widgets_values"][0] = w
        expected = Page().compose(**values, uid="1", graph=graph, extra={"workflow": doc})
        assert expected[1:6] == (w, 64, 42, 24, 4.5)
        job = json.loads(fetch("/prompt", {"prompt": graph,
                                           "extra_data": {"extra_pnginfo": {"workflow": doc}}}))["prompt_id"]
        for _ in range(100):
            item = json.loads(fetch("/history/"+job)).get(job)
            if item:
                break
            time.sleep(.1)
        if not item or item["status"]["status_str"] != "success":
            raise RuntimeError("合成分镜执行失败")
        outputs = item["outputs"]
        for key, slot in zip(("2","3","4","5","6"), (0,3,4,5,6)):
            assert outputs[key]["text"][0] == str(expected[slot])
        image, = outputs["8"]["images"]
        assert image["type"] == "temp"
        png = fetch("/view?"+urlencode(image))
        assert png[:8] == b"\x89PNG\r\n\x1a\n"
        assert int.from_bytes(png[16:20], "big") == w and int.from_bytes(png[20:24], "big") == 64
        results.append(w)
    # 使用 Rust 的真实分支导出，确保生成端完全不在这次任务中。
    branch = folder/"report.api.json"
    subprocess.run([executable, EXAMPLE, "--catalog", file, "--only-output", "6",
                    "--export-api", branch], cwd=ROOT, check=True)
    report = json.loads(branch.read_bytes())
    assert set(report) == {"1", "6"} and all(report[k] == graph[k] for k in report)
    job = json.loads(fetch("/prompt", {"prompt": report,
                                       "extra_data": {"extra_pnginfo": {"workflow": doc}}}))["prompt_id"]
    for _ in range(100):
        item = json.loads(fetch("/history/"+job)).get(job)
        if item:
            break
        time.sleep(.1)
    assert item and item["status"]["status_str"] == "success" and set(item["outputs"]) == {"6"}
    message = item["outputs"]["6"]["text"][0]
    assert "160×64" in message and "size_source=report_workflow" in message
    print(f"story_cpu executions=3 report_only=ok text_outputs=5 preview_widths={results} height=64 models=0 private_graphs=0")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", action="store_true", help="额外运行隔离 ComfyUI 端到端测试")
    args = parser.parse_args()
    if not unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Contract)).wasSuccessful():
        raise SystemExit(1)
    if args.cpu:
        with TemporaryDirectory(prefix="better-cui-story-") as tmp:
            with isolated(Path(tmp)) as catalog:
                cpu(Path(tmp), catalog)
