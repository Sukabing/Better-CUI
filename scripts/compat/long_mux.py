"""在 30000/1001 fps 的十分钟色卡上，核对本地 FLAC 混流的采样边界与原声。"""
import argparse
from fractions import Fraction
import json
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import wave

from mux_sync import packets, run


# 末尾特意取半个 44.1 kHz 采样点。先转六位小数的秒数会低估目标长度。
FPS = Fraction(30000, 1001)
FRAMES = 18050
RATE = 44100
BACKUP_RATE = 48000
FLASHES = (1, *range(1799, 18000, 1800), FRAMES - 1)
REFERENCE = (*range(898, 18000, 1800), FRAMES - 2)
PULSE = b"\x00\x50" * 44 + b"\x00\xb0" * 44


def at(frame, rate):
    # 每帧单独换算，避免累计 18050 次舍入误差。恰好半点时向上。
    return int(frame * rate / FPS + Fraction(1, 2))


def clicks(path, rate, count, positions):
    """生成单声道测试脉冲。静音区分块输出，内存与片长无关。"""
    silence = bytes(2 * rate)
    with wave.open(str(path), "wb") as wav:
        wav.setparams((1, 2, rate, count, "NONE", ""))
        cursor = 0
        for start in [*positions, count]:
            if start < cursor:
                raise ValueError("脉冲重叠或超过音轨长度")
            while cursor < start:
                n = min(rate, start - cursor)
                wav.writeframesraw(silence[:2 * n])
                cursor += n
            if start < count:
                wav.writeframesraw(PULSE)
                cursor += len(PULSE) // 2


def fixture(root):
    """带第一路原声的闪帧色卡，避免以新增音轨本身作为时长基准。"""
    wav = root / "reference.wav"
    clicks(wav, BACKUP_RATE, at(FRAMES, BACKUP_RATE), [at(f, BACKUP_RATE) for f in REFERENCE])
    enable = "+".join(f"eq(n,{i})" for i in FLASHES)
    source = root / "video.mp4"
    run("ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "lavfi", "-i",
        f"color=black:s=160x96:r={FPS},trim=end_frame={FRAMES}", "-i", wav,
        "-vf", f"drawbox=color=white:t=fill:enable='{enable}'", "-c:v", "libx264",
        "-threads:v", "2", "-c:a", "aac", "-movie_timescale", "1000000", source)
    return source


