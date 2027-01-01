"""以真实上游节点运行一条合成音效时间线。只使用显式提供的本地权重。

独立 CPU/GPU 后端监听 127.0.0.1:18225。默认只加载固定版本的标准插件和仓库兼容包。
指定本地副本时才读取工作流，并增加固定版本的 VHS。缺失依赖或模型即失败，不注册替身，也不会请求下载权重。
"""
import argparse
from array import array
from fractions import Fraction
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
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


# 仅保留已核对副本的时间边界，绝不拼接原始文本。九个分块独立列出，
# 防止重复使用兼容节点的分段算法而掩盖越界、重叠或少一帧。
MINUTE_CUES = (0, 12, 28, 42, 52, 60)
MINUTE_BLOCKS = (0, 6, 12, 20, 28, 35, 42, 47, 52, 60)
MINUTE_EFFECTS = ("quiet footsteps crossing a gravel path", "wind rustling dry autumn leaves",
                  "light rain tapping on a window", "waves rolling onto a pebble beach",
                  "a small stream flowing over rocks")


def minute_timeline(original):
    """仅验证本机原始时间线中的数值。通过后直接返回内置合成样例。"""
    if not isinstance(original, str):
        raise ValueError("一分钟测试需要文字时间线")
    ranges = []
    for line in original.splitlines():
        if re.match(r"^\s*[+.\d-]", line) and ":" in line:
            pair = re.match(r"^\s*(\d+(?:\.\d+)?)\s*-\s*(\d+(?:\.\d+)?)\s*:", line)
            if not pair:
                raise ValueError("时间线边界格式无法确认，未提交")
            ranges.append(tuple(Fraction(v) for v in pair.groups()))
    expected = list(zip(MINUTE_CUES, MINUTE_CUES[1:]))
    if ranges != expected:
        raise ValueError("时间线与核对过的一分钟五段样例不符，未提交")
    return "\n".join(f"{a}-{b}: {effect}" for (a, b), effect in zip(expected, MINUTE_EFFECTS, strict=True))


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
    config = source(args.vocoder_config or models / CONFIG, args.fetch_code,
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
    if args.workflow:
        stage_vhs(plugins, args.vhs_exact)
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
                    f"testsrc2=size=128x128:rate=25:duration={60 if args.minute else 2}", "-c:v", "libx264",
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


VHS = "ComfyUI-VideoHelperSuite"
# stage_vhs.py 固定版本的后端文件。只在需要原有视频连线时引入，不加载 Web 脚本。
VHS_HASH = "87f7e3e56ed25d761426969d6a9f50079606779decdaa9af4438c30f320e85b9"


def stage_vhs(plugins, exact=False):
    """核对文件名和内容，防止从测试环境复制额外节点、缓存和本地改动。"""
    root = SERVICE.parent / "custom_nodes" / VHS
    files = {}
    for path in root.rglob("*"):
        rel = path.relative_to(root)
        if path.suffix in (".py", ".json") and (rel.parts[0] in ("videohelpersuite", "video_formats")
                                                or rel.as_posix() == "__init__.py"):
            files[rel.as_posix()] = path.read_bytes()
    directory = b"".join(k.encode() + b"\0" + hashlib.sha256(files[k]).digest() for k in sorted(files))
    if hashlib.sha256(directory).hexdigest() != VHS_HASH:
        raise RuntimeError("请先用 scripts/compat/stage_vhs.py 准备未修改的 VHS 测试包")
    if exact:
        from vhs_exact import transform
        files = transform(files)
        print("vhs_exact enabled=1 isolated=1", flush=True)
    for name, data in files.items():
        path = plugins / VHS / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


def export_local(work, exe, workflow, definitions):
    """用当前隔离服务的声明导出，保留全部节点元数据，仅用于本机比较。"""
    # 原图引用的原片并不在隔离服务中。只导出，不要求当前服务能打开原片。
    # 捕获并丢弃程序诊断，以免原片路径、提示词或节点标题被写进公开日志。
    exported = work / "api.json"
    result = subprocess.run([exe, workflow, "--catalog", definitions, "--export-api", exported],
                            timeout=45, cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        if result.returncode:
            raise RuntimeError("本地导出失败，请核对时间线与节点目录")
        return json.loads(exported.read_bytes())
    finally:
        exported.unlink(missing_ok=True)


def workflow_graph(work, exe, workflow, catalog, precision, minute=False, compare=None):
    """先逐项核对原图与副本，再用合成参数替换所有个人内容。绝不提交第二张图。"""
    definitions = work / "object_info.json"
    definitions.write_text(json.dumps(catalog), "utf8")
    raw = export_local(work, exe, workflow, definitions)
    if compare is not None:
        # 对比必须发生在清理元数据、替换时间线和种子之前。排序仅消除映射键顺序，
        # 保留列表、字符串空白、数值类型等差异，失败时不打印带私人内容的 diff。
        other = export_local(work, exe, compare, definitions)
        if json.dumps(raw, sort_keys=True) != json.dumps(other, sort_keys=True):
            raise ValueError("原件与对照图执行参数或元数据不一致，未提交")
        print(f"mmaudio_graph nodes={len(raw)} before_redaction=identical", flush=True)
    # 丢弃 _meta。按类别和实际连线辨别两个 PreviewAny，不依赖用户图的编号及数组顺序。
    prompt = {i: {"class_type": node["class_type"], "inputs": node["inputs"]} for i, node in raw.items()}
    if len(prompt) != 11 or not all(i.isascii() and i.isdecimal() for i in prompt):
        raise ValueError("只支持包含 11 个 API 节点的时间线工作流")

    def one(kind, source=None):
        matches = [i for i, n in prompt.items() if n["class_type"] == kind
                   and (source is None or n["inputs"].get("source") == source)]
        if len(matches) != 1:
            raise ValueError(f"找不到唯一的 {kind} 或其输入连线已变化")
        return matches[0]

    load = one("VHS_LoadVideo")
    fps = one("VHS_VideoInfoLoaded")
    size = one("GetImageSize")
    model = one("MMAudioModelLoader")
    features = one("MMAudioFeatureUtilsLoader")
    sampler = one("MMAudioTimelineSampler")
    audio = one("SaveAudio")
    combine = one("VHS_VideoCombine")
    mux = one("MMAudioMuxToSource")
    report = one("PreviewAny", [sampler, 1])
    preview = one("PreviewAny", [mux, 0])

    # 这些字段允许使用任意原始值，但不允许缺失或改成连线。后端绝不接收原有路径、
    # 提示词、种子或额外输入。其余每个值及边均与固定的测试合同逐项比较。
    base = graph(precision)
    if minute:
        base["5"]["inputs"]["timeline"] = minute_timeline(prompt[sampler]["inputs"].get("timeline"))
    replacements = {
        load: {"video": "test.mp4"},
        model: {"base_precision": precision},
        features: {"precision": precision},
        sampler: {k: base["5"]["inputs"][k] for k in ("timeline", "seed", "steps")},
        audio: {"filename_prefix": "sample"},
        combine: {"filename_prefix": "combined"},
        mux: {"source_video": "test.mp4", "output_name": "sample"},
    }
    for i, fields in replacements.items():
        inputs = prompt[i]["inputs"]
        if any(type(inputs.get(k)) is not type(v) for k, v in fields.items()):
            raise ValueError("时间线的输入文件、采样或输出字段格式不符")
        inputs.update(fields)

    expected = {
        load: {"video": "test.mp4", "force_rate": 25, "custom_width": 320, "custom_height": 480,
               "frame_load_cap": 0, "skip_first_frames": 0, "select_every_nth": 1, "format": "AnimateDiff"},
        fps: {"video_info": [load, 3]},
        size: {"image": [load, 0]},
        model: base["3"]["inputs"],
        features: base["4"]["inputs"],
        sampler: {**base["5"]["inputs"], "mmaudio_model": [model, 0], "feature_utils": [features, 0],
                  "images": [load, 0], "fps": [fps, 0]},
        audio: {**base["6"]["inputs"], "audio": [sampler, 0]},
        combine: {"images": [load, 0], "audio": [sampler, 0], "frame_rate": [fps, 0], "loop_count": 0,
                  "filename_prefix": "combined", "format": "video/h264-mp4", "pix_fmt": "yuv420p", "crf": 19,
                  "save_metadata": True, "trim_to_audio": False, "pingpong": False, "save_output": False},
        mux: {**base["8"]["inputs"], "audio": [sampler, 0]},
        report: {"source": [sampler, 1]},
        preview: {"source": [mux, 0]},
    }
    for i, fields in expected.items():
        if prompt[i]["inputs"] != fields:
            raise ValueError(f"{prompt[i]['class_type']} 的参数或连线与预期不符，未提交")
    roots = {i for i, node in prompt.items() if catalog[node["class_type"]]["output_node"]}
    if roots != {audio, combine, mux, report, preview}:
        raise RuntimeError("时间线工作流需要 5 个输出节点")
    return prompt, (audio, combine, mux, report, preview)


def timed_audio(path):
    """用轨道时间基核实无损输出总长，再导出单声道 PCM 检查实际内容。"""
    stream, = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_streams", "-of", "json", path
    ], timeout=30))["streams"]
    if stream["codec_name"] != "flac" or stream["sample_rate"] != "44100":
        raise ValueError("SaveAudio 的编码或采样率不符")
    return int(stream["duration_ts"]) * Fraction(stream["time_base"])


