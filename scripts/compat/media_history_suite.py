"""在同一个临时 CPU 服务上串行核验八项历史、上传和音视频测试。

使用 target/test-venv 的 Python，另需 Edge、Playwright、ffmpeg 和 ffprobe。
--test-exe 指向已构建的 Rust 单元测试程序。不会调用 Cargo、连接已有服务或加载用户插件。
"""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode
from urllib.request import urlopen
from uuid import uuid4


ROOT = Path(__file__).resolve().parents[2]
COMFY = ROOT / "target/comfy-test"
# 两个历史点击测试及其原版参考脚本都绑定了这个地址。冲突就退出，不自动换端口。
HOST, PORT = "127.0.0.1", 18199
URL = f"http://{HOST}:{PORT}"
CASES = {
    "history_mixed_video_tracks": "app::job_gallery_tests",
    "history_media_click": "app::job_gallery_tests",
    "history_text_click": "app::job_gallery_tests",
    "local_upload": "upload::tests",
    "save_video_dynamic_format": "app::tests",
    "video_seek_upload_and_history": "app::tests",
    "audio_waveform_and_export": "app::tests",
    "embedded_video_history": "app::original_tests",
}


def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False), "utf8")
    return str(path)


@contextmanager
def backend(root, no_wmi, *, canvas_fixture=None, indexed=False):
    # 与 node_stars.check 一样校验本轮随机账号。单独管理进程以便将 --no-wmi、
    # --offline 和资源限制传给后端，并在后续每次运行 Rust 前确认服务身份。
    account = "media_" + uuid4().hex
    profiles = {account: "镜头组", "default": "默认组"}
    base = root / "stage"
    # 默认只放入本仓库的兼容节点，不复制或扫描用户的 custom_nodes。
    plugin = base / "custom_nodes" / "better_cui_compat"
    plugin.mkdir(parents=True)
    for file in ("__init__.py", "h3.py", "story.py", "mmaudio.py"):
        shutil.copyfile(ROOT / "integrations/better_cui_compat" / file, plugin / file)
    whitelist = [plugin.name]
    if canvas_fixture is not None:
        # 仅供扩展画布测试。此目录属于本轮临时树，白名单名称不由工作流指定。
        fixture = plugin.parent / "better_cui_fixture"
        fixture.mkdir()
        canvas_fixture(fixture)
        whitelist.append(fixture.name)
    user = base / "user"
    for name in profiles:
        (user / name / "workflows").mkdir(parents=True)
        write_json(user / name / "comfy.settings.json", {"Comfy.Locale": "zh"})
    write_json(user / "users.json", profiles)
    with socket.socket() as sock:
        if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        sock.bind((HOST, PORT))

    # Windows 的 venv 启动器会再派生 python.exe。持有真正的子进程，避免退出后残留服务。
    env = os.environ.copy()
    python = [sys.executable, "-B", "-s", "-X", "utf8"]
    if os.name == "nt":
        python[0] = sys._base_executable
        env["PYTHONPATH"] = str(Path(sys.prefix) / "Lib/site-packages")
        if no_wmi:
            python += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                       "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd = [*python, str(COMFY / "main.py"), "--cpu", "--offline", "--disable-dynamic-vram",
           "--listen", HOST, "--port", str(PORT), "--multi-user", "--disable-auto-launch",
           "--base-directory", str(base), "--disable-all-custom-nodes",
           "--whitelist-custom-nodes", *whitelist, "--database-url", "sqlite:///:memory:"]
    if indexed:
        # 素材索引需要跨线程共享数据库。只在指定测试的独立目录建库，避免连接日常数据库。
        cmd[-1] = "sqlite:///" + (root / "assets.db").resolve().as_posix()
        cmd.append("--enable-assets")
    with (root / "server.log").open("xb") as log:
        proc = subprocess.Popen(cmd, cwd=root, env=env, stdin=subprocess.DEVNULL, stdout=log,
                                stderr=subprocess.STDOUT, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            def verify():
                if proc.poll() is not None:
                    raise RuntimeError("临时后端已退出\n" + (root / "server.log").read_text("utf8", errors="replace")[-1400:])
                with urlopen(URL + "/users", timeout=3) as response:
                    if json.load(response)["users"] != profiles:
                        raise RuntimeError("端口上的账号与临时用户不符，拒绝继续")

            deadline = time.monotonic() + 120
            while True:
                try:
                    verify()
                    break
                except OSError:
                    if time.monotonic() >= deadline:
                        raise TimeoutError("临时 CPU 后端未就绪")
                    time.sleep(.5)
            yield account, verify
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def text_reference(account):
    """沿用 job_text 的三种任务和原版队列逻辑。原脚本的 exercise 会自行编译并要求空历史。"""
    from job_text import fetch, original, submit

    def node(kind, **inputs):
        return {"class_type": kind, "inputs": inputs}

    def file(ext, text):
        return node("SaveText", text=text, format=ext, filename_prefix="说明/测试 A+#")

    payload = json.dumps({"镜头": 12, "时长": 3.5, "备注": "原件包含缩进与换行"}, ensure_ascii=False)
    mixed = submit({
        "31": file("json", payload),
        "22": file("md", "# 分镜草稿\n\n保留 **Markdown**。"),
        "7": file("txt", "第 1 行\r\n第二行 + #\n\n末尾\n"),
        "10": node("SaveImage", images=["2", 0], filename_prefix="图像"),
        "2": node("EmptyImage", width=160, height=128, batch_size=1, color=0x375A92),
    })
    saved = submit({"16": file("json", payload)})
    # 纯文本任务必须处于首行。三页正文要长于原版摘要，才能验证复制的是完整内容。
    body = "分镜清单 · 第三幕\n\n" + "".join(
        f"{i:03}   山谷的雾气渐渐散开。镜头向左移动，远处出现一座桥。  {i/10:.1f} s\n"
        for i in range(520)) + "结尾 ✓ 完整内容"
    pure = submit({"11": node("PreviewAny", source=body)})
    ref = original(account, [pure, saved, mixed])
    assert ref[0]["short"] == body[:1024] and ref[0]["cut"] is True
    assert [row[0] for row in ref[2]["assets"]] == ["7", "10", "22", "31"]
    assert ref[2]["active"] == 1 and ref[1]["assets"][0][0] == "16"
    assert fetch("/api/jobs/" + pure)["outputs"]["11"]["text"] == [body]
    ref[0]["contents"] = [body]
    # Saved JSON 可能被后端重排缩进，复制结果应逐字等于 /view 返回的实际文件。
    for job in ref[1:]:
        outputs = fetch("/api/jobs/" + job["id"])["outputs"]
        job["contents"] = []
        for node_id, name in job["assets"]:
            if name.endswith(".png"):
                job["contents"].append(None)
                continue
            desc, = outputs[node_id]["files"]
            assert desc["filename"] == name
            with urlopen(URL + "/view?" + urlencode(desc), timeout=15) as response:
                job["contents"].append(response.read().decode("utf8"))
    assert json.loads(ref[1]["contents"][0]) == json.loads(payload) and ref[1]["contents"][0] != payload
    return ref


def video_reference(root):
    """只复用本轮上传的四帧视频。移除原容器标签后，分别封装画布、API 和无图三种样本。"""
    from job_text import fetch

    source, = (root / "stage/input").glob("*.mp4")
    folder = root / "clips"
    folder.mkdir()
    for tag, sample in [("workflow", "gradient.json"), ("prompt", "api/gradient.json"), ("plain", None)]:
        metadata = []
        if sample:
            graph = json.loads((ROOT / "examples" / sample).read_bytes())
            metadata = ["-metadata", tag + "=" + json.dumps(graph, ensure_ascii=False, separators=(",", ":"))]
        subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-n", "-protocol_whitelist", "file",
                        "-f", "mov", "-i", source, "-map", "0:v:0", "-map_metadata", "-1", "-c:v", "copy",
                        "-movflags", "+use_metadata_tags", *metadata, folder / (tag + ".mp4")],
                       timeout=20, check=True)
    return {"BETTER_CUI_TEST_VIDEO_HISTORY": str(folder),
            "BETTER_CUI_TEST_VIDEO_CATALOG": write_json(root / "catalog.json", fetch("/object_info"))}


