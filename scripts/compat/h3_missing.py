"""静态核对 01 使用的四个节点声明。只解析固定版本源码，不导入插件或打开模型文件。

默认离线。--fetch 只下载公开的固定来源，不读取用户图的下载地址。
--workflow 可选，只在本机统计端口、版本及旁路状态，输出目录不含工作流数据。
"""
import argparse
import ast
from collections import Counter
import hashlib
import io
import json
from pathlib import Path
from urllib.request import urlopen
from zipfile import ZipFile

DENO = "DenoMiniMaxH3AccLoader"
T8 = "MiniMaxH3LoRACompatibilityLoaderT8Advanced"
KJ = "PathchSageAttentionKJ"  # 原类名中的 Pathch 拼写必须保留。
H3 = "MiniMaxH3MemoryEfficientSageAttentionPatch"
AMD = "MiniMaxH3SageAttentionPatchAMD"
KJ_REV = "57105374f47d0fbb49c9c3926fb981702e0a4b5c"
T8_REV = "b8574103574b7dbaa09f5e6350ff7d290bbd425c"
AMD_REV = "d2679d5c134457600531c75fd17721d95d7e1fc6"
AMD_REPO = "Newaiguy/ComfyUI-h3_sage_amd"
RAW = "https://raw.githubusercontent.com/"
KJ_URL = RAW + f"kijai/ComfyUI-KJNodes/{KJ_REV}/"
T8_URL = RAW + f"T8mars/comfyui-minimax-h3-audio-T8/{T8_REV}/h3_t8/"
SOURCES = {
    "deno.zip": ("https://cdn.comfy.org/deno2026/deno-custom-nodes/0.7.106/node.zip",
                 "bcacf6bc93fefbc4c8a16ec2f4931d5d2114b76a693f535540a073819640c698"),
    "t8-entry.py": (T8_URL + "nodes.py", "2563b0947cb2bcf7e1c799cb27a5fe0cf5b8682064bca2915a3fce92b8378023"),
    "t8-nodes.py": (T8_URL + "nodes_h3_lora_compat_advanced.py",
                    "8cbd5dd6bee09a798c1bbc67c3b9df07fd54f4dcf8751d7c57b273a77d86cd45"),
    "kj-init.py": (KJ_URL + "__init__.py", "14640298feed1aad22198c5bfbd645ece19be125a6114645aa73c55cc9264d6e"),
    "kj-nodes.py": (KJ_URL + "nodes/model_optimization_nodes.py",
                    "f77bb07d3b086c18e55143a125e4f91debac6fcc9fe6e0d5856f65381ad728dd"),
    "kj-ltxv.py": (KJ_URL + "nodes/ltxv_nodes.py",
                   "11286583c56e653dbd57f5e8eda6902c84b759f16b359b3bf0c895b43e6b5364"),
    "amd-nodes.py": (RAW + f"{AMD_REPO}/{AMD_REV}/nodes.py",
                     "e3f25c937717b9af4938cba4ef3f5282e43b4171204c76b4f527303515efee1e"),
}


def require(ok, label):
    if not ok:
        raise ValueError(label)


def sources(folder, fetch):
    """先校验完整性，Deno 只从内存读取两个明确文件，不解包、不运行安装器。"""
    result = {}
    for name, (url, digest) in SOURCES.items():
        path = folder / name
        if path.exists():
            data = path.read_bytes()
        else:
            require(fetch, f"缺少 {name}，可指定 --fetch 准备固定源码")
            with urlopen(url, timeout=45) as response:
                data = response.read(24 << 20)
        require(hashlib.sha256(data).hexdigest() == digest, f"{name} 摘要不符")
        if fetch and not path.exists():
            folder.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as tmp:
                tmp.write(data)
        if name == "deno.zip":
            with ZipFile(io.BytesIO(data)) as z:
                result["deno-init"] = ast.parse(z.read("__init__.py"))
                result["deno-nodes"] = ast.parse(z.read("deno_minimax_h3_acc_loader.py"))
        else:
            result[path.stem] = ast.parse(data)
    return result


