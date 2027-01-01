"""真实 CPU 后端回归测试。默认只读两份公开合成示例，仅提交已核对全图的文本副本。

--test-exe 可追加 Rust 窗口快捷键、取消和单次提交验收。
本地测试环境需要已准备好的 better_cui_fixture 和 better_board_fixture。
临时后端只加载三种相关类，不装 LoRA、图库路由或浏览器脚本，不访问外部图库。
"""
import argparse
import ast
from contextlib import contextmanager
from copy import deepcopy
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
from urllib.request import Request, build_opener, ProxyHandler

ROOT = Path(__file__).resolve().parents[2]
COMFY = ROOT / "target/comfy-test"
BASE = "http://127.0.0.1:18221"
LOCAL = build_opener(ProxyHandler({}))
SWITCH = "CR Text Input Switch"
SHOW = "ShowText|pysssss"
GALLERY = "DanbooruGalleryNode"
BODY = "line one\nline two"


def request(route, data=None):
    body = None if data is None else json.dumps(data).encode()
    req = Request(BASE + route, data=body, headers={"Content-Type": "application/json"})
    with LOCAL.open(req, timeout=15) as response:
        return json.load(response)


def stage(folder, module):
    """只提取已经准备好的原类，绕过夹具初始化时无关的模型创建与网络路由。"""
    plugin = folder / "custom_nodes" / module
    plugin.mkdir(parents=True)
    classes = {
        SWITCH: ("better_cui_fixture", "CR_TextInputSwitch"),
        SHOW: ("better_cui_fixture", "ShowText"),
        GALLERY: ("better_board_fixture", "DanbooruGalleryNode"),
    }
    parts = ["import json, logging, torch", "logger = logging.getLogger(__name__)",
             "icons = {'Comfyroll/Utils/Logic': 'Comfyroll/Utils/Logic'}"]
    for fixture, name in classes.values():
        source = (COMFY / "custom_nodes" / fixture / "__init__.py").read_text("utf8")
        node, = [n for n in ast.parse(source).body if isinstance(n, ast.ClassDef) and n.name == name]
        parts.append(ast.get_source_segment(source, node))
    pairs = ", ".join(f"{key!r}: {cls}" for key, (_, cls) in classes.items())
    parts.append("NODE_CLASS_MAPPINGS = {" + pairs + "}")
    # 后端在校验节点前分发 on_prompt。每次只记一个字节，既能发现校验失败而
    # 未进入历史的重复提交，又不在磁盘上保存请求中的文本和工作流。
    parts.append("""
from pathlib import Path
from server import PromptServer

def count_submission(payload):
    with (Path(__file__).resolve().parents[2] / "submitted.bin").open("ab") as stream:
        stream.write(b"+")
    return payload

PromptServer.instance.add_on_prompt_handler(count_submission)
""")
    (plugin / "__init__.py").write_text("\n\n".join(parts), "utf8")


