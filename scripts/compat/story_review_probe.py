"""从 Rust 分镜编辑器测试的匿名管道接收一页审核前后输入，核对目录编译器输出。

本脚本只接受带手工框、没有构图模板的旧记录。只暂存本仓库的兼容代码和
固定摘要的目录编译器。原稿、历史报告和生成的提示词仅存在于进程内存中。
"""
from copy import deepcopy
from importlib import import_module
import json
import logging
import os
from pathlib import Path
import re
import sys
from tempfile import TemporaryDirectory
import warnings

from stage_story_layout import stage


def require(ok):
    if not ok:
        raise ValueError("分镜审核副本不一致")


def unique(pairs):
    """原稿中的原始键必须都可识别，禁止 JSON 解码器默认覆盖重名字段。"""
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def canonical(data):
    # 不能用 == 判断 JSON 类型。Python 中 False、0 和 0.0 会比较为相等。
    return json.dumps(data, allow_nan=False, ensure_ascii=False, sort_keys=True)


def verify(engine, dataset, before, after, report):
    """按原稿独立重建预期输入和上游提示词。没有接触实时服务或下载外部模型。"""
    require(before.keys() == after.keys() == {"json_text", "layout_override", "seed_override"})
    require(before["layout_override"] == "" and before["seed_override"] == -1)
    require(after["seed_override"] == -1 and after["layout_override"] == "")
    original = json.loads(before["json_text"], object_pairs_hook=unique)
    data = deepcopy(original)
    # 本批历史记录都有完整的两项页注、每格两项附注。只允许去掉这四类，
    # 不能借审核之名丢弃其他任意插件字段、调整格序或改演员和对白。
    del data["page_no"], data["page_summary"]
    require(sorted(len(p.get("boxes", [])) for p in data["panels"]) == [0, 2, 2])
    for panel in data["panels"]:
        del panel["title"], panel["note"]
        # 同页混有无手工框的单人格，不能给它补空框或套用其他格的双人模板。
        require(not panel.get("composition") and len(panel["actors"]) == (2 if "boxes" in panel else 1))
    try:
        engine.compose(**before)
    except ValueError as error:
        require("尚未核实" in str(error))
    else:
        require(False)

    name, width, height = re.search(r"版面=(.+?)\s*｜\s*(\d+)×(\d+)$", report.splitlines()[0]).groups()
    template = dataset.load_layout(name.strip())
    # 分镜编辑器在正文中固定版式，旧图覆盖值仍应为空。
    require(data["layout"]["layout_id"] == f"auto:{len(data['panels'])}")
    data["layout"]["layout_id"] = template["id"]
    require(canonical(data) == canonical(json.loads(after["json_text"], object_pairs_hook=unique)))
    # 参考值来自历史输出及审核前的原文，不从被测兼容函数提取数值、角色顺序或坐标。
    layout = original["layout"]
    expected = [int(width), int(height)]
    for key in ("seed", "steps", "cfg"):
        value, = re.findall(r"\b" + key + r"=([0-9]+(?:\.[0-9]+)?)\b", report, re.I)
        expected.append(float(value) if key == "cfg" else int(value))
        require(layout[key] == expected[-1])
    panels = [dict(scene=p["scene_en"], actors=p["actors"], dialogue=p.get("lines", []),
                   composition_boxes=p.get("boxes")) for p in original["panels"]]
    cast = {c["name"]: c["appearance"] for c in original["characters"]}
    reference = json.loads(dataset.compile_prompt(template, panels=panels, cast=cast))
    if style := layout["style"].strip():
        reference["summary"]["caption"] += " Style: " + style
    result = engine.compose(**after)
    require(len(result) == 8 and result[0] == dataset.dumps(reference))
    require(result[1:6] == tuple(expected) and result[7] == layout.get("negative", ""))
    require(f"版面={name.strip()} ｜ {width}×{height}" in result[6].splitlines()[0])
    require("size_source=panel_dataset" in result[6])


def main():
    source = Path(os.environ["MOSS_PANEL_SOURCE"]).resolve(strict=True)
    # 管道里只传一条，避免误将两页串起来或接受截断的输入。
    raw = sys.stdin.buffer.read((4 << 20) + 1)
    require(0 < len(raw) <= 4 << 20)
    args = json.loads(raw, object_pairs_hook=unique)
    with TemporaryDirectory(prefix="story-review-") as tmp:
        package = Path(tmp) / "reviewed_story"
        package.mkdir()
        code = Path(__file__).resolve().parents[2] / "integrations/better_cui_compat/story.py"
        (package / "story.py").write_bytes(code.read_bytes())
        (package / "__init__.py").write_bytes(b"")
        stage(package, source)
        sys.path.insert(0, tmp)
        try:
            engine = import_module("reviewed_story.story").StoryPage()
            dataset = import_module("reviewed_story._panel_dataset.dataset")
            verify(engine, dataset, **args)
        finally:
            sys.path.pop(0)


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    warnings.simplefilter("ignore")
    try:
        main()
    except Exception as error:
        # 不把历史数据或本机路径带入 Rust 诊断日志。成功时仅用退出状态传递结果。
        raise SystemExit("审核副本核对失败 " + type(error).__name__) from None