def decode_audio(path):
    pcm = subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-i", str(path),
                                   "-map", "0:a:0", "-f", "f32le", "-ac", "1", "-"], timeout=30)
    return array("f", pcm)


def minute_tracks(path, reference, video, sound, preview, *, exact=False):
    """按原生轨道时间基计算尾差。单独核对两个有损音轨在九个时间窗的内容。"""
    import numpy as np

    # 总帧数与平均帧率相同，仍可能存在重复时间戳或缺帧。按显示序逐帧核对。
    frames = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pts",
        "-of", "json", path
    ], timeout=30))["frames"]
    unit = Fraction(video["time_base"])
    if len(frames) != 1500 or any(int(f["pts"]) * unit * 25 != i for i, f in enumerate(frames)):
        raise ValueError("一分钟视频的逐帧显示时间不符")
    if sound["channels"] != 1:
        raise ValueError("一分钟音效应保留单声道")
    if any(int(stream["start_pts"]) != 0 for stream in (video, sound)):
        raise ValueError("视频或声音未从零开始")
    if int(video["duration_ts"]) * Fraction(video["time_base"]) != 60:
        raise ValueError("视频实际时长不等于 60 秒")
    ticks = int(sound["duration_ts"]) * Fraction(sound["time_base"]) * 44100
    delta = ticks - len(reference)
    # 仅原版 VHS 对照组允许 -shortest 截尾，修复后的预览和正式成片必须逐点等长。
    if delta.denominator != 1 or not (-1023 if preview and not exact else 0) <= delta <= 0:
        raise ValueError(f"音轨长度误差超出允许范围，偏差 {delta} 个采样点")
    decoded = decode_audio(path)
    if not 0 <= len(decoded) - ticks < 1024 or not all(map(math.isfinite, decoded)):
        raise ValueError("AAC 解码长度或末帧填充不符")
    scores = []
    for a, b in zip(MINUTE_BLOCKS, MINUTE_BLOCKS[1:]):
        # 按绝对采样点比较。不能仅凭非静音就接受复制错段或整体移位的音轨。
        first, last = a * 44100, min(b * 44100, int(ticks))
        x, y = reference[first:last], decoded[first:last]
        energy = math.sqrt(sum(v*v for v in x) * sum(v*v for v in y))
        if not energy:
            raise ValueError("AAC 或无损参考分块静音")
        scores.append(sum(i*j for i, j in zip(x, y, strict=True)) / energy)
    # 仅检测原始切点附近的偏移，绝不用找到的峰位修正样本。每个窗口两侧各取
    # 100 ms，覆盖一个 AAC 帧的错位范围，按各候选窗口的实际能量归一化。
    x, y = (np.asarray(a, dtype=np.float64) for a in (reference, decoded))
    seams = []
    for cut in MINUTE_BLOCKS[1:-1]:
        at = cut * 44100
        ref = x[at - 4410:at + 4410]
        area = y[at - 4410 - 1024:at + 4410 + 1024]
        energy = np.concatenate(([0.], np.cumsum(area * area)))
        denom = np.sqrt((ref @ ref) * (energy[len(ref):] - energy[:-len(ref)]))
        if not np.all(denom > 0):
            raise ValueError(f"{cut} 秒切点附近静音")
        corr = np.correlate(area, ref, mode="valid") / denom
        lag = int(corr.argmax()) - 1024
        if lag or corr[1024] < .5:
            raise ValueError(f"{cut} 秒切点偏移 {lag} 点，零偏移相关度 {corr[1024]}")
        seams.append(corr[1024])
    branch = "vhs" if preview else "mux"
    print(f"mmaudio_track path={branch} start_pts=0 video_s=60 audio_delta_samples={delta} "
          f"chunks={len(scores)} min_similarity={min(scores):.5f} pts=1500 "
          f"seams={len(seams)} lag=0 min_seam={min(seams):.5f}", flush=True)
    if min(scores) < .5:
        raise ValueError("AAC 与 FLAC 对应时窗的波形相关程度过低")