@contextmanager
def backend(folder, no_wmi=False, *, prepare=stage, expected=(SWITCH, SHOW, GALLERY)):
    """通过随机包名验证端口归属。其它只读回放可指定自己的夹具和待核对的类名。"""
    module = "recovery_" + os.urandom(8).hex()
    prepare(folder, module)
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", 18221))
    env = {**os.environ, "PYTHONPATH": str(ROOT / "target/test-venv/Lib/site-packages"),
           "CUDA_VISIBLE_DEVICES": "-1", "TEMP": str(folder), "TMP": str(folder),
           "TORCH_HOME": str(folder), "HF_HOME": str(folder), "PYTHONDONTWRITEBYTECODE": "1"}
    (folder / "user").mkdir()
    cmd = [sys._base_executable, "-B", "-s", "-X", "utf8"]
    if no_wmi:
        cmd += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd += [str(COMFY / "main.py"), "--offline",
           "--cpu", "--cache-none", "--listen", "127.0.0.1", "--port", "18221",
           "--disable-all-custom-nodes", "--whitelist-custom-nodes", module,
           "--disable-auto-launch", "--database-url", "sqlite:///:memory:",
           "--base-directory", str(folder), "--user-directory", str(folder / "user"),
           "--input-directory", str(folder / "input"), "--output-directory", str(folder / "output"),
           "--temp-directory", str(folder / "temp")]
    log = folder / "backend.log"
    with log.open("xb") as stream:
        proc = subprocess.Popen(cmd, cwd=folder, env=env, stdout=stream, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            deadline = time.monotonic() + 180
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(log.read_text("utf8", errors="replace")[-1200:])
                try:
                    nodes = request("/object_info")
                except OSError:
                    time.sleep(.25)
                    continue
                if not expected or not all(nodes.get(k, {}).get("python_module") == "custom_nodes." + module
                                           for k in expected):
                    raise RuntimeError("隔离服务未加载指定的节点")
                stats = request("/system_stats")
                assert [d["type"] for d in stats["devices"]] == ["cpu"]
                print("CPU ComfyUI", stats["system"]["comfyui_version"], flush=True)
                catalog = folder / "catalog.json"
                catalog.write_text(json.dumps(nodes), "utf8")
                yield catalog
                return
            raise TimeoutError("隔离服务启动超时")
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=30)


def gallery():
    """对齐 src/app/recovery.rs 的 compatibility_gallery_requires_unique_direct_text。"""
    doc = json.loads((ROOT / "examples/board-branches.json").read_bytes())
    node = doc["nodes"][0]
    node["outputs"][0]["links"] = None
    node["outputs"][1]["links"] = [1]
    doc["nodes"] = [node, {
        "id": 2, "type": SHOW, "pos": [500, 0], "size": [250, 100],
        "inputs": [{"name": "text", "type": "STRING", "link": 1}], "outputs": [],
        "widgets_values": [BODY], "widgets_values_named": {"text_0": BODY},
    }]
    doc["links"] = [[1, 1, 1, 2, 0, "STRING"]]
    return doc


def make_copy(exe, catalog, tag, doc, reject=False):
    """原图只在临时目录中交给 CLI。验证拒绝时不落副本，成功后也不覆盖已有文件。"""
    folder = catalog.parent
    source = folder / f"{tag}.json"
    copy = folder / f"{tag}.copy.json"
    api = folder / f"{tag}.api.json"
    original = json.dumps(doc, ensure_ascii=False).encode()
    source.write_bytes(original)
    args = [exe, "--compat-copy", source, "--catalog", catalog, "--write-copy", copy]
    result = subprocess.run(args, cwd=folder, capture_output=True, timeout=30)
    assert source.read_bytes() == original
    if reject:
        assert result.returncode != 0 and not copy.exists(), tag
        return
    result.check_returncode()
    content = copy.read_bytes()
    assert b"created=1 submitted=0" in result.stdout
    again = subprocess.run(args, cwd=folder, capture_output=True, timeout=30)
    assert again.returncode != 0 and copy.read_bytes() == content and source.read_bytes() == original
    subprocess.run([exe, copy, "--catalog", catalog, "--export-api", api], cwd=folder,
                   stdout=subprocess.DEVNULL, check=True, timeout=30)
    return json.loads(content), json.loads(api.read_bytes())


def execute(tag, workflow, graph, expected, output, value):
    """只允许逐项核对过的节点、接线和输入。图库只可携带提示词，不包含图片或地址。"""
    assert set(graph) == set(expected)
    for key, (kind, inputs) in expected.items():
        node = graph[key]
        assert node["class_type"] == kind and node["inputs"] == inputs, (tag, key)
    payload = {"prompt": graph, "extra_data": {"extra_pnginfo": {"workflow": workflow}}}
    job = request("/prompt", payload)["prompt_id"]
    for _ in range(200):
        entry = request("/history/" + job).get(job)
        if entry:
            assert entry["status"]["status_str"] == "success", tag
            assert entry["outputs"][output]["text"] == [value], tag
            print(f"{tag} nodes={len(graph)} exact_text=1 source_unchanged=1 overwrite_blocked=1")
            return
        time.sleep(.1)
    raise TimeoutError(tag)


