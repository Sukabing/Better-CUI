"""可选的八端口 MossJSONPage 兼容节点，采用 Better-CUI 原生分镜副本的模板。

只处理调用者交付的 JSON 和本次工作流元数据，无模型、文件、网络或进程操作。
不能从版式名称推出画幅，也不尝试重现未知插件的排版器。
"""
import json
import math

_LIMIT = 256 * 1024
_MAX_SEED = (1 << 53) - 1
_NODE = "MossJSONPage"


def _require(condition, message):
    if not condition:
        raise ValueError(f"Better-CUI 分镜兼容节点：{message}")


def _integer(value, label, low, high):
    # bool 是 int 子类，不能把 JSON true 当成宽度 1 或随机种子 1。
    _require(type(value) is int and low <= value <= high, f"{label} 需要 {low} 到 {high} 的整数")
    return value


def _text(value, label):
    _require(isinstance(value, str), f"{label} 需要字符串")
    return value


def _size(text):
    # 拒绝未成对的 UTF-16 转义，避免在向前端发送结果时才失败。
    try:
        return len(text.encode("utf8"))
    except UnicodeError:
        raise ValueError("分镜含无效 Unicode 字符") from None


def _object(pairs):
    """JSON 默认保留重名字段中的最后一项，可能无提示地改变种子或台词。"""
    result = {}
    for key, value in pairs:
        _require(key not in result, "JSON 含重名字段")
        result[key] = value
    return result


def _fields(record, allowed, label):
    _require(isinstance(record, dict) and record.keys() <= allowed, f"{label} 结构或扩展字段不支持")


def _parse(text):
    _require(_size(_text(text, "json_text")) <= _LIMIT, "正文超过 256 KiB")
    try:
        data = json.loads(text, object_pairs_hook=_object)
    except (json.JSONDecodeError, RecursionError):
        raise ValueError("分镜 JSON 无效或嵌套过深") from None
    _fields(data, {"characters", "panels", "layout", "extra"}, "分镜")
    _fields(data.get("layout"), {"layout_id", "style", "seed", "steps", "cfg",
                                 "width", "height", "negative"}, "版式")
    for name, limit in (("characters", 128), ("panels", 256)):
        group = data.get(name)
        _require(isinstance(group, list) and 1 <= len(group) <= limit, f"{name} 需要 1 至 {limit} 项")
    return data


def _describe(data, layout_id):
    """按 src/app/story/portable.rs 的顺序逐项写入单页文字，不改写用户台词。"""
    style = _text(data["layout"].get("style"), "style")
    rows = [f"A single comic page with {len(data['panels'])} panels in reading order.",
            f"Layout: {layout_id}", f"Style: {style}", "", "Characters:"]
    names = set()
    for role in data["characters"]:
        _fields(role, {"name", "appearance"}, "角色")
        name = _text(role.get("name"), "角色名")
        _require(name.strip() and name not in names, "角色名不能为空或重复")
        names.add(name)
        appearance = _text(role.get("appearance"), "外观")
        rows.append(f"- {name}: {appearance}")
    for i, panel in enumerate(data["panels"], 1):
        _fields(panel, {"scene_en", "composition", "actors", "lines"}, "分镜格")
        scene = _text(panel.get("scene_en"), "scene_en")
        composition = _text(panel.get("composition"), "composition")
        rows.extend(["", f"Panel {i}", f"Scene: {scene}", f"Composition: {composition}"])
        actors = panel.get("actors")
        lines = panel.get("lines", [])
        _require(isinstance(actors, list) and len(actors) <= 128
                 and all(isinstance(v, str) for v in actors), "出场名单需要至多 128 个字符串")
        if actors:
            rows.append("Characters: " + ", ".join(actors))
        _require(isinstance(lines, list) and len(lines) <= 128, "每格至多 128 行对白")
        for line in lines:
            _fields(line, {"speaker", "text"}, "对白")
            speaker = _text(line.get("speaker"), "speaker")
            text = _text(line.get("text"), "text")
            rows.append(f"{speaker}: “{text}”")
    result = "\n".join(rows) + "\n"
    _require(_size(result) <= _LIMIT, "生成的提示词超过 256 KiB")
    return result


def _edges(graph, uid):
    """只取当前执行图以本节点为来源的边。不能把未提交分支里的值当作运行输入。"""
    for key, target in graph.items():
        for field, value in target.get("inputs", {}).items():
            if (isinstance(value, list) and len(value) == 2 and str(value[0]) == uid
                    and type(value[1]) is int):
                yield str(key), target.get("class_type"), field, value[1]


