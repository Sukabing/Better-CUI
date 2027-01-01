"""只检查配对图库原件。显式指定 --write-copy 时另存 CPU Lanczos 2× 副本。

只运行 Better-CUI 的离线导出。不会连接 ComfyUI、运行模型、下载 SDK 或发送通知。
副本保留原件中的个人提示词、模型名和保存设置，不要公开上传。
"""
import argparse
from copy import deepcopy
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from board_finish import RTX, NOTIFY, UPSCALE, base, check_source, cli

CORE = "ImageScaleBy"
TARGETS = ("PreviewImage", base.GALLERY, base.SHOW, "SaveImage", NOTIFY)
SLOTS = (("images", "IMAGE"), ("resize_type", "COMFY_DYNAMICCOMBO_V3"),
         ("resize_type.scale", "FLOAT"), ("quality", "COMBO"))


class Refused(ValueError):
    """诊断只报告结构类型，不能把原件中的文字、路径和控件内容送往控制台。"""


def check(ok, reason):
    if not ok:
        raise Refused(reason)


def decode(data):
    # 重复字段若被 JSON 解析器静默折叠，写回时将丢失未参与转换的原始值。
    def unique(pairs):
        obj = dict(pairs)
        check(len(obj) == len(pairs), "JSON 中存在重复字段")
        return obj
    return json.loads(data, object_pairs_hook=unique)


def locate(path):
    if not path.is_dir():
        return path
    matches = []
    for entry in path.glob("*.json"):
        if entry.is_symlink():
            continue
        doc = decode(entry.read_bytes())
        if isinstance(doc, dict) and any(isinstance(n, dict) and n.get("type") == base.GALLERY
                                        for n in doc.get("nodes", [])):
            matches.append(entry)
    check(len(matches) == 1, "目录中须恰好有一份图库工作流")
    return matches[0]


def validate_links(doc):
    """执行图通常只使用输入侧索引。额外核对边表与每个输出，拒绝悬空和多对一。"""
    nodes = {n["id"]: n for n in doc["nodes"]}
    check(len(nodes) == len(doc["nodes"]) == 16 and all(type(k) is int and k > 0 for k in nodes)
          and all(n.get("mode", 0) == 0 for n in nodes.values()), "仅支持已核对的 16 个启用节点")
    edges, inputs, outputs = set(), {}, {}
    for link, src, a, dst, b, kind in doc["links"]:
        check(all(type(i) is int and i >= 0 for i in (link, src, a, dst, b))
              and link > 0 and link not in edges and (dst, b) not in inputs, "边编号或输入端口重复")
        out = nodes[src]["outputs"][a]
        port = nodes[dst]["inputs"][b]
        check(out["type"] == kind and port["type"] in (kind, "*"), "连线类型不一致")
        edges.add(link)
        inputs[dst, b] = link
        outputs.setdefault((src, a), []).append(link)
    for key, node in nodes.items():
        for index, port in enumerate(node.get("inputs", [])):
            value = port.get("link")
            check((value is None or type(value) is int) and value == inputs.get((key, index)),
                  "输入索引与边表不符")
        for index, port in enumerate(node.get("outputs", [])):
            links = port.get("links")
            links = [] if links is None else links
            check(isinstance(links, list) and all(type(k) is int for k in links)
                  and sorted(links) == sorted(outputs.get((key, index), [])), "输出索引与边表不符")


