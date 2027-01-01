"""精确定位的逐帧对照。临时生成五份短片，用真实 Rust 解码器从每一帧重播到片尾。"""
import argparse
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


def make(root, name, bframes, pyramid, slices):
    # 同时覆盖闭合 GOP、连续非参考 B 帧、参考 B 帧、多切片和显示间距不等的轨道。
    # 用时间基 1/120 秒构造按 4、5、6 个刻度交替的间距，禁止封装器自行复制帧。
    filters = []
    if name == "variable":
        filters = ["-vf", "settb=1/120,setpts=5*N+eq(mod(N\\,3)\\,1)", "-fps_mode", "vfr",
                   "-enc_time_base", "1/120"]
    params = f"bframes={bframes}:b-adapt=0:b-pyramid={pyramid}:slices={slices}:scenecut=0"
    subprocess.run([
        "ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "lavfi", "-i",
        "testsrc2=size=192x96:rate=24:duration=4", *filters, "-an", "-c:v", "libx264",
        "-threads", "2", "-g", "48", "-x264-params", params, "-pix_fmt", "yuv420p",
        root / f"{name}.mp4",
    ], check=True, timeout=45)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", required=True, type=Path)
    parser.add_argument("--mf", action="store_true",
                        help="另用 Windows x64 系统软件解码器独立对照，要求媒体组件和 AVX2")
    options = parser.parse_args()
    exe = options.test_exe.resolve(strict=True)
    with TemporaryDirectory(prefix="better-seek-") as folder:
        cases = [("pyramid", 3, "normal", 1), ("flat", 3, "none", 1), ("slices", 2, "normal", 3),
                 ("variable", 2, "normal", 1), ("plain", 0, "none", 1)]
        for args in cases:
            make(Path(folder), *args)
        env = {**os.environ, "BETTER_CUI_INTERNAL_ONLY": "1", "BETTER_CUI_SEEK_MATRIX": folder}
        checks = [("seek_every_suffix", "seek_matrix")]
        if options.mf:
            checks.append(("system_seek_matrix", "mf_matrix"))
        for test, label in checks:
            result = subprocess.run([exe, "--ignored", "--exact", f"media::avc::checks::{test}",
                                     "--nocapture", "--test-threads=1"], env=env, cwd=folder,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=180,
                                    encoding="utf8", errors="replace")
            print(result.stdout, end="")
            result.check_returncode()
            if "1 passed" not in result.stdout or any(
                    f"{label} case={name} positions=96 frames=4656 " not in result.stdout for name, *_ in cases):
                raise RuntimeError(f"测试程序缺失或未覆盖全部样片 {label}")


if __name__ == "__main__":
    main()
