"""原版重存 Rust 兼容副本，再用 Rust 重编译并运行。只允许内置合成输入。"""
from array import array
import argparse
import ast
from contextlib import contextmanager
from importlib.metadata import version
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.request import Request

from playwright.sync_api import sync_playwright

from h3_manifest_test import clip, director_case, media, preview, verify_join
from recovery_live import COMFY, LOCAL, ROOT, SWITCH, make_copy
from ultratex import SITE, offline

MANIFEST = "H3ConcatManifest"
TEXT = "PrimitiveStringMultiline"


def stage(folder, package):
    """只取已准备好的 Comfyroll 原类和仓库拼接节点，跳过其余插件与初始化逻辑。"""
    module = folder / "custom_nodes" / package
    module.mkdir(parents=True)
    shutil.copyfile(ROOT / "integrations/better_cui_compat/h3.py", module / "h3.py")
    data = (COMFY / "custom_nodes/better_cui_fixture/__init__.py").read_text("utf8")
    node, = [n for n in ast.parse(data).body if isinstance(n, ast.ClassDef) and n.name == "CR_TextInputSwitch"]
    parts = ["from .h3 import H3ConcatManifest", "icons = {'Comfyroll/Utils/Logic': 'Comfyroll/Utils/Logic'}",
             ast.get_source_segment(data, node),
             f"NODE_CLASS_MAPPINGS = {{{SWITCH!r}: CR_TextInputSwitch, {MANIFEST!r}: H3ConcatManifest}}"]
    (module / "__init__.py").write_text("\n\n".join(parts), "utf8")


@contextmanager
def backend(folder, no_wmi):
    """服务与浏览器完全分隔。仅测试进程向随机回环端口提交核对过的整图。"""
    module = "copy_review_" + os.urandom(8).hex()
    stage(folder, module)
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", 0))
        port = guard.getsockname()[1]

    def api(route, data=None):
        body = None if data is None else json.dumps(data).encode()
        req = Request(f"http://127.0.0.1:{port}" + route, data=body, headers={"Content-Type": "application/json"})
        with LOCAL.open(req, timeout=15) as response:
            return json.load(response)

    cmd = [sys._base_executable, "-B", "-s", "-X", "utf8"]
    if no_wmi:
        cmd += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd += [str(COMFY / "main.py"), "--offline", "--cpu", "--cache-none", "--disable-auto-launch",
            "--listen", "127.0.0.1", "--port", str(port), "--disable-all-custom-nodes",
            "--whitelist-custom-nodes", module, "--database-url", "sqlite:///:memory:",
            "--base-directory", str(folder)]
    for name in ("user", "input", "output", "temp"):
        (folder / name).mkdir()
        cmd += [f"--{name}-directory", str(folder / name)]
    env = dict(os.environ, PYTHONPATH=str(ROOT / "target/test-venv/Lib/site-packages"),
               CUDA_VISIBLE_DEVICES="-1", TEMP=str(folder), TMP=str(folder), HF_HOME=str(folder),
               TORCH_HOME=str(folder), PYTHONDONTWRITEBYTECODE="1")
    log = folder / "backend.log"
    with log.open("xb") as stream:
        proc = subprocess.Popen(cmd, env=env, cwd=folder, stdout=stream, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            deadline = time.monotonic() + 150
            while proc.poll() is None and time.monotonic() < deadline:
                try:
                    info = api("/object_info")
                except OSError:
                    time.sleep(.25)
                    continue
                assert all(info[k]["python_module"] == "custom_nodes." + module for k in (MANIFEST, SWITCH))
                stats = api("/system_stats")
                assert [d["type"] for d in stats["devices"]] == ["cpu"]
                print("CPU ComfyUI", stats["system"]["comfyui_version"], flush=True)
                yield info, api
                return
            raise RuntimeError(log.read_text("utf8", errors="replace")[-1200:])
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=30)


def reopen(page, workflow):
    return page.evaluate("""async doc => {
        await app.loadGraphData(doc,true,true)
        return JSON.parse(JSON.stringify(await app.graphToPrompt()))
    }""", workflow)


def verify(graph, expected):
    # 标题与位置信息不参与执行。禁止额外节点和额外输入，且要区分布尔值与 0/1。
    actual = {key: [n["class_type"], n["inputs"]] for key, n in graph.items()}
    assert json.dumps(actual, sort_keys=True) == json.dumps(expected, sort_keys=True), actual


def run(page, api, exe, catalog, tag, source, expected):
    """先逐项核对副本和重存图，提交后再从历史取回重开，不以本地原副本冒充历史。"""
    copy, graph = make_copy(exe, catalog, tag, source)
    verify(graph, expected)
    browser = reopen(page, copy)
    verify(browser["output"], expected)
    path = catalog.parent / f"{tag}-saved.json"
    out = catalog.parent / f"{tag}-saved-api.json"
    path.write_text(json.dumps(browser["workflow"], ensure_ascii=False), "utf8")
    subprocess.run([exe, path, "--catalog", catalog, "--check", "--export-api", out], check=True,
                   stdout=subprocess.DEVNULL, timeout=30)
    submitted = json.loads(out.read_bytes())
    verify(submitted, expected)
    payload = {"prompt": submitted, "extra_data": {"extra_pnginfo": {"workflow": browser["workflow"]}}}
    key = api("/prompt", payload)["prompt_id"]
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        job = api("/history/" + key).get(key)
        if job is not None:
            assert job["status"]["status_str"] == "success" and job["status"]["completed"], tag
            verify(job["prompt"][2], expected)
            history = job["prompt"][3]["extra_pnginfo"]["workflow"]
            assert history == browser["workflow"]
            reopened = reopen(page, history)
            verify(reopened["output"], expected)
            return job["outputs"], reopened["workflow"]
        time.sleep(.1)
    raise TimeoutError(tag)