def replace(doc):
    """只替换一个根节点的类型、端口和控件。ID、几何、样式、上游与所有消费者原样保留。"""
    check(doc.get("version") == .4 and not doc.get("definitions"), "仅支持无子图的 0.4 画布")
    validate_links(doc)
    changed = deepcopy(doc)
    matches = [n for n in changed["nodes"] if n["type"] == RTX]
    check(len(matches) == 1, "需要且只允许一处 RTX 放大")
    node, = matches
    props = node["properties"]
    check(props.get("cnr_id") == "comfyui_nvidia_rtx_nodes" and props.get("ver") == "0.1.3"
          and props.get("Node name for S&R") == RTX, "RTX 插件标识或版本不符")
    check(node["widgets_values"] == list(UPSCALE.values()) and node["widgets_values_named"] == UPSCALE,
          "仅支持 2× ULTRA，且位置和具名控件必须一致")
    ports = node["inputs"]
    check(len(ports) == len(SLOTS) and len(node["outputs"]) == 1, "不支持额外端口")
    for i, (field, kind) in enumerate(SLOTS):
        p = ports[i]
        check((p["name"], p["type"]) == (field, kind)
              and p.get("slot_index", i) == i and p.get("widget") == ({"name": field} if i else None)
              and (p["link"] is None if i else type(p["link"]) is int), "RTX 控件接线或顺序不符")
        if i:
            check(set(p) <= {"name", "type", "link", "widget", "localized_name", "slot_index"},
                  "不能丢弃未知控件属性")
    out, = node["outputs"]
    check(out["name"] == "upscaled_images" and out["type"] == "IMAGE"
          and out.get("slot_index", 0) == 0 and len(out["links"]) == 2, "RTX 输出不符")
    extra = doc.get("extra", {})
    check(not extra.get("ue_links") and not extra.get("links_added_by_ue"), "存在自动接线")
    linear = extra.get("linearData", {})
    key = str(node["id"])
    check(all(key not in ref.split(":") for ref, _ in linear.get("inputs", []))
          and all(key not in str(ref).split(":") for ref in linear.get("outputs", [])),
          "线性布局引用了 RTX 控件")
    # UE 只在原件中记录了三项可连标记。不能继承旧动态控件的键或重解释自定义限制。
    ue = props["ue_properties"]
    check(set(ue) == {"widget_ue_connectable", "input_ue_unconnectable", "version"}
          and ue["input_ue_unconnectable"] == {} and set(ue["widget_ue_connectable"]) == set(UPSCALE)
          and all(v is True for v in ue["widget_ue_connectable"].values()), "自动接线配置不受支持")
    ue["widget_ue_connectable"] = {"upscale_method": True, "scale_by": True}
    props.update({"cnr_id": "comfy-core", "Node name for S&R": CORE})
    del props["ver"]  # 原值是 RTX 包的版本，不能标到核心节点上。
    node["type"] = CORE
    ports[0].update(name="image", localized_name="image")
    ports[1:] = [dict(name=k, type=t, link=None, widget={"name": k})
                 for k, t in (("upscale_method", "COMBO"), ("scale_by", "FLOAT"))]
    out.update(name="IMAGE", localized_name="IMAGE")
    node["widgets_values"] = ["lanczos", 2.0]
    node["widgets_values_named"] = {"upscale_method": "lanczos", "scale_by": 2.0}
    validate_links(changed)
    return changed, key


def compare(before, after, key):
    """只放行 2× 放大节点本身的预期差异。其他节点包括 _meta 均要求相等。"""
    if key in before:
        original = before[key]
        fields = original["inputs"]
        check(original["class_type"] == RTX and fields == {**UPSCALE, "images": fields["images"]},
              "原件导出时的 RTX 参数不符")
        # 默认标题由节点目录按类型生成。自定义标题在文档层从未改动。
        after[key].pop("_meta", None)
        before[key] = {"class_type": CORE, "inputs": {"image": fields["images"],
                                                      "upscale_method": "lanczos", "scale_by": 2.0}}
    check(before == after, "替换后导出参数或依赖发生额外变化")


