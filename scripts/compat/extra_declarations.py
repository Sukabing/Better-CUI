"""只用固定公开来源核对七类离线声明。默认不联网；必须显式启用 --fetch。
不导入插件、不加载模型。可选的本机工作流只用于比对结构，不参与网络和目录生成。
"""
import argparse
import ast
from collections import Counter
import hashlib
from io import BytesIO
import json
from pathlib import Path
from urllib.request import urlopen
from zipfile import ZipFile

from h3_missing import entry, member, require, returned, value

DL = "DLSS5NeuralRender"
REEL = "LayerUtility: ImageReel"
JOIN = "LayerUtility: ImageReelComposit"
MASK = "MaskPreview+"
MODEL = "llama_cpp_model_loader"
PARAM = "llama_cpp_parameters"
CHAT = "llama_cpp_instruct_adv"

DL_REPO = "storyAura/DLSS5-Comfyui"
LL_REPO = "lihaoyun6/ComfyUI-llama-cpp_vlm"
DL_REV = "b00ccbbc0510abcbb8afc7d383dafa5c9b31f793"
RE_REV = "89014d833d2ad0998d724090eff1456692692a1d"
LL_REV = "c3a6314175e440b4bfc6526ba8ea1156bc0d9de3"
OLD_REV = "3064ca917d834816c8b68acf98439074e30defac"
RAW = "https://raw.githubusercontent.com/"
DL_URL = RAW + f"{DL_REPO}/{DL_REV}/"
RE_URL = RAW + f"chflame163/ComfyUI_LayerStyle/{RE_REV}/"
LL_URL = RAW + f"{LL_REPO}/{LL_REV}/"
OLD_URL = RAW + f"{LL_REPO}/{OLD_REV}/"
CORE = RAW + "Comfy-Org/ComfyUI/"
SOURCES = {
    "dl-init.py": (DL_URL + "__init__.py", "36ae45caf754307b190a0ef201bae5c8eff13dbaeb9abf7aef1e012dced8842c"),
    "dl-nodes.py": (DL_URL + "nodes.py", "8cdfdb23ab4d6e4e5867f16f70ef44788f317b9af6652e3c7e4928ef83d76f4a"),
    "dl-dlss5_backend.py": (DL_URL + "dlss5_backend.py",
                            "f8bb267091039a230639a572b5fe2157417050d0ab4145d83abb6bf8eff7c9cf"),
    "dl-vendor_dlls.py": (DL_URL + "vendor_dlls.py",
                          "87572cd608ca011104609bdc55ecaf6ad9ab924190c5edb2fba33627396d601e"),
    "re-init.py": (RE_URL + "__init__.py", "952d1d20b52a8d9d544c12adad99a7ab633bd7dc9db4a352972eb127e10eb4a0"),
    "re-nodes.py": (RE_URL + "py/image_reel.py", "d6f792c4e468d6bab6c87cd5632ff2c0cc71da5d603e63181576d2f72443dd8f"),
    "ll-init.py": (LL_URL + "__init__.py", "b18de9dc0005d53c6f3d873b501fc60dee4a6810b74a3722dd0f9420633a04e8"),
    "ll-nodes.py": (LL_URL + "nodes.py", "3ca2102e17f18a3c7a0d339830eedcae3ac378d4ef82ffccc34d6f5401e95ea9"),
    "ll-old-init.py": (OLD_URL + "__init__.py", "b18de9dc0005d53c6f3d873b501fc60dee4a6810b74a3722dd0f9420633a04e8"),
    "ll-40.py": (OLD_URL + "nodes.py", "4acdacde61b1b5c28e27d9f3feb4e3e0ba8bf3338c86df510664e87a106c507a"),
    "mask.tar.gz": ("https://cdn.comfy.org/matteo/comfyui_essentials/1.1.0/node.tar.gz",
                    "ebd99d7463c7be7f13cf8ddd064d6e9bda151199c267b0b9cb27ff634ccb6840"),
    "comfy-early.py": (CORE + "v0.1.0/nodes.py", "60a486e2e938fc64e9ac428a4c6e106d1e0b06bd20d5bd59bda0e16466eb52cb"),
    "comfy-nodes.py": (CORE + "v0.45.0/nodes.py", "bc13c5b30448ab9af58491a07c343b21c5300bb952bb22d2552b1c7c8194ac35"),
}


