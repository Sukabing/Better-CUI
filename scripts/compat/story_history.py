"""本机分镜 PNG 只读核对。只输出计数，不加载模型、发送任务或写出历史内容。

布局编译器只接受 stage_story_layout 固定版本校验过的本地源码。对双份 ShowText
有冲突的样本，显式按 PNG 画布中本次结果复测，不能据此自动改写任何稿件。
"""
import argparse
from collections import Counter, defaultdict
from hashlib import sha256
from importlib import import_module
import json
import logging
from pathlib import Path
import re
import sys
from tempfile import TemporaryDirectory
import warnings

from PIL import Image

from stage_story_layout import stage

NODE = "MossJSONPage"


def require(ok):
    if not ok:
        raise ValueError("分镜样本的记录或输出不一致")


def compare_layout(catalog, data, name, size, counts, distinct):
    """旧报告仅作观测值。按格数和正文尺寸筛选候选，报告宽高不能用于预测。"""
    layout, count = data["layout"], len(data["panels"])
    if layout.get("layout_id") != f"auto:{count}":
        return
    candidates = [p for p in catalog if len(p["panels"]) == count]
    if "width" in layout or "height" in layout:
        candidates = [p for p in candidates if [p["width"], p["height"]] ==
                      [layout.get("width"), layout.get("height")]]
    # 目录只能提供已知名称、形状和画幅。手选名称必须唯一并与旧报告画幅一致。
    active, = [p["id"] for p in candidates if name in (p["id"], p["name"], p["name_en"])
               and [p["width"], p["height"]] == size]
    ids = sorted(p["id"] for p in candidates)
    require(len(set(ids)) == len(ids))
    counts["auto_reports"] += 1
    counts["first_id_matches"] += int(active == ids[0])
    counts["seeded_matches"] += int(active == ids[layout["seed"] % len(ids)])
    # 比较同格数直格 ID 的字典序首项。缺少 01 时首项未必是 01，因此下方
    # 仍单列历史样本的精确 ID 命中数，没有直格候选则单列为未覆盖。
    first = next((i for i in ids if i.startswith(f"catalog_{count}_straight_")), None)
    counts["first_straight_available"] += int(first is not None)
    counts["first_straight_matches"] += int(active == first)
    # 仅汇总观察到的目录条目，不把样本中的集中分布当作自动选版算法。
    counts[f"auto_{count}_pages"] += 1
    counts[f"auto_{count}_straight_01"] += int(active == f"catalog_{count}_straight_01")

    # 文件去重后，同一份正文仍可能对应多次生成。只消除 JSON 键序和排版差异，
    # 保留数组顺序、种子、附注等内容。摘要仅在内存里去重，不写入计数报告。
    body = json.dumps(data, sort_keys=True, separators=(",", ":")).encode("utf8")
    digest = sha256(body).digest()
    for group in ("auto", f"auto_{count}"):
        distinct[f"{group}_distinct_bodies"].add(digest)
        distinct[f"{group}_distinct_seeds"].add(layout["seed"])
        distinct[f"{group}_distinct_styles"].add(layout["style"])


def compare_record(raw, data):
    """独立核对保存时的报告与分镜字段。只返回计数和布尔量，不判断整份正文是否等价。"""
    lines = raw.splitlines()
    require(len(lines) >= 3 and len(raw.encode("utf8")) <= 256 << 10)
    header = re.fullmatch(r"JSON：(\d+) 人 / (\d+) 格 ｜ 画风=([^｜]*) ｜ 版面=[^｜]+ ｜ (\d+)×(\d+)", lines[0])
    numbers = re.fullmatch(r"seed=(\d+) steps=(\d+) cfg=([0-9]+(?:\.[0-9]+)?)", lines[1])
    lengths = re.fullmatch(r"prompt (\d+) 字(?: ｜ negative (\d+) 字)?", lines[-1])
    require(header and numbers and lengths)
    cast, count, style, width, height = header.groups()
    seed, steps, cfg = numbers.groups()
    prompt = int(lengths[1])
    negative = int(lengths[2]) if lengths[2] is not None else None
    boxes = sum(line.startswith("⚠ 格") and line.endswith(" 用自定义 boxes") for line in lines[2:-1])
    empty = sum(line.startswith("  格") and " [无人物]" in line for line in lines[2:-1])
    layout, panels = data["layout"], data["panels"]
    matches = (
        int(cast) == len(data["characters"]) and int(count) == len(panels)
        and style == layout["style"] and int(width) == layout.get("width", int(width))
        and int(height) == layout.get("height", int(height))
        and (int(seed), int(steps), float(cfg)) == (layout["seed"], layout["steps"], layout["cfg"])
        and boxes == sum("boxes" in panel for panel in panels)
        and empty == sum(panel.get("actors") == "none" for panel in panels)
        and (negative is None or "negative" not in layout or negative == len(layout["negative"]))
    )
    return matches, prompt, negative