def check_switch(page, api, exe, catalog):
    for choice in (1, 2):
        source = json.loads((ROOT / "examples/compat-text.json").read_bytes())
        values = ["", "换行\n二行，标点。"] if choice == 1 else ["上方", "下方\nsecond"]
        for n, text in zip(source["nodes"][:2], values):
            n["widgets_values"] = [text]
        source["nodes"][:2] = reversed(source["nodes"][:2])
        source["nodes"][2]["widgets_values"] = [choice]
        expected = {"1": (TEXT, {"value": values[0]}), "2": (TEXT, {"value": values[1]}),
                    "3": (SWITCH, {"Input": choice, "text1": ["1", 0], "text2": ["2", 0]}),
                    "4": ("PreviewAny", {"source": ["3", 0]})}
        outputs, _ = run(page, api, exe, catalog, f"switch-{choice}", source, expected)
        assert outputs["4"]["text"] == [values[choice - 1]]
    print("switch=2 draft_order=reversed empty=match multiline=match history=match", flush=True)


def check_manifest(page, api, exe, catalog):
    output = catalog.parent / "output"
    clip(output / "red.mp4", "red", 440)
    clip(output / "blue.mp4", "blue", 880)
    folder, report = director_case(output, output, "red.mp4", "blue.mp4")
    before = {p.name: p.read_bytes() for p in folder.glob("*.mp4")}
    assert len(before) == 2
    # 用原版创建真实的八控件布局和 after 端口，报告只取自隔离输出目录中的测试片。
    settings = dict(manifest_path="", manifest_json="", output_dir="joined", filename="result",
                    delete_sources=True, verify=True, skip_signature_check=False,
                    segment_dir="minimax_seg_export/latest")
    doc, first, second = page.evaluate("""([text, values]) => {
        const g = app.graph
        g.clear()
        const src = LiteGraph.createNode('PrimitiveStringMultiline')
        const dst = LiteGraph.createNode('H3ConcatManifest')
        g.add(src); g.add(dst)
        src.widgets.find(w=>w.name==='value').value = text
        for (const [name,value] of Object.entries(values)) dst.widgets.find(w=>w.name===name).value=value
        src.connect(0, dst, dst.findInputSlot('after'))
        return JSON.parse(JSON.stringify([g.serialize(), String(src.id), String(dst.id)]))
    }""", [report, settings])
    node, = [n for n in doc["nodes"] if n["type"] == MANIFEST]
    assert node["widgets_values"] == list(settings.values()) and node["widgets_values_named"] == settings
    # 不允许旧图的删源意图绕过普通兼容包的检查。出错时也不能遗留可误运行的执行图。
    original = catalog.parent / "unsafe.json"
    refused = catalog.parent / "unsafe-api.json"
    original.write_text(json.dumps(doc), "utf8")
    denied = subprocess.run([exe, original, "--catalog", catalog, "--check", "--export-api", refused],
                            capture_output=True, timeout=30)
    assert denied.returncode and not refused.exists(), "未拦截原始删源请求"
    settings["delete_sources"] = False
    expected = {first: (TEXT, {"value": report}), second: (MANIFEST, dict(settings, after=[first, 0]))}
    outputs, history = run(page, api, exe, catalog, "manifest", doc, expected)
    node, = [n for n in history["nodes"] if n["type"] == MANIFEST]
    assert node["widgets_values"] == list(settings.values()) and node["widgets_values_named"] == settings
    path = output / "joined/result.mp4"
    # ComfyUI 可给历史中的视频条目补上 metadata，四个路径与格式字段仍须严格一致。
    entry, = outputs[second]["gifs"]
    assert {"gifs": [{k: v for k, v in entry.items() if k != "metadata"}]} == preview(path, output)
    verify_join(path)
    # 用每段中央半秒的正向过零数核对声音次序，避开 AAC 起止填充及转场边界。
    raw = media("-i", path, "-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "s16le", "-")
    pcm = array("h", raw)
    if sys.byteorder != "little":
        pcm.byteswap()
    for start, hz in [(12000, 440), (60000, 880)]:
        crossings = sum(pcm[i - 1] <= 0 < pcm[i] for i in range(start, start + 24000))
        assert abs(2 * crossings - hz) <= 4, (start, crossings)
    assert before == {p.name: p.read_bytes() for p in folder.glob("*.mp4")}
    print("manifest widgets=8 after=match sources=unchanged history=match frames=16 audio=440,880", flush=True)


def main(exe, no_wmi):
    with TemporaryDirectory(prefix="copy-roundtrip-") as td, sync_playwright() as pw:
        folder = Path(td)
        with backend(folder, no_wmi) as (info, api):
            catalog = folder / "catalog.json"
            catalog.write_text(json.dumps(info), "utf8")
            browser = pw.chromium.launch(channel="msedge", headless=True,
                                         args=["--disable-gpu", "--disable-background-networking"])
            print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
            ctx = browser.new_context(service_workers="block")
            offline(ctx, {k: info[k] for k in (TEXT, SWITCH, "PreviewAny", MANIFEST)})
            page = ctx.new_page()
            page.goto(SITE + "/", wait_until="domcontentloaded")
            page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.H3ConcatManifest")
            page.wait_for_timeout(1300)
            check_switch(page, api, exe, catalog)
            check_manifest(page, api, exe, catalog)
            assert len(api("/history")) == 3
            browser.close()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请启用断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--no-wmi", action="store_true")
    args = parser.parse_args()
    main(args.exe.resolve(strict=True), args.no_wmi)