def sources(folder, fetch):
    result = {}
    for name, (url, sha) in SOURCES.items():
        path = folder / name
        if path.is_file():
            data = path.read_bytes()
        else:
            require(fetch, f"缺少 {name}，可指定 --fetch 准备公开源码")
            with urlopen(url, timeout=45) as response:
                data = response.read(2 << 20)
        require(hashlib.sha256(data).hexdigest() == sha, f"{name} 摘要不符")
        if fetch and not path.exists():
            folder.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as out:
                out.write(data)
        if name == "mask.tar.gz":
            # Registry 上这份发行包的扩展名与格式不同。只从内存读注册表和定义。
            with ZipFile(BytesIO(data)) as archive:
                result["mask-init"] = ast.parse(archive.read("__init__.py"))
                result["mask"] = ast.parse(archive.read("mask.py"))
        else:
            result[path.stem] = ast.parse(data)
    return result


def table(expr):
    return {ast.literal_eval(k): v for k, v in zip(expr.keys, expr.values, strict=True)}


def build(tree, name, *, symbols=None, parent=None):
    """核实公开类名、注册键和标题。仅对已知声明里的符号做字面量替换。"""
    classes, titles = (("MASK_CLASS_MAPPINGS", "MASK_NAME_MAPPINGS") if name == MASK
                       else ("NODE_CLASS_MAPPINGS", "NODE_DISPLAY_NAME_MAPPINGS"))
    cls = member(tree, table(value(tree, classes))[name].id)
    title = ast.literal_eval(table(value(tree, titles))[name])
    fields = {}
    for section, items in table(returned(cls, "INPUT_TYPES")).items():
        fields[section] = {}
        for key, spec in table(items).items():
            expr = ast.unparse(spec)
            if symbols and expr in symbols:
                fields[section][key] = symbols[expr]
            else:
                fields[section][key] = ast.literal_eval(spec)
    base = parent or cls
    outputs = ast.literal_eval(value(base, "RETURN_TYPES"))
    names = ast.literal_eval(value(base, "RETURN_NAMES")) if outputs else ()
    meta = entry(fields, outputs, names, ast.literal_eval(value(cls, "CATEGORY")), title)
    meta["name"] = name
    if parent:
        require(ast.unparse(cls.bases[0]) == "SaveImage", "MaskPreview 基类变化")
        meta["output_node"] = ast.literal_eval(value(parent, "OUTPUT_NODE"))
    if name == CHAT and len(outputs) > 1:
        meta["output_is_list"] = list(ast.literal_eval(value(cls, "OUTPUT_IS_LIST")))
    return meta


