"""离线回归私有工作流与兼容副本。只报告计数，绝不打印子进程输出或工作流标识。"""
import argparse
from collections import Counter
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory


class Mismatch(Exception):
    """只允许固定诊断，不把路径、节点值或 CLI 错误写入共享日志。"""


def require(ok, reason):
    if not ok:
        raise Mismatch(reason)


def digest(path):
    return sha256(path.read_bytes()).digest()


def inventory(folder):
    paths = sorted(p for p in folder.iterdir() if p.suffix.lower() == ".json")
    require(paths and all(p.is_file() and not p.is_symlink() for p in paths), "需要普通 JSON 文件")
    return {p: digest(p) for p in paths}


def roots(doc, info):
    # 这批样本的根节点没有动态状态开关。将来出现开关时必须改用 Rust Plan
    # 解析实际模式，不能把画布上保存的 mode 当成当前状态。
    result = {}
    for node in doc["nodes"]:
        kind = node["type"]
        require(kind != "DaSiWa_NodeStatusSwitch", "根画布含动态开关，请按 Plan 解析输出")
        if kind in ("Note", "MarkdownNote", "Reroute", "PrimitiveNode") or node.get("mode") in (2, 4):
            continue
        if info.get(kind, {}).get("output_node") is True:
            key = str(node["id"])
            require(key and ":" not in key and key not in result, "根输出 ID 无效")
            result[key] = kind
    return result


def same(left, right):
    # Python 会把布尔值和 0/1 判为相等。参数对照保留 JSON 类型差异，只忽略键顺序。
    return json.dumps(left, sort_keys=True) == json.dumps(right, sort_keys=True)


def check_branch(api, key, kind, info, full):
    """从目标反向遍历，不遗漏共享上游，也不允许夹带未选中的孤立节点。"""
    require(api[key]["class_type"] == kind, "目标输出类型改变")
    visited = set()
    pending = [key]
    while pending:
        current = pending.pop()
        if current in visited:
            continue
        visited.add(current)
        node = api[current]
        require(node["class_type"] in info, "分支出现未声明节点")
        if full is not None:
            require(same(node, full.get(current)), "分支参数或连线与整图不符")
        for value in node["inputs"].values():
            if not isinstance(value, list):
                continue
            # 当前语料没有列表字面量。遇到其他数组先拒绝，避免猜测插件约定。
            require(len(value) == 2 and isinstance(value[0], str) and value[0] in api
                    and type(value[1]) is int, "输入数组无法解析为上游连接")
            source, port = value
            outputs = info[api[source]["class_type"]]["output"]
            require(0 <= port < len(outputs), "上游端口越界")
            pending.append(source)
    require(visited == api.keys(), "分支含不相关节点")


