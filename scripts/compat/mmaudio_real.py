"""以真实上游节点运行一条合成音效时间线。只使用显式提供的本地权重。

独立 CPU/GPU 后端监听 127.0.0.1:18225。只允许固定版本的标准插件和仓库兼容包，
不读取用户工作流。缺失依赖或模型即失败，不注册替身，也不会请求下载权重。
"""
import argparse
from array import array
import hashlib
import io
import json
import math
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode
from urllib.request import Request, urlopen
from uuid import uuid4
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2]
SERVICE = ROOT / "target/comfy-test/main.py"
PORT = 18225
URL = f"http://127.0.0.1:{PORT}"
REV = "841b307095f3cdc448d940a5787bc36706e49f1d"
ZIP_HASH = "4258f395c66dc417b8fe58c35824b7102b944a1a1243ec7f30e9aec9d61d2d9c"
CONFIG_HASH = "65b7f487bfaf15256056a75f6667ef5f640214c981922a111927873705ea4ddb"
BIGVGAN = Path("nvidia/bigvgan_v2_44khz_128band_512x")
VOCODER = BIGVGAN / "bigvgan_generator.pt"
CONFIG = BIGVGAN / "config.json"
MODEL = "mmaudio_small_44k.pth"
VAE = "mmaudio_vae_44k_fp16.safetensors"
SYNC = "mmaudio_synchformer_fp16.safetensors"
CLIP = "apple_DFN5B-CLIP-ViT-H-14-384_fp16.safetensors"


def source(path, fetch, url, digest):
    """仅在显式允许时下载固定来源的小文件，校验完整摘要后再解压或加载。"""
    if path is not None and path.is_file():
        data = path.read_bytes()
    elif fetch:
        with urlopen(url, timeout=45) as response:
            data = response.read(2 << 20)
    else:
        raise RuntimeError("缺少上游插件 ZIP 或 NVIDIA 配置，请提供本地文件或指定 --fetch-code")
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError("插件 ZIP 或声码器配置与固定版本不一致")
    return data


def stage(work, args):
    models = args.models.resolve(strict=True)
    for name in (MODEL, VAE, SYNC, CLIP, VOCODER):
        if not (models / name).is_file():
            raise FileNotFoundError(f"缺少本地权重 {name}")
    archive = source(args.plugin_zip, args.fetch_code,
                     f"https://codeload.github.com/kijai/ComfyUI-MMAudio/zip/{REV}", ZIP_HASH)
    config = source(models / CONFIG, args.fetch_code,
                    f"https://huggingface.co/{BIGVGAN.as_posix()}/resolve/main/config.json", CONFIG_HASH)
    plugins = work / "custom_nodes"
    with ZipFile(io.BytesIO(archive)) as bundle:
        for entry in bundle.namelist():
            tail = Path(entry).relative_to(f"ComfyUI-MMAudio-{REV}")
            if tail.is_absolute() or ".." in tail.parts:
                raise ValueError("压缩包包含非法路径")
            # 保留原包中的 MotionFormer YAML，否则同步器会在启动时再请求远端配置。
            if tail.suffix not in (".py", ".json", ".yaml"):
                continue
            target = plugins / "mma_upstream" / tail
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(bundle.read(entry))
    local = plugins / "better_cui_compat"
    local.mkdir()
    for name in ("__init__.py", "mmaudio.py", "h3.py", "story.py"):
        shutil.copyfile(ROOT / "integrations/better_cui_compat" / name, local / name)

    # 标准插件在第一个 mmaudio 搜索目录寻找声码器。临时副本带完整配置，
    # 防止初始化过程尝试联网补齐文件或将配置写回原始模型库。
    isolated = work / "models/mmaudio"
    (isolated / BIGVGAN).mkdir(parents=True)
    (isolated / CONFIG).write_bytes(config)
    shutil.copyfile(models / VOCODER, isolated / VOCODER)
    if "\n" in str(models) or "\r" in str(models):
        raise ValueError("模型目录不能包含换行")
    config = {"test": {"mmaudio": f"{isolated}\n{models}"}}
    (work / "paths.yaml").write_text(json.dumps(config), "utf-8")
    for name in ("input", "output", "user", "tmp"):
        (work / name).mkdir()
    account = "mma_" + uuid4().hex
    (work / "user/users.json").write_text(json.dumps({account: "MMAudio"}), "utf-8")
    (work / "user" / account).mkdir()
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-n", "-f", "lavfi", "-i",
                    "testsrc2=size=128x128:rate=25:duration=2", "-c:v", "libx264",
                    "-threads", "2", "-pix_fmt", "yuv420p", str(work / "input/test.mp4")],
                   check=True, timeout=60)
    return account


