"""离线复现媒体解码验收。传入 Windows metrics 版 libtest 程序，不运行 Cargo。

默认串行执行全部项目，包括生成 64 秒 4K 测试片。--skip-long 跳过长片，
--only 可重复指定单项。只使用仓库的合成样例、色卡和单点脉冲，不访问后端。
"""
import argparse
from fractions import Fraction
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import time


ROOT = Path(__file__).resolve().parents[2]
PTS = (0, 7, 30, 34, 46, 72, 78, 95, 100, 109, 130, 148, 165, 194, 200, 204, 207, 211, 224, 239, 248)
PAUSE = "external_pause_stops_after_one_frame"
POSTER = "external_poster_matches_and_releases_files"
OPUS = "external_audio_waveform_and_playback"
VFR = "external_vfr_numbered_frames"
MOV = "embedded_video_drag_play_and_restore"
EBML = "embedded_ebml_drag_play_and_restore"
HISTORY = "embedded_video_history"
SYSTEM = "system_vfr_loop_and_cancel"
LONG = "long_gop_pause_seek"
TESTS = (PAUSE, POSTER, OPUS, VFR, MOV, EBML, HISTORY, SYSTEM, LONG)


def require(condition, message):
    # Python -O 也不能关闭验收条件。
    if not condition:
        raise RuntimeError(message)


def expect(text, *fragments):
    for required in fragments:
        require(required in text, f"缺少预期记录 {required!r}")


def check_output(name, text, mf):
    """Rust 内部断言检查图像内容，这里再核实所选路径、计数和退出条件。"""
    expect(text, "test result: ok. 1 passed; 0 failed; 0 ignored;")
    if name == PAUSE:
        expect(text, "external playing=false frames=1 closed=true",
               "external playing=true frames=24 closed=true")
    elif name == POSTER:
        expect(text, "poster_pixels=230400 match=true temp_files_released=2")
    elif name == OPUS:
        expect(text, "audio_play frames=156000 impulses=[12000, 84000, 155000] tail=ok output_device=false",
               "audio_seek frames=108000 impulses=[36000, 107000] tail=ok output_device=false",
               "waveform_pixels=327680 match=true temp_files_released=2")
    elif name == VFR:
        for codec in ("vp9-webm", "h264-mkv"):
            expect(text, f"vfr_seek source={codec} exact=21 seeks=9 steps=41",
                   f"vfr_stream source={codec} order=match holds=21 flash_cs=[30, 100, 165, 224] catchup=16",
                   f"vfr_midpoint source={codec} seeks=21 order=match",
                   f"vfr_resume source={codec} first_hold_ms=40")
    elif name in (MOV, EBML):
        for ext in (("mp4",) if name == MOV else ("webm", "mkv")):
            expect(text, f"embedded_video type={ext} drag=match duplicate=focus viewer=match "
                   "source=unchanged invalid=unchanged disconnected=unchanged plain=preview submitted=0")
    elif name == HISTORY:
        expect(text, "embedded_history_video files=3 canvas_rendered=1 api_rendered=1",
               "plain=1 ffprobe=match submitted=0")
    elif name == SYSTEM:
        expect(text, "system_vfr frames=43 timestamps=match pixels=match cancelled=true")
    elif name == LONG:
        expect(text, f"long_compare required_mf={str(mf).lower()} frames=1920 "
               f"pixels={1920 * 1080 * 1920} changed=0 timestamps=match",
               "long_gop frames=1920 references=6 stalled_step=match temporary_file=released")
        if mf:
            expect(text, "reference=ffmpeg_cpu_i420")
        workspaces = re.findall(r"workspace_seek width=(\d+) backend=(\w+) frame=119 elapsed_ms=\d+ pixels=match", text)
        backend = "in_process_mf_cpu" if mf else "in_process_openh264"
        require(workspaces == [(w, backend) for w in ("1280", "640", "480")],
                f"编辑器、时间线或悬停预览的解码器或画面不符 {workspaces}")
        seeks = re.findall(r"long_seek frame=(\d+) playing=(\w+) elapsed_ms=\d+ pixels=match", text)
        expected = [(str(i), "false") for i in (1919, 0, 119, 1801, 1799, 1800)]
        require(seeks == expected + [("1800", "true"), ("1801", "false")],
                f"4K 暂停、恢复或逐帧定位顺序错误 {seeks}")

    # 单帧与连续播放必须分别捕获有效样本，不能将无观察结果视作零显存。
    counters = {PAUSE: {"": 2}, POSTER: {"ffprobe_": 1, "poster_": 1},
                OPUS: {"ffprobe_": 1, "waveform_": 1, "audio_play_": 1, "audio_seek_": 1}}
    for prefix, count in counters.get(name, {}).items():
        pattern = (rf"(?<!\w){prefix}decoder_samples=[1-9]\d* missing=0 "
                   r"decoder_peak_local_bytes=Some\(0\) decoder_peak_nonlocal_bytes=Some\(0\)")
        require(len(re.findall(pattern, text)) == count, f"{prefix}解码子进程独立计量不完整")


