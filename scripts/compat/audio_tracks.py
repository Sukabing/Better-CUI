"""用色卡和固定频率测试信号核对播放、选轨及前导静音。仅在临时目录生成素材。"""
import argparse
import os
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
    exe = parser.parse_args().test_exe.resolve(strict=True)
    with TemporaryDirectory(prefix="better-tracks-") as tmp:
        prepare(Path(tmp))
        env = {**os.environ, "BETTER_CUI_TRACK_FIXTURES": tmp, "BETTER_CUI_INTERNAL_ONLY": "0"}
        result = subprocess.run([exe, "--exact", TEST, "--ignored", "--nocapture"], env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
        text = result.stdout.decode("utf8", "replace")
        print(text, end="")
        if result.returncode or "1 passed" not in text or "track_menu=ok" not in text:
            raise RuntimeError("播放器验收未执行或未通过，请检查测试程序版本")


if __name__ == "__main__":
    main()
