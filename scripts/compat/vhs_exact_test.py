"""同一组合成图在两个隔离的 CPU ComfyUI 中回放。只加载固定 VHS，不加载模型。"""
import argparse
from contextlib import contextmanager
from fractions import Fraction
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.request import Request, urlopen
from uuid import uuid4
import wave

from mmaudio_real import ROOT, SERVICE, VHS, stage_vhs

PORT = 18229


@contextmanager
def server(folder, exact, no_wmi):
    """每次只加载一种实现，通过临时随机用户验证端口归属。"""
    stage_vhs(folder / "custom_nodes", exact)
    token = uuid4().hex
    for name in ("input", "output", "user", "tmp"):
        (folder / name).mkdir()
    (folder / "user" / token).mkdir()
    (folder / "user/users.json").write_text(json.dumps({token: "audio"}), "utf8")

    def api(path, obj=None):
        req = Request(f"http://127.0.0.1:{PORT}/{path}",
                      json.dumps(obj).encode() if obj else None,
                      headers={"Comfy-User": token, "Content-Type": "application/json"})
        with urlopen(req, timeout=30) as response:
            return json.load(response)

    env = {**os.environ, "CUDA_VISIBLE_DEVICES": "-1", "PYTHONDONTWRITEBYTECODE": "1",
           "TMP": str(folder / "tmp"), "TEMP": str(folder / "tmp"), "HF_HUB_OFFLINE": "1"}
    cmd = [sys.executable, "-B", "-s", "-X", "utf8"]
    if os.name == "nt":
        cmd[0] = sys._base_executable
        env["PYTHONPATH"] = str(Path(sys.prefix) / "Lib/site-packages")
    if no_wmi:
        cmd += ["-c", "import os,sys,runpy;sys.modules['_wmi']=None;sys.argv.pop(0);"
                "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd += [str(SERVICE), "--base-directory", str(folder), "--listen", "127.0.0.1",
            "--port", str(PORT), "--cpu", "--offline", "--disable-auto-launch", "--multi-user",
            "--database-url", "sqlite:///:memory:", "--user-directory", str(folder / "user"),
            "--temp-directory", str(folder / "tmp"), "--disable-all-custom-nodes",
            "--whitelist-custom-nodes", VHS]
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", PORT))
    with (folder / "service.log").open("xb") as log:
        proc = subprocess.Popen(cmd, cwd=ROOT, env=env, stdin=subprocess.DEVNULL, stdout=log,
                                stderr=subprocess.STDOUT, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            deadline = time.monotonic() + 180
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError("隔离服务意外退出")
                try:
                    users = api("users")["users"]
                except OSError:
                    time.sleep(.3)
                    continue
                if token not in users:
                    raise RuntimeError("回环端口不属于本次启动的服务")
                break
            else:
                raise TimeoutError("服务启动超时")
            catalog = api("object_info")
            assert catalog["VHS_VideoCombine"]["python_module"] == f"custom_nodes.{VHS}"
            assert [d["type"] for d in api("system_stats")["devices"]] == ["cpu"]
            yield api
        except Exception:
            print((folder / "service.log").read_text("utf8", errors="replace")[-1600:])
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=30)


