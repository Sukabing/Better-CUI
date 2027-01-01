"""可选的八端口 MossJSONPage 兼容节点，采用 Better-CUI 原生分镜副本的模板。

默认只处理调用者交付的 JSON 和工作流元数据。明确指定目录版式才读取已安装的
MossPanelDataset 编译器与数据。节点不下载文件，不启动进程，也不加载模型。
"""
from functools import lru_cache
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
    _require(not isinstance(data, dict) or not data.keys() & {"page_no", "page_summary"},
             "尚未核实 page_no、page_summary 的执行含义，请在原稿中核对页码与概述")
    _fields(data, {"characters", "panels", "layout", "extra"}, "分镜")
    _fields(data.get("layout"), {"layout_id", "style", "seed", "steps", "cfg",
                                 "width", "height", "negative"}, "版式")
    for name, limit in (("characters", 128), ("panels", 256)):
        group = data.get(name)
        _require(isinstance(group, list) and 1 <= len(group) <= limit, f"{name} 需要 1 至 {limit} 项")
    return data


def _actors(panel, names):
    """仅把旧报告明确标作无人物的结构视作空名单，保留输入对象本身。"""
    actors = panel.get("actors")
    if actors == "none":
        _require("none" not in names and panel.get("lines", []) == []
                 and not panel.get("composition", "").strip() and "boxes" not in panel,
                 "无人物标记与角色、对白、构图或人物框冲突")
        return []
    _require(isinstance(actors, list) and len(actors) <= 128
             and all(isinstance(v, str) for v in actors), "出场名单需要至多 128 个字符串")
    return actors


def _check_boxes(panel, actors, names):
    """目录编译器使用每格内容区域内的相对矩形，坐标顺序为左、上、右、下。"""
    boxes = panel["boxes"]
    _require(not panel.get("composition", "").strip(), "人物框和构图不能同时指定")
    _require(isinstance(boxes, list) and 1 <= len(boxes) == len(actors) <= 3
             and len(set(actors)) == len(actors) and set(actors) <= names, "人物框与登记的出场角色不匹配")
    for box in boxes:
        _require(isinstance(box, list) and len(box) == 4
                 and all(type(v) in (int, float) and 0 <= v <= 1 for v in box)
                 and box[0] < box[2] and box[1] < box[3], "人物框需要有效的归一化矩形")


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
        _require(not isinstance(panel, dict) or not panel.keys() & {"title", "note"},
                 "尚未核实 title、note 的执行含义，请在原稿中核对格标题与备注")
        _fields(panel, {"scene_en", "composition", "actors", "lines", "boxes"}, "分镜格")
        scene = _text(panel.get("scene_en"), "scene_en")
        # 历史执行记录允许缺省构图。与显式留空采用同一模板，保留 null 等类型错误。
        composition = _text(panel.get("composition", ""), "composition")
        rows.extend(["", f"Panel {i}", f"Scene: {scene}", f"Composition: {composition}"])
        actors = _actors(panel, names)
        lines = panel.get("lines", [])
        if "boxes" in panel:
            _check_boxes(panel, actors, names)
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


@lru_cache(maxsize=1)
def _palette():
    """从本机安装的目录生成 Rust 选择器声明。按阅读顺序发送归一化多边形，不传场景数据。"""
    try:
        from ._panel_dataset import composition, dataset
        # 可选数据包缺失或安装不完整时仍须正常公布三个原有输入。预检两份目录，
        # 避免显示一个缺少构图文件、随后无法解释已有场景的选择器。
        if not composition.records():
            return None
        entries = []
        ids = set()
        for item in dataset.load_catalog():
            spec = item["specification"]
            dataset.validate_layout(spec)
            labels = {key: _text(item[key], key) for key in ("id", "name", "name_en")}
            _require(all(v.strip() for v in labels.values()) and labels["id"] not in ids
                     and labels["id"] == spec["id"], "目录版式编号或名称错误")
            ids.add(labels["id"])
            panels = [dataset.panel_polygon(panel) for panel in spec["panels"]]
            entries.append({**labels, "width": _integer(spec["width"], "width", 1, 16384),
                            "height": _integer(spec["height"], "height", 1, 16384),
                            "panels": panels})
        # ComfyUI 会多次请求 INPUT_TYPES。验证只做一次，调用者各自拿到一个独立副本，
        # 避免插件就地修改声明时污染下一次刷新。更换目录后需重新启动服务。
        return json.dumps(entries, allow_nan=False, separators=(",", ":")) if entries else None
    except Exception:
        # 此处仅隔离可选目录的初始化错误。显式版式执行仍需通过上游编译器，不能静默回退。
        return None


