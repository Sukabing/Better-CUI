"""默认独立验证 H3 清单拼接，--cpu 通过隔离后端验证插件注册与实际执行。"""
import argparse
from array import array
from fractions import Fraction
from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import subprocess
import sys
import time
from urllib.parse import urlencode
from urllib.request import Request, urlopen
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]


def media(*args):
    return subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-n", *map(str, args)])


def clip(path, color, tone=None, size="64x48"):
    audio = [] if tone is None else [
        "-f", "lavfi", "-i", f"sine=frequency={tone}:sample_rate=48000:duration=1",
    ]
    media("-f", "lavfi", "-i", f"color=c={color}:s={size}:r=8:d=1", *audio,
          "-c:v", "libx264", "-threads", "2", "-pix_fmt", "yuv420p", "-c:a", "aac", path)


def verify_join(path):
    # 文件名字典序和清单顺序相反。直接检查解码像素与音频，不能只凭退出码断言。
    rgb = media("-i", path, "-vf", "scale=1:1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-")
    assert len(rgb) == 16 * 3 and rgb[0] > 220 and rgb[2] < 25 and rgb[-1] > 220 and rgb[-3] < 25
    pcm = media("-i", path, "-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "s16le", "-")
    assert len(pcm) >= 2 * 2 * 47000


def timing_cases(module):
    """真实 H3 片段对应 52000 点。仅在元数据足以识别尾部填充时启用限制。"""
    video = dict(start_pts=0, duration="1.0")
    audio = dict(codec_name="aac", profile="LC", start_pts=0, time_base="1/32000",
                 sample_rate="32000", duration_ts=52000, nb_frames="52")
    limit = module._aac_samples
    assert limit(video, audio) == 52000  # 声音本身可以比视频长，绝不套用视频时长。
    assert limit(video, dict(audio, time_base="1/90000", duration_ts=146250)) == 52000
    assert limit(dict(video, start_pts=100), audio) is None
    for key in ("time_base", "duration_ts", "sample_rate", "nb_frames", "start_pts"):
        assert limit(video, {k: v for k, v in audio.items() if k != key}) is None
    for bad in (dict(time_base="0/0"), dict(time_base="N/A"), dict(time_base="1/90000"),
                dict(nb_frames=51), dict(nb_frames=53), dict(start_pts=1024), dict(start_pts=-1024),
                dict(profile="HE-AAC"), dict(codec_name="opus"), dict(duration_ts=52224)):
        assert limit(video, dict(audio, **bad)) is None


def preview(path, root):
    return {"gifs": [{"filename": path.name, "subfolder": "/".join(path.parent.relative_to(root).parts),
                      "type": "output", "format": "video/h264-mp4"}]}


def director_case(root, clips, red, blue):
    """合成两段真实 MP4 和官方执行器的文本协议，乱序列出终稿并夹入其他轮次。"""
    folder = root / "minimax_seg_export/20260101_120000_002"
    folder.mkdir(parents=True)
    for i, source in enumerate((red, blue)):
        (folder / f"seg_{i:04}.mp4").write_bytes((clips / source).read_bytes())
    report = "\n".join([
        "Execution path: ComfyUI official MiniMax H3",
        f"Segment mp4 export dir: {folder}",
        f"Segment 2/2: mp4 saved → {folder / 'seg_0001.mp4'}",
        f"Segment 1/2: 一采 mp4 saved → {folder / 'seg_0000_pre.mp4'}",
        f"Segment 1/2: mp4 saved → {folder / 'seg_0000.mp4'}",
        f"Segment 1: mp4 updated after continuity trim → {folder / 'seg_0000.mp4'}",
    ])
    return folder, report


def resource_checks(module, run, request, root):
    """使用很小的预算验证上限，不为故障用例分配超大视频。"""
    import nodes

    def blocked(action, reason="", error=ValueError):
        try:
            action()
        except error as exc:
            assert reason in str(exc), str(exc)
        else:
            raise AssertionError("应中止但意外成功")

    before = set((root / "out").iterdir())
    export = lambda: run(**{**request, "filename": "limited"})
    for name, limit, reason in (
        ("_MAX_SECONDS", 1.5, "累计播放时长"),
        ("_MAX_PIXELS", 2048, ""),  # 部分 ffprobe 会直接拒绝解码
        ("_MAX_INPUT_PIXELS", 4096, "总像素"),
    ):
        with patch.object(module, name, limit):
            blocked(export, reason)

    # 实际子进程写满管道，再尝试休眠。拒绝超量输出时，读端不能等待子进程自然退出。
    children = []
    popen = subprocess.Popen

    def launch(*args, **kwargs):
        child = popen(*args, **kwargs)
        children.append(child)
        return child

    def worker(code, budget):
        cmd = [sys.executable, "-B", "-s", "-c", f"import sys,time; {code}; time.sleep(10)"]
        module._run(cmd, time.monotonic() + budget)

    class Interrupted(BaseException):
        pass

    def interrupt():
        # 使用真实 FFmpeg 进程，模拟 ComfyUI 在输出阶段收到了中断请求。
        if children and children[-1].args[0] == "ffmpeg":
            raise Interrupted()

    with patch.object(module.subprocess, "Popen", launch):
        blocked(lambda: worker("pass", .15), "超时")
        blocked(lambda: worker("sys.stdout.buffer.write(b'x'*1048576)", 5), "输出过大")
        blocked(lambda: worker("sys.stderr.buffer.write(b'x'*1048576)", 5), "探测或拼接失败")
        assert len(children) == 3 and all(c.poll() is not None for c in children)
        with patch.object(nodes, "before_node_execution", interrupt):
            blocked(export, error=Interrupted)
        assert children[-1].args[0] == "ffmpeg" and all(c.poll() is not None for c in children)
        assert all(c.stdout.closed and c.stderr.closed for c in children)

    # 最后一次校验后、发布前仍须响应取消。所有步骤都继承同一个截止时间。
    deadlines = set()
    original = module._concat
    finished = False

    def complete(*args):
        nonlocal finished
        result = original(*args)
        finished = True
        return result

    check_budget = module._check

    def record(deadline):
        deadlines.add(deadline)
        if finished:
            raise Interrupted()
        check_budget(deadline)

    with patch.object(module, "_concat", complete), patch.object(module, "_check", record):
        blocked(export, error=Interrupted)
    assert finished and len(deadlines) == 1
    assert set((root / "out").iterdir()) == before
    print("h3_limits duration=ok pixels=ok deadline=shared pipe=bounded "
          "interrupt=ffmpeg,prepublish children=reaped staging=clean")


def check(root):
    spec = spec_from_file_location("compat_h3", ROOT / "integrations/better_cui_compat/h3.py")
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    timing_cases(module)
    cls = module.NODE_CLASS_MAPPINGS["H3ConcatManifest"]
    fields = cls.INPUT_TYPES()
    saved = json.loads((ROOT / "src/saved_widgets.json").read_text("utf8"))["H3ConcatManifest"]
    assert [(k, v[0]) for k, v in fields["required"].items()] == [(k, v[0]) for k, v in saved.items()]
    assert fields["optional"]["after"][0] == "*" and cls.RETURN_NAMES == ("report", "output_path")
    assert cls.OUTPUT_NODE and cls.RETURN_TYPES == ("STRING", "STRING")
    run = getattr(cls(), cls.FUNCTION)
    clips = root / "clips"
    clips.mkdir()
    red, blue = "z 'red.mp4", "a blue.mp4"
    clip(clips / red, "red", 440)
    clip(clips / blue, "blue", 880)
    clip(clips / "small.mp4", "red", 440, "32x32")
    clip(clips / "silent.mp4", "blue")
    originals = {p: p.read_bytes() for p in clips.iterdir()}
    text = json.dumps({"segments": [red, blue]})
    request = dict(manifest_json=text, manifest_path="", output_dir="out", filename="test",
                   segment_dir="clips", delete_sources=False, skip_signature_check=False, verify=True)
    result = run(**request, after="上游已完成")
    report, path = result["result"]
    assert result["ui"] == preview(Path(path), root)
    assert "16" in report and Path(path) == root / "out/test.mp4"
    first = Path(path).read_bytes()
    verify_join(path)
    # 两段各 48000 点。未修剪时 AAC 解码的尾包会多出 128 点/段。
    track, = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-select_streams", "a:0", "-show_entries",
        "stream=sample_rate,duration_ts,time_base", "-of", "json", str(path)]))["streams"]
    assert Fraction(track["time_base"]) * track["duration_ts"] == 2

    # 两段各五帧，末点不在整毫秒上。排除仅把接缝修正但在最终封装再次舍入的情况。
    fractional = root / "fractional"
    fractional.mkdir()
    for name in ("first.mp4", "second.mp4"):
        media("-f", "lavfi", "-i", "color=s=64x48:r=24:d=0.20", "-f", "lavfi", "-i",
              "anullsrc=r=48000:cl=mono", "-af", "atrim=end_sample=10000", "-c:v", "libx264",
              "-threads", "1", "-c:a", "aac", "-movie_timescale", "1000000", fractional / name)
    cfg = dict(request, segment_dir="fractional", output_dir="timing", filename="submillisecond",
               manifest_json=json.dumps({"segments": ["first.mp4", "second.mp4"]}))
    _, out = run(**cfg)["result"]
    clocks = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_entries",
                       "stream=duration_ts,time_base", "-of", "json", str(out)]))["streams"]
    assert len(clocks) == 2 and all(Fraction(s["time_base"]) * s["duration_ts"] == Fraction(10, 24)
                                    for s in clocks), clocks
    print("h3_fractional frames=10 samples=20000 seconds=5/12")
    # 文件清单路径、无音轨、单个片段和上游 JSON 都应能独立使用。
    silent = json.dumps({"segments": ["silent.mp4"]})
    (root / "list.json").write_text(silent, "utf8")
    for overrides in (dict(filename="silent.mp4", manifest_path="list.json"),
                      dict(filename="report_%Y%m%d", after=silent)):
        _, output = run(**{**request, "verify": False, "manifest_json": "", **overrides})["result"]
        assert Path(output).is_file()

    # 任一失败不得留下半个输出文件或修改已有结果。不要把失败误判成重名拦截。
    invalid = [
        dict(filename="test"), dict(filename="../escape"), dict(filename="CON"), dict(filename="output.mov"),
        dict(output_dir="../other"), dict(segment_dir="C:/"), dict(manifest_path="list.json"),
        dict(manifest_json="", after="普通报告"), dict(manifest_json='{"segments":[],"segments":[]}'),
        dict(manifest_json=json.dumps({"segments": ["../out/test.mp4"]})),
        dict(manifest_json=json.dumps({"segments": [red, "small.mp4"]})),
        dict(manifest_json=json.dumps({"segments": [red, "silent.mp4"]})),
        dict(delete_sources=True), dict(skip_signature_check=True),
    ]
    # VHS 的先后顺序取自外层。内层是同一段的多份文件，封面、无声中间件可已被清理。
    batches = [(True, [str((clips / name).with_suffix(".png")), str(clips / name)]) for name in (red, blue)]
    assert module._vhs_segments(clips, batches) == [red, blue]
    assert module._vhs_segments(clips, batches[::-1]) == [blue, red]
    invalid.extend(dict(manifest_json="", after=entries) for entries in (
        batches[:1], [], [batches[0], (False, batches[1][1])], [batches[0], (True, [])],
        [batches[0], (True, [*batches[1][1], str(clips / red)])], [text, text],
        [(True, [str(root / "other.png"), str(root / "other.mp4")]), batches[1]],
    ))
    invalid.append(dict(filename=["one", "two"]))
    folder, report = director_case(root, clips, red, blue)
    for alias in ("", "minimax_seg_export", "minimax_seg_export/latest",
                  "minimax_seg_export\\latest", folder.relative_to(root).as_posix()):
        assert module._director_segments(root, alias, report) == (folder, ["seg_0000.mp4", "seg_0001.mp4"])
    newer = report.replace("seg_0001.mp4", "seg_0002.mp4").replace("seg_0000.mp4", "seg_0001.mp4")
    assert module._director_segments(root, "", newer)[1] == ["seg_0001.mp4", "seg_0002.mp4"]
    invalid.extend(dict(manifest_json="", segment_dir="", after=bad) for bad in (
        report + "\nPartial run: output contains 1 re-generated clip(s) only.",
        report + "\n" + report.splitlines()[2], report.replace("Segment 2/2:", "Segment 2/3:"),
        report.replace("seg_0001.mp4", "seg_0002.mp4"), report.replace("2/2: mp4", "2/2: 一采 mp4"),
        report.replace("seg_0001.mp4", "../seg_0001.mp4"), report.replace("1: mp4 updated", "2: mp4 updated"),
        report.replace("seg_0001.mp4", "seg_0001_p2.mp4"),
    ))
    invalid.append(dict(manifest_json="", after=report, segment_dir="minimax_seg_export/other"))
    for case in invalid:
        try:
            run(**{**request, "filename": "blocked", **case})
        except ValueError:
            pass
        else:
            raise AssertionError(f"本应拦截的参数 {case}")
    resource_checks(module, run, request, root)
    assert len(list((root / "out").iterdir())) == 3 and Path(path).read_bytes() == first
    assert originals == {p: p.read_bytes() for p in clips.iterdir()}
    print(f"h3_manifest frames=16 order=red-blue audio=yes silent=yes refused={len(invalid)} sources=unchanged")