def suite(args, root):
    # 测试中的相对路径全部指向新目录。清掉外部语料、强制解码策略等遗留开关。
    env = {k: v for k, v in os.environ.items() if not k.startswith("BETTER_CUI_")}
    env.update(TEMP=str(root), TMP=str(root), TMPDIR=str(root), PYTHONUTF8="1",
               PYTHONDONTWRITEBYTECODE="1", RUST_BACKTRACE="1")
    tools = os.environ.get("BETTER_CUI_FFMPEG_DIR")
    directory = Path(tools).resolve(strict=True) if tools else None
    if directory:
        env["PATH"] = str(directory) + os.pathsep + env["PATH"]
        env["BETTER_CUI_FFMPEG_DIR"] = str(directory)
    # Windows 的 CreateProcess 在搜索主程序时不读取子进程的新 PATH。
    # 这里显式固定工具路径，避免合成和解码分别使用不同版本的 FFmpeg。
    executables = {}
    for name in ("ffmpeg", "ffprobe"):
        location = directory / f"{name}.exe" if directory else shutil.which(name)
        require(location and Path(location).is_file(), f"找不到 {name}，请检查 PATH 或 BETTER_CUI_FFMPEG_DIR")
        executables[name] = Path(location).resolve()

    def invoke(label, cmd, *, timeout=180, echo=False, **settings):
        print(f"[{label}]", flush=True)
        try:
            proc = subprocess.run(cmd, cwd=root, env={**env, **settings}, timeout=timeout,
                                  stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  encoding="utf8", errors="replace", creationflags=subprocess.CREATE_NO_WINDOW)
        except subprocess.TimeoutExpired as exc:
            tail = (exc.stdout or b"")[-4000:].decode("utf8", "replace")
            raise RuntimeError(f"{label} 在 {timeout} 秒内未完成\n{tail}") from None
        if proc.returncode:
            raise RuntimeError(f"{label} 退出码 {proc.returncode}\n{proc.stdout[-7000:]}")
        if echo:
            print(proc.stdout, flush=True)
        return proc.stdout

    selected = [n for n in TESTS if not args.only or n in args.only]
    if args.skip_long:
        selected.remove(LONG)
    binary = root / "decode-tests.exe"
    shutil.copyfile(args.test_exe.resolve(strict=True), binary)
    listing = invoke("检查测试程序", [binary, "--list"])
    tests = {}
    for name in selected:
        found = re.findall(rf"^([\w:]+::{name}): test$", listing, re.M)
        require(len(found) == 1, f"找不到唯一的 {name}，请使用 Windows x64 启用 metrics 的测试程序")
        tests[name] = found[0]

    target = root / "target"
    target.mkdir()
    for filename in ("examples/timing.mp4", "examples/gradient.json",
                     "examples/api/gradient.json", "scripts/compat/film.py"):
        destination = root / filename
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / filename, destination)

    def make(path, source, *options):
        invoke(f"合成 {path.name}", [executables["ffmpeg"], "-nostdin", "-v", "error", "-n", "-f", "lavfi",
                                    "-i", source, *options, path], timeout=1200)

    def verify_packets(path, codec, expected):
        # PTS 需按显示顺序排序。含 B 帧的轨道不能用 DTS 或平均帧率代替真实时间表。
        output = invoke(f"检查 {path.name} 时间戳", [
            executables["ffprobe"], "-v", "error", "-select_streams", "v:0", "-show_entries",
            "stream=codec_name,time_base:packet=pts,flags", "-of", "json", path])
        probe = json.loads(output)
        stream, = probe["streams"]
        require(stream["codec_name"] == codec, f"{path.name} 编码错误")
        packets = sorted(probe["packets"], key=lambda packet: int(packet["pts"]))
        require(len(packets) == len(expected), f"{path.name} 实际 {len(packets)} 帧，预期 {len(expected)} 帧")
        scale = Fraction(stream["time_base"])
        for i, (packet, timestamp) in enumerate(zip(packets, expected)):
            actual = int(packet["pts"]) * scale
            require(actual == timestamp, f"{path.name} 第 {i} 帧时间戳 {actual}，预期 {timestamp}")
            if len(expected) == 1920:
                require(("K" in packet["flags"]) == (i % 120 == 0), f"4K 第 {i} 帧关键帧标记错误")

    if PAUSE in tests or POSTER in tests:
        poster = root / "poster.webm"
        make(poster, "testsrc2=s=640x360:r=24:d=1", "-an", "-c:v", "libvpx-vp9",
             "-threads", "2", "-speed", "6")
        env["BETTER_CUI_TEST_VP9"] = str(poster)
    if OPUS in tests:
        # 与 audio_decoder.py 使用相同的三个单样本脉冲。测试只读 PCM，不打开声卡。
        opus = root / "impulses.opus"
        make(opus, r"aevalsrc=0.6*eq(n\,12000)+0.8*eq(n\,84000)+0.9*eq(n\,155000):s=48000:d=3.25",
             "-c:a", "libopus", "-b:a", "128k")
        env["BETTER_CUI_TEST_OPUS"] = str(opus)
    film = [sys.executable, "-B", "-I", root / "scripts/compat/film.py"]
    if MOV in tests or HISTORY in tests:
        invoke("生成工作流标签 MP4", film)
    if HISTORY in tests:
        # 非法 JSON 由拖放用例验证，不属于应可恢复的历史语料。
        history = root / "history"
        history.mkdir()
        for tag in ("both", "plain", "api"):
            shutil.copyfile(target / f"filmqa-{tag}.mp4", history / f"{tag}.mp4")
        env["BETTER_CUI_TEST_VIDEO_HISTORY"] = str(history)
    if VFR in tests or EBML in tests:
        invoke("生成工作流标签 WebM 和 MKV", [*film, "--ebml"])
        for path, codec in (("ebmlqa-both.webm", "vp9"), ("ebmlqa-api.mkv", "h264")):
            verify_packets(target / path, codec, [Fraction(p, 100) for p in PTS])

    completed = 0
    for name in selected:
        modes = ["default"]
        if name == LONG:
            # 仅编码一份无声长片供两条解码路径共用。原始 I420 基准由 Rust 逐帧读管道。
            long_video = root / "long.mp4"
            make(long_video, "testsrc2=size=3840x2160:rate=30:duration=64", "-an",
                 "-c:v", "libx264", "-preset", "veryfast", "-crf", "22", "-threads", "4",
                 "-pix_fmt", "yuv420p", "-bf", "2", "-g", "120", "-keyint_min", "120",
                 "-sc_threshold", "0", "-movflags", "+faststart")
            verify_packets(long_video, "h264", [Fraction(i, 30) for i in range(1920)])
            env["BETTER_CUI_LONG_VIDEO"] = str(long_video)
            modes = ["mf", "openh264"] if args.long_decoder == "both" else [args.long_decoder]
        for mode in modes:
            start = time.monotonic()
            text = invoke(f"{name} {mode}", [binary, "--ignored", "--exact", tests[name],
                          "--nocapture", "--test-threads=1"], timeout=1800 if name == LONG else 300,
                          echo=True, BETTER_CUI_INTERNAL_ONLY="1" if name in (MOV, SYSTEM, LONG) else "0",
                          BETTER_CUI_OPENH264_ONLY="1" if mode == "openh264" else "0",
                          BETTER_CUI_REQUIRE_MF="1" if mode == "mf" else "0")
            check_output(name, text, mode == "mf")
            completed += 1
            print(f"PASS {name} {mode} {time.monotonic()-start:.2f}s", flush=True)
    return completed


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", required=True, type=Path, help="已编译的 Windows x64 metrics 测试程序")
    parser.add_argument("--only", action="append", choices=TESTS, help="可重复指定测试函数名")
    parser.add_argument("--skip-long", action="store_true", help="跳过 64 秒 4K 测试")
    parser.add_argument("--long-decoder", choices=("mf", "openh264", "both"), default="mf")
    parser.add_argument("--temp-root", type=Path, help="可选的临时目录父路径，默认遵循系统 TEMP")
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("需要 Windows x64、Media Foundation 与可用的 WDDM 计量器")
    if args.only and args.skip_long:
        parser.error("--only 和 --skip-long 请二选一")
    try:
        with TemporaryDirectory(prefix="better-cui-decode-", dir=args.temp_root) as tmp:
            count = suite(args, Path(tmp).resolve())
    except Exception as exc:
        raise SystemExit(f"媒体验收失败\n{exc}") from None
    print(f"media_decode_suite passed={count} temporary_files=released")