def _geometry(data, identifier, seed):
    """只在显式选版时使用上游坐标。按种子选版和固定版式共用同一套编译与校验。"""
    catalog = _palette()
    _require(catalog, "版式编译器未安装或数据不完整，请核对固定版 MossPanelDataset 或使用 auto:格数")
    from ._panel_dataset import composition, dataset
    count = len(data["panels"])
    layout = data["layout"]
    size = None
    if "width" in layout or "height" in layout:
        size = (_integer(layout.get("width"), "width", 1, 16384),
                _integer(layout.get("height"), "height", 1, 16384))
    selection = ""
    if identifier.startswith("seeded:"):
        _require(identifier == f"seeded:{count}", "请核对版式格数和覆盖值")
        # 只依赖最终种子和目录 ID，避免文件顺序或全局随机数状态改变同一分镜。
        # 画幅按正文过滤，不读取下游可能过时的控件值。无匹配项时禁止退回文字。
        candidates = sorted(p["id"] for p in json.loads(catalog)
                            if len(p["panels"]) == count and (size is None or (p["width"], p["height"]) == size))
        _require(candidates, "目录没有符合分镜格数和正文尺寸的版式")
        index = seed % len(candidates)
        selection = f" selection={identifier} candidate={index + 1}/{len(candidates)}"
        identifier = candidates[index]
    # 只接受数据集中的完整名称或 ID，输入不参与路径拼接，也不解析成文件。
    page = dataset.load_layout(identifier)
    _require(len(page["panels"]) == count, "所选版式格数与正文不符")
    width, height = page["width"], page["height"]
    _require(size is None or size == (width, height), "正文尺寸与目录版式不一致，请核对 width、height")

    # 上游只接受注册的角色、在场发言人和每格至多三句台词，统一交由原编译器校验。
    # composition 使用与 MossMangaPanel 相同的描述和相对坐标。顺序对应 actors，
    # 不能按角色表或发言人重新排序，否则气泡会指向另一位角色。
    cast = {role["name"]: role["appearance"] for role in data["characters"]}
    panels, selected = [], []
    for index, source in enumerate(data["panels"], 1):
        panel = {"scene": source["scene_en"], "actors": _actors(source, cast),
                 "dialogue": source.get("lines", [])}
        _require(panel["scene"].strip(), f"第 {index} 格缺少场景描述")
        choice = source.get("composition", "").strip()
        if "boxes" in source:
            # _describe 已核对坐标、人数及互斥条件。按出场顺序保留手工框，
            # 不反推最接近的构图模板，避免改变人物位置或插入额外场景提示词。
            panel["composition_boxes"] = source["boxes"]
            selected.append("boxes")
        elif choice:
            template = composition.load(choice)
            _require(len(template["boxes"]) == len(panel["actors"]), f"第 {index} 格构图人数不匹配")
            panel["scene"] += " Composition: " + template["prompt"]
            panel["composition_boxes"] = template["boxes"]
            selected.append(template["id"])
        else:
            selected.append("-")
        panels.append(panel)
    text = dataset.compile_prompt(page, cast=cast, panels=panels)
    style = layout["style"].strip()
    if style:
        # 原始编译器没有风格参数。仅追加调用者明确提供的风格，几何和对白逐项保留。
        structured = json.loads(text)
        structured["summary"]["caption"] += " Style: " + style
        text = dataset.dumps(structured)
    _require(_size(text) <= _LIMIT, "生成的提示词超过 256 KiB")
    detail = f'{page["name"]} [{page["id"]}] compositions={",".join(selected)}'
    return text, width, height, detail + selection, page["name"]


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
                   "已安装版式包时可填写完整目录 ID、名称或 seeded:格数。后者按最终种子选择目录版式。")
    RETURN_NAMES = ("PROMPT", "WIDTH", "HEIGHT", "SEED", "STEPS", "CFG", "REPORT", "NEGATIVE")
    RETURN_TYPES = ("STRING", "INT", "INT", "INT", "INT", "FLOAT", "STRING", "STRING")
    FUNCTION = "compose"

    @classmethod
    def INPUT_TYPES(cls):
        options = {"default": ""}
        if palette := _palette():
            options["better_cui_layouts"] = json.loads(palette)
            options["better_cui_seeded_layout"] = True
        return {
            "required": {
                "json_text": ("STRING", {"multiline": True, "dynamicPrompts": False}),
                "layout_override": ("STRING", options),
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
        # auto 与 page_N 始终保留原有文字模板。不能因后来安装了编译器而改变既有图。
        layout_id = _text(layout_id, "版式")
        plain = layout_id in (f"auto:{count}", f"page_{count}")
        _require(plain or not layout_id.startswith(("auto:", "page_")), "请核对版式格数和覆盖值")
        override = _integer(seed_override, "seed_override", -1, _MAX_SEED)
        seed = _integer(layout.get("seed") if override == -1 else override, "seed", 0, _MAX_SEED)
        steps = _integer(layout.get("steps"), "steps", 1, 10000)
        cfg = layout.get("cfg")
        _require(type(cfg) in (int, float) and 0 <= cfg <= 100 and math.isfinite(cfg), "cfg 需要 0 至 100")
        edges = list(_edges(graph or {}, str(uid)))
        # 两种模式共享原来对角色名、场景字段、对白和大小的检查。
        prompt = _describe(data, layout_id)
        label = "兼容模板"
        if plain:
            _require(not any("boxes" in panel for panel in data["panels"]),
                     "文字模板无法保留人物框，请在分镜编辑器中明确选择目录版式")
            (width, height), origin = _dimensions(layout, str(uid), edges, extra)
        else:
            prompt, width, height, layout_id, name = _geometry(data, layout_id, seed)
            # 延续旧 ShowText 的首行约定，重跑报告后仍能按名称及画幅选择上次版面。
            origin, label = "panel_dataset", "目录版式"
        negative = _text(layout.get("negative", ""), "negative")
        _require(_size(negative) <= _LIMIT, "负面提示词超过 256 KiB")
        _require(not any(edge[3] == 7 for edge in edges) or negative.strip(),
                 "NEGATIVE 输出已接线，请在 layout.negative 填写负面提示词")
        size = f"{width}×{height}"
        if not plain:
            size = f"版面={name} ｜ {size}"
        report = (f"Better-CUI · 分镜{label} · {count} 格 · {size}\n"
                  f"seed={seed} steps={steps} cfg={cfg} layout={layout_id} size_source={origin}")
        return prompt, width, height, seed, steps, float(cfg), report, negative


NODE_CLASS_MAPPINGS = {_NODE: StoryPage}
NODE_DISPLAY_NAME_MAPPINGS = {_NODE: "MossJSONPage · Better-CUI 兼容模板"}