def run(api, folder, frames, fps, rate, delta, trim=False):
    """末尾注入短脉冲。解码时同时核对有声尾端和编解码器补齐的空样本。"""
    from array import array
    expected = int(Fraction(frames * rate, 1) / fps + Fraction(1, 2))
    samples = expected + delta
    name = f"clip-{frames}-{rate}-{delta}-{trim}.wav"
    signal = array("h", [0]) * samples
    for i in range(1, min(samples, expected, 800)):
        signal[min(samples, expected) - i] = 13000 if i % 32 < 16 else -13000
    with wave.open(str(folder / "input" / name), "wb") as wav:
        wav.setparams((1, 2, rate, 0, "NONE", ""))
        wav.writeframes(signal.tobytes())
    graph = {
        "1": {"class_type": "EmptyImage", "inputs": {"width": 64, "height": 64,
                                                       "batch_size": frames, "color": 0}},
        "2": {"class_type": "LoadAudio", "inputs": {"audio": name}},
        "3": {"class_type": "VHS_VideoCombine", "inputs": {
            "images": ["1", 0], "audio": ["2", 0], "frame_rate": float(fps), "loop_count": 0,
            "filename_prefix": "combined", "format": "video/h264-mp4", "pix_fmt": "yuv420p",
            "crf": 19, "save_metadata": True, "trim_to_audio": trim, "pingpong": False, "save_output": False}},
    }
    job = api("prompt", {"prompt": graph})["prompt_id"]
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        entry = api(f"history/{job}").get(job)
        if entry:
            break
        time.sleep(.1)
    else:
        raise TimeoutError("VHS 未在规定时间内结束")
    assert entry["status"]["completed"]
    item, = entry["outputs"]["3"]["gifs"]
    assert item["type"] == "temp" and item["format"] == "video/h264-mp4"
    path = Path(item["fullpath"]).resolve(strict=True)
    assert path.is_relative_to(folder)
    video, audio = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_streams", "-of", "json", path], timeout=60))["streams"]
    assert audio["codec_name"] == "aac" and int(audio["sample_rate"]) == rate
    assert audio["start_pts"] == video["start_pts"] == 0
    ticks = int(audio["duration_ts"]) * Fraction(audio["time_base"]) * rate
    duration = int(video["duration_ts"]) * Fraction(video["time_base"])
    if not trim:
        assert int(video["nb_frames"]) == frames and duration == frames / fps
    packets = subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-i", path, "-map", "0:v",
                                       "-c", "copy", "-f", "hash", "-hash", "sha256", "-"], timeout=60)
    raw = subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-i", path, "-map", "0:a",
                                   "-f", "s16le", "-"], timeout=60)
    decoded = array("h", raw)
    return expected, ticks, duration, packets, hashlib.sha256(raw).digest(), decoded


def check(no_wmi):
    # 对照组复现原版截尾、主动裁画面和分数帧率封装。不要把未修复的结果当作合格标准。
    base = [(1500, Fraction(25), 44100, 0, False), (37, Fraction(24), 48000, -24000, True)]
    cases = [(n, f, r, d, False) for n, f in ((37, Fraction(24)), (47, Fraction(30000, 1001)))
             for r in (44100, 48000) for d in (0, -r // 2, r // 2)]
    original = {}
    for exact in (False, True):
        with TemporaryDirectory(prefix="vhs-cpu-") as tmp:
            folder = Path(tmp).resolve()
            with server(folder, exact, no_wmi) as api:
                for case in base + cases:
                    count, ticks, length, packets, digest, decoded = run(api, folder, *case)
                    if not exact:
                        original[case] = length, packets, ticks, digest
                        if case == base[0]:
                            print(f"baseline minute_delta={ticks-count}", flush=True)
                        continue
                    assert (length, packets) == original[case][:2]
                    if case[-1]:
                        assert (ticks, digest) == original[case][2:]
                        continue
                    assert ticks == count and 0 <= len(decoded) - count < 1024, (case, count, ticks)
                    end = min(count + case[3], count)
                    assert max(map(abs, decoded[end-600:end])) > 2000
                    if case[3] < 0:
                        assert max(map(abs, decoded[count-600:count])) < 10
                    if case == base[0]:
                        print(f"exact minute_samples={ticks} delta=0 tail=signal", flush=True)
    print("vhs_compare originals=14 patched=14 packets=match trim=unchanged short_cases=12")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("测试依赖断言，请勿使用 -O")
    parser = argparse.ArgumentParser()
    parser.add_argument("--no-wmi", action="store_true")
    check(parser.parse_args().no_wmi)