def check_vhs(outputs, ids, work, account, movie, reference, seconds, *, exact=False):
    """VHS 用缩放后的帧重新编码，兼容混流则复用源视频。两条通路应分别在历史中出现。"""
    audio, combine, _, _, preview = ids
    if (outputs[preview]["text"] != [str(movie)] or not outputs[audio]["audio"]
            or len(outputs[combine]["gifs"]) != 1):
        raise ValueError("成片路径、音频或 VHS 预览缺失")
    entry, = outputs[combine]["gifs"]
    if entry["type"] != "temp" or entry["subfolder"] or entry["format"] != "video/h264-mp4":
        raise ValueError("VHS 未发布临时 MP4 预览")
    query = urlencode({k: entry[k] for k in ("filename", "subfolder", "type")})
    with urlopen(Request(URL + "/view?" + query, headers={"Comfy-User": account}), timeout=30) as response:
        downloaded = work / "preview.mp4"
        downloaded.write_bytes(response.read())
    for path, size in ((downloaded, (320, 480)), (movie, (128, 128))):
        streams = json.loads(subprocess.check_output([
            "ffprobe", "-v", "error", "-count_frames", "-show_streams", "-of", "json", path
        ], timeout=30))["streams"]
        video, sound = streams
        if ((video["width"], video["height"]) != size or video["codec_name"] != "h264"
                or int(video["nb_read_frames"]) != seconds * 25 or video["avg_frame_rate"] != "25/1"
                or sound["codec_name"] != "aac" or sound["sample_rate"] != "44100"
                or abs(float(sound["duration"]) - seconds) > .1):
            raise ValueError("VHS 或混流输出的分辨率、帧数或音频格式不符")
        if seconds == 60:
            minute_tracks(path, reference, video, sound, path == downloaded, exact=exact)
        elif exact and int(sound["duration_ts"]) * Fraction(sound["time_base"]) * 44100 != len(reference):
            raise ValueError("短片音轨时长未保留完整样本")
    if seconds == 60:
        # 另一条 VHS 分支对图像做缩放和重编码，只对兼容混流分支核对压缩包。
        def digest(path):
            return subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-i", path, "-map", "0:v:0",
                                            "-c", "copy", "-f", "hash", "-hash", "sha256", "-"], timeout=30)
        if digest(work / "input/test.mp4") != digest(movie):
            raise ValueError("混流改写了源视频码流")
        print("mmaudio_minute cues=5 video_packets=match")
    print(f"mmaudio_workflow exported=11 roots=5 history=5 vhs=320x480 mux=128x128 frames={seconds*25} aac=44100")