def report_evidence(api, uid, output, data, report, counts):
    """负面词输出是否真的送入采样器，要检查执行图，不能靠字数或画布连线推断。"""
    matches, prompt, negative = compare_record(report, data)
    require(matches and negative is not None)
    counts["prompt_chars_min"] = min(prompt, counts.get("prompt_chars_min", prompt))
    counts["prompt_chars_max"] = max(prompt, counts["prompt_chars_max"])
    named = output["widgets_values_named"]["text_0"]
    if isinstance(named, list):
        named, = named
    if named == report:
        counts["named_matches"] += 1
    else:
        same, _, recorded = compare_record(named, data)
        counts["named_negative_unrecorded"] += int(recorded is None)
        counts["conflict_fields_same" if same else "conflict_fields_differ"] += 1

    missing = "negative" not in data["layout"]
    counts["negative_missing" if missing else "negative_chars_matched"] += 1
    if missing:
        counts[f"negative_missing_report_{negative}"] += 1
    connected = any(v == [uid, 7] for n in api.values() for v in n["inputs"].values())
    counts["negative_output_connected"] += int(connected)
    for node in api.values():
        if node.get("class_type") != "KSampler":
            continue
        link = node["inputs"].get("negative")
        if not isinstance(link, list) or len(link) != 2 or link[1] != 0:
            continue
        encoder = api.get(str(link[0]), {})
        literal = encoder.get("inputs", {}).get("text")
        if encoder.get("class_type") == "CLIPTextEncode" and isinstance(literal, str):
            counts["sampler_literal_negative"] += 1
            counts["sampler_literal_chars_differ"] += int(len(literal) != negative)
            if missing:
                counts[f"missing_sampler_literal_{len(literal)}"] += 1


def audit(page, catalog, api, doc, counts, distinct):
    """同一张 PNG 可包含多个分镜。分别核对执行输入、画布输入和唯一 REPORT 接线。"""
    nodes = {str(n["id"]): n for n in doc["nodes"]}
    require(len(nodes) == len(doc["nodes"]))
    for uid, item in api.items():
        if item.get("class_type") != NODE:
            continue
        node, values = nodes[uid], item["inputs"]
        require(node["type"] == NODE and node["widgets_values"] ==
                [values[k] for k in ("json_text", "layout_override", "seed_override")])
        require(all(node["widgets_values_named"].get(k) == v for k, v in values.items()))
        # 这批记录没有版面或种子覆盖。避免用缓存结果改写一份已有的人工选择。
        require(values["layout_override"] == "" and values["seed_override"] == -1)
        sink, = [k for k, n in api.items() if n.get("class_type") == "ShowText|pysssss"
                 and n["inputs"].get("text") == [uid, 6]]
        edge, = [l for l in doc["links"] if str(l[1]) == uid and l[2] == 6]
        output = nodes[sink]
        require(output["type"] == "ShowText|pysssss" and str(edge[3]) == sink and edge[4] == 0
                and output["inputs"][0]["link"] == edge[0])
        report, = output["widgets_values"]
        if isinstance(report, list):
            report, = report
        counts["reports"] += 1
        match = re.search(r"版面=(.+?)\s*｜\s*(\d+)×(\d+)$", report.splitlines()[0])
        require(match)
        name, width, height = match.groups()
        data = json.loads(values["json_text"])
        layout, panels = data["layout"], data["panels"]
        expected = [int(width), int(height)]
        for field in ("seed", "steps", "cfg"):
            raw, = re.findall(r"\b" + field + r"=([0-9]+(?:\.[0-9]+)?)\b", report, re.I)
            number = float(raw) if field == "cfg" else int(raw)
            require(number == layout[field])
            expected.append(number)
        report_evidence(api, uid, output, data, report, counts)
        if catalog is not None:
            compare_layout(catalog, data, name.strip(), expected[:2], counts, distinct)
        boxes = [p["boxes"] for p in panels if "boxes" in p]
        silent = sum(p["actors"] == "none" for p in panels)
        require(report.count("无人物") == silent and report.count("boxes") == len(boxes))
        counts["panels"] += len(panels)
        counts["missing_composition"] += sum("composition" not in p for p in panels)
        counts["no_actor"] += silent
        counts["box_panels"] += len(boxes)
        counts["rectangles"] += sum(map(len, boxes))
        notes = bool(data.keys() & {"page_summary", "page_no"} or
                     any(p.keys() & {"title", "note"} for p in panels))
        counts["annotated"] += int(notes)
        for key in ("page_summary", "page_no"):
            counts[key] += int(key in data)
        for key in ("title", "note"):
            counts[key] += sum(key in panel for panel in panels)
        if page is None:
            continue
        # 仅调用本机纯函数。两次试算分别使用原始参数、明确指定的旧报告版式。
        # 对受阻记录也检查原因，避免其他错误被误计为预期拒绝。
        for mode in ("plain", "catalog"):
            args = dict(values)
            if mode == "catalog":
                args["layout_override"] = name.strip()
            try:
                result = page.compose(**args, uid=uid, graph=api, extra={"workflow": doc})
            except ValueError as exc:
                if notes:
                    require("尚未核实" in str(exc))
                else:
                    require(boxes and mode == "plain" and "明确选择目录版式" in str(exc))
                continue
            require(not notes and (mode == "catalog" or not boxes))
            require(result[1:6] == tuple(expected))
            counts[mode + "_matched"] += 1