def member(tree, name):
    node, = [node for node in tree.body if getattr(node, "name", None) == name]
    return node


def value(tree, name):
    expr, = [node.value for node in tree.body if isinstance(node, ast.Assign)
             and getattr(node.targets[0], "id", None) == name]
    return expr


def returned(tree, method):
    expr, = [node.value for node in member(tree, method).body if isinstance(node, ast.Return)]
    return expr


def entry(inputs, outputs, names, category, title):
    return dict(input=inputs, input_order={k: list(v) for k, v in inputs.items()},
                output=list(outputs), output_name=list(names), output_is_list=[False] * len(outputs),
                category=category, display_name=title, output_node=False, better_cui_static_only=True)


def legacy(tree, name, title):
    """只替换 INPUT_TYPES 里的两个已知变量。动态模型目录无离线候选，保留控件类型。"""
    cls = member(tree, name)
    expr = returned(cls, "INPUT_TYPES")
    if name == DENO:
        require(ast.unparse(value(member(cls, "INPUT_TYPES"), "files"))
                == "folder_paths.get_filename_list(MODEL_FOLDER)", "Deno 目录表达式变化")
        symbol, replacement = "files", ast.Constant("COMBO")
    else:
        symbol, replacement = "sageattn_modes", value(tree, "sageattn_modes")
    for node in ast.walk(expr):
        if isinstance(node, ast.Tuple) and node.elts and getattr(node.elts[0], "id", None) == symbol:
            node.elts[0] = replacement
    inputs = ast.literal_eval(expr)
    outputs = ast.literal_eval(value(cls, "RETURN_TYPES"))
    names = ast.literal_eval(value(cls, "RETURN_NAMES")) if name == DENO else outputs
    return entry(inputs, outputs, names, ast.literal_eval(value(cls, "CATEGORY")), title)


def schema(tree, name):
    """解析两个 V3 io.Schema 的已知字段。遇到其他类型或动态表达式直接拒绝。"""
    call = returned(member(tree, name), "define_schema")
    fields = {kw.arg: kw.value for kw in call.keywords}
    require(ast.unparse(call.func) == "io.Schema" and ast.literal_eval(fields["node_id"]) == name, name)
    category = fields["category"]
    if isinstance(category, ast.Name):
        category = value(tree, category.id)
    inputs, outputs, names = {}, [], []
    for port in fields["inputs"].elts:
        kind = {"io.Model.Input": "MODEL", "io.Float.Input": "FLOAT", "io.Combo.Input": "COMBO"}[ast.unparse(port.func)]
        key = ast.literal_eval(port.args[0])
        if kind == "COMBO":
            require(ast.unparse(port.keywords[0].value) == "_lora_options()", "T8 模型目录变化")
            inputs[key] = [kind, {"options": []}]
        else:
            inputs[key] = [kind, {kw.arg: ast.literal_eval(kw.value) for kw in port.keywords}]
    for port in fields["outputs"].elts:
        outputs.append({"io.Model.Output": "MODEL", "io.String.Output": "STRING"}[ast.unparse(port.func)])
        names.append(ast.literal_eval(port.args[0] if port.args else port.keywords[0].value))
    return entry({"required": inputs}, outputs, names, ast.literal_eval(category), ast.literal_eval(fields["display_name"]))


def kj_title(tree, name):
    """既检查初始 NODE_CONFIG，也检查受可选依赖保护的 update 注册块。"""
    matches = []
    for node in ast.walk(tree):
        if not isinstance(node, ast.Dict):
            continue
        for key, config in zip(node.keys, node.values):
            if getattr(key, "value", None) != name or not isinstance(config, ast.Dict):
                continue
            fields = {k.value: v for k, v in zip(config.keys, config.values)}
            require(fields["class"].id == name, f"{name} 被注册为别名")
            matches.append(ast.literal_eval(fields["name"]))
    title, = matches
    return title