class Matrix:
    def __init__(self, exe, catalog, temp):
        self.exe = exe
        self.catalog = catalog
        self.info = json.loads(catalog.read_bytes())
        self.temp = temp
        self.api = temp / "api.json"

    def run(self, *args):
        # --audit 还会创建内部临时目录。将它及导出的执行图都约束在本轮目录内。
        env = dict(os.environ, TEMP=str(self.temp), TMP=str(self.temp), TMPDIR=str(self.temp))
        result = subprocess.run([self.exe, *args], cwd=self.temp,
                                stdin=subprocess.DEVNULL, capture_output=True, env=env, timeout=120)
        require(result.returncode in (0, 1), "CLI 异常退出")
        return result

    def export(self, source, *target):
        result = self.run(source, "--catalog", self.catalog, "--check", *target, "--export-api", self.api)
        if result.returncode:
            require(not self.api.exists(), "严格检查失败却写出执行图")
            return None
        api = json.loads(self.api.read_bytes())
        self.api.unlink()
        require(isinstance(api, dict) and api, "导出执行图为空")
        for node in api.values():
            if node["class_type"] == "H3ConcatManifest":
                value = node["inputs"]
                marker = self.info["H3ConcatManifest"]["input"]["required"]["delete_sources"][1]
                paired = marker.get("better_cui_director") == 1 and value.get("verify") is True
                require(value.get("skip_signature_check") is False and
                        (value.get("delete_sources") is False or
                         (paired and value.get("delete_sources") is True)), "拼接保护选项错误")
        return api

    def measure(self, label, files):
        # 对照 Rust 批量审计。仅提取固定数字字段，后面的私有插件名等不能转发。
        audit = self.run("--audit", next(iter(files)).parent, "--check", "--catalog", self.catalog)
        compiled = re.search(rb"(?m)^compiled=(\d+)/(\d+) ", audit.stdout)
        branches = re.search(
            rb"(?m)^branch_audit root_outputs=(\d+) direct=(\d+) awaiting_page=(\d+) "
            rb"files_with_direct=(\d+)/(\d+) additional_files=(\d+) skipped_files=(\d+)", audit.stdout)
        require(not audit.returncode and compiled and branches, "无法取得离线审计计数")
        count = Counter()
        results = {}
        for source in files:
            targets = roots(json.loads(source.read_bytes()), self.info)
            full = self.export(source)
            accepted = {}
            for key, kind in targets.items():
                api = self.export(source, "--only-output", key)
                if api is not None:
                    check_branch(api, key, kind, self.info, full)
                    accepted[key] = api
                    count["nodes"] += len(api)
            if full is not None:
                require(targets.keys() == accepted.keys(), "整图通过的输出无法单独导出")
            results[source] = (full, accepted)
            count.update(full=int(full is not None), roots=len(targets), direct=len(accepted),
                         covered=int(bool(accepted)), extra=int(full is None and bool(accepted)))
        size = len(files)
        waiting = int(branches[3])
        require(tuple(map(int, compiled.groups())) == (count["full"], size)
                and tuple(map(int, branches.groups())) == (count["roots"], count["direct"], waiting,
                    count["covered"], size, count["extra"], 0), "逐分支导出与批量审计不符")
        print(f'{label} full={count["full"]}/{size} branches={count["direct"]}/{count["roots"]} '
              f'awaiting_page={waiting} covered={count["covered"]} extra={count["extra"]} '
              f'branch_nodes={count["nodes"]}', flush=True)
        return results

    def paired(self, originals, saved):
        """沿用同批原件，独立度量已配对目录。安全副本和原件只容许清理开关不同。"""
        checked = self.measure("paired", originals)
        copies = [self.export(path) for path in saved]
        matched = galleries = outputs = 0
        paired = self.info.get("DanbooruGalleryNode", {}).get("input", {}).get("required", {})
        check_gallery = paired.get("random_mode", [None, {}])[1].get("better_cui_draw") == 1
        for path, (full, branches) in checked.items():
            for key, node in (full or {}).items():
                if check_gallery and node["class_type"] == "DanbooruGalleryNode":
                    # 比对十个执行值，不能把历史文字、候选页或 CLI 默认种子塞回空列表。
                    source = json.loads(path.read_bytes())
                    raw = next(n for n in source["nodes"] if str(n["id"]) == key)
                    fields = ("random_mode", "random_count", "seed", "control_after_generate",
                              "selection_data", "filter_data", "search_query", "search_rating",
                              "search_categories", "source", "danbooru_gallery_widget")
                    expected = dict(zip(fields, raw["widgets_values"], strict=True))
                    require(same(expected, raw["widgets_values_named"]), "图库具名副本不一致")
                    expected.pop("control_after_generate")
                    require(expected["random_mode"] is True and expected["selection_data"] == "{}"
                            and same(node["inputs"], expected), "不是原始随机抽取参数")
                    require(branches and all(same(b[key], node) for b in branches.values()),
                            "各输出没有共用原始图库参数")
                    galleries += 1
                    outputs += len(branches)
                if node["class_type"] != "H3ConcatManifest":
                    continue
                source = json.loads(path.read_bytes())
                raw = next(n for n in source["nodes"] if str(n["id"]) == key)
                require(raw["widgets_values"][4] is True and node["inputs"]["delete_sources"] is True
                        and branches[key][key] == node, "导演清理开关或分支发生变化")
                # 在内存中只翻转该位，对照旧目录上已审核的兼容副本。绝不送到后端。
                toggled = json.loads(json.dumps(full))
                toggled[key]["inputs"]["delete_sources"] = False
                require(sum(same(toggled, copy) for copy in copies) == 1, "未匹配唯一安全副本")
                matched += 1
        require(matched > 0, "没有经配对验证的原件")
        print(f"paired manifest={matched} only_difference=delete_sources")
        if check_gallery:
            require(galleries > 0, "没有可核对的随机图库")
            print(f"paired gallery={galleries} outputs={outputs} inputs=10 selection=unchanged")

    def compare(self, originals, saved):
        # 旧副本名不参与映射。重建时每份原图均尝试一次，用文件字节找回配对。
        before = self.measure("original", originals)
        previous = self.measure("saved", saved)
        rebuilt = self.temp / "rebuilt"
        rebuilt.mkdir()
        pairs = {}
        for index, source in enumerate(originals):
            target = rebuilt / f"{index}.json"
            result = self.run("--compat-copy", source, "--catalog", self.catalog, "--write-copy", target)
            if result.returncode:
                require(not target.exists() and before[source][0] is not None, "未能为失败原图创建副本")
            else:
                require(target.is_file(), "未写出副本")
                pairs[target] = source
        after = self.measure("rebuilt", pairs)
        unmatched = {sha: path for path, sha in saved.items()}
        require(len(unmatched) == len(saved), "旧副本内容重复，无法唯一配对")
        index_only = recovered = preserved = added = 0
        for target, source in pairs.items():
            full, accepted = after[target]
            require(full is not None, "重建副本未通过整图检查")
            old = unmatched.pop(digest(target), None)
            if old is not None:
                require(same(previous[old], after[target]), "新旧副本执行图不一致")
            else:
                check_index_only(source, target)
                require(same(before[source], after[target]), "索引修复改变执行图")
                index_only += 1
            original, direct = before[source]
            require(original is None or same(original, full), "原本可编译的整图发生变化")
            require(all(same(accepted.get(k), api) for k, api in direct.items()), "原本可编译的分支发生变化")
            recovered += int(original is None)
            preserved += len(direct)
            added += len(accepted) - len(direct)
        require(not unmatched, "旧副本无法按字节重建")
        print(f'copies exact={len(saved)} index_only={index_only} recovered_files={recovered} '
              f'preserved_branches={preserved} added_branches={added}', flush=True)
        return pairs.values()

    def probe(self, sources):
        # 只测已重建成功的原件。必须有逐窗口正样本，不能将未编入 metrics
        # 的普通版无统计输出、启动失败或已关闭的窗口误判为显存为零。
        counts = []
        for source in sources:
            result = self.run("--compat-copy", source, "--catalog", self.catalog, "--probe", "--hidden")
            usage = re.findall(rb"(?m)^samples=([1-9]\d*) peak_local_bytes=0 peak_nonlocal_bytes=0\r?$",
                               result.stdout)
            require(not result.returncode and len(usage) == 1, "隐藏窗口显存验收失败")
            counts.append(int(usage[0]))
            print(f"preview window={len(counts)} samples={counts[-1]} local=0 nonlocal=0", flush=True)
        require(counts, "没有可核对的副本")
        print(f"previews={len(counts)} samples={sum(counts)} peak_local_bytes=0 peak_nonlocal_bytes=0")