def verify_empty(exe, catalog, source):
    """原有空白开关副本必须保持空字符串。只提交四节点执行图，不上传画布元数据。"""
    target = catalog.parent / "empty-api.json"
    before = source.read_bytes()
    subprocess.run([exe, source, "--catalog", catalog, "--export-api", target],
                   cwd=catalog.parent, capture_output=True, timeout=30, check=True)
    graph = json.loads(target.read_bytes())
    assert len(graph) == 4 and all(k.isascii() and k.isdecimal() for k in graph)
    output, = (k for k, v in graph.items() if v["class_type"] == "PreviewAny")
    switch, = (k for k, v in graph.items() if v["class_type"] == SWITCH)
    inputs = graph[switch]["inputs"]
    a, b = inputs["text1"][0], inputs["text2"][0]
    assert type(inputs["Input"]) is int and inputs["Input"] in (1, 2)
    # 先白名单核对完整接线。任何有内容的文本框或未知参数均在本机拒绝。
    expected = {a: ("PrimitiveStringMultiline", {"value": ""}),
                b: ("PrimitiveStringMultiline", {"value": ""}),
                switch: (SWITCH, {"Input": inputs["Input"], "text1": [a, 0], "text2": [b, 0]}),
                output: ("PreviewAny", {"source": [switch, 0]})}
    assert set(graph) == set(expected)
    for key, (kind, values) in expected.items():
        node = graph[key]
        node.pop("_meta", None)
        assert node == {"class_type": kind, "inputs": values}
    ticket = request("/prompt", {"prompt": graph})["prompt_id"]
    for _ in range(200):
        item = request("/history/" + ticket).get(ticket)
        if item:
            assert item["status"]["completed"] and item["outputs"][output]["text"] == [""]
            assert source.read_bytes() == before and len(request("/history")) == 5
            print("empty_switch nodes=4 output=empty source_unchanged=1")
            return
        time.sleep(.1)
    raise TimeoutError("等待空字符串预览超时")


def verify(exe, catalog):
    source = json.loads((ROOT / "examples/compat-text.json").read_bytes())
    a, b = [n["widgets_values"][0] for n in source["nodes"][:2]]
    for choice, value in [(2, b), (1, a)]:
        doc = deepcopy(source)
        if choice == 1:
            # 同时打乱节点数组顺序，检验实际接线依照画布高低而非遍历顺序。
            doc["nodes"][:2] = reversed(doc["nodes"][:2])
            doc["nodes"][2]["widgets_values"] = [choice]
        tag = f"switch-{choice}"
        workflow, api = make_copy(exe, catalog, tag, doc)
        expected = {"1": ("PrimitiveStringMultiline", {"value": a}),
                    "2": ("PrimitiveStringMultiline", {"value": b}),
                    "3": (SWITCH, {"Input": choice, "text1": ["1", 0], "text2": ["2", 0]}),
                    "4": ("PreviewAny", {"source": ["3", 0]})}
        execute(tag, workflow, api, expected, "4", value)
    doc = gallery()
    workflow, api = make_copy(exe, catalog, "gallery", doc)
    selection = api["1"]["inputs"]["selection_data"]
    assert json.loads(selection) == {"selections": [{"prompt": BODY}]}
    # 旧版还会保存空筛选器和空图库控件。即便后端不消费，也只允许默认空值。
    fields = {"selection_data": selection, "danbooru_gallery_widget": "",
              "filter_data": '{"startTime":null,"endTime":null,"startPage":null}'}
    expected = {"1": (GALLERY, fields), "2": (SHOW, {"text": ["1", 1]})}
    execute("gallery", workflow, api, expected, "2", BODY)
    # 历史 PNG 画布把一条 ShowText 缓存写成列表。保留原包装用于重开画布，
    # 只有单条正文进入本次用户确认的固定候选。批量结果不能替用户截取首项。
    nested = gallery()
    nested["nodes"][1]["widgets_values"] = [[BODY]]
    embedded, actual = make_copy(exe, catalog, "embedded-gallery", nested)
    assert embedded["nodes"][1]["widgets_values"] == [[BODY]] and api == actual
    execute("embedded-gallery", embedded, actual, expected, "2", BODY)
    nested["nodes"][1]["widgets_values"] = [[BODY, BODY]]
    make_copy(exe, catalog, "ambiguous-gallery", nested, reject=True)
    source["nodes"][0]["pos"][1] = source["nodes"][1]["pos"][1]
    make_copy(exe, catalog, "same-row", source, reject=True)
    doc["nodes"][1]["widgets_values_named"]["text_0"] = "stale"
    make_copy(exe, catalog, "stale", doc, reject=True)
    doc = gallery()
    doc["nodes"][0]["widgets_values"][1] = 2
    make_copy(exe, catalog, "multiple", doc, reject=True)
    assert len(request("/history")) == 4
    print("recovery_live executed=4 blocked=4 external_gallery=0")


