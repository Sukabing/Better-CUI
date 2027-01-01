"""固定版 VHS 的可选混流逻辑。只处理保留完整画面的 H.264/AAC 分支。"""
from fractions import Fraction
import json
from pathlib import Path
import shutil
import subprocess


def audio_pass(video, rate, env):
    """用实际编码后的首条视频轨计时，包含回文帧、循环、分批导出和 FFmpeg 取整。

    调用方仍负责把原版的浮点 PCM 经 stdin 交给原版编码器。任何探测错误都在
    创建带音轨文件之前报告，不回退到已知会截掉末尾的 -shortest。
    """
    if type(rate) is not int or rate not in (7350, 8000, 11025, 12000, 16000, 22050, 24000,
                                              32000, 44100, 48000, 64000, 88200, 96000):
        raise ValueError("需要 AAC 支持的整数采样率，请先重采样")
    probe = shutil.which("ffprobe", path=env.get("PATH"))
    if not probe:
        raise RuntimeError("按采样点混流需要在后端 PATH 中安装 FFprobe")
    cmd = [probe, "-v", "error", "-protocol_whitelist", "file", "-f", "mov", "-enable_drefs", "0",
           "-select_streams", "V:0", "-show_entries", "stream=codec_name,start_pts,duration_ts,time_base",
           "-of", "json", "-i", str(Path(video).resolve(strict=True))]
    data = subprocess.check_output(cmd, stdin=subprocess.DEVNULL, timeout=60, env=env)
    track, = json.loads(data)["streams"]
    if track["codec_name"] != "h264" or track.get("start_pts") != 0:
        raise ValueError("需要从零开始的 H.264 视频轨")
    duration = int(track["duration_ts"]) * Fraction(track["time_base"])
    # 先乘采样率再四舍五入。按毫秒或浮点秒裁尾会在部分帧率少一个采样点。
    count = int(duration * rate + Fraction(1, 2))
    if count < 1:
        raise ValueError("无法确定正的视频时长")
    return ["-af", f"apad=whole_len={count},atrim=end_sample={count}",
            "-movie_timescale", "1000000"]