def check_index_only(source, target):
    # 原图本身已可编译时，重建旧输出索引仍可能产生额外副本。
    # 仅允许 outputs[*].links 变化，顶层边表、端口、参数及其他字段都要保留。
    docs = [json.loads(path.read_bytes()) for path in (source, target)]
    require(docs[0] != docs[1], "额外副本未产生索引修复")
    for doc in docs:
        for node in doc["nodes"]:
            for port in node.get("outputs", []):
                port.pop("links", None)
    require(same(docs[0], docs[1]), "额外副本包含索引以外的变更")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("exe", "catalog", "workflows", "copies", "temp-root"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--paired-catalog", type=Path, help="同时对照从配对服务采集的第二份目录")
    parser.add_argument("--probe-exe", type=Path, help="可选的 Windows metrics 版本，测量每份原图的兼容预览")
    args = parser.parse_args()
    catalog = args.catalog.resolve(strict=True)
    originals = inventory(args.workflows.resolve(strict=True))
    saved = inventory(args.copies.resolve(strict=True))
    signature = digest(catalog)
    args.temp_root.mkdir(parents=True, exist_ok=True)
    try:
        with TemporaryDirectory(dir=args.temp_root.resolve(), prefix="matrix-") as folder:
            temp = Path(folder)
            # 固定同一二进制版本，避免重建 release 影响跨轮对照。
            exe = Path(shutil.copyfile(args.exe, temp / args.exe.name))
            sources = Matrix(exe, catalog, temp).compare(originals, saved)
            if args.paired_catalog:
                paired = args.paired_catalog.resolve(strict=True)
                before = digest(paired)
                Matrix(exe, paired, temp).paired(originals, saved)
                require(before == digest(paired), "配对目录发生变化")
            if args.probe_exe:
                metrics = Path(shutil.copyfile(args.probe_exe, temp / "metrics-preview.exe"))
                Matrix(metrics, catalog, temp).probe(sources)
    finally:
        require(originals == inventory(args.workflows.resolve())
                and saved == inventory(args.copies.resolve()) and signature == digest(catalog),
                "工作流、旧副本或目录快照发生变化")
    print("matrix sha256=unchanged submitted=0")


if __name__ == "__main__":
    try:
        main()
    except Mismatch as error:
        raise SystemExit(str(error)) from None
    except Exception as error:
        raise SystemExit(f"本地校验异常 ({type(error).__name__})") from None