def verify_picture(path):
    # 逐帧核对显示时间，不用平均帧率或容器标称时长代替 PTS。
    probe = json.loads(run("ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                           "frame=pts:stream=time_base,start_pts,duration_ts", "-of", "json", path))
    track, = probe["streams"]
    tick = Fraction(track["time_base"])
    if (track["start_pts"] != 0 or track["duration_ts"] * tick != FRAMES / FPS
            or len(probe["frames"]) != FRAMES
            or any(frame["pts"] * tick != i / FPS for i, frame in enumerate(probe["frames"]))):
        raise RuntimeError("画面 PTS、帧数或轨道有效长度不符")
    pixels = run("ffmpeg", "-v", "error", "-hwaccel", "none", "-i", path, "-an",
                 "-vf", "scale=1:1", "-pix_fmt", "gray", "-fps_mode", "passthrough",
                 "-f", "rawvideo", "-")
    if len(pixels) != FRAMES or tuple(i for i, value in enumerate(pixels) if value > 128) != FLASHES:
        raise RuntimeError("画面标记丢失或错位")


def verify_clicks(path, track, rate, positions, *, padded=False):
    # FFmpeg 可能解出末包填充。仅在有效区内查找脉冲，轨道声明长度另行核对。
    # s16le 高字节落入 0x14..0xeb，表示绝对幅度超过约 5120，可忽略 AAC 前回声。
    pcm = run("ffmpeg", "-v", "error", "-i", path, "-map", f"0:a:{track}", "-f", "s16le", "-")
    length = at(FRAMES, rate)
    if len(pcm) % 2 or not 0 <= len(pcm) // 2 - length < 1024:
        raise RuntimeError("解码长度不足或末包填充超过范围")
    # AAC 可能在最后一个有声包后残留短暂振铃。跳过两包后再检查整个静音尾段，
    # 防止仅依赖脉冲阈值漏掉响度较低的串音。
    if padded and any(pcm[2 * (length - rate + 2048):2 * length]):
        raise RuntimeError("补齐的尾段含有非零信号")
    hits = []
    for peak in re.finditer(rb"[\x14-\xeb]", pcm[1:2 * length:2]):
        if not hits or peak.start() - hits[-1] > rate // 100:
            hits.append(peak.start())
    if len(hits) != len(positions):
        raise RuntimeError(f"第 {track+1} 轨脉冲数 {len(hits)}，预期 {len(positions)}")
    error = max(abs(actual - expected) for actual, expected in zip(hits, positions, strict=True))
    if error > 4:
        raise RuntimeError(f"第 {track+1} 轨的标记偏移 {error} 个采样点")
    return error


def exercise(root, exe):
    source = fixture(root)
    video = packets(source, "0:v:0")
    original = packets(source, "0:a:0")
    backup = [at(f, BACKUP_RATE) for f in REFERENCE]
    target = at(FRAMES, RATE)
    for case, delta in (("trim", RATE), ("pad", -RATE)):
        wav, flac, result = (root / f"{case}.{suffix}" for suffix in ("wav", "flac", "mp4"))
        count = target + delta
        marks = [at(f, RATE) for f in FLASHES if at(f, RATE) < count]
        # 片尾前约 3 毫秒的标记应保留。超出目标的额外标记必须消失。
        marks.append(min(target, count) - 132)
        clicks(wav, RATE, count, marks + ([target + RATE // 2] if delta > 0 else []))
        run("ffmpeg", "-nostdin", "-v", "error", "-n", "-i", wav, "-c:a", "flac", flac)
        run(exe, "--mux", source, flac, result, "--keep-original-audio", "--fit-audio")
        if packets(result, "0:v:0") != video or packets(result, "0:a:1") != original:
            raise RuntimeError("保留的视频或原声包被改写")
        verify_picture(result)
        streams = json.loads(run("ffprobe", "-v", "error", "-select_streams", "a",
                                 "-show_streams", "-of", "json", result))["streams"]
        if len(streams) != 2:
            raise RuntimeError("需要两条音轨")
        for i, (track, rate) in enumerate(zip(streams, (RATE, BACKUP_RATE), strict=True)):
            if (track["codec_name"] != "aac" or track["start_pts"] != 0 or track["channels"] != 1
                    or int(track["sample_rate"]) != rate or track["time_base"] != f"1/{rate}"
                    or track["disposition"]["default"] != int(i == 0)
                    or track["duration_ts"] != at(FRAMES, rate)):
                raise RuntimeError(f"{case} 第 {i+1} 轨不符，预期 {at(FRAMES, rate)} 点，"
                                   f"实际 {track['duration_ts']} 点")
        new = verify_clicks(result, 0, RATE, marks, padded=delta < 0)
        old = verify_clicks(result, 1, BACKUP_RATE, backup)
        print(f"long_mux case={case} fps={FPS} frames={FRAMES} flashes={len(FLASHES)} "
              f"samples={target},{at(FRAMES, BACKUP_RATE)} pulses={len(marks)},{len(backup)} "
              f"max_error_samples={new},{old} packets=match pts=match", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/release/Better-CUI.exe"))
    args = parser.parse_args()
    if os.environ.get("BETTER_CUI_INTERNAL_ONLY") == "1":
        parser.error("本地混流需要允许使用 FFmpeg")
    with TemporaryDirectory(prefix="better-long-mux-") as folder:
        exercise(Path(folder), args.exe.resolve(strict=True))