def execute(work, account, server, precision, args):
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
    ids = None
    if args.workflow:
        for name in ("VHS_LoadVideo", "VHS_VideoInfoLoaded", "VHS_VideoCombine"):
            if catalog.get(name, {}).get("python_module") != f"custom_nodes.{VHS}":
                raise RuntimeError(f"未载入原版 {name}，请检查 VHS 依赖")
        prompt, ids = workflow_graph(work, args.exe, args.workflow, catalog, precision, args.minute,
                                     args.compare_workflow)
        _, _, mux, report, _ = ids
    else:
        prompt = graph(precision)
        mux, report = "8", "7"
    ticket = api("/prompt", {"prompt": prompt})
    key = ticket["prompt_id"]
    print(f"mmaudio_real plugin={REV[:7]} precision={precision} queued=1", flush=True)
    deadline = time.monotonic() + (2400 if args.minute else 900)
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
    info = json.loads(outputs[report]["text"][0])
    bounds = MINUTE_BLOCKS if args.minute else (0, 1, 2)
    seconds = bounds[-1]
    frames = [[a*25, b*25] for a, b in zip(bounds, bounds[1:])]
    if info != {"fps": 25., "frames": frames, "sample_rate": 44100, "samples": seconds * 44100}:
        raise ValueError("分块边界、采样率或总采样数与合成片不符")

    # 直接读取原生 SaveAudio 的无损导出。逐块确认非静音和样本数，不为特定显卡锁定波形。
    flac, = (work / "output").glob("sample*.flac")
    samples = decode_audio(flac)
    if (len(samples) != seconds * 44100 or not all(map(math.isfinite, samples))
            or any(not any(samples[a*44100:b*44100]) for a, b in zip(bounds, bounds[1:]))):
        raise ValueError("实际导出的音轨时长异常、为空或含无效样本")
    if args.minute and timed_audio(flac) != seconds:
        raise ValueError("SaveAudio 导出的 FLAC 轨道时长不符")
    item, = outputs[mux]["gifs"]
    path = Path(item["filename"])
    if (item["type"] != "output" or item["subfolder"] or path.name != str(path)
            or path.suffix != ".mp4" or "fullpath" in item):
        raise ValueError("混流输出没有发布为相对路径")
    query = urlencode({k: item[k] for k in ("filename", "subfolder", "type")})
    with urlopen(Request(URL + "/view?" + query, headers={"Comfy-User": account}), timeout=30) as response:
        if response.read() != (work / "output" / path).read_bytes():
            raise ValueError("历史查看器下载的成片与实际输出不一致")
    if ids:
        if set(ids) != set(outputs):
            raise ValueError("时间线历史的输出节点集合不符")
        check_vhs(outputs, ids, work, account, work / "output" / path, samples, seconds, exact=args.vhs_exact)
    if args.export_minute:
        # 只发布已核对的合成媒体。VHS 写入的执行参数来自脱敏后重新构建的请求。
        # 复测时严禁覆盖已有输出，目录不包含任何服务日志、配置或原工作流。
        args.export_minute.mkdir()
        for filename, src in (("mux.mp4", work / "output" / path),
                              ("vhs.mp4", work / "preview.mp4"), ("reference.flac", flac)):
            with (args.export_minute / filename).open("xb") as out:
                out.write(src.read_bytes())
    print(f"mmaudio_real calls={len(frames)} steps=2 frames={seconds*25} rate=44100 samples={len(samples)} "
          f"non_silent={len(frames)} preview=verified")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--models", type=Path, required=True, help="本地受信任的 MMAudio 权重目录")
    parser.add_argument("--plugin-zip", type=Path, help="固定提交的官方 ZIP")
    parser.add_argument("--vocoder-config", type=Path, help="单独存放的官方 BigVGAN 配置，校验固定摘要")
    parser.add_argument("--workflow", type=Path, help="本地 MMAudio 时间线原件或副本，启用脱敏的 VHS 全图验证")
    parser.add_argument("--compare-workflow", type=Path, help="在脱敏前比对另一份工作流，导出图不一致时停止")
    parser.add_argument("--vhs-exact", action="store_true", help="在本次隔离服务中应用 VHS 逐采样点混流，要求音轨等长")
    parser.add_argument("--minute", action="store_true", help="核对五段时间边界并测试一分钟合成片，需指定 --workflow")
    parser.add_argument("--temp-root", type=Path, default=ROOT / "target", help="本次独立服务使用的临时父目录")
    parser.add_argument("--exe", type=Path, help="用于导出副本 API 的 Better-CUI 可执行文件")
    parser.add_argument("--fetch-code", action="store_true", help="允许下载插件源码与缺少的配置")
    parser.add_argument("--cpu", action="store_true", help="使用 CPU 和 fp32，默认 CUDA 和 fp16")
    parser.add_argument("--no-wmi", action="store_true", help="Windows 机器信息查询阻塞时使用 Python 的后备查询")
    parser.add_argument("--export-minute", type=Path, help="将核验后的两份合成成片和 FLAC 导出至新目录")
    args = parser.parse_args()
    if args.export_minute and (not args.minute or args.export_minute.exists()):
        parser.error("--export-minute 仅支持 --minute 且需要指定不存在的新目录")
    if args.vhs_exact and not args.workflow:
        parser.error("--vhs-exact 需要 --workflow")
    if args.minute and not args.workflow:
        parser.error("--minute 需同时提供 --workflow 和 --exe")
    if bool(args.workflow) != bool(args.exe):
        parser.error("--workflow 与 --exe 需同时指定")
    if args.compare_workflow:
        if not args.workflow:
            parser.error("--compare-workflow 需要 --workflow")
        args.compare_workflow = args.compare_workflow.resolve(strict=True)
        if args.compare_workflow.samefile(args.workflow):
            parser.error("对照文件与输入文件相同")
    if args.workflow:
        args.workflow = args.workflow.resolve(strict=True)
        args.exe = args.exe.resolve(strict=True)
    if not SERVICE.is_file():
        raise FileNotFoundError("请准备项目隔离 ComfyUI")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", PORT))

    with TemporaryDirectory(prefix="mmaudio-real-", dir=args.temp_root.resolve(strict=True)) as temp:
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
        if args.workflow:
            cmd.append(VHS)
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
                execute(work, account, server, "fp32" if args.cpu else "fp16", args)
            finally:
                server.terminate()
                try:
                    server.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()


if __name__ == "__main__":
    main()