def verify_ui(test_exe, catalog):
    """用同一隔离后端验证窗口。只计新增的任务，避免前三个 CLI 任务污染结果。"""
    before = request("/history")
    counter = catalog.parent / "submitted.bin"
    assert counter.stat().st_size == len(before)
    module = json.loads(catalog.read_bytes())[SWITCH]["python_module"]
    assert request("/object_info")[SWITCH]["python_module"] == module
    case = "app::recovery_live::cancel_then_run_copy"
    proc = subprocess.run(
        [test_exe, "--ignored", "--exact", case, "--nocapture", "--test-threads=1"],
        env={**os.environ, "BETTER_CUI_RECOVERY_MODULE": module},
        cwd=catalog.parent, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120,
    )
    # 旧测试程序遇到未知过滤词仍会返回成功，必须检查完整断言之后的标记。
    print(proc.stdout.decode("utf8", errors="replace"), flush=True)
    proc.check_returncode()
    assert b"recovery_ui canceled=1 submitted=1 source_unchanged=1 text=exact" in proc.stdout
    after = request("/history")
    assert counter.stat().st_size == len(before) + 1
    assert before.keys() < after.keys()
    ticket, = after.keys() - before.keys()
    item = after[ticket]
    # 原件第二项应与本轮 CLI 创建的 2 号选择完全一致，含两个文本框、开关和预览接线。
    expected = json.loads((catalog.parent / "switch-2.api.json").read_bytes())
    graph = item["prompt"][2]
    assert graph.keys() == expected.keys()
    for key, node in expected.items():
        assert graph[key]["class_type"] == node["class_type"]
        assert graph[key]["inputs"] == node["inputs"]
    assert item["outputs"]["4"]["text"] == [expected["2"]["inputs"]["value"]]


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("本脚本依赖断言，不能用 -O 运行")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/Better-CUI.exe")
    parser.add_argument("--test-exe", type=Path, help="追加真实窗口快捷键和副本提交测试，传入 Rust 测试程序")
    parser.add_argument("--empty-switch", type=Path, help="额外核对两个输入均为空字符串的本地文本开关副本")
    parser.add_argument("--no-wmi", action="store_true", help="仅在测试后端进程内禁用 WMI 查询")
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="better-cui-recovery-") as tmp:
        with backend(Path(tmp), args.no_wmi) as catalog:
            verify(exe, catalog)
            if args.empty_switch:
                verify_empty(exe, catalog, args.empty_switch.resolve(strict=True))
            if args.test_exe:
                verify_ui(args.test_exe.resolve(strict=True), catalog)
