"""原版导演双段随机 H3 → ComfyUI 的 CreateVideo 和 SaveVideo → Rust 清单与兼容拼接。

CPU 单线程采样。所有媒体都来自本轮的随机小网络，不读素材、权重或用户图，不播放。
仅 --fetch-code 允许下载一个固定源码包，校验完整摘要后才落盘或导入。
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode
from urllib.request import urlopen

import h3_director_tiny as h3
import media_history_suite as suite
import stage_director
from audio_workflow import request

WORK = suite.ROOT / "target/parity-0101/h3-render"
SEGMENT = 52000
RATE = 32000


def verify_source(fetch):
    """已有归档也要复核，不使用其他版本或自动退回模拟导演。"""
    stage_director.ROOT = WORK
    archive = WORK / "director.zip"
    if archive.is_file():
        data = archive.read_bytes()
    elif fetch:
        url = f"https://codeload.github.com/AIMixer/ComfyUI_MiniMaxH3_Director/zip/{stage_director.REV}"
        with urlopen(url, timeout=45) as response:
            data = response.read(4 << 20)
    else:
        raise FileNotFoundError("请准备固定版本的 director.zip，或明确选择 --fetch-code")
    if hashlib.sha256(data).hexdigest() != stage_director.SHA:
        raise ValueError("导演源码摘要不符")
    if not archive.exists():
        with archive.open("xb") as f:
            f.write(data)


def generate(root, no_wmi):
    """原样复用 image_timeline 的全部断言，在导演返回处取最终画面和归一化波形。"""
    if os.name == "nt" and no_wmi:
        sys.modules["_wmi"] = None
    work = root / "director"
    work.mkdir()
    sys.path.insert(0, str(h3.COMFY))
    sys.argv = [sys.argv[0], "--cpu", "--offline", "--disable-dynamic-vram",
                "--use-pytorch-cross-attention", "--base-directory", str(work)]
    import comfy.options
    comfy.options.enable_args_parsing()
    import torch
    torch.set_num_threads(1)
    torch.set_num_interop_threads(1)
    import comfy.model_management
    import comfy.model_patcher
    import comfy.utils
    from comfy.ldm.minimax import model as native
    from comfy_extras.nodes_minimax_h3 import EmptyMiniMaxH3LatentAV
    import numpy as np

    assert comfy.model_management.cpu_mode() and Path(native.__file__).resolve() == h3.SOURCE.resolve()
    comfy.utils.PROGRESS_BAR_ENABLED = False
    _, _, director = h3.director_modules(work, False)

    class Capture:
        def execute(self, **kwargs):
            self.result = director().execute(**kwargs)
            return self.result

    capture = Capture()
    with torch.inference_mode():
        model = h3.tiny_model(torch, text_dim=128)
        clip = h3.tiny_clip(torch)
        # decode 构造并检查两个缩小的 H3 VAE。首个空潜空间经官方四步链采样，
        # 仅用于解码器自检。这里没有 Loop 案例，无需导入额外的 Loop 插件。
        empty = EmptyMiniMaxH3LatentAV.execute(64, 64, 39).args[0]
        cond = clip.encode_from_tokens_scheduled(clip.tokenize("天空"))
        warmup = h3.explicit_nodes(model, empty, cond, [], 1., 71, "euler")
        va, aa = h3.decode(torch, None, (), warmup)
        h3.image_timeline(torch, model, va, aa, lambda: capture, clip)
        frames, sounds = capture.result[:2]
        pixels, wave = frames[0], sounds[0]["waveform"]
        for part in (pixels, wave):
            assert part.device.type == "cpu" and part.isfinite().all() and part.std() > 0
        assert not torch.equal(pixels[:39], pixels[39:])
        assert not torch.equal(wave[..., :SEGMENT], wave[..., SEGMENT:])
        # 只跨进程传递两组 float32 张量，不经图片、WAV 或媒体编码中转。
        np.savez(root / "pair.npz", frames=pixels.numpy(), wave=wave.numpy())
        comfy.model_management.unload_all_models()
    print(f"h3_source revision={stage_director.REV[:8]} cpu=true pretrained=false", flush=True)


def canvas_fixture(folder):
    """测试节点只对本轮内存张量切片。无任意路径输入，合并对照与分段来自同一份数据。"""
    (folder / "__init__.py").write_text('''from pathlib import Path
import numpy as np
import torch

class Pair:
    @classmethod
    def INPUT_TYPES(cls):
        return {"required": {"part": (["first", "second", "whole"],)}}

    RETURN_TYPES = ("IMAGE", "AUDIO")
    FUNCTION = "read"
    CATEGORY = "test"

    def read(self, part):
        begin, end = {"first": (0, 1), "second": (1, 2), "whole": (0, 2)}[part]
        path = Path(__file__).resolve().parents[3] / "pair.npz"
        with np.load(path, allow_pickle=False) as data:
            frames = torch.from_numpy(data["frames"][begin*39:end*39])
            wave = torch.from_numpy(data["wave"][..., begin*52000:end*52000]).contiguous()
        return frames, {"waveform": wave, "sample_rate": 32000}

NODE_CLASS_MAPPINGS = {"BetterH3Pair": Pair}
''', "utf8")


def submit(graph):
    job = request("/prompt", {"prompt": graph})["prompt_id"]
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        row = request("/history/" + job).get(job)
        if row is not None:
            assert row["status"]["status_str"] == "success", row["status"]
            assert row["prompt"][2] == graph
            return row["outputs"]
        time.sleep(.1)
    raise TimeoutError("H3 视频保存或拼接超时")


def save(root, export, exe, verify):
    """先用原生节点保存两段和连续参照，再用 Rust CLI 构建并导出单节点清单。"""
    verify()
    assert request("/history") == {}
    catalog = {}
    for kind in ("CreateVideo", "SaveVideo", "H3ConcatManifest"):
        meta = request("/object_info/" + kind)[kind]
        expected = "custom_nodes.better_cui_compat" if kind == "H3ConcatManifest" else "comfy_extras.nodes_video"
        assert meta["python_module"] == expected
        catalog[kind] = meta
    directory = (root / "stage/output").resolve()

    def collect(asset, name):
        path = (directory / asset["subfolder"] / asset["filename"]).resolve(strict=True)
        assert path.is_relative_to(directory) and path.suffix == ".mp4" and asset["type"] == "output"
        data = request("/view?" + urlencode(asset))
        assert data == path.read_bytes()
        (export / (name + ".mp4")).write_bytes(data)
        return path.relative_to(directory).as_posix()

    graph = {}
    parts = ("first", "second", "whole")
    for i, part in enumerate(parts):
        src, video, dest = [str(i * 3 + n) for n in (1, 2, 3)]
        graph[src] = {"class_type": "BetterH3Pair", "inputs": {"part": part}}
        graph[video] = {"class_type": "CreateVideo", "inputs": {
            "images": [src, 0], "fps": 24., "audio": [src, 1]}}
        graph[dest] = {"class_type": "SaveVideo", "inputs": {
            "video": [video, 0], "filename_prefix": "clips/" + part, "format": "mp4", "format.codec": "auto"}}
    outputs = submit(graph)
    paths = []
    for part, uid in zip(parts, ("3", "6", "9"), strict=True):
        asset, = outputs[uid]["images"]
        paths.append(collect(asset, part))
    verify()
    catalog_path = suite.write_json(root / "catalog.json", catalog)
    copy, api = root / "join.json", root / "prompt.json"
    subprocess.run([exe, "--join-clips", "--catalog", catalog_path, "--write-copy", copy, *paths[:2]],
                   cwd=root, check=True, timeout=40)
    subprocess.run([exe, copy, "--catalog", catalog_path, "--export-api", api],
                   cwd=root, check=True, timeout=40)
    graph = json.loads(api.read_bytes())
    assert list(graph) == ["1"] and graph["1"]["class_type"] == "H3ConcatManifest"
    values = graph["1"]["inputs"]
    assert json.loads(values["manifest_json"]) == {"segments": paths[:2]}
    assert values["delete_sources"] is False and values["verify"] is True
    assert values["skip_signature_check"] is False and "after" not in values
    joined, = submit(graph)["1"]["gifs"]
    collect(joined, "joined")
    assert len(request("/history")) == 2
    for name, path in zip(parts, paths, strict=True):
        assert (directory / path).read_bytes() == (export / (name + ".mp4")).read_bytes()
    print("h3_mux jobs=2 native=3 joined=1 sources=unchanged", flush=True)


def read_mp4(path, count):
    """从解码帧核对实际展示时间，同时保留完整解码波形观察末包填充。"""
    from fractions import Fraction
    import numpy as np

    meta = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-protocol_whitelist", "file", "-threads", "1",
        "-show_streams", "-show_frames", "-show_entries",
        "stream=codec_name,time_base,duration_ts,start_pts,sample_rate,channels:frame=media_type,best_effort_timestamp",
        "-of", "json", path], timeout=30))
    streams = {s["codec_name"]: s for s in meta["streams"]}
    assert set(streams) == {"h264", "aac"} and len(meta["streams"]) == 2
    video, audio = streams["h264"], streams["aac"]
    assert (audio["channels"], int(audio["sample_rate"])) == (2, RATE)
    assert video["start_pts"] == audio["start_pts"] == 0
    clock = Fraction(video["time_base"])
    points = [f["best_effort_timestamp"] * clock for f in meta["frames"] if f["media_type"] == "video"]
    assert points == [Fraction(i, 24) for i in range(count)]
    assert video["duration_ts"] * clock == Fraction(count, 24)
    samples = audio["duration_ts"] * Fraction(audio["time_base"]) * RATE

    def decode(*args):
        return subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-protocol_whitelist", "file",
                                        "-threads", "1", "-i", path, *args, "-"], timeout=30)

    pcm = np.frombuffer(decode("-map", "0:a:0", "-f", "f32le"), np.float32).reshape(-1, 2)
    raw = decode("-map", "0:v:0", "-vf", "extractplanes=y", "-fps_mode", "passthrough", "-f", "rawvideo")
    luma = np.frombuffer(raw, "u1").reshape(count, 64, 64).astype(np.float32)
    assert np.isfinite(pcm).all() and pcm.std() > 0 and samples <= len(pcm) < samples + 1024
    print(f"h3_file name={path.name} frames={count} declared_samples={samples} decoded_samples={len(pcm)}")
    return pcm, luma, samples


def alignment(source, decoded, start, expected):
    """双声道归一化互相关。按每个平移窗口的能量归一，避免仅凭音量判断接缝。"""
    import numpy as np
    from scipy.signal import correlate

    length, radius = 8192, 1024
    x = source[start:start + length].astype(np.float64)
    y = decoded[expected - radius:expected + length + radius].astype(np.float64)
    assert x.shape == (length, 2) and y.shape == (length + 2 * radius, 2)
    score = sum(correlate(y[:, i], x[:, i], mode="valid", method="fft") for i in range(2))
    energy = np.r_[0., (y * y).sum(axis=1).cumsum()]
    score /= np.sqrt((x * x).sum() * (energy[length:] - energy[:-length]))
    best = int(score.argmax())
    return best - radius, float(score[best])


def measure(root, export):
    """视频有两次有损压缩，要求逐帧最相似源位置不变。音频按原始 PCM 独立核对。"""
    import numpy as np
    with np.load(root / "pair.npz", allow_pickle=False) as source:
        wave = source["wave"][0].T
        # 解码器给出有限范围的 Y 平面。这里只用于核对原始图像确实写入各片。
        luminance = (source["frames"] @ np.array([.299, .587, .114])) * 219 + 16
    first, second, whole, joined = [read_mp4(export / (name + ".mp4"), n)
                                    for name, n in (("first", 39), ("second", 39), ("whole", 78), ("joined", 78))]
    parts = np.concatenate([first[1], second[1]])
    for frames in (parts, whole[1]):
        assert np.abs(frames - luminance).mean(axis=(1, 2)).max() < 7
    errors = np.array([np.abs(frame - parts).mean(axis=(1, 2)) for frame in joined[1]])
    assert (errors.argmin(axis=1) == np.arange(78)).all() and errors.diagonal().max() < 5
    for index, part in enumerate((first, second)):
        offset = index * SEGMENT
        for label, audio, base in (("part", part, 0), ("whole", whole, offset), ("joined", joined, offset)):
            checks = [alignment(wave, audio[0], offset + pos, base + pos) for pos in (1200, 15000, 42000)]
            lags, scores = zip(*checks)
            print(f"h3_lag part={index+1} file={label} lag={lags} min_score={min(scores):.4f}")
            assert min(scores) > .70 and lags == (0, 0, 0)
    assert first[2] == second[2] == SEGMENT and whole[2] == joined[2] == 2 * SEGMENT
    print("h3_render frames=78 order=exact seam=39 samples=104000 duration=3.25s lag=0 played=false")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="绕过可能阻塞的 Windows WMI 查询")
    parser.add_argument("--fetch-code", action="store_true", help="允许下载并校验固定版导演源码")
    parser.add_argument("--exe", type=Path, default=suite.ROOT / "target/release/Better-CUI.exe")
    parser.add_argument("--keep", action="store_true", help="在测试目录下保留四个 MP4，仅供诊断")
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    if not __debug__ or not (h3.COMFY / "main.py").is_file() or (h3.COMFY / "extra_model_paths.yaml").exists():
        parser.error("需要启用断言并准备不含额外路径配置的隔离后端")
    if not all(shutil.which(tool) for tool in ("ffmpeg", "ffprobe")):
        parser.error("需要 ffmpeg 和 ffprobe")
    suite.PORT = 18240
    suite.URL = f"http://{suite.HOST}:{suite.PORT}"
    WORK.mkdir(parents=True, exist_ok=True)
    verify_source(args.fetch_code)
    with TemporaryDirectory(dir=WORK, prefix="session-") as temp:
        root = Path(temp)
        # 仅保留明确要求的成片及校验后的源码。缓存、图片和中间张量随会话清理。
        export = WORK / (root.name + "-media") if args.keep else root / "media"
        export.mkdir()
        for key in list(os.environ):
            if key.upper().startswith("BETTER_CUI_") or key.upper().endswith("_PROXY") or key == "PYTHONPATH":
                del os.environ[key]
        os.environ.update(TEMP=temp, TMP=temp, TMPDIR=temp, PYTHONUTF8="1", NO_PROXY="127.0.0.1,localhost",
                          HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", CUDA_VISIBLE_DEVICES="-1",
                          HF_HOME=str(root / "hf"), TORCH_HOME=str(root / "torch"),
                          OMP_NUM_THREADS="1", MKL_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1")
        generate(root, args.no_wmi)
        with suite.backend(root, args.no_wmi, canvas_fixture=canvas_fixture) as (_, verify):
            save(root, export, exe, verify)
        if args.keep:
            print(f"h3_media folder={export.name}")
        measure(root, export)


if __name__ == "__main__":
    main()