def graph(precision):
    # 原版解码节点同时提供图像与帧率，两段提示词驱动两次真实标准采样。
    return {
        "1": {"class_type": "LoadVideo", "inputs": {"file": "test.mp4"}},
        "2": {"class_type": "GetVideoComponents", "inputs": {"video": ["1", 0]}},
        "3": {"class_type": "MMAudioModelLoader",
              "inputs": {"mmaudio_model": MODEL, "base_precision": precision}},
        "4": {"class_type": "MMAudioFeatureUtilsLoader", "inputs": {
            "vae_model": VAE, "synchformer_model": SYNC, "clip_model": CLIP,
            "mode": "44k", "precision": precision}},
        "5": {"class_type": "MMAudioTimelineSampler", "inputs": {
            "mmaudio_model": ["3", 0], "feature_utils": ["4", 0], "images": ["2", 0],
            "fps": ["2", 2], "seed": 42, "steps": 2, "cfg": 4.5,
            "timeline": "0-1: one quiet wooden tap\n1-2: a short gust of wind"}},
        "6": {"class_type": "SaveAudio", "inputs": {"audio": ["5", 0], "filename_prefix": "sample"}},
        "7": {"class_type": "PreviewAny", "inputs": {"source": ["5", 1]}},
        "8": {"class_type": "MMAudioMuxToSource", "inputs": {
            "audio": ["5", 0], "source_video": "test.mp4", "output_name": "sample",
            "audio_bitrate": "192k"}},
    }


