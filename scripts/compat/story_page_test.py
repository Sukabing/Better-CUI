"""MossJSONPage 兼容模板的契约测试。

默认只用标准库。--layout-source 核对离线版式包。--cpu 在独立临时目录启动 CPU ComfyUI，固定使用随库示例，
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
        self.assertEqual(Page.INPUT_TYPES()["required"]["layout_override"], ("STRING", {"default": ""}))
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

    def test_omitted_composition(self):
        panel = self.data["panels"][0]
        panel["composition"] = ""
        expected = self.compose()
        del panel["composition"]
        self.assertEqual(self.compose(), expected)
        for invalid in (None, 0, False, [], {}):
            panel["composition"] = invalid
            with self.assertRaisesRegex(ValueError, "composition"):
                self.compose()

    def test_empty_cast_marker(self):
        panel = self.data["panels"][1]
        del panel["composition"]
        expected = self.compose()
        panel["actors"] = "none"
        self.assertEqual(self.compose(), expected)
        for bad in ("None", "A", "a,b", ""):
            panel["actors"] = bad
            with self.assertRaises(ValueError):
                self.compose()
        panel["actors"] = "none"
        for key, value in [("composition", "wide"), ("boxes", []),
                           ("lines", [{"speaker": "A", "text": "no"}])]:
            panel[key] = value
            with self.assertRaisesRegex(ValueError, "无人物"):
                self.compose()
            del panel[key]
        self.data["characters"][0]["name"] = "none"
        with self.assertRaisesRegex(ValueError, "无人物"):
            self.compose()

    def test_custom_boxes_and_annotations(self):
        panel = self.data["panels"][0]
        del panel["composition"]
        panel["boxes"] = [[0, 0, .45, 1], [.6, .3, 1, .9]]
        with self.assertRaisesRegex(ValueError, "明确选择目录版式"):
            self.compose()
        for invalid in [None, {}, [], [0, 0, 1, 1], [0, 0, 0, 1], [0, .9, 1, .5],
                        [0, 0, 1, 1.1], [True, 0, 1, 1], [0, 0, float("nan"), 1]]:
            panel["boxes"] = [invalid, [.5, .1, 1, 1]] if isinstance(invalid, list) else invalid
            if invalid == [0, 0, 1, 1]:
                panel["boxes"] = [invalid]
            with self.assertRaisesRegex(ValueError, "人物框与登记|归一化矩形"):
                self.compose()
        panel["composition"] = "duo_30"
        with self.assertRaisesRegex(ValueError, "不能同时"):
            self.compose()
        for where, key in ((panel, "title"), (panel, "note"),
                           (self.data, "page_no"), (self.data, "page_summary")):
            where[key] = "sample"
            with self.assertRaisesRegex(ValueError, "尚未核实"):
                self.compose()
            del where[key]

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


def three_panels():
    data = sample()
    data["layout"] = dict(layout_id="auto:3", style="", seed=42, steps=25, cfg=3.5)
    data["panels"] = [
        dict(scene_en="At the station", composition="solo_16", actors=["A"]),
        dict(scene_en="On the train", composition="solo_22", actors=["A"]),
        dict(scene_en="At the lake", composition="duo_30", actors=["A", "B"],
             lines=[dict(speaker="A", text="早上好！")]),
    ]
    return data


def custom_page():
    custom = three_panels()
    boxes = [[.02, .27, .48, .97], [.57, .26, .94, .9]]
    custom["panels"] = [
        dict(scene_en="Park", actors="none"),
        dict(scene_en="Sky", actors=[]),
        dict(scene_en="Bus", actors=["A", "B"], boxes=boxes, lines=[dict(speaker="B", text="Hi")]),
    ]
    return custom


def geometry(folder, source):
    """用固定的本地源码编译参照，不加载上游 Web API。只提交合成角色与场景。"""
    from stage_story_layout import stage
    plugin = folder / "story_geometry"
    plugin.mkdir()
    (plugin / "story.py").write_bytes(FILE.read_bytes())
    stage(plugin, source)
    sys.path.insert(0, str(folder))
    try:
        from story_geometry import story as installed
        from story_geometry._panel_dataset import composition, dataset
    finally:
        sys.path.pop(0)

    data = three_panels()
    page = dataset.load_layout("catalog_3_straight_01")
    engine = installed.StoryPage()

    def compose(key):
        return engine.compose(json.dumps(data), layout_override=key)

    # 直接使用上游编译器生成参考。再核对具体气泡和人物框，防止用相同的错误桥接方式自证。
    panels = []
    for panel in data["panels"]:
        choice = composition.load(panel["composition"])
        panels.append(dict(scene=panel["scene_en"] + " Composition: " + choice["prompt"],
                           actors=panel["actors"], composition_boxes=choice["boxes"],
                           dialogue=panel.get("lines", [])))
    expected = dataset.compile_prompt(page, cast={"A": "blue", "B": "red"}, panels=panels)
    example = next(record for record in dataset.load_catalog() if record["id"] == page["id"])
    for key in (example["id"], example["name"], example["name_en"]):
        result = compose(key)
        assert result[0] == expected and result[1:6] == (1024, 1536, 42, 25, 3.5)
        assert result[6].splitlines()[0].endswith(f"版面={page['name']} ｜ 1024×1536")
        assert "compositions=solo_16,solo_22,duo_30" in result[6]
    # 目录模式也应沿用无构图编译路径，缺省构图不能触发自动选取或改写输入。
    first = data["panels"][0]
    saved = first["composition"]
    first["composition"] = ""
    empty = compose(page["id"])
    del first["composition"]
    assert compose(page["id"]) == empty and "compositions=-,solo_22,duo_30" in empty[6]
    first["composition"] = saved
    # 手工框不应按对白发言人重排。特意让第二位角色先发言，并与原编译器逐字对照。
    custom = custom_page()
    boxes = custom["panels"][2]["boxes"]
    custom_text = dataset.compile_prompt(page, cast={"A": "blue", "B": "red"}, panels=[
        dict(scene="Park", actors=[], dialogue=[]),
        dict(scene="Sky", actors=[], dialogue=[]),
        dict(scene="Bus", actors=["A", "B"], composition_boxes=boxes, dialogue=[dict(speaker="B", text="Hi")]),
    ])
    custom_result = engine.compose(json.dumps(custom), layout_override=page["id"])
    assert custom_result[0] == custom_text and "compositions=-,-,boxes" in custom_result[6]
    items = json.loads(expected)["items"]
    assert [item["bbox"] for item in items] == [
        [-707, -471, -261, 471], [-662, -179, -298, 179],
        [-223, -471, 223, 471], [-152, -286, 178, 286],
        [261, -471, 707, 471], [272, 27, 695, 430],
        [272, -430, 695, -27], [289, -268, 395, 394],
    ]
    assert items[-1]["text"] == "早上好！"
    # 不带宽高的正文直接取目录画幅。正文种子、外层覆盖（含零）、越过一圈和
    # 最大安全整数都必须与手选 ID 的上游提示词相同，报告首行仍可恢复具体版式。
    triple = sorted(l["id"] for l in dataset.load_catalog() if len(l["specification"]["panels"]) == 3)
    assert len(triple) == 39
    seeded = deepcopy(data)
    seeded["layout"]["layout_id"] = "seeded:3"
    for override in (-1, 0, 1, 39, 2**53 - 1):
        final = 42 if override == -1 else override
        selected = engine.compose(json.dumps(seeded), seed_override=override)
        direct = compose(triple[final % 39])
        assert selected[:3] == direct[:3] and selected[3] == final
        assert selected[6].splitlines()[0] == direct[6].splitlines()[0]
        assert f"selection=seeded:3 candidate={final % 39 + 1}/39" in selected[6]
    assert engine.compose(json.dumps(seeded), layout_override=page["id"])[0] == expected
    with unittest.TestCase().assertRaisesRegex(ValueError, "格数"):
        compose("seeded:2")
    data["layout"]["style"] = "ink"
    styled = json.loads(compose(page["id"])[0])
    assert styled["items"] == items and styled["summary"]["caption"].endswith("Style: ink")
    data["layout"].update(width=1024, height=1536)
    assert compose("")[0] == Page().compose(json.dumps(data))[0]
    with unittest.TestCase().assertRaisesRegex(ValueError, "版式编译器"):
        Page().compose(json.dumps(data), layout_override=page["id"])
    data["layout"]["width"] = 512
    with unittest.TestCase().assertRaisesRegex(ValueError, "尺寸"):
        compose(page["id"])
    with unittest.TestCase().assertRaisesRegex(ValueError, "尺寸"):
        compose("seeded:3")
    data["layout"]["width"] = 1024
    data["panels"][0]["composition"] = "duo_30"
    with unittest.TestCase().assertRaisesRegex(ValueError, "构图人数"):
        compose(page["id"])
    data["panels"].pop()
    with unittest.TestCase().assertRaisesRegex(ValueError, "格数"):
        compose(page["id"])
    # 对照全目录，交替使用中性场景和一至三人构图。所有页面的每个物体框独立核算。
    layouts = dataset.load_catalog()
    choices = composition.catalog()
    assert (len(layouts), len(choices)) == (196, 120)
    data["characters"].append(dict(name="C", appearance="green"))
    # 选择器元数据经过一次与 /object_info 相同的 JSON 序列化，逐一检查上游读序和形状。
    required = json.loads(json.dumps(engine.INPUT_TYPES()))["required"]
    assert list(required) == ["json_text", "layout_override", "seed_override"]
    kind, options = required["layout_override"]
    assert kind == "STRING" and options["default"] == ""
    assert options["better_cui_seeded_layout"] is True
    palette = options["better_cui_layouts"]
    assert len(palette) == len(layouts)
    for i, layout in enumerate(layouts):
        spec = layout["specification"]
        assert palette[i] == dict(id=layout["id"], name=layout["name"], name_en=layout["name_en"],
                                  width=spec["width"], height=spec["height"],
                                  panels=[dataset.panel_polygon(p) for p in spec["panels"]])
        data["panels"] = [dict(scene_en="Meadow", actors=[], composition="") for _ in spec["panels"]]
        if i < len(choices):
            choice = choices[i]
            data["panels"][0].update(actors=list("ABC"[:len(choice["boxes"])]), composition=choice["id"])
        prompt, w, h, *_ = compose(layout["id"])
        assert (w, h) == (spec["width"], spec["height"])
        # 参照按上游原始记录分组，不复用兼容层的候选列表或目录排列顺序。
        n = len(spec["panels"])
        ids = sorted(l["id"] for l in layouts if len(l["specification"]["panels"]) == n)
        selected = engine.compose(json.dumps(data), layout_override=f"seeded:{n}", seed_override=ids.index(layout["id"]))
        assert selected[:3] == (prompt, w, h) and f'[{layout["id"]}]' in selected[6]
        content = json.loads(prompt)["items"]
        frames = [item["bbox"] for item in content if item["label"] == "object"]
        expected_frames = [[round(y*h)-h//2, round(x*w)-w//2, round(b*h)-h//2, round(r*w)-w//2]
                           for x, y, r, b in (panel["bbox"] for panel in spec["panels"])]
        assert frames == expected_frames
        if i < len(choices):
            assert sum(item["label"] == "character" for item in content) == len(choice["boxes"])
    # 模拟目录损坏或只有部分文件。只改临时副本，重置缓存模拟重启，不能影响文字模式。
    exposed = engine.INPUT_TYPES()["required"]["layout_override"][1]["better_cui_layouts"]
    exposed[0]["panels"][0][0][0] = 99
    assert engine.INPUT_TYPES()["required"]["layout_override"][1]["better_cui_layouts"] == palette
    good = dataset.CATALOG.read_bytes()
    damaged = deepcopy(layouts[0])
    damaged["specification"]["panels"][0]["id"] = 500
    for body in (b"{", json.dumps(dict(schema_version=1, layouts=[damaged])).encode("utf8")):
        dataset.CATALOG.write_bytes(body)
        installed._palette.cache_clear()
        assert engine.INPUT_TYPES() == Page.INPUT_TYPES()
    dataset.CATALOG.write_bytes(good)
    composition.CATALOG.unlink()
    installed._palette.cache_clear()
    assert engine.INPUT_TYPES() == Page.INPUT_TYPES()
    assert engine.compose(json.dumps(sample())) == Page().compose(json.dumps(sample()))
    with unittest.TestCase().assertRaisesRegex(ValueError, "版式编译器"):
        compose(page["id"])
    with unittest.TestCase().assertRaisesRegex(ValueError, "版式编译器"):
        compose(f"seeded:{len(data['panels'])}")
    print("story_geometry layouts=196 compositions=120 sample_boxes=8 aliases=3 upstream=exact "
          "palette=match damaged=hidden seeded=196/196")
    return expected, custom_text


def fetch(route, data=None):
    request = Request(URL + route, data=None if data is None else json.dumps(data).encode(),
                      headers={"Content-Type": "application/json"})
    with urlopen(request, timeout=10) as response:
        return response.read()


@contextmanager
def isolated(folder, source, no_wmi):
    # 使用唯一模块名核对端点归属。只启用临时目录中的这一份插件。
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", 18221))
    module = "story_" + os.urandom(8).hex()
    plugin = folder/"stage"/"custom_nodes"/module
    plugin.mkdir(parents=True)
    (plugin/"story.py").write_bytes(FILE.read_bytes())
    (plugin/"__init__.py").write_text("from .story import NODE_CLASS_MAPPINGS\n", "utf8")
    if source:
        from stage_story_layout import stage
        stage(plugin, source)
    (folder/"user").mkdir()
    env = {**os.environ, "TEMP": str(folder), "TMP": str(folder), "PYTHONUTF8": "1",
           "PYTHONDONTWRITEBYTECODE": "1", "PYTHONPATH": str(ROOT/"target/test-venv/Lib/site-packages")}
    python = [sys._base_executable, "-B", "-s"]
    if no_wmi and os.name == "nt":
        python += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                   "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    args = [*python, "target/comfy-test/main.py", "--cpu", "--offline",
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


def execute(graph, doc):
    job = json.loads(fetch("/prompt", {"prompt": graph,
                                       "extra_data": {"extra_pnginfo": {"workflow": doc}}}))["prompt_id"]
    for _ in range(100):
        item = json.loads(fetch("/history/"+job)).get(job)
        if item:
            break
        time.sleep(.1)
    if not item or item["status"]["status_str"] != "success":
        raise RuntimeError("合成分镜执行失败")
    return item


def cpu(folder, catalog, executable, reference):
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
        item = execute(graph, doc)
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
    item = execute(report, doc)
    assert set(item["outputs"]) == {"6"}
    message = item["outputs"]["6"]["text"][0]
    assert "160×64" in message and "size_source=report_workflow" in message
    print(f"story_cpu executions=3 report_only=ok text_outputs=5 preview_widths={results} height=64 models=0 private_graphs=0")

    # 旧 PNG 中的分镜允许完全省略构图。由 Rust 重新导出，避免由后端测试
    # 代码替它补字段。文本模板、报告和执行参数都应与显式留空的样例一致。
    payload = sample()
    for panel in payload["panels"]:
        panel["composition"] = ""
    blank = Page().compose(json.dumps(payload))
    for panel in payload["panels"]:
        del panel["composition"]
    text = json.dumps(payload, ensure_ascii=False)
    omitted = deepcopy(doc)
    node = omitted["nodes"][0]
    node["widgets_values"] = [text, "", -1]
    node["widgets_values_named"] = dict(json_text=text, layout_override="", seed_override=-1)
    src, dest = folder/"omitted.json", folder/"omitted.api.json"
    src.write_text(json.dumps(omitted), "utf8")
    subprocess.run([executable, src, "--catalog", file, "--export-api", dest], cwd=ROOT, check=True)
    actual = json.loads(dest.read_bytes())
    expected_graph = deepcopy(graph)
    expected_graph["1"]["inputs"] = node["widgets_values_named"]
    assert actual == expected_graph
    outputs = execute(actual, omitted)["outputs"]
    for key, slot in zip(("2", "3", "4", "5", "6"), (0, 3, 4, 5, 6)):
        assert outputs[key]["text"][0] == str(blank[slot])
    print("story_omitted_cpu panels=2 text=exact parameters=exact report=exact source=synthetic")

    if not reference:
        return
    reference, custom_text = reference
    # 同一个三格样本分别手选和按种子命中固定版式。第二次只改变正文版式和
    # 外层种子。两次都经 Rust 完整导出，不能直接改 API 图跳过控件映射。
    options = meta["input"]["required"]["layout_override"][1]
    layouts = options["better_cui_layouts"]
    assert len(layouts) == 196 and options["better_cui_seeded_layout"] is True
    key = "catalog_3_straight_01"
    ids = sorted(p["id"] for p in layouts if len(p["panels"]) == 3)
    index = ids.index(key)
    assert len(ids) == 39
    for mode, override in ((key, -1), ("seeded:3", index)):
        workflow = json.loads(EXAMPLE.read_bytes())
        node = workflow["nodes"][0]
        body = three_panels()
        body["layout"]["layout_id"] = mode
        encoded = json.dumps(body, ensure_ascii=False)
        node["widgets_values"] = [encoded, "", override]
        expected = dict(json_text=encoded, layout_override="", seed_override=override)
        node["widgets_values_named"] = expected
        src, dest = folder/f"geometry-{override}.json", folder/f"geometry-{override}.api.json"
        src.write_text(json.dumps(workflow), "utf8")
        subprocess.run([executable, src, "--catalog", file, "--export-api", dest], cwd=ROOT, check=True)
        actual = json.loads(dest.read_bytes())
        graph["1"]["inputs"] = expected
        assert actual == graph
        outputs = execute(actual, workflow)["outputs"]
        # 参照由固定版式源码直接编译，在 geometry() 中已独立验证全部气泡与人物框。
        assert outputs["2"]["text"][0] == reference
        final = 42 if override == -1 else override
        assert [outputs[str(i)]["text"][0] for i in range(3, 6)] == [str(final), "25", "3.5"]
        report = outputs["6"]["text"][0]
        selection = "" if override == -1 else f" selection=seeded:3 candidate={index + 1}/39"
        assert "1024×1536" in report and report.endswith(
            f"[{key}] compositions=solo_16,solo_22,duo_30{selection} size_source=panel_dataset")
        image, = outputs["8"]["images"]
        assert image["type"] == "temp"
        png = fetch("/view?"+urlencode(image))
        assert png[:8] == b"\x89PNG\r\n\x1a\n"
        assert int.from_bytes(png[16:20], "big") == 1024 and int.from_bytes(png[20:24], "big") == 1536
    # 同样从工作流源文件经 Rust 导出。与独立调用原编译器生成的完整提示词比较，
    # 特别检查无人物场景、手工框顺序和第二位角色先发言时的气泡。
    body = custom_page()
    encoded = json.dumps(body, ensure_ascii=False)
    workflow = json.loads(EXAMPLE.read_bytes())
    node = workflow["nodes"][0]
    node["widgets_values"] = [encoded, key, -1]
    node["widgets_values_named"] = dict(json_text=encoded, layout_override=key, seed_override=-1)
    src, dest = folder/"custom.json", folder/"custom.api.json"
    src.write_text(json.dumps(workflow), "utf8")
    subprocess.run([executable, src, "--catalog", file, "--export-api", dest], cwd=ROOT, check=True)
    actual = json.loads(dest.read_bytes())
    graph["1"]["inputs"] = node["widgets_values_named"]
    assert actual == graph
    outputs = execute(actual, workflow)["outputs"]
    assert outputs["2"]["text"][0] == custom_text
    assert "compositions=-,-,boxes" in outputs["6"]["text"][0]
    print("story_custom_cpu no_actor=1 rectangles=2 speech=1 prompt=exact source=synthetic")
    print(f"story_geometry_cpu layouts=196 nodes=8 boxes=8 prompt=exact preview=1024x1536 seeded={index}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", action="store_true", help="额外运行隔离 ComfyUI 端到端测试")
    parser.add_argument("--layout-source", type=Path, help="额外对照固定版本的本地 MossPanelDataset 源码")
    parser.add_argument("--no-wmi", action="store_true", help="Windows 机器信息查询阻塞时使用后备查询")
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release" /
                        ("Better-CUI.exe" if os.name == "nt" else "Better-CUI"))
    args = parser.parse_args()
    reference = None
    if not __debug__:
        parser.error("版式对照需要启用 Python 断言")
    if not unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Contract)).wasSuccessful():
        raise SystemExit(1)
    if args.layout_source:
        with TemporaryDirectory(prefix="better-cui-layout-") as tmp:
            reference = geometry(Path(tmp), args.layout_source.resolve(strict=True))
    if args.cpu:
        with TemporaryDirectory(prefix="better-cui-story-") as tmp:
            with isolated(Path(tmp), args.layout_source, args.no_wmi) as catalog:
                cpu(Path(tmp), catalog, args.exe.resolve(strict=True), reference)
