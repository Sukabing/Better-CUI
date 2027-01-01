"""用色卡和固定频率测试信号核对播放、选轨及前导静音。仅在临时目录生成素材。"""
import argparse
import os
import re
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

TEST = "media::tracks::tests::tracks_playback_and_timeline"


def prepare(folder, *, mux_only=False):
    def create(name, *args):
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-n", *args,
                        folder / name], check=True, timeout=45)

    def tone(hz):
        return ["-f", "lavfi", "-i", f"sine=frequency={hz}:sample_rate=48000:duration=2"]

    def image(seconds):
        return ["-f", "lavfi", "-i", f"testsrc2=size=160x96:rate=24:duration={seconds}"]

    video = ["-c:v", "libx264", "-threads:v", "2", "-pix_fmt", "yuv420p"]
    audio = ["-c:a", "aac", "-b:a", "128k"]
    multi = ["-map", "0:v", "-map", "1:a", "-map", "2:a", "-disposition:a:0", "0",
             "-disposition:a:1", "default"]
    create("original.mp4", *image(2), *tone(440), *video, *audio)
    create("new.wav", *tone(880), "-c:a", "pcm_s16le")
    if mux_only:
        return
    create("tail.mp4", *image(1), *tone(440), *video, *audio)
    create("tail-external.mp4", *image(1), *tone(440), "-c:v", "mpeg4", "-bf", "0", *audio)
    create("dual-aac.mkv", *image(2), *tone(440), *tone(880), *multi, *video, *audio)
    create("second-default.mp4", *image(2), *tone(440), *tone(880), *multi, *video, *audio)
    # 将第二轨真正推迟半秒。首包之前没有 PCM 数据，需由播放器补齐。
    create("late.mkv", *image(3), *tone(440), "-itsoffset", "0.500", *tone(880),
           *multi, *video, "-c:a", "pcm_s16le")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path, required=True)
    parser.add_argument("--device-clock", action="store_true",
                        help="额外连接 Windows 默认输出设备，以零增益核对采样时钟，需 metrics 测试程序")
    parser.add_argument("--second-output", action="store_true",
                        help="在 --device-clock 中改用第二个真实播放端点，两个端点均只发送静音")
    parser.add_argument("--startup", action="store_true",
                        help="配合 --device-clock 检查首帧启动、流复用、拖动静音和超时释放")
    args = parser.parse_args()
    if args.startup and not args.device_clock:
        parser.error("--startup 需要 --device-clock")
    if args.second_output and not args.device_clock:
        parser.error("--second-output 需要 --device-clock")
    exe = args.test_exe.resolve(strict=True)
    with TemporaryDirectory(prefix="better-tracks-") as tmp:
        prepare(Path(tmp))
        env = {**os.environ, "BETTER_CUI_TRACK_FIXTURES": tmp, "BETTER_CUI_INTERNAL_ONLY": "0"}
        result = subprocess.run([exe, "--exact", TEST, "--ignored", "--nocapture"], env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
        text = result.stdout.decode("utf8", "replace")
        print(text, end="")
        if result.returncode or "1 passed" not in text or "track_menu=ok" not in text:
            raise RuntimeError("播放器验收未执行或未通过，请检查测试程序版本")

        if args.device_clock:
            # 单独运行，避免与并行测试共享设备。只传递本次生成的双轨文件。
            endpoint = "different" if args.second_output else "same"
            env.update(BETTER_CUI_INTERNAL_ONLY="1", BETTER_CUI_DEVICE_CLOCK="1",
                       BETTER_CUI_SECOND_OUTPUT="1" if args.second_output else "0",
                       BETTER_CUI_DEVICE_DUAL=str(Path(tmp) / "second-default.mp4"))
            def device_test(name):
                result = subprocess.run([exe, "--exact", f"media::audio::device_clock::{name}",
                                         "--ignored", "--nocapture", "--test-threads=1"], env=env,
                                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
                report = result.stdout.decode("utf8", "replace")
                print(report, end="")
                result.check_returncode()
                if "1 passed" not in report:
                    raise RuntimeError(f"未执行设备测试 {name}")
                return report

            text = device_test("silent_device_transport")
            phases = re.findall(r"device_phase track=(\d+) speed=([\d.]+) rate=[1-9]\d* readings=[1-9]\d*", text)
            if (phases != [("2", "1"), ("2", "1"), ("1", "1"), ("1", "1"), ("1", "0.5"),
                           ("1", "0.5"), ("1", "2")]
                    or not re.search(rf"device_default changed=injected endpoint={endpoint} consumed=[1-9]\d* "
                                     r"rate=[1-9]\d* speed=0\.5 resume=match", text)
                    or not re.search(r"samples=[1-9]\d* peak_local_bytes=0 peak_nonlocal_bytes=0", text)
                    or not re.search(r"device_clock callbacks=[1-9]\d* ", text)
                    or "device_reopen failure=injected same_device_retry=ok" not in text
                    or "gain=0 silent=true pause=ok seek=ok switched=ok released=true" not in text):
                raise RuntimeError("默认声卡的静音回调或播放器时钟验收不完整")
            if args.startup:
                # 不设本机毫秒阈值。设备从省电状态恢复会显著影响首次打开时间。
                starts = device_test("silent_startup")
                if (re.findall(r"trial=(\d+) first_ms=", starts) != list("01234")
                        or len(re.findall(r"audio_start_ms .* callback=.* write=.* drain=", starts)) != 5):
                    raise RuntimeError("缺少首帧或设备启动阶段")
                pairs = device_test("silent_handoff")
                if (re.findall(r"handoff=(\w+) pairs=6 reopen_ms=\S+ reuse_ms=\S+ cold_ms=", pairs)
                        != ["track", "speed", "seek"]
                        or "handoff_burst speed_changes=3 extra_opens=0" not in pairs):
                    raise RuntimeError("设备复用对照或连续变速验收不完整")
                scrub = device_test("silent_scrub")
                if (not re.search(r"scrub_drag reused=3 holds=[1-9]\d* median_ms=\S+ timeout_ms=\d+ "
                                  r"reopen_ms=\S+ pause=ok", scrub)
                        or not re.search(r"samples=[1-9]\d* peak_local_bytes=0 peak_nonlocal_bytes=0", scrub)):
                    raise RuntimeError("拖动定位、超时释放或回调静音验收不完整")


if __name__ == "__main__":
    main()