def declarations(src):
    # 确认注册入口也引用真实的类。AMD 以另一实现注册相同键，仅作为冲突证据。
    deno = src["deno-nodes"]
    record, = [n for n in ast.walk(src["deno-init"]) if isinstance(n, ast.Tuple)
               and len(n.elts) == 3 and getattr(n.elts[1], "value", None) == DENO]
    module, _, deno_title = ast.literal_eval(record)
    require(module == "deno_minimax_h3_acc_loader", DENO)
    group = "H3_LORA_COMPAT_ADVANCED_NODE_CLASSES"
    require([e.id for e in value(src["t8-nodes"], group).elts] == [T8]
            and any(isinstance(n, ast.Starred) and getattr(n.value, "id", None) == group
                    for n in ast.walk(src["t8-entry"])), T8)
    kj_title(src["kj-init"], H3)
    mapping = value(src["amd-nodes"], "NODE_CLASS_MAPPINGS")
    require({k.value: v.id for k, v in zip(mapping.keys, mapping.values)}[H3] == AMD, "AMD 别名变化")
    catalog = {
        DENO: legacy(deno, DENO, deno_title),
        T8: schema(src["t8-nodes"], T8),
        KJ: legacy(src["kj-nodes"], KJ, kj_title(src["kj-init"], KJ)),
        H3: schema(src["kj-ltxv"], H3),
    }
    for name, meta in catalog.items():
        meta["name"] = name
    catalog[H3]["better_cui_source_conflict"] = "KJNodes schema only, AMD alias excluded"
    return catalog


def compare(doc, catalog):
    """不联网、不输出工作流内容。仅验特定四类节点的版本、端口顺序和控件名。"""
    counts, bypass = Counter(), 0
    versions = {DENO: ("deno-custom-nodes", "0.7.106"), T8: ("minimax-h3-audio-t8", T8_REV),
                KJ: ("comfyui-kjnodes", KJ_REV), H3: ("comfyui-kjnodes", AMD_REV)}
    for graph in [doc, *doc.get("definitions", {}).get("subgraphs", [])]:
        for node in graph.get("nodes", []):
            name = node.get("type")
            if name not in catalog:
                continue
            meta = catalog[name]
            props = node["properties"]
            require((props.get("cnr_id"), props.get("ver")) == versions[name], f"{name} 版本不同")
            if name == H3:
                require(props.get("aux_id") == AMD_REPO, "H3 来源标识不同")
            inputs = [(k, "COMBO" if isinstance(spec[0], list) else spec[0])
                      for group in meta["input"].values() for k, spec in group.items()]
            outputs = list(zip(meta["output_name"], meta["output"], strict=True))
            for field, expected in [("inputs", inputs), ("outputs", outputs)]:
                require([(p["name"], p["type"]) for p in node[field]] == expected, f"{name} {field} 不符")
            widgets = [k for k, t in inputs if t != "MODEL"]
            require(list(node.get("widgets_values_named", {})) == widgets
                    and len(node.get("widgets_values", [])) == len(widgets), f"{name} 控件不符")
            counts[name] += 1
            bypass += node.get("mode") == 4
    require(counts.keys() == catalog.keys(), "未找到全部四类节点")
    print(f"h3_workflow instances={counts.total()} bypass={bypass} ports=match widget_keys=match "
          f"source_conflicts={counts[H3]}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sources", required=True, type=Path, help="只存放公开源码的本机目录")
    parser.add_argument("--fetch", action="store_true", help="按需获取固定来源，核对摘要后缓存")
    parser.add_argument("--workflow", type=Path, help="可选，核对相同版本的本地 01 工作流")
    parser.add_argument("--catalog", type=Path, help="仅新建四项离线声明文件，不覆盖已有目录或工作流")
    args = parser.parse_args()
    catalog = declarations(sources(args.sources, args.fetch))
    require(len(catalog[KJ]["input"]["required"]["sage_attention"][0]) == 8, "KJ 枚举数变化")
    print("h3_declarations classes=4 sage_modes=8 model_lists=unavailable amd_alias=excluded inference=false")
    if args.workflow:
        compare(json.loads(args.workflow.read_bytes()), catalog)
    if args.catalog:
        with args.catalog.open("x", encoding="utf8") as out:
            json.dump(catalog, out, ensure_ascii=False, indent=2)


if __name__ == "__main__":
    main()
