"""本地混流的长片对照。测试色卡在 24 fps 下持续 1500 帧，两个脉冲轨有不同的时间表。"""
import argparse
from array import array
from fractions import Fraction
import json
import os
import re
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import wave

FPS, RATE, FRAMES = 24, 48000, 1500
# 在整秒、跨秒、靠近片头和最后一帧各放单帧标记。两路音频不会在同一帧发声。
FLASH = (1, 119, 240, 361, 480, 599, 720, 841, 959, 1080, 1201, 1319, 1440, 1499)
REFERENCE = (23, 142, 263, 384, 505, 626, 747, 868, 989, 1110, 1231, 1352, 1473)


def run(*args):
    # 4K 长片编码、逐帧探测和解码分开限时，低速 CPU 可能需要数分钟。
    return subprocess.check_output(args, stdin=subprocess.DEVNULL, timeout=1800)


def packets(path, selector):
    # 多分钟的运动图案可能占数百 MiB。直接在 FFmpeg 内对选中的原始包做流式摘要，
    # 避免把完整的 H.264 码流复制到测试进程，后续设备内存读数也不依赖 Python 缓冲。
    digest = run("ffmpeg", "-v", "error", "-i", path, "-map", selector,
                 "-c", "copy", "-f", "hash", "-hash", "sha256", "-").strip()
    if not re.fullmatch(rb"SHA256=[0-9a-fA-F]{64}", digest):
        raise RuntimeError("没有取得轨道负载摘要")
    return digest


def pulses(path, frames):
    # 每个脉冲只有两毫秒。以绝对采样号定位，不按前一个脉冲累积时长。
    block = RATE // FPS
    with wave.open(str(path), "wb") as wav:
        wav.setparams((1, 2, RATE, 0, "NONE", ""))
        for i in range(FRAMES):
            signal = b"\x00\x50" * 48 + b"\x00\xb0" * 48 if i in frames else b""
            wav.writeframesraw(signal.ljust(2 * block, b"\0"))