def cpu_check(root):
    """随机用户与独立目录由 node_stars 创建，仅加载仓库兼容包和固定版 VHS。"""
    import node_stars

    inputs, outputs = root / "input", root / "output"
    inputs.mkdir()
    clips = outputs / "clips"
    clips.mkdir(parents=True)
    red, blue = "red.mp4", "blue.mp4"
    clip(clips / red, "red", 440)
    clip(clips / blue, "blue", 880)
    # 混流从 input 读取原片，拼接从 output 读取。保留两套原始字节，逐份核验。
    for original in clips.iterdir():
        (inputs / original.name).write_bytes(original.read_bytes())
    originals = {p: p.read_bytes() for folder in (inputs, clips) for p in folder.iterdir()}

    def exercise(user, account, env):
        def api(route, body=None):
            data = json.dumps(body).encode() if body is not None else None
            request = Request(node_stars.URL + route, data=data,
                              headers={"Comfy-User": account, "Content-Type": "application/json"})
            with urlopen(request, timeout=30) as response:
                if route == "/interrupt":
                    assert response.status == 200
                    return None
                return json.load(response)

        def queue(prompt, refusal=None, *, interrupt=False, node_id="2"):
            ticket = api("/prompt", {"prompt": prompt})
            assert not ticket.get("node_errors"), ticket.get("node_errors")
            key = ticket["prompt_id"]
            deadline = time.monotonic() + 180
            if interrupt:
                # 临时目录证明这个节点已经开始运行，避免只测到取消尚未执行的队列项。
                while not any((outputs / "joined").glob(".better-cui-*")):
                    if time.monotonic() >= deadline or api("/history/" + key).get(key):
                        raise AssertionError("未观察到 H3 开始处理")
                    time.sleep(.02)
                api("/interrupt", {"prompt_id": key})
            while time.monotonic() < deadline:
                job = api("/history/" + key).get(key)
                if job is not None:
                    status = job["status"]
                    if interrupt:
                        assert not status["completed"] and any(
                            event == "execution_interrupted" and detail["node_id"] == "2"
                            for event, detail in status["messages"]
                        ), status
                        return
                    if refusal:
                        errors = [e for event, e in status["messages"] if event == "execution_error"]
                        assert status["status_str"] == "error" and any(
                            e["node_id"] == "2" and refusal in e["exception_message"] for e in errors
                        ), status
                        return
                    assert status["status_str"] == "success" and status["completed"], status
                    # 两个 API 均需记录同一份可直接下载的视频；不能只检查文字输出。
                    history = job["outputs"]
                    detail = api("/api/jobs/" + key)
                    assert detail["id"] == key and detail["outputs"][node_id] == history[node_id]
                    entry, = history[node_id]["gifs"]
                    if "VHS_VideoCombine" not in {n["class_type"] for n in prompt.values()}:
                        assert detail["preview_output"] == {**entry, "nodeId": node_id, "mediaType": "gifs"}
                    path = outputs / entry["subfolder"] / entry["filename"]
                    assert path.resolve().is_relative_to(outputs.resolve())
                    # 后端会补上视频尺寸与时长，客户端只需四个受控字段。
                    plain = {k: v for k, v in entry.items() if k != "metadata"}
                    assert {"gifs": [plain]} == preview(path, outputs), entry
                    with urlopen(node_stars.URL + "/view?" + urlencode(plain), timeout=15) as response:
                        assert response.read() == path.read_bytes()
                    return history
                time.sleep(.25)
            raise TimeoutError("未收到隔离 CPU 任务的执行记录")

        catalog = api("/object_info")
        registered = {name for name, meta in catalog.items() if meta["category"] == "Better-CUI/compat"}
        assert registered == {"H3ConcatManifest", "MossJSONPage", "MMAudioMuxToSource",
                              "MMAudioTimelineSampler"}, registered
        h3 = catalog["H3ConcatManifest"]
        assert h3["output_node"] and h3["output_name"] == ["report", "output_path"]
        assert h3["is_input_list"] and catalog["VHS_VideoCombine"]["output"] == ["VHS_FILENAMES"]
        assert h3["input"]["optional"]["after"][0] == "*"
        # 真实接线传递 JSON，两个 PreviewAny 从执行历史中读回报告与成片路径。
        graph = {
            "1": {"class_type": "PrimitiveString", "inputs": {
                "value": json.dumps({"segments": [red, blue]})}},
            "2": {"class_type": "H3ConcatManifest", "inputs": {
                "after": ["1", 0], "manifest_path": "", "manifest_json": "", "output_dir": "joined",
                "filename": "two", "delete_sources": False, "verify": True,
                "skip_signature_check": False, "segment_dir": "clips"}},
            "3": {"class_type": "PreviewAny", "inputs": {"source": ["2", 0]}},
            "4": {"class_type": "PreviewAny", "inputs": {"source": ["2", 1]}},
        }
        result = queue(graph)
        target = outputs / "joined/two.mp4"
        assert "16" in result["3"]["text"][0] and Path(result["4"]["text"][0]) == target
        verify_join(target)
        published = target.read_bytes()
        queue(graph, "输出已存在")
        graph["2"]["inputs"].update(filename="forbidden", delete_sources=True)
        queue(graph, "delete_sources")
        graph["1"]["inputs"]["value"] = json.dumps({"segments": [red, blue] * 16})
        graph["2"]["inputs"].update(filename="cancelled", delete_sources=False)
        queue(graph, interrupt=True)
        assert list(target.parent.iterdir()) == [target] and target.read_bytes() == published

        folder, report = director_case(outputs, clips, red, blue)
        graph["1"]["inputs"]["value"] = report
        graph["2"]["inputs"].update(filename="from_director", segment_dir="minimax_seg_export/latest")
        rendered = queue(graph)
        assert "16" in rendered["3"]["text"][0]
        verify_join(outputs / "joined/from_director.mp4")
        for i, name in enumerate((red, blue)):
            assert (folder / f"seg_{i:04}.mp4").read_bytes() == originals[clips / name]

        # 两个有序批次通过实际 VideoCombine 分别导出。每批含封面、无声 MP4 和带声成片，
        # 最终必须只得到两个片段的 16 帧，保留声音，不能误把中间文件当成额外片段。
        settings = {**graph["2"]["inputs"], "filename": "from_vhs", "segment_dir": "parts",
                    "after": ["6", 0]}
        vhs = queue({
            "1": {"class_type": "EmptyImage", "inputs": {
                "width": 64, "height": 48, "batch_size": 8, "color": 0xff0000}},
            "2": {"class_type": "EmptyImage", "inputs": {
                "width": 64, "height": 48, "batch_size": 8, "color": 0x0000ff}},
            "3": {"class_type": "ImageBatch", "inputs": {"image1": ["1", 0], "image2": ["2", 0]}},
            "4": {"class_type": "RebatchImages", "inputs": {"images": ["3", 0], "batch_size": 8}},
            "5": {"class_type": "LoadAudio", "inputs": {"audio": red}},
            "6": {"class_type": "VHS_VideoCombine", "inputs": {
                "images": ["4", 0], "audio": ["5", 0], "frame_rate": 8, "loop_count": 0,
                "filename_prefix": "parts/clip", "format": "video/h264-mp4", "pingpong": False,
                "save_output": True, "pix_fmt": "yuv420p", "crf": 19, "save_metadata": False,
                "trim_to_audio": False}},
            "7": {"class_type": "H3ConcatManifest", "inputs": settings},
        }, node_id="7")
        assert len(vhs["6"]["gifs"]) == 2
        assert all((outputs / item["subfolder"] / item["filename"]).is_file()
                   and item["filename"].endswith("-audio.mp4") for item in vhs["6"]["gifs"])
        combined = outputs / "joined/from_vhs.mp4"
        assert vhs["7"]["gifs"][0]["filename"] == combined.name
        verify_join(combined)

        # 将蓝片的 880 Hz 音轨送进红片。检查解码画面相同，音频主频已替换原来的 440 Hz。
        mux = queue({
            "1": {"class_type": "LoadAudio", "inputs": {"audio": blue}},
            "2": {"class_type": "MMAudioMuxToSource", "inputs": {
                "audio": ["1", 0], "source_video": red, "output_name": "replaced",
                "audio_bitrate": "192k"}},
            "3": {"class_type": "PreviewAny", "inputs": {"source": ["2", 0]}},
        })
        mixed = Path(mux["3"]["text"][0])
        assert mixed.parent == outputs and mixed.is_file()
        assert mux["2"]["gifs"][0]["filename"] == mixed.name

        def video(path):
            return media("-i", path, "-map", "0:v:0", "-c:v", "copy", "-f", "h264", "-")

        assert video(mixed) == video(inputs / red)
        samples = array("h", media("-i", mixed, "-map", "0:a:0", "-ac", "1",
                                   "-ar", "48000", "-f", "s16le", "-"))
        middle = samples[4800:43200]
        crossings = sum(a <= 0 < b for a, b in zip(middle, middle[1:]))
        assert len(middle) == 38400 and abs(crossings / .8 - 880) < 5
        assert all(path.read_bytes() == data for path, data in originals.items())
        print("h3_cpu registered=4 queued=7 interrupted=1 frames=16 order=red-blue collision=refused "
              "delete=refused sources=unchanged mux=video-copy audio=880Hz "
              "director=2 vhs=2 history=match jobs=match view=bytes", flush=True)

    node_stars.check(root, exercise, compat=True, vhs=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--cpu", action="store_true", help="使用隔离 ComfyUI 实测 H3 和混流")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="better-h3-test-") as tmp:
        if args.cpu:
            cpu_check(Path(tmp))
        else:
            folders = SimpleNamespace(get_output_directory=lambda: tmp)
            service = SimpleNamespace(before_node_execution=lambda: None)
            with patch.dict("sys.modules", folder_paths=folders, nodes=service):
                check(Path(tmp))