def declarations(src):
    """目录、历史版本、冲突参考分别保存，绝不为通过检查拼接不同版本的端口。"""
    for key in ("dl-init", "ll-init", "ll-old-init"):
        require("from .nodes import NODE_CLASS_MAPPINGS, NODE_DISPLAY_NAME_MAPPINGS"
                in ast.unparse(src[key]), "缺少注册表入口")
    require("**imported_module.NODE_CLASS_MAPPINGS" in ast.unparse(src["re-init"]), REEL)
    require("NODE_CLASS_MAPPINGS.update(MASK_CLASS_MAPPINGS)" in ast.unparse(src["mask-init"]), MASK)

    dl = src["dl-nodes"]
    choices = {}
    for var, source, key in [("STYLE_LIST", "dl-dlss5_backend", "STYLE_CHOICES"),
                             ("OUTVIEW_LIST", "dl-dlss5_backend", "OUTVIEW_CHOICES"),
                             ("GPU_GEN_LIST", "dl-vendor_dlls", "GPU_GEN_LABELS")]:
        require(ast.unparse(value(dl, var)) == f"list({key}.keys())", DL)
        choices[var] = list(table(value(src[source], key)))
    dl_specs = {}
    for spec in table(table(returned(member(dl, DL), "INPUT_TYPES"))["required"]).values():
        if isinstance(spec.elts[0], ast.Name):
            dl_specs[ast.unparse(spec)] = [choices[spec.elts[0].id], ast.literal_eval(spec.elts[1])]
    reel = src["re-nodes"]
    method = member(member(reel, "ImageReelComposit"), "INPUT_TYPES")
    require(ast.unparse(value(method, "FONT_LIST")) == "list(FONT_DICT.keys())", JOIN)
    nodes = {
        DL: build(dl, DL, symbols=dl_specs),
        REEL: build(reel, REEL),
        JOIN: build(reel, JOIN, symbols={
            "(FONT_LIST,)": ["COMBO", {"options": []}],
            "(color_theme_list,)": [ast.literal_eval(value(method, "color_theme_list"))],
        }),
    }

    old, new = src["ll-40"], src["ll-nodes"]
    legacy = {
        MODEL: build(old, MODEL, symbols={
            "(folder_paths.get_filename_list('LLM'),)": ["COMBO", {"options": []}],
            "(['None'] + folder_paths.get_filename_list('LLM'), {'default': 'None'})":
                ["COMBO", {"options": ["None"], "default": "None"}],
        }),
        PARAM: build(old, PARAM),
        MASK: build(src["mask"], MASK, parent=member(src["comfy-early"], "SaveImage")),
    }
    for name in (MODEL, PARAM):
        legacy[name]["better_cui_source_conflict"] = f"Matches {OLD_REV}, recorded version {LL_REV} differs"
    current = member(src["comfy-nodes"], "SaveImage")
    require(ast.literal_eval(value(current, "RETURN_TYPES")) == ("IMAGE",) and not legacy[MASK]["output"], MASK)
    legacy[MASK]["better_cui_source_conflict"] = "SaveImage outputs match core 0.1.0, not core 0.45.0"

    # 只读取公开预设的键名。预设内容、工作流中的控件值和实际模型文件均不写入声明。
    require(ast.unparse(value(new, "any_type")) == "AnyType('*')", CHAT)
    tags = list(table(value(new, "preset_prompts")))
    require(ast.unparse(value(new, "preset_tags")) == "list(preset_prompts.keys())", CHAT)
    optional = table(table(returned(member(new, CHAT), "INPUT_TYPES"))["optional"])
    queue = optional["queue_handler"]
    require(ast.unparse(queue.elts[0]) == "any_type", CHAT)
    chat = build(new, CHAT, symbols={
        "(preset_tags, {'default': preset_tags[1]})": [tags, {"default": tags[1]}],
        ast.unparse(queue): ["*", ast.literal_eval(queue.elts[1])],
    })
    chat["better_cui_source_conflict"] = "Recorded version only; saved input and widget layouts differ"
    return nodes, legacy, {CHAT: chat}


def visible(meta):
    """LiteGraph 保存的控件排在连接端口之后，隐藏输入没有对应的画布槽。"""
    links, widgets = [], []
    for section in ("required", "optional"):
        for name, spec in meta["input"].get(section, {}).items():
            kind = "COMBO" if isinstance(spec[0], list) else spec[0]
            pair = (name, kind)
            if kind in {"STRING", "INT", "FLOAT", "BOOLEAN", "COMBO"}:
                widgets.append(pair)
            else:
                links.append(pair)
    return links + widgets, [key for key, _ in widgets]