def _dimensions(layout, uid, edges, extra):
    """只从已核对的直连端口读取具名值。仅请求报告时，允许读取被裁掉的画布接线。"""
    keys = ("width", "height")
    if any(k in layout for k in keys):
        return tuple(_integer(layout.get(k), k, 1, 16384) for k in keys), "layout"

    message = "请在正文 layout 同时填写 width、height，或提交带下游同名宽高备用值的完整画布"
    workflow = extra.get("workflow") if isinstance(extra, dict) else None
    _require(isinstance(workflow, dict) and isinstance(workflow.get("nodes"), list)
             and isinstance(workflow.get("links"), list), message)
    nodes = {}
    for node in workflow["nodes"]:
        _require(isinstance(node, dict) and "id" in node, message)
        key = str(node["id"])
        _require(key not in nodes, "画布节点编号重复")
        nodes[key] = node
    _require(nodes.get(uid, {}).get("type") == _NODE, message)
    # 兼容 v0.4 元组和 v1 对象。先按边编号建索引，避免对每个下游重复扫描全图。
    links = {}
    for link in workflow["links"]:
        if isinstance(link, dict):
            link = [link.get(k) for k in ("id", "origin_id", "origin_slot",
                                          "target_id", "target_slot", "type")]
        _require(isinstance(link, list) and len(link) >= 6 and link[0] is not None, message)
        key = str(link[0])
        _require(key not in links, "画布连线编号重复")
        links[key] = link

    origin = "workflow"
    if edges and all(slot == 6 for _, _, _, slot in edges):
        # 单独运行 REPORT 时，裁剪后的执行图没有尺寸接收者。只为报告读取
        # 原画布的直连备用值，不向生成分支传递推断尺寸，也不恢复已裁掉的节点。
        origin = "report_workflow"
        edges = []
        for link in links.values():
            if str(link[1]) != uid or link[2] not in (1, 2):
                continue
            key, index = str(link[3]), link[4]
            target = nodes.get(key)
            _require(target and type(link[2]) is int and type(index) is int, message)
            ports = target.get("inputs")
            _require(isinstance(ports, list) and 0 <= index < len(ports), message)
            field = keys[link[2] - 1]
            _require(isinstance(ports[index], dict) and ports[index].get("name") == field
                     and str(ports[index].get("link")) == str(link[0]), message)
            edges.append((key, target.get("type"), field, link[2]))

    candidates = {"width": set(), "height": set()}
    for key, kind, field, slot in edges:
        if slot not in (1, 2) or field != keys[slot - 1]:
            continue
        node = nodes.get(key)
        _require(node and node.get("type") == kind, message)
        ports = node.get("inputs")
        _require(isinstance(ports, list), message)
        matches = [(i, p) for i, p in enumerate(ports) if isinstance(p, dict) and p.get("name") == field]
        _require(len(matches) == 1, message)
        index, port = matches[0]
        link = links.get(str(port.get("link")))
        _require(link and port.get("type") == link[5] == "INT" and str(link[1]) == uid
                 and link[2] == slot and str(link[3]) == key and link[4] == index, message)
        named = node.get("widgets_values_named")
        _require(isinstance(named, dict) and field in named, message)
        candidates[field].add(_integer(named[field], field, 1, 16384))
    _require(all(candidates.values()), message)
    _require(all(len(values) == 1 for values in candidates.values()),
             "下游宽高备用值冲突，请在 layout 明确指定 width、height")
    return tuple(next(iter(candidates[k])) for k in keys), origin


class StoryPage:
    CATEGORY = "Better-CUI/compat"
    DESCRIPTION = ("独立分镜文字模板。支持 auto:格数 或 page_格数。建议明确填写 layout.width、height。"
                   "不包含原插件的画格几何排版。")
    RETURN_NAMES = ("PROMPT", "WIDTH", "HEIGHT", "SEED", "STEPS", "CFG", "REPORT", "NEGATIVE")
    RETURN_TYPES = ("STRING", "INT", "INT", "INT", "INT", "FLOAT", "STRING", "STRING")
    FUNCTION = "compose"

    @classmethod
    def INPUT_TYPES(cls):
        return {
            "required": {
                "json_text": ("STRING", {"multiline": True, "dynamicPrompts": False}),
                "layout_override": ("STRING", {"default": ""}),
                "seed_override": ("INT", {"default": -1, "min": -1, "max": _MAX_SEED}),
            },
            "hidden": {"uid": "UNIQUE_ID", "graph": "PROMPT", "extra": "EXTRA_PNGINFO"},
        }

    @classmethod
    def IS_CHANGED(cls, **kwargs):
        # 工作流隐藏字段不进入普通缓存键，也不一定传入 IS_CHANGED。
        # 改宽高备用值或新增负面接线后，必须重新检查，不能沿用上一轮尺寸。
        return float("nan")

    def compose(self, json_text, layout_override="", seed_override=-1, uid=None, graph=None, extra=None):
        data = _parse(json_text)
        layout = data["layout"]
        count = len(data["panels"])
        layout_id = _text(layout_override, "layout_override").strip() or layout.get("layout_id")
        _require(layout_id in (f"auto:{count}", f"page_{count}"),
                 "版式只支持 auto:格数 或 page_格数，请核对数量和覆盖值")
        override = _integer(seed_override, "seed_override", -1, _MAX_SEED)
        seed = _integer(layout.get("seed") if override == -1 else override, "seed", 0, _MAX_SEED)
        steps = _integer(layout.get("steps"), "steps", 1, 10000)
        cfg = layout.get("cfg")
        _require(type(cfg) in (int, float) and 0 <= cfg <= 100 and math.isfinite(cfg), "cfg 需要 0 至 100")
        edges = list(_edges(graph or {}, str(uid)))
        (width, height), origin = _dimensions(layout, str(uid), edges, extra)
        negative = _text(layout.get("negative", ""), "negative")
        _require(_size(negative) <= _LIMIT, "负面提示词超过 256 KiB")
        _require(not any(edge[3] == 7 for edge in edges) or negative.strip(),
                 "NEGATIVE 输出已接线，请在 layout.negative 填写负面提示词")
        report = (f"Better-CUI · 分镜兼容模板 · {count} 格 · {width}×{height}\n"
                  f"seed={seed} steps={steps} cfg={cfg} layout={layout_id} size_source={origin}")
        return _describe(data, layout_id), width, height, seed, steps, float(cfg), report, negative


NODE_CLASS_MAPPINGS = {_NODE: StoryPage}
NODE_DISPLAY_NAME_MAPPINGS = {_NODE: "MossJSONPage · Better-CUI 兼容模板"}