def execute(work, account, server, precision):
    def api(route, body=None):
        query = Request(URL + route, None if body is None else json.dumps(body).encode(),
                        headers={"Content-Type": "application/json", "Comfy-User": account})
        with urlopen(query, timeout=30) as response:
            return json.load(response)

    deadline = time.monotonic() + 240
    while time.monotonic() < deadline:
        if server.poll() is not None:
            raise RuntimeError("隔离后端启动失败，请检查 ComfyUI 环境和依赖")
        try:
            users = api("/users")["users"]
        except OSError:
            time.sleep(.5)
            continue
        if account not in users:
            raise RuntimeError("响应不属于本轮隔离服务，终止测试")
        break
    else:
        raise TimeoutError("隔离后端启动超时")

    catalog = api("/object_info")
    for name in ("MMAudioModelLoader", "MMAudioFeatureUtilsLoader", "MMAudioSampler"):
        if catalog.get(name, {}).get("python_module") != "custom_nodes.mma_upstream":
            raise RuntimeError(f"未载入原版 {name}，请检查插件依赖")
    if not catalog["MMAudioMuxToSource"]["output_node"]:
        raise RuntimeError("未加载兼容混流输出节点")
    ticket = api("/prompt", {"prompt": graph(precision)})
    key = ticket["prompt_id"]
    print(f"mmaudio_real plugin={REV[:7]} precision={precision} queued=1", flush=True)
    deadline = time.monotonic() + 900
    while time.monotonic() < deadline:
        if server.poll() is not None:
            raise RuntimeError("后端意外退出，请检查可用内存和模型版本")
        job = api("/history/" + key).get(key)
        if job is not None:
            break
        time.sleep(.4)
    else:
        raise TimeoutError("等待 MMAudio 推理超时")
    if not job["status"]["completed"]:
        for kind, error in job["status"]["messages"]:
            if kind == "execution_error":
                raise RuntimeError(f"节点 {error['node_id']} 推理失败，{error['exception_type']}")
        raise RuntimeError("隔离推理未完成")
    outputs = job["outputs"]
    info = json.loads(outputs["7"]["text"][0])
    if info != {"fps": 25., "frames": [[0, 25], [25, 50]], "sample_rate": 44100, "samples": 88200}:
        raise ValueError("分块边界、采样率或总采样数与两秒输入不符")

    # 直接读取原生 SaveAudio 的无损导出。逐段确认非静音和样本数，不为特定显卡锁定波形。
    flac, = (work / "output").glob("sample*.flac")
    pcm = subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-i", str(flac),
                                   "-f", "f32le", "-ac", "1", "-"], timeout=30)
    samples = array("f", pcm)
    if (len(samples) != 88200 or not all(map(math.isfinite, samples))
            or not any(samples[:44100]) or not any(samples[44100:])):
        raise ValueError("实际导出的音轨时长异常、为空或含无效样本")
    item, = outputs["8"]["gifs"]
    path = Path(item["filename"])
    if (item["type"] != "output" or item["subfolder"] or path.name != str(path)
            or path.suffix != ".mp4" or "fullpath" in item):
        raise ValueError("混流输出没有发布为相对路径")
    query = urlencode({k: item[k] for k in ("filename", "subfolder", "type")})
    with urlopen(Request(URL + "/view?" + query, headers={"Comfy-User": account}), timeout=30) as response:
        if response.read() != (work / "output" / path).read_bytes():
            raise ValueError("历史查看器下载的成片与实际输出不一致")
    print("mmaudio_real calls=2 steps=2 frames=50 rate=44100 samples=88200 "
          "non_silent=2 preview=verified")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--models", type=Path, required=True, help="本地受信任的 MMAudio 权重目录")
    parser.add_argument("--plugin-zip", type=Path, help="固定提交的官方 ZIP")
    parser.add_argument("--fetch-code", action="store_true", help="允许下载插件源码与缺少的配置")
    parser.add_argument("--cpu", action="store_true", help="使用 CPU 和 fp32，默认 CUDA 和 fp16")
    parser.add_argument("--no-wmi", action="store_true", help="Windows 机器信息查询阻塞时使用 Python 的后备查询")
    args = parser.parse_args()
    if not SERVICE.is_file():
        raise FileNotFoundError("请准备项目隔离 ComfyUI")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", PORT))

    with TemporaryDirectory(prefix="mmaudio-real-", dir=ROOT / "target") as temp:
        work = Path(temp)
        account = stage(work, args)
        # Windows 的虚拟环境启动器会再派生一个 Python。直接持有真实后端进程，
        # 避免 finally 只终止启动器，留下占用显存和临时文件的服务。
        python = [sys._base_executable if os.name == "nt" else sys.executable, "-B", "-s"]
        if args.no_wmi:
            # 只在本次后端进程中使用 platform 的无 WMI 分支，不操作 Windows 服务。
            python += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                       "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
        cmd = [*python, str(SERVICE), "--base-directory", str(work), "--offline", "--disable-dynamic-vram",
               "--listen", "127.0.0.1", "--port", str(PORT), "--disable-auto-launch",
               "--multi-user", "--database-url", "sqlite:///:memory:",
               "--user-directory", str(work / "user"), "--temp-directory", str(work / "tmp"),
               "--extra-model-paths-config", str(work / "paths.yaml"),
               "--disable-all-custom-nodes", "--whitelist-custom-nodes", "mma_upstream", "better_cui_compat"]
        if args.cpu:
            cmd.append("--cpu")
        env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1", "HF_HUB_OFFLINE": "1",
               "TRANSFORMERS_OFFLINE": "1", "TORCH_FORCE_WEIGHTS_ONLY_LOAD": "1",
               "HF_HOME": str(work / "hf"), "TORCH_HOME": str(work / "torch"),
               "NUMBA_DISABLE_JIT": "1", "TEMP": str(work / "tmp"), "TMP": str(work / "tmp")}
        if os.name == "nt":
            libs = [env.get("PYTHONPATH", ""), str(Path(sys.prefix) / "Lib/site-packages")]
            env["PYTHONPATH"] = os.pathsep.join(filter(None, libs))
        with (work / "log").open("xb") as log:
            server = subprocess.Popen(cmd, cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                                      stdout=log, stderr=subprocess.STDOUT,
                                      creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            try:
                execute(work, account, server, "fp32" if args.cpu else "fp16")
            finally:
                server.terminate()
                try:
                    server.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()


if __name__ == "__main__":
    main()
