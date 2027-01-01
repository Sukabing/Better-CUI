"""验证本地混流 CLI。只使用临时色卡和合成测试音，不需要 ComfyUI 服务。"""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


def run(*args, reject=False):
    result = subprocess.run(args, capture_output=True)
    if (result.returncode != 0) != reject:
        raise RuntimeError(result.stderr.decode("utf8", "replace")[-600:])
    return result.stdout


def packets(path, selector):
    # 以未解码的轨道负载做比较，容器头的时间戳和元数据不参与比较。
    return sha256(run("ffmpeg", "-v", "error", "-i", path, "-map", selector,
                      "-c", "copy", "-f", "data", "-")).digest()


def exercise(root, exe, measure):
    video = root / "原片 test.mp4"
    sound = root / "新音轨.wav"
    short = root / "不等长.wav"
    result = root / "双轨.mp4"
    fitted = root / "补齐.mp4"
    run("ffmpeg", "-v", "error", "-f", "lavfi", "-i", "color=c=blue:s=160x96:r=16:d=2",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-c:v", "libx264",
        "-c:a", "aac", "-metadata", "comment=private-input", video)
    for path, duration in [(sound, 2), (short, 1)]:
        run("ffmpeg", "-v", "error", "-f", "lavfi", "-i",
            f"sine=frequency=880:duration={duration}", path)

    def mux(src, out, *flags, reject=False):
        return run(exe, "--mux", video, src, out, *flags, reject=reject)

    before = sha256(video.read_bytes()).digest()
    trace = mux(sound, result, "--keep-original-audio", *(["--measure"] if measure else []))
    print(trace.decode("utf8", "replace").strip())
    if packets(video, "0:v") != packets(result, "0:v") or packets(video, "0:a") != packets(result, "0:a:1"):
        raise AssertionError("原有视频或备用音轨发生了变化")
    if packets(result, "0:a:0") == packets(result, "0:a:1"):
        raise AssertionError("新音轨未替换")
    info = json.loads(run("ffprobe", "-v", "error", "-show_streams", "-show_format",
                          "-of", "json", result))
    tracks = [s for s in info["streams"] if s["codec_type"] == "audio"]
    if [s["disposition"]["default"] for s in tracks] != [1, 0] or "private-input" in str(info):
        raise AssertionError("音轨默认设置或元数据清理失败")
    original = result.read_bytes()
    mux(sound, result, reject=True)
    mux(sound, video, reject=True)
    mux(short, fitted, reject=True)
    if result.read_bytes() != original or sha256(video.read_bytes()).digest() != before or fitted.exists():
        raise AssertionError("源文件或既有输出被覆盖")
    mux(short, fitted, "--fit-audio")
    pcm = run("ffmpeg", "-v", "error", "-i", fitted, "-map", "0:a:0", "-ac", "1",
              "-ar", "8000", "-f", "s16le", "-")
    if not (31500 < len(pcm) < 33000 and any(pcm[:8000]) and not any(pcm[24000:])):
        raise AssertionError("补静音后的时长或内容不符")
    # 较长轨道应从末尾裁切。窄于 2 秒的结果可能误把首音轨当成画面时长。
    long = root / "长音轨.wav"
    trimmed = root / "裁切.mp4"
    run("ffmpeg", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=880:duration=3", long)
    mux(long, trimmed, "--fit-audio")
    duration = float(run("ffprobe", "-v", "error", "-select_streams", "a:0", "-show_entries",
                         "stream=duration", "-of", "csv=p=0", trimmed))
    if abs(duration - 2.) > .03 or packets(video, "0:v") != packets(trimmed, "0:v"):
        raise AssertionError("裁切后的音轨时长或视频码流不符")
    if list(root.glob(".better-mux-*")):
        raise AssertionError("临时输出未释放")
    print("local_mux video=packet_match alternate=packet_match default=new pad=ok trim=ok refused=3 sources=unchanged")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/release/Better-CUI.exe"))
    parser.add_argument("--measure", action="store_true")
    args = parser.parse_args()
    if os.environ.get("BETTER_CUI_INTERNAL_ONLY") == "1":
        raise SystemExit("测试需要允许使用本地 FFmpeg。")
    with TemporaryDirectory(prefix="better-mux-") as tmp:
        exercise(Path(tmp), args.exe.resolve(strict=True), args.measure)