def check(folder, source):
    with TemporaryDirectory(prefix="story-history-") as tmp:
        package = Path(tmp) / "verified_story"
        package.mkdir()
        code = Path(__file__).resolve().parents[2] / "integrations/better_cui_compat/story.py"
        (package / "story.py").write_bytes(code.read_bytes())
        (package / "__init__.py").write_bytes(b"")
        stage(package, source)
        sys.path.insert(0, tmp)
        try:
            page = import_module("verified_story.story").StoryPage()
            catalog = page.INPUT_TYPES()["required"]["layout_override"][1]["better_cui_layouts"]
        finally:
            sys.path.pop(0)
        return scan(folder, page, catalog)


def scan(folder, page=None, catalog=None):
    counts = Counter()
    distinct = defaultdict(set)
    seen = set()
    for path in folder.rglob("*"):
        if path.suffix.lower() != ".png" or path.is_symlink() or not path.is_file():
            continue
        # 大小写不同的入口可能打开同一文件。路径总数与按文件身份去重的
        # 证据数分开统计，防止把重复读取当成更多独立样本。
        stat = path.stat()
        require(stat.st_ino and stat.st_size <= 128 << 20)
        counts["paths"] += 1
        identity = (stat.st_dev, stat.st_ino)
        if identity in seen:
            continue
        seen.add(identity)
        # verify 核对 PNG 块校验和。再次打开读取完整文本，涵盖图像块后的报告。
        with Image.open(path, formats=["PNG"]) as image:
            image.verify()
        with Image.open(path, formats=["PNG"]) as image:
            meta = image.text
        counts["files"] += 1
        api = json.loads(meta.get("prompt", "{}"))
        if any(n.get("class_type") == NODE for n in api.values()):
            counts["story_files"] += 1
            audit(page, catalog, api, json.loads(meta["workflow"]), counts, distinct)
    require(counts["reports"] > 0 and (page is None or counts["catalog_matched"] > 0))
    counts.update({key: len(values) for key, values in distinct.items()})
    print("story_history", json.dumps(counts, sort_keys=True), "submitted=0 written=0")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--history", type=Path, required=True, help="只读的分镜 PNG 子目录")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--layout-source", type=Path, help="固定版 MossPanelDataset 本地源码")
    mode.add_argument("--reports-only", action="store_true", help="仅读取 PNG 核对报告，不暂存或加载版式代码")
    args = parser.parse_args()
    logging.disable(logging.CRITICAL)
    warnings.simplefilter("ignore")
    try:
        folder = args.history.resolve(strict=True)
        if args.reports_only:
            scan(folder)
        else:
            check(folder, args.layout_source.resolve(strict=True))
    except Exception as error:
        # 底层异常可能携带源路径或 JSON 正文。只返回错误类别。
        raise SystemExit("分镜记录复测未通过 " + type(error).__name__) from None
