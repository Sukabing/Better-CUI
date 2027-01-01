"""用私有临时目录和真实 FFmpeg 验证 H3 配对清理边界，无需后端、模型或历史文件。"""
from importlib import import_module
import json
import math
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch

from h3_manifest_test import clip, verify_join


class DynamicPrompt:
    """只模拟执行器的原始图、运行时改线和动态扩展，不读取用户图。"""

    def __init__(self):
        self.original_prompt = {
            "1": {"class_type": "MiniMaxH3Director", "inputs": {}},
            "2": {"class_type": "H3ConcatManifest",
                  "inputs": {"after": ["1", 5], "delete_sources": True}},
        }
        self.node_overrides = {}
        self.ephemeral_prompt = {}

    def get_original_prompt(self):
        return self.original_prompt

    def all_node_ids(self):
        return set(self.original_prompt) | set(self.ephemeral_prompt)

    def get_node(self, key):
        for nodes in (self.node_overrides, self.ephemeral_prompt, self.original_prompt):
            if key in nodes:
                return nodes[key]
        raise KeyError(key)


class Director:
    """只重现独占建目录、写入回调和报告端口，使用合成红蓝样片替代推理。"""

    @classmethod
    def INPUT_TYPES(cls):
        return {"hidden": {"unique_id": "UNIQUE_ID"}}

    @classmethod
    def IS_CHANGED(cls, **kwargs):
        return "ordinary"

    def execute(self, unique_id, folder, samples, omit=False, fail=False):
        assert unique_id == "1"
        folder.mkdir(parents=True, exist_ok=False)
        paired.created(folder)
        if fail:
            raise RuntimeError("模拟导演中断")
        red, blue = samples
        first, second = folder / "seg_0000.mp4", folder / "seg_0001.mp4"
        for path, data in [(folder / "seg_0000_pre.mp4", red),
                           (folder / "seg_0000_refine_1.mp4", blue),
                           (first, blue), (second, blue), (first, red)]:
            path.write_bytes(data)
            if not omit or path != second:
                paired.written(path)
        # 编号决定拼接顺序。修剪后的第一段应覆盖原先的蓝色终稿凭据。
        report = "\n".join([
            "Execution path: ComfyUI official MiniMax H3",
            f"Segment mp4 export dir: {folder}",
            f"Segment 2/2: mp4 saved → {second}",
            f"Segment 1/2: mp4 saved → {first}",
            f"Segment 1: mp4 updated after continuity trim → {first}",
        ])
        return (None,) * 5 + (report,)


class PairedTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        global paired
        # 用临时包名加载生产模块，避开插件注册和 ComfyUI 的全局输出目录。
        package = ModuleType("_paired_fixture")
        package.__path__ = [str(Path(__file__).resolve().parents[2] / "integrations/better_cui_compat")]
        cls.enterClassContext(patch.dict(sys.modules, _paired_fixture=package,
                                         nodes=SimpleNamespace(NODE_CLASS_MAPPINGS={},
                                                               before_node_execution=lambda: None)))
        paired = import_module("_paired_fixture.paired")
        cls.director = paired.pair(Director)
        sys.modules["nodes"].NODE_CLASS_MAPPINGS["ComfyMiniMaxH3Director"] = cls.director
        with TemporaryDirectory(prefix="h3-samples-") as tmp:
            red, blue = Path(tmp) / "red.mp4", Path(tmp) / "blue.mp4"
            clip(red, "red", 440)
            clip(blue, "blue", 880)
            cls.samples = red.read_bytes(), blue.read_bytes()

    def setUp(self):
        self.root = Path(self.enterContext(TemporaryDirectory(prefix="h3-paired-"))).resolve()
        folders = SimpleNamespace(get_output_directory=lambda: str(self.root))
        self.enterContext(patch.dict(sys.modules, folder_paths=folders))
        self.graph = DynamicPrompt()
        self.folder = self.root / "minimax_seg_export/20260101_120000_002"
        self.first = self.folder / "seg_0000.mp4"
        self.second = self.folder / "seg_0001.mp4"
        self.target = self.root / "out/join.mp4"

    def export(self, **options):
        return self.director().execute(execution_graph=self.graph, unique_id="1", folder=self.folder,
                                       samples=self.samples, **options)[5]

    def join(self, report, **options):
        # 经过 INPUT_IS_LIST 实际入口，同时校验隐藏输入与报告在展开后仍属本轮。
        params = dict(execution_graph=self.graph, sink="2", after=report, delete_sources=True,
                      verify=True, skip_signature_check=False, manifest_json="", manifest_path="",
                      segment_dir="minimax_seg_export/latest", filename="join", output_dir="out")
        params.update(options)
        node = paired.PairedConcat()
        return getattr(node, node.FUNCTION)(**{key: [value] for key, value in params.items()})

    def snapshot(self):
        return {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()}

    def refused(self, report, error=ValueError, **options):
        before = self.snapshot()
        with self.assertRaises(error):
            self.join(report, **options)
        self.assertEqual(before, self.snapshot())
        self.assertFalse(list(self.root.rglob(".better-cui-*")))

    def test_unpaired_override_hides_capability(self):
        with patch.dict(sys.modules["nodes"].NODE_CLASS_MAPPINGS, ComfyMiniMaxH3Director=Director):
            fields = paired.PairedConcat.INPUT_TYPES()
            self.assertNotIn("better_cui_director", fields["required"]["delete_sources"][1])

    def test_interface_and_cache(self):
        self.assertEqual(self.director.INPUT_TYPES()["hidden"]["execution_graph"], "DYNPROMPT")
        fields = paired.PairedConcat.INPUT_TYPES()
        self.assertEqual(fields["hidden"], {"execution_graph": "DYNPROMPT", "sink": "UNIQUE_ID"})
        self.assertEqual(fields["required"]["delete_sources"][1]["better_cui_director"], 1)
        self.assertTrue(math.isnan(self.director.IS_CHANGED('{"output":{"exportMode":"segments"}}')))
        self.assertEqual(self.director.IS_CHANGED('{"output":{"exportMode":"video"}}'), "ordinary")

    def test_report_and_graph_binding(self):
        report = self.export()
        self.refused(str(report))
        self.refused(json.loads(json.dumps(report)))
        for overrides in [dict(execution_graph=DynamicPrompt()), dict(execution_graph=None),
                          dict(sink="3"), dict(verify=False), dict(skip_signature_check=True),
                          dict(manifest_json="{}"), dict(manifest_path="list.json"),
                          dict(segment_dir="minimax_seg_export/20260101_120000_001")]:
            with self.subTest(keys=list(overrides)):
                self.refused(report, **overrides)

    def test_multiple_consumers(self):
        self.graph.original_prompt["3"] = self.graph.get_node("2")
        self.refused(self.export())

    def test_late_consumer(self):
        report = self.export()
        self.graph.ephemeral_prompt["3"] = {"class_type": "PreviewAny", "inputs": {"source": ["1", 5]}}
        self.refused(report)

    def test_rewired_sink(self):
        report = self.export()
        self.graph.node_overrides["2"] = {"class_type": "H3ConcatManifest",
                                          "inputs": {"after": ["9", 5], "delete_sources": True}}
        self.refused(report)

    def test_untracked_file(self):
        self.refused(self.export(omit=True))

    def test_director_interrupted(self):
        with self.assertRaisesRegex(RuntimeError, "导演中断"):
            self.export(fail=True)
        self.assertIsNone(paired._run.get())

    def test_replaced_file_and_hardlink(self):
        report = self.export()
        other = self.root / "copy.mp4"
        os.link(self.first, other)
        self.refused(report)
        other.unlink()
        other.write_bytes(self.first.read_bytes())
        other.replace(self.first)
        self.refused(report)

    def test_replaced_folder(self):
        report = self.export()
        # 保留原文件和同名路径，只替换父目录。旧的目录凭据不能授权新目录。
        previous = self.folder.with_name("previous")
        self.folder.rename(previous)
        self.folder.mkdir()
        for path in previous.iterdir():
            path.rename(self.folder / path.name)
        self.refused(report)

    def test_same_size_overwrite(self):
        # Windows 的 ctime 可能仅代表创建时间，等长覆盖并恢复 mtime 仍须留存。
        report = self.export()
        old = self.second.stat()
        data = bytearray(self.second.read_bytes())
        data[-1] ^= 1
        self.second.write_bytes(data)
        os.utime(self.second, ns=(old.st_atime_ns, old.st_mtime_ns))
        with patch.object(paired.H3ConcatManifest, "concat", side_effect=AssertionError("应在拼接前拒绝")):
            self.refused(report)

    def test_publish_failure(self):
        report = self.export()
        with patch.object(os, "link", side_effect=PermissionError("模拟发布失败")) as publish:
            self.refused(report, error=RuntimeError)
            publish.assert_called_once()
        self.target.write_bytes(b"previous output")
        self.refused(report)

    def test_changed_after_publish(self):
        # 在发布成片与清理之间更改第二个文件，应先复核整组，连第一段也保留。
        report = self.export()
        link = os.link

        def publish(staged, target):
            link(staged, target)
            self.second.write_bytes(b"changed after publication")

        with patch.object(os, "link", publish):
            result = self.join(report)
        self.assertIn("清理中止", result["ui"]["text"][0])
        self.assertEqual(self.first.read_bytes(), self.samples[0])
        self.assertEqual(self.second.read_bytes(), b"changed after publication")
        verify_join(self.target)

    def test_cleanup_interrupted(self):
        report = self.export()
        unlink = Path.unlink

        def remove(path, *args, **kwargs):
            if path == self.second:
                raise PermissionError("模拟第二段被占用")
            return unlink(path, *args, **kwargs)

        # 已发布的成片仍应返回给用户，明确指出部分清理，避免调度器重新执行。
        with patch.object(Path, "unlink", remove):
            result = self.join(report)
        for note in (result["ui"]["text"][0], result["result"][0]):
            self.assertIn("清理中止", note)
            self.assertIn("已清理 1 个终稿", note)
        self.assertFalse(self.first.exists())
        self.assertEqual(self.second.read_bytes(), self.samples[1])
        verify_join(self.target)

    def test_without_consent(self):
        self.graph.original_prompt["2"]["inputs"]["delete_sources"] = False
        report = self.export()
        self.refused(report)
        before = self.snapshot()
        result = self.join(report, delete_sources=False)
        self.assertIn("保留所有源文件", result["result"][0])
        self.assertEqual(self.snapshot(), {**before, self.target: self.target.read_bytes()})
        verify_join(self.target)

    def test_success(self):
        report = self.export()
        # 同目录下未被报告列出的成片以及一采、精修副本均不属于可清理终稿。
        (self.folder / "seg_0002.mp4").write_bytes(self.samples[0])
        keep = self.snapshot()
        del keep[self.first], keep[self.second]
        result = self.join(report)
        note, target = result["result"]
        self.assertIn("已清理本次生成的 2 个终稿", note)
        self.assertEqual(Path(target), self.target)
        self.assertEqual(self.snapshot(), {**keep, self.target: self.target.read_bytes()})
        verify_join(self.target)


if __name__ == "__main__":
    unittest.main(verbosity=2)