def check_sound(path, track, frames):
    signal = array("h")
    signal.frombytes(run("ffmpeg", "-v", "error", "-i", path, "-map", f"0:a:{track}",
                         "-ar", str(RATE), "-ac", "1", "-f", "s16le", "-"))
    if sys.byteorder == "big":
        signal.byteswap()
    # AAC 尾包可能补零。禁止少播或多于一个编码帧的填充。
    if not 0 <= len(signal) - FRAMES * RATE // FPS < 1024:
        raise RuntimeError("音轨有效长度不符")
    hits = []
    for i, value in enumerate(signal):
        if abs(value) > 5000 and (not hits or i - hits[-1] > RATE // 100):
            hits.append(i)
    offsets = [abs(i - frame * RATE // FPS) for i, frame in zip(hits, frames, strict=True)]
    if max(offsets) > RATE // 500:
        raise RuntimeError(f"第 {track+1} 轨与画面标记相差超过 2 ms")
    return max(offsets)


def short_aac(root, exe):
    """复现 24 fps 下 H3 的 39 帧片段。编解码器可能解出末包全部 1024 点，
    但交给播放器的有效时长及保留轨道的原始包必须与输入相符。仅生成静音色卡。
    """
    source = root / "short-aac.mp4"
    run("ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "lavfi", "-i",
        "color=black:s=64x64:r=24:d=1.625", "-f", "lavfi", "-i",
        "anullsrc=r=32000:cl=stereo:d=1.625", "-map", "0:v", "-map", "1:a",
        "-c:v", "libx264", "-threads", "1", "-c:a", "aac", source)

    def clocks(path):
        data = json.loads(run("ffprobe", "-v", "error", "-show_entries",
                              "stream=codec_name,time_base,duration_ts,start_pts,nb_frames",
                              "-of", "json", path))
        audio = []
        for s in data["streams"]:
            duration = Fraction(s["time_base"]) * s["duration_ts"]
            if s["start_pts"] != 0:
                raise RuntimeError("短片起点偏移")
            if s["codec_name"] == "aac":
                audio.append(duration * 32000)
            elif duration != Fraction(39, 24) or int(s["nb_frames"]) != 39:
                raise RuntimeError("短片帧数或时长变化")
        return audio

    if clocks(source) != [52000]:
        raise RuntimeError("输入 AAC 没有标记有效尾端")
    for fit in (False, True):
        dest = root / f"retained-{int(fit)}.mp4"
        run(exe, "--mux", source, source, dest, "--keep-original-audio",
            *(["--fit-audio"] if fit else []))
        if clocks(dest) != [52000, 52000]:
            raise RuntimeError("重新编码或保留原声时带入 AAC 末包填充")
        if (packets(source, "0:a:0") != packets(dest, "0:a:1")
                or packets(source, "0:v:0") != packets(dest, "0:v:0")):
            raise RuntimeError("原声包或视频包发生变化")
    print("mux_aac frames=39 rate=32000 samples=52000,52000 fit=both packets=match", flush=True)


def short_wav(root, exe):
    """PCM 源没有 AAC 尾包信息。核对编辑列表后的有效时长，避免只看解码样本总数。"""
    # 44.1 kHz 两例的尾端恰好在半个采样点上。先换算成微秒会向下漂移，
    # 直接在轨道时基上取最近整数，恰好居中时向上，与 FFmpeg 的重采样规则一致。
    for fps, frames, rate in [(Fraction(24), 37, 48000), (Fraction(30000, 1001), 47, 48000),
                              (Fraction(24), 35, 44100), (Fraction(30000, 1001), 50, 44100)]:
        source = root / f"silent-{frames}.mp4"
        run("ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "lavfi", "-i",
            f"color=black:s=64x64:r={fps}", "-frames:v", str(frames), "-c:v", "libx264",
            "-threads", "1", source)
        target = int(frames * rate / fps + Fraction(1, 2))
        digest = packets(source, "0:v:0")
        # 等长输入走直接编码，另两种输入分别要求补静音和裁尾。
        for delta in (0, -rate, rate):
            wav = root / f"pcm-{frames}-{delta}.wav"
            dest = wav.with_suffix(".mp4")
            with wave.open(str(wav), "wb") as sound:
                sound.setparams((1, 2, rate, 0, "NONE", ""))
                sound.writeframes(bytes(2 * (target + delta)))
            run(exe, "--mux", source, wav, dest, *(["--fit-audio"] if delta else []))
            data = json.loads(run("ffprobe", "-v", "error", "-select_streams", "a",
                                  "-show_entries", "stream=sample_rate,time_base,start_pts,duration_ts",
                                  "-of", "json", dest))
            track, = data["streams"]
            samples = Fraction(track["time_base"]) * track["duration_ts"] * rate
            if track["start_pts"] != 0 or int(track["sample_rate"]) != rate or samples != target:
                raise RuntimeError(f"{frames} 帧输入差 {delta} 点，成片有效采样为 {samples}，应为 {target}")
            if packets(dest, "0:v:0") != digest:
                raise RuntimeError("WAV 混流改变了原始视频包")
        print(f"mux_wav frames={frames} fps={fps} rate={rate} samples={target} "
              "exact=ok pad=ok trim=ok packets=match", flush=True)


def pcm_timestamp_gap(root, exe):
    """PCM 本身有两秒，但第 0.5 秒处有 100 ms 时间戳跳变。按画面时钟裁到一秒。"""
    source = root / "gap-video.mp4"
    audio = root / "gap-audio.mov"
    dest = root / "gap-result.mp4"
    run("ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "lavfi", "-i",
        "color=black:s=64x64:r=24:d=1", "-c:v", "libx264", "-threads", "1", source)
    run("ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "lavfi", "-i",
        "anullsrc=r=48000:cl=mono:d=2", "-af", r"asetnsamples=n=480,asetpts=PTS+gte(T\,0.5)*4800",
        "-c:a", "pcm_s16le", "-movflags", "empty_moov+default_base_moof+frag_every_frame",
        "-f", "mov", audio)
    # MOV 可能把间隙记在前包的 duration 内。按单声道 s16 包字节数独立计算
    # 连续音频本应出现的位置，确保生成器确实保留了间隙，没有自动补齐静音。
    data = json.loads(run("ffprobe", "-v", "error", "-select_streams", "a:0", "-show_entries",
                          "stream=codec_name,time_base,start_pts:packet=pts,size", "-of", "json", audio))
    track, = data["streams"]
    if track["codec_name"] != "pcm_s16le" or track["time_base"] != "1/48000" or track["start_pts"] != 0:
        raise RuntimeError("间隙样例的 PCM 时基不符")
    samples = 0
    for packet in data["packets"]:
        if packet["pts"] != samples + (4800 if samples >= 24000 else 0):
            raise RuntimeError("间隙样例未保留预期的 100 ms 时间戳跳变")
        samples += int(packet["size"]) // 2
    if samples != 96000:
        raise RuntimeError("间隙样例未保留两秒 PCM")

    digest = packets(source, "0:v:0")
    run(exe, "--mux", source, audio, dest, "--fit-audio")
    data = json.loads(run("ffprobe", "-v", "error", "-show_entries",
                          "stream=codec_type,codec_name,start_pts,time_base,duration_ts,sample_rate",
                          "-of", "json", dest))
    video, sound = data["streams"]
    if video["codec_type"] != "video" or packets(dest, "0:v:0") != digest:
        raise RuntimeError("间隙样例的原始视频包被改写")
    if sound["codec_name"] != "aac" or int(sound["sample_rate"]) != 48000:
        raise RuntimeError("间隙样例未输出 48 kHz AAC")
    for track in (video, sound):
        duration = Fraction(track["time_base"]) * track["duration_ts"]
        if track["start_pts"] != 0 or duration != 1:
            raise RuntimeError(f"间隙样例的 {track['codec_type']} 有效时长 {duration} 秒，应为 1 秒")
    print("mux_pcm_gap rate=48000 samples=96000 gap_ms=100 target_samples=48000 packets=match", flush=True)


def exercise(root, exe, play, device_test=None, *, uhd=False):
    short_aac(root, exe)
    short_wav(root, exe)
    pcm_timestamp_gap(root, exe)
    source, result = root / "source.mp4", root / "result.mp4"
    first, original = root / "new.wav", root / "ref.wav"
    pulses(first, FLASH)
    pulses(original, REFERENCE)
    enable = "+".join(f"eq(n,{n})" for n in FLASH)
    if uhd:
        # 保留测试图的运动和颜色，只在正中心的 128×128 区域插入闪烁时标。
        # 边界按 I420 的色度采样对齐，独立参考解码器只分析该区域。
        pattern = "testsrc2=size=3840x2160"
        square = "x=1856:y=1016:w=128:h=128:t=fill"
        marker = f"drawbox={square}:color=black,drawbox={square}:color=white:enable='{enable}'"
        encoder = ["-threads:v", "4", "-preset", "veryfast", "-crf", "22", "-pix_fmt", "yuv420p",
                   "-g", "120", "-keyint_min", "120", "-bf", "2", "-sc_threshold", "0",
                   "-movflags", "+faststart"]
        crop = "crop=128:128:1856:1016,scale=1:1"
    else:
        pattern = "color=black:s=160x96"
        marker = f"drawbox=color=white:t=fill:enable='{enable}'"
        encoder = ["-threads:v", "2"]
        crop = "scale=1:1"
    run("ffmpeg", "-v", "error", "-n", "-f", "lavfi", "-i",
        f"{pattern}:rate={FPS}:duration={FRAMES/FPS}", "-i", original, "-vf", marker,
        "-c:v", "libx264", *encoder, "-c:a", "aac", source)
    run(exe, "--mux", source, first, result, "--keep-original-audio")
    if (packets(source, "0:v") != packets(result, "0:v")
            or packets(source, "0:a") != packets(result, "0:a:1")):
        raise RuntimeError("原视频或原声码流已改变")
    # 先读显示时间，再独立解出画面标记。关闭帧率修正以免 FFmpeg 自动补齐缺失帧。
    pts = json.loads(run("ffprobe", "-v", "error", "-select_streams", "v:0",
                         "-show_entries", "frame=pts,key_frame:stream=time_base,width,height,codec_name",
                         "-of", "json", result))
    stream, = pts["streams"]
    size = (stream["width"], stream["height"])
    if stream["codec_name"] != "h264" or size != ((3840, 2160) if uhd else (160, 96)):
        raise RuntimeError("视频编码或画幅不符")
    if uhd and [i for i, f in enumerate(pts["frames"]) if f["key_frame"]] != list(range(0, FRAMES, 120)):
        raise RuntimeError("4K 输入未保持 120 帧同步间距")
    unit = Fraction(stream["time_base"])
    if [f["pts"] * unit * FPS for f in pts["frames"]] != list(range(FRAMES)):
        raise RuntimeError("显示时间表缺帧或有偏移")
    pixels = run("ffmpeg", "-v", "error", "-hwaccel", "none", "-i", result, "-an", "-vf", crop,
                 "-pix_fmt", "gray", "-fps_mode", "passthrough", "-f", "rawvideo", "-")
    if len(pixels) != FRAMES or tuple(i for i, x in enumerate(pixels) if x > 128) != FLASH:
        raise RuntimeError("闪烁标记不符")
    new = check_sound(result, 0, FLASH)
    old = check_sound(result, 1, REFERENCE)
    print(f"mux_sync frames={FRAMES} fps={FPS} flashes={len(FLASH)} reference={len(REFERENCE)} "
          f"max_error_samples={new},{old} rate={RATE} packets=match size={size[0]}x{size[1]}", flush=True)
    if play:
        # 全片窗口仅测无声预览和最后一帧，音轨对齐由上方 PCM 对照独立判定。
        env = {**os.environ, "BETTER_CUI_INTERNAL_ONLY": "1"}
        subprocess.run([exe, "--video-probe-hidden", result, "--full"], env=env,
                       timeout=600, check=True)

    if device_test:
        # 与 --play 共用同一个封装结果，序列执行，避免窗口探针对设备计时造成干扰。
        # 回调检查软件增益后再次清空所有声道。整个过程不修改操作系统音量。
        env = {**os.environ, "BETTER_CUI_INTERNAL_ONLY": "1", "BETTER_CUI_DEVICE_CLOCK": "1",
               "BETTER_CUI_DEVICE_MUX": str(result), "BETTER_CUI_DEVICE_UHD": "1" if uhd else "0"}
        proc = subprocess.run([device_test, "--ignored", "--exact",
                               "media::audio::device_clock::silent_device_mux",
                               "--nocapture", "--test-threads=1"], env=env, timeout=600,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              encoding="utf8", errors="replace")
        print(proc.stdout, end="", flush=True)
        proc.check_returncode()
        if uhd and ("device_mux_decoder=in_process_mf_cpu frames=1500" not in proc.stdout
                    or "display=3840x2160 preview=1920x1080 tail=match skipped=0" not in proc.stdout):
            raise RuntimeError("4K 软件解码器、预览尺寸或全片交付不符")
        if ("1 passed" not in proc.stdout or "device_mux track=1 gain=0 silent=true" not in proc.stdout
                or "frames=1500 skipped=0 flashes=14/14" not in proc.stdout
                or "mux_scrub positions=28 flashes=14" not in proc.stdout
                or "tail=match released=true" not in proc.stdout
                or not re.search(r"samples=[1-9]\d* peak_local_bytes=0 peak_nonlocal_bytes=0", proc.stdout)):
            raise RuntimeError("长片设备回调、帧数、片尾或显存验收不完整")
        if uhd:
            # 同一系统解码器交替执行完整和裁剪预卷。只断言内容、时间边界和确实
            # 省略过非参考包，速度受本机负载影响，不把毫秒阈值作为正确性的依据。
            pairs = subprocess.run([device_test, "--ignored", "--exact",
                                    "media::avc::checks::system_seek_cost", "--nocapture", "--test-threads=1"],
                                   env=env, timeout=240, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                   encoding="utf8", errors="replace")
            print(pairs.stdout, end="", flush=True)
            pairs.check_returncode()
            if (not re.search(r"mf_seek_pairs=12 omitted=[1-9]\d* ", pairs.stdout)
                    or pairs.stdout.count("pixels=match") != 12
                    or not re.search(r"samples=[1-9]\d* peak_local_bytes=0 peak_nonlocal_bytes=0", pairs.stdout)
                    or "1 passed" not in pairs.stdout):
                raise RuntimeError("4K 预卷裁剪缺少成对验收记录")
            # 在同一码流上逐像素比较。两条解码路径的 YUV 舍入可能不同，各自以
            # 同一解码器的顺序输出为准，既校验实际后端，也校验只派发一个窗口。
            for force, backend in [("0", "in_process_mf_cpu"), ("1", "in_process_openh264")]:
                trial = subprocess.run([device_test, "--ignored", "--exact",
                                        "media::scrub::adjacent_frames", "--nocapture", "--test-threads=1"],
                                       env={**env, "BETTER_CUI_OPENH264_ONLY": force}, timeout=180,
                                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                       encoding="utf8", errors="replace")
                print(trial.stdout, end="", flush=True)
                trial.check_returncode()
                if (trial.stdout.count(f"backend={backend} latency_ms=") != 11
                        or "windows=1 resident=" not in trial.stdout
                        or "paused_release=exact" not in trial.stdout
                        or "scrub_copy=released" not in trial.stdout
                        or "adjacent=10 pixels=match" not in trial.stdout
                        or not re.search(r"samples=[1-9]\d* peak_local_bytes=0 peak_nonlocal_bytes=0", trial.stdout)
                        or "1 passed" not in trial.stdout):
                    raise RuntimeError(f"4K 相邻帧定位验收不完整 {backend}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--uhd", action="store_true",
                        help="4K 运动片，120 帧 GOP。与 --device-test 同用时要求全片 MF CPU 软解")
    parser.add_argument("--play", action="store_true", help="需要 Windows metrics 版，静音播放全片")
    parser.add_argument("--device-test", type=Path, metavar="METRICS_TEST_EXE",
                        help="用 Windows metrics 测试程序连接默认声卡，零增益播放整片后倒序定位 28 帧，4K 另检两种软解的相邻帧")
    args = parser.parse_args()
    if os.environ.get("BETTER_CUI_INTERNAL_ONLY") == "1":
        parser.error("本地混流需要 FFmpeg")
    with TemporaryDirectory(prefix="better-sync-") as folder:
        exercise(Path(folder), args.exe.resolve(strict=True), args.play,
                 args.device_test.resolve(strict=True) if args.device_test else None, uhd=args.uhd)