def exercise(root, exe, account, verify):
    import job_gallery
    import job_text

    def run(name, marker="", **env):
        verify()
        case = CASES[name] + "::" + name
        print("running", case, flush=True)
        result = subprocess.run([exe, "--ignored", "--exact", case, "--nocapture", "--test-threads=1"],
                                cwd=root, env={**os.environ, "BETTER_CUI_TEST_SERVER": URL, **env},
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120,
                                encoding="utf8", errors="replace")
        print(result.stdout, flush=True)
        result.check_returncode()
        # libtest 没匹配到测试也会返回 0。两个点击测试缺少环境变量还会直接返回 Ok。
        if "test result: ok. 1 passed;" not in result.stdout or marker not in result.stdout:
            raise RuntimeError(f"{case} 未执行或缺少预期断言结果")

    if job_gallery.URL != URL or job_text.URL != URL:
        raise RuntimeError("参考脚本使用了不同端口")
    verify()
    assert not job_text.fetch("/history")
    # 媒体测试要求队列只有一张缩略图。保留该记录，不调用清空或删除历史的接口。
    media = job_gallery.sample()
    ref = {**job_gallery.original(account, media), "id": media}
    run("history_media_click", "history_media items=4 active=3",
        BETTER_CUI_JOB_RESULTS=write_json(root / "media.json", ref))
    assert set(job_text.fetch("/history")) == {media}
    verify()
    texts = text_reference(account)
    run("history_text_click", "history_text jobs=3 copies=5",
        BETTER_CUI_JOB_TEXT=write_json(root / "texts.json", texts))
    initial = {media, *(job["id"] for job in texts)}
    assert set(job_text.fetch("/history")) == initial

    run("local_upload")
    run("save_video_dynamic_format")
    run("video_seek_upload_and_history")
    run("audio_waveform_and_export")
    verify()
    before = set(job_text.fetch("/history"))
    assert initial < before and len(before - initial) == 2
    run("embedded_video_history",
        "files=3 canvas_rendered=1 api_rendered=1 placeholders=0 plain=1 ffprobe=match submitted=0",
        **video_reference(root))
    assert set(job_text.fetch("/history")) == before

    # 最后使用独立色卡，避免影响上面从单一上传文件构建的三种恢复样本。
    from audio_tracks import prepare
    verify()
    name = "MMAudioMuxToSource"
    meta = job_text.fetch("/object_info/" + name)[name]
    if meta["python_module"] != "custom_nodes.better_cui_compat" or not meta["output_node"]:
        raise RuntimeError("混流节点来源或版本不符")
    # LoadAudio 的控件目录仅枚举 input 顶层，使用与上传样本不同的固定文件名。
    fixture = root / "stage/input"
    prepare(fixture, mux_only=True)
    job = job_gallery.submit({
        "1": {"class_type": "LoadAudio", "inputs": {"audio": "new.wav"}},
        "2": {"class_type": name, "inputs": {"audio": ["1", 0], "source_video": "original.mp4",
               "output_name": "dual", "audio_bitrate": "192k", "keep_original_audio": True}},
    })
    record = job_text.fetch("/api/jobs/" + job)
    item, = record["outputs"]["2"]["gifs"]
    preview = record["preview_output"]
    assert str(preview["nodeId"]) == "2" and preview["mediaType"] == "gifs"
    assert item["filename"] == preview["filename"] and item["format"] == "video/h264-mp4"
    assert Path(item["filename"]).name == item["filename"] and not item["subfolder"]
    output = root / "stage/output" / item["filename"]
    tracks = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-select_streams", "a", "-show_streams", "-of", "json", output
    ], timeout=20))["streams"]
    assert [s["disposition"]["default"] for s in tracks] == [1, 0]
    run("history_mixed_video_tracks", "history_mux tracks=2 switched=ok paused=kept",
        BETTER_CUI_MIX_ACCOUNT=account, BETTER_CUI_MIX_JOB=job)
    assert set(job_text.fetch("/history")) == before | {job}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path, required=True, help="Rust 单元测试可执行文件，不是应用程序")
    parser.add_argument("--no-wmi", action="store_true", help="在 Windows 上绕过可能阻塞的 Python WMI 查询")
    args = parser.parse_args()
    if not __debug__ or not args.test_exe.is_file():
        parser.error("请提供存在的测试文件并勿使用 Python -O")
    if not (COMFY / "main.py").is_file() or (COMFY / "extra_model_paths.yaml").exists():
        parser.error("需要不含额外模型路径配置的 target/comfy-test 隔离环境")
    if not all(shutil.which(tool) for tool in ("ffmpeg", "ffprobe")):
        parser.error("请将 ffmpeg 和 ffprobe 加入 PATH")
    if os.name == "nt" and args.no_wmi:
        sys.modules["_wmi"] = None

    with TemporaryDirectory(prefix="better-cui-media-") as temp:
        root = Path(temp).resolve()
        exe = root / ("suite.exe" if os.name == "nt" else "suite")
        shutil.copy2(args.test_exe, exe)
        # 仅影响此脚本及其子进程。清掉继承的测试开关、服务地址和代理，防止误用真实数据。
        for key in list(os.environ):
            if key.upper().startswith("BETTER_CUI_") or key.upper().endswith("_PROXY") or key == "PYTHONPATH":
                del os.environ[key]
        os.environ.update(TEMP=str(root), TMP=str(root), TMPDIR=str(root), PYTHONUTF8="1",
                          NO_PROXY="127.0.0.1,localhost", HF_HUB_OFFLINE="1", CUDA_VISIBLE_DEVICES="-1",
                          HF_HOME=str(root / "hf"), TORCH_HOME=str(root / "torch"),
                          OMP_NUM_THREADS="1", MKL_NUM_THREADS="1")
        # 提前拒绝过期测试程序，避免启动服务后才发现过滤器没有命中。
        listing = subprocess.check_output([exe, "--ignored", "--list"], cwd=root, timeout=20,
                                          encoding="utf8").splitlines()
        missing = [name for name, module in CASES.items() if f"{module}::{name}: test" not in listing]
        if missing:
            parser.error("测试程序缺少所需的条件测试 " + ", ".join(missing))
        with backend(root, args.no_wmi) as (account, verify):
            exercise(root, exe, account, verify)
    print(f"media_history passed={len(CASES)} jobs=7 backend=stopped temp=removed", flush=True)


if __name__ == "__main__":
    main()
