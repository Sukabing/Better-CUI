"""只供固定版 Director 配对安装使用。默认兼容包不注册这个实现。

报告正文提供片段顺序，不能授予清理权限。权限来自同一执行图内的内存对象，
只记录独占新目录里本轮写出的终稿。失败、未接线和普通导出都保留文件。
"""
from contextvars import ContextVar
import hashlib
import json
from pathlib import Path
import re
import stat
from weakref import ref

from .h3 import H3ConcatManifest, _director_segments, _require

_run = ContextVar("better_h3_export", default=None)


def _identity(path, *, digest=True):
    """快速检测目录重定向、文件替换和硬链接。仅用于可信、单用户的输出目录。"""
    info = path.lstat()
    _require(path.resolve(strict=True) == path and info.st_ino, "分段路径已重定向或不可核对")
    if stat.S_ISDIR(info.st_mode):
        return info.st_dev, info.st_ino
    _require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "分段必须是独立的普通文件")
    stamps = info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns
    if not digest:
        return stamps
    # Windows 的 ctime 可能是创建时刻。即使同长度原地改写并恢复时间也要拒绝清理。
    with path.open("rb") as stream:
        return (*stamps, hashlib.file_digest(stream, "sha256").digest())


def created(folder):
    """仅由固定上游的 mkdir(exist_ok=False) 成功分支调用。"""
    if (run := _run.get()) is not None:
        _require("folder" not in run, "一次只能处理一个新目录")
        run.update(folder=folder, identity=_identity(folder))


def written(path):
    """跟踪实际写入，连续性修剪后以最后一次成功写入为准，保留一采和精修副本。"""
    path = Path(path)
    if (run := _run.get()) is not None and re.fullmatch(r"seg_[0-9]{4}\.mp4", path.name):
        _require(path.parent == run.get("folder"), "终稿位置与本次新目录不符")
        run["files"][path] = _identity(path)


class _Report(str):
    """经过 JSON、手写或重新排队的字符串都不能继承本次执行凭据。"""

    def checked(self, graph, sink, segment_dir):
        run = self.run
        _require(graph is not None and run["graph"]() is graph and run["sink"] == sink
                 and _consumer(graph, run["source"]) == sink,
                 "需要本次执行直接连接的唯一拼接节点")
        import folder_paths
        root = Path(folder_paths.get_output_directory()).resolve(strict=True)
        folder, names = _director_segments(root, segment_dir, self)
        files = run["files"]
        _require(folder == run.get("folder") and run["identity"] == _identity(folder)
                 and set(files) == {folder / name for name in names}
                 and all(_identity(p) == identity for p, identity in files.items()),
                 "分段未由本轮生成或已经变化，保留源文件")
        return files


def _consumer(graph, source):
    """不允许一份报告同时交给多个下游。只在静态、显式要求清理时收集凭据。"""
    if graph is None:
        return None
    uses = [(key, name) for key in graph.all_node_ids()
            for name, value in graph.get_node(key)["inputs"].items()
            if isinstance(value, list) and value == [source, 5]]
    if len(uses) != 1 or uses[0][1] != "after":
        return None
    key = uses[0][0]
    node = graph.get_node(key)
    if node["class_type"] == "H3ConcatManifest" and node["inputs"].get("delete_sources") is True:
        return key


def pair(director):
    class PairedDirector(director):
        _paired_sink = PairedConcat

        @classmethod
        def INPUT_TYPES(cls):
            fields = super().INPUT_TYPES()
            fields["hidden"]["execution_graph"] = "DYNPROMPT"
            return fields

        @classmethod
        def IS_CHANGED(cls, timeline_data=None, **kwargs):
            # 计算缓存键时 ComfyUI 尚不提供执行图。分段导出需重新写文件，
            # 否则连续排队可能得到上次已消费的报告。普通模式沿用上游缓存策略。
            try:
                timeline = json.loads(timeline_data)
                if timeline.get("output", {}).get("exportMode") != "segments":
                    return super().IS_CHANGED(**kwargs)
            except (TypeError, ValueError, AttributeError):
                pass
            return float("nan")

        def execute(self, execution_graph=None, unique_id=None, **kwargs):
            sink = _consumer(execution_graph, unique_id)
            if sink is None:
                return super().execute(unique_id=unique_id, **kwargs)
            run = dict(graph=ref(execution_graph), source=unique_id, sink=sink, files={})
            token = _run.set(run)
            try:
                result = super().execute(unique_id=unique_id, **kwargs)
            finally:
                _run.reset(token)
            report = _Report(result[5])
            report.run = run
            return (*result[:5], report, *result[6:])

    return PairedDirector


class PairedConcat(H3ConcatManifest):
    @classmethod
    def INPUT_TYPES(cls):
        fields = super().INPUT_TYPES()
        # 声明能力前检查最终注册表。另一份插件覆盖同名导演时，前端应在推理前告警。
        import nodes
        installed = nodes.NODE_CLASS_MAPPINGS.get("ComfyMiniMaxH3Director")
        if getattr(installed, "_paired_sink", None) is cls:
            fields["required"]["delete_sources"][1]["better_cui_director"] = 1
        fields["hidden"] = {"execution_graph": "DYNPROMPT", "sink": "UNIQUE_ID"}
        return fields

    def concat(self, execution_graph=None, sink=None, **kwargs):
        if kwargs.get("delete_sources") is not True:
            return super().concat(**kwargs)
        report, folder = kwargs.get("after"), kwargs["segment_dir"]
        _require(type(report) is _Report and kwargs["verify"] is True
                 and kwargs["manifest_path"] == kwargs["manifest_json"] == "",
                 "delete_sources 只支持本轮导演完整报告、空清单和逐帧校验")
        report.checked(execution_graph, sink, folder)
        # 复用普通拼接的流检查、逐帧验证和不覆盖发布。只有硬链接发布成功才能清理。
        result = super().concat(**dict(kwargs, delete_sources=False))
        summary, path = result["result"]
        removed = 0
        try:
            files = report.checked(execution_graph, sink, folder)
            for clip, identity in files.items():
                _require(_identity(clip, digest=False) == identity[:-1], "分段已变化")
                clip.unlink()
                removed += 1
            note = f"已清理本次生成的 {removed} 个终稿"
        except (OSError, ValueError):
            # 成片已发布，不能让自动重试重复生成。保留剩余文件并明确告警。
            note = f"清理中止，已清理 {removed} 个终稿，请检查剩余文件"
            result["ui"]["text"] = [note]
        result["result"] = (summary.removesuffix("保留所有源文件") + note, path)
        return result
