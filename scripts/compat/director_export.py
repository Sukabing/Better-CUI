"""在独立 CPU 后端对照 Rust 导演台与原版的两个导出选项，不排队也不加载模型。"""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.request import ProxyHandler, build_opener

from playwright.sync_api import sync_playwright

from director import graph
from stage_director import DEST

ROOT = Path(__file__).resolve().parents[2]
BASE = "http://127.0.0.1:18224"


def stage(folder):
    # 只复制 stage_director.py 已准备的节点声明和原版网页，不引入模型执行器。
    files = sorted([DEST/"__init__.py", *(DEST/"js").glob("*.js")])
    content = {p.relative_to(DEST).as_posix(): p.read_text("utf8").encode() for p in files}
    digest = sha256(b"".join(k.encode()+b"\0"+v+b"\0" for k, v in content.items()))
    if digest.hexdigest() != "c44ed045681ee8537058f623d4ee86da25788a94b9f97cc25f70ba1c78ea539f":
        raise ValueError("请先核对 stage_director.py 准备的固定版本")
    for name, data in content.items():
        file = folder / "custom_nodes" / DEST.name / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(data)


def compare(page, root, exe):
    def load(data):
        page.evaluate("async d=>{await app.loadGraphData(d,true,true)}", graph(data))
        page.wait_for_function("() => !!app.graph.getNodeById(1)?._minimaxEditor")
        page.wait_for_timeout(350)

    def inputs(mode=None):
        # 使用原版下拉框的 change 处理，等挂载完成再强制同步隐藏控件。
        return page.evaluate("""async mode=>{
            const editor=app.graph.getNodeById(1)._minimaxEditor;
            const picker=editor.outExportMode;
            if (!picker || picker.disabled) throw Error('export mode unavailable');
            if (mode) {
                picker.value=mode;
                picker.dispatchEvent(new Event('change',{bubbles:true}));
            }
            editor.flushTimelineSync();
            const result=await app.graphToPrompt();
            return [picker.value,result.output["1"].inputs];
        }""", mode)

    load(json.loads((ROOT/"examples/director.json").read_bytes()))
    assert inputs()[0] == "all"
    for mode in ("segments", "all"):
        chosen, reference = inputs(mode)
        assert chosen == mode and json.loads(reference["timeline_data"])["output"]["exportMode"] == mode
        doc = json.loads((root/f"{mode}.json").read_bytes())
        path, output = root/f"{mode}-graph.json", root/f"{mode}-api.json"
        path.write_text(json.dumps(graph(json.loads(json.dumps(doc)))), "utf8")
        subprocess.run([exe, path, "--server", BASE, "--export-api", output], check=True)
        rust = json.loads(output.read_bytes())["1"]["inputs"]
        load(doc)
        reopened, after = inputs()
        assert reopened == mode
        for actual in (rust, after):
            # JSON 分隔符不影响语义，但两套分段、工作区和未编辑字段必须一起核对。
            for k in set(actual) | set(reference):
                if k == "timeline_data":
                    a, b = (json.loads(x[k]) for x in (reference, actual))
                    assert a == b, [field for field in set(a) | set(b) if a.get(field) != b.get(field)]
                else:
                    assert actual[k] == reference[k], k
        print(f"director_export mode={mode} rust=match native_reopen=match submitted=0")


def run(root, tests, exe):
    stage(root)
    (root/"user").mkdir()
    env = {**os.environ, "TEMP": str(root), "TMP": str(root), "PYTHONDONTWRITEBYTECODE": "1",
           "PYTHONPATH": str(ROOT/"target/test-venv/Lib/site-packages"),
           "BETTER_CUI_DIRECTOR_EXPORT": str(root)}
    subprocess.run([tests, "--ignored", "--exact", "app::segments::tests::director_export_reference"],
                   env=env, check=True, timeout=45)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 18224))
    args = [sys._base_executable, "-B", "-s", "-X", "utf8", str(ROOT/"target/comfy-test/main.py"),
            "--cpu", "--listen", "127.0.0.1", "--port", "18224", "--disable-all-custom-nodes",
            "--whitelist-custom-nodes", DEST.name, "--disable-auto-launch", "--database-url",
            "sqlite:///:memory:", "--base-directory", str(root), "--user-directory", str(root/"user"),
            "--input-directory", str(root/"input"), "--output-directory", str(root/"output"),
            "--temp-directory", str(root/"temp")]
    client = build_opener(ProxyHandler({}))
    with (root/"backend.log").open("xb") as log:
        proc = subprocess.Popen(args, cwd=root, env=env, stdout=log, stderr=subprocess.STDOUT,
                                creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            for _ in range(300):
                if proc.poll() is not None:
                    raise RuntimeError((root/"backend.log").read_text("utf8", errors="replace")[-750:])
                try:
                    with client.open(BASE+"/object_info/ComfyMiniMaxH3Director", timeout=3) as response:
                        meta = json.load(response)["ComfyMiniMaxH3Director"]
                        assert meta["python_module"] == "custom_nodes." + DEST.name
                        break
                except OSError:
                    time.sleep(.5)
            else:
                raise TimeoutError("临时导演服务未启动")
            with sync_playwright() as pw:
                browser = pw.chromium.launch(channel="msedge", headless=True,
                                             args=["--disable-gpu", "--disable-background-networking"])
                page = browser.new_page()
                page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BASE+"/")
                           and "/prompt" not in r.request.url else r.abort())
                page.goto(BASE, wait_until="domcontentloaded")
                page.wait_for_function("()=>!!window.app?.graph && !!window.LiteGraph?.registered_node_types?.ComfyMiniMaxH3Director")
                compare(page, root, exe)
                browser.close()
            with client.open(BASE+"/history", timeout=5) as response:
                assert json.load(response) == {}
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=30)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tests", type=Path, required=True)
    parser.add_argument("--exe", type=Path, required=True)
    args = parser.parse_args()
    with TemporaryDirectory(prefix="director-export-") as tmp:
        run(Path(tmp), args.tests.resolve(strict=True), args.exe.resolve(strict=True))