def compare(folder, groups, src):
    """只比公开的节点结构和来源。不向控制台输出路径、实例编号或工作流值。"""
    nodes, legacy, reference = groups
    catalog = nodes | legacy | reference
    expected = {
        DL: (None, DL_REPO, DL_REV), MASK: ("comfyui_essentials", None, "1.1.0"),
        **dict.fromkeys((REEL, JOIN), ("comfyui_layerstyle", None, RE_REV)),
        **dict.fromkeys((MODEL, PARAM, CHAT), ("llama-cpp_vllm", LL_REPO, LL_REV)),
    }
    # 独立验证旧版签名，避免把保留在保存图里的历史端口误归给标注版本。
    for name in (MODEL, PARAM):
        current = table(returned(member(src["ll-nodes"], name), "INPUT_TYPES"))
        keys = list(table(current["required"]))
        require(keys != visible(legacy[name])[1], f"{name} 未检出预期的版本差异")
    old_chat = member(src["ll-40"], CHAT)
    old_keys = table(table(returned(old_chat, "INPUT_TYPES"))["required"])
    require("llamamodel" in old_keys and "llama_model" not in old_keys
            and ast.literal_eval(value(old_chat, "RETURN_TYPES")) == ("STRING",), CHAT)

    counts = Counter()
    modes = Counter()
    files = matched = 0
    for path in folder.iterdir():
        if path.is_symlink() or not path.is_file() or path.suffix.lower() != ".json":
            continue
        files += 1
        doc = json.loads(path.read_bytes())
        found = False
        for graph in [doc, *doc.get("definitions", {}).get("subgraphs", [])]:
            for node in graph.get("nodes", []):
                name = node.get("type")
                if name not in catalog:
                    continue
                found = True
                props = node.get("properties", {})
                require(tuple(props.get(k) for k in ("cnr_id", "aux_id", "ver")) == expected[name],
                        f"{name} 来源或版本变化")
                meta = catalog[name]
                inputs, keys = visible(meta)
                ports = [(p["name"], p["type"]) for p in node.get("inputs", [])]
                outputs = [(p["name"], p["type"]) for p in node.get("outputs", [])]
                require(outputs == list(zip(meta["output_name"], meta["output"], strict=True)), f"{name} 输出变化")
                saved_keys = list(node.get("widgets_values_named", {}))
                if name == CHAT:
                    # 保存图里新旧模型口共存，且只连接新版模型端口。当前声明不做任何拼接。
                    slot = {p["name"]: p for p in node["inputs"]}
                    require(ports != inputs and keys != saved_keys and "llamamodel" in slot
                            and slot["llamamodel"].get("link") is None
                            and slot["llama_model"].get("link") is not None
                            and saved_keys == list(old_keys)[2:] + ["control_after_generate"],
                            "没有复现预期的 Instruct 版本冲突")
                else:
                    require(ports == inputs and saved_keys == keys
                            and len(node.get("widgets_values", [])) == len(keys), f"{name} 端口或控件变化")
                counts[name] += 1
                modes[node.get("mode", 0)] += 1
        matched += found
    require(counts.keys() == catalog.keys(), "未找到全部七类节点")
    print(f"extra_workflows files={files} matched={matched} instances={counts.total()} "
          f"bypass={modes[4]} disabled={modes[2]} other_modes={modes.total()-modes[4]-modes[2]} "
          f"ports_exact={counts.total()-counts[CHAT]} reference_only={counts[CHAT]}")
    require(modes.total() == modes[4] + modes[2], "存在启用实例，须另核对执行图")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sources", required=True, type=Path, help="公开源码缓存目录")
    parser.add_argument("--fetch", action="store_true", help="获取缺失的固定公开源码")
    parser.add_argument("--workflows", type=Path, help="只读核对本机工作流目录")
    parser.add_argument("--output", type=Path, help="仅新建三个分开的 JSON 文件，已存在则拒绝写入")
    args = parser.parse_args()
    # 保护核对目录，包括用户把缓存或输出目录误指向工作流内的情况。
    if args.workflows:
        for path in (args.output, args.sources if args.fetch else None):
            if path:
                require(not path.resolve().is_relative_to(args.workflows.resolve()), "不可向工作流目录写入")
    src = sources(args.sources, args.fetch)
    groups = declarations(src)
    print("extra_declarations direct=3 legacy=3 reference_only=1 inference=false")
    if args.workflows:
        compare(args.workflows, groups, src)
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
        targets = [args.output / name for name in ("nodes.json", "legacy.json", "another.json")]
        require(not any(p.exists() for p in targets), "请指定新的输出目录")
        for path, group in zip(targets, groups, strict=True):
            with path.open("x", encoding="utf8") as out:
                json.dump(group, out, ensure_ascii=False, indent=2, allow_nan=False)


if __name__ == "__main__":
    main()