def check_catalog(info):
    """同名节点也可能更换字段。先检查可用枚举和缩放范围，再允许 Rust 解释原图。"""
    for name, image, ports in [(CORE, "image", {"image", "upscale_method", "scale_by"}),
                                (RTX, "images", {"images", "resize_type", "quality"})]:
        entry = info[name]
        fields = entry["input"]["required"]
        check(entry["output"] == ["IMAGE"] and entry["output_node"] is False
              and entry["output_is_list"] == [False] and set(fields) == ports
              and fields[image][0] == "IMAGE", "放大节点目录的端口或控件不符")
    core = info[CORE]["input"]["required"]
    check(info[CORE]["python_module"] == "nodes" and isinstance(core["upscale_method"][0], list)
          and "lanczos" in core["upscale_method"][0], "目录缺少核心 ImageScaleBy Lanczos")
    rtx = info[RTX]["input"]["required"]
    check(rtx["resize_type"][0] == "COMFY_DYNAMICCOMBO_V3" and rtx["quality"][0] == "COMBO"
          and "ULTRA" in rtx["quality"][1]["options"], "RTX 动态控件不匹配")
    multiplier, = [opt for opt in rtx["resize_type"][1]["options"] if opt["key"] == UPSCALE["resize_type"]]
    for value in (core["scale_by"], multiplier["inputs"]["required"]["scale"]):
        check(value[0] == "FLOAT" and value[1]["min"] <= 2 <= value[1]["max"], "不支持 2 倍放大")


def verify(work, args, raw, catalog):
    source, replacement = work / "source-canvas.json", work / "cpu-canvas.json"
    source.write_bytes(raw)
    doc = decode(raw)
    changed, key = replace(doc)
    body = json.dumps(changed, ensure_ascii=False, allow_nan=False, indent=2).encode("utf8") + b"\n"
    replacement.write_bytes(body)
    # 两个目录只在 RTX 声明上不同，避免用机器上实际运行的服务补齐缺失节点。
    info = decode(catalog)
    check_catalog(info)
    before, after = work / "original-info.json", work / "core-info.json"
    before.write_bytes(catalog)
    del info[RTX]
    after.write_text(json.dumps(info, allow_nan=False), "utf8")
    check_source(work, argparse.Namespace(workflow=source, catalog=before, exe=args.exe, paired=True))
    roots = [n["id"] for n in doc["nodes"] if n["type"] in TARGETS]
    check(len(roots) == 5 and all(info[k]["output_node"] is True for k in TARGETS),
          "需要已核对的五个输出")
    for number, selection in enumerate([[]] + [[k] for k in roots]):
        results = []
        for label, path, schema in [("before", source, before), ("after", replacement, after)]:
            dst = work / f"{label}-{number}.json"
            cli(work, args, path, "--export-api", dst, schema, selection)
            results.append(decode(dst.read_bytes()))
        compare(*results, key)
    return body


def run(args):
    source = locate(args.workflow)
    check(source.suffix.lower() == ".json" and args.catalog.suffix.lower() == ".json", "仅支持 JSON 输入")
    dest = args.write_copy
    if dest is not None:
        check(dest.suffix.lower() == ".json" and ":" not in dest.name and not dest.is_reserved()
              and not os.path.lexists(dest), "副本必须使用未占用的新 JSON 文件名")
    raw, catalog = source.read_bytes(), args.catalog.read_bytes()
    with TemporaryDirectory(prefix="board-cpu-") as folder:
        body = verify(Path(folder), args, raw, catalog)
    check(raw == source.read_bytes() and catalog == args.catalog.read_bytes(), "检查期间输入已变化")
    if dest is not None:
        # 先在同一目录写完整文件，再以硬链接发布。目标即使在检查期间被抢占也不会被覆盖。
        with TemporaryDirectory(prefix=".board-cpu-", dir=dest.parent) as folder:
            staged = Path(folder) / "verified.json"
            staged.write_bytes(body)
            os.link(staged, dest)
    print("board_cpu_copy checked=16 outputs=5 rtx_removed=1 method=lanczos scale=2 "
          f"source_unchanged=1 submitted=0 written={int(dest is not None)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("workflow", "catalog", "exe"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--write-copy", type=Path, help="另存新文件。保留个人信息和原始联网条件，不触发运行")
    try:
        run(parser.parse_args())
    except Refused as err:
        parser.error(str(err))
    except (OSError, ValueError, TypeError, KeyError, IndexError, AttributeError, subprocess.SubprocessError):
        parser.error("工作流、节点目录或端口未通过离线核对，或无法独占创建副本")
