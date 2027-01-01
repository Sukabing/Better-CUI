"""用隔离 ComfyUI 保存双声道静音，核对 FLAC、MP3 和 Ogg Opus 中的工作流。

只提交本文件构造的两个四节点任务。可导出六个原文件和期望值，也可在后端存活时
运行已构建的 Rust 测试。不会调用 Cargo、读取个人素材、连接已有服务或打开声卡。
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode
from urllib.request import Request, urlopen

import media_history_suite as suite


WORK = suite.ROOT / "target/parity-0101/sound"
TEST = "app::original_tests::audio_metadata_live"
FORMATS = {"2": ("SaveAudio", "flac"), "3": ("SaveAudioMP3", "mp3"), "4": ("SaveAudioOpus", "opus")}


def request(route, payload=None):
    data = None if payload is None else json.dumps(payload, ensure_ascii=False).encode()
    req = Request(suite.URL + route, data=data, headers={"Content-Type": "application/json"})
    with urlopen(req, timeout=15) as response:
        return response.read() if route.startswith("/view?") else json.load(response)


def graphs(mode, catalog):
    """画布和执行图用同一组参数构造。不同前缀强制保存节点重新执行，防止复用旧元数据。"""
    prompt, nodes, links = {}, [], []

    def add(uid, kind, title, pos, **widgets):
        source = uid == 1
        args, ports = {}, []
        if not source:
            link = uid - 1
            links.append([link, 1, 0, uid, 0, "AUDIO"])
            ports.append(dict(name="audio", type="AUDIO", link=link))
            args["audio"] = ["1", 0]
        args.update(widgets)
        meta = catalog[kind]
        assert list(meta["input"]["required"]) == list(args)
        assert meta["output"] == ["AUDIO"] and meta["output_node"] == (not source)
        for key in widgets:
            kind_id = meta["input"]["required"][key][0]
            ports.append(dict(name=key, type="COMBO" if isinstance(kind_id, list) else kind_id,
                              widget={"name": key}, link=None))
        output = dict(name=meta["output_name"][0], type="AUDIO", links=[1, 2, 3] if source else [], slot_index=0)
        nodes.append(dict(id=uid, type=kind, title=title, pos=pos, size=[330, 142], flags={}, mode=0,
                          order=uid - 1, inputs=ports, outputs=[output], properties={"Node name for S&R": kind},
                          widgets_values=list(widgets.values()), widgets_values_named=widgets))
        # 原版编辑器导出时也会带上节点标题，保证两份图可以逐字段比较。
        prompt[str(uid)] = dict(class_type=kind, inputs=args, _meta={"title": title})

    add(1, "EmptyAudio", "四分之一秒 · 双声道静音", [60, 280], duration=0.25, sample_rate=48000, channels=2)
    for uid, (kind, ext) in FORMATS.items():
        quality = {} if ext == "flac" else {"quality": "128k"}
        add(int(uid), kind, f"保存原件 · {ext.upper()}", [510, 70 + (int(uid) - 2) * 210],
            filename_prefix=f"静音样本/{mode} + {ext}", **quality)
    group = dict(id=1, title="音频导出 · 三种格式", bounding=[24, 6, 860, 660],
                 color="#426789", font_size=24, flags={})
    doc = dict(version=0.4, last_node_id=4, last_link_id=3, nodes=nodes, links=links, groups=[group],
               config={}, extra={"ds": {"scale": 1, "offset": [40, 50]}})
    return prompt, doc if mode == "workflow" else None


def submit(prompt, workflow):
    """无画布时完全省略 extra_data，不能用一个内容为 null 的 workflow 标签替代。"""
    payload = {"prompt": prompt}
    if workflow is not None:
        payload["extra_data"] = {"extra_pnginfo": {"workflow": workflow}}
    job = request("/prompt", payload)["prompt_id"]
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        row = request("/history/" + job).get(job)
        if row is not None:
            assert row["status"]["status_str"] == "success", row["status"]
            info = row["prompt"]
            assert info[1:3] == [job, prompt]
            assert info[3].get("extra_pnginfo", {}).get("workflow") == workflow
            assert set(row["outputs"]) == set(FORMATS)
            record = request("/api/jobs/" + job)
            assert record["status"] == "completed"
            for uid in FORMATS:
                assert row["outputs"][uid]["audio"] == record["outputs"][uid]["audio"]
            return job, row["outputs"]
        time.sleep(.1)
    raise TimeoutError("隔离音频任务未完成")


def probe(path, codec, prompt, workflow):
    """ffprobe 独立读取标签。Ogg Opus 的标签位于音频流，另两种格式位于容器。"""
    result = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-protocol_whitelist", "file", "-of", "json",
        "-show_format", "-show_streams", path], timeout=20))
    stream, = result["streams"]
    assert (stream["codec_name"], stream["channels"], stream["sample_rate"]) == (codec, 2, "48000")
    scope = "stream" if codec == "opus" else "format"
    for source, obj in [("stream", stream), ("format", result["format"])]:
        tags = {key.lower(): val for key, val in obj.get("tags", {}).items()}
        if source == scope:
            assert json.loads(tags["prompt"]) == prompt
            if workflow is not None:
                assert json.loads(tags["workflow"]) == workflow
        else:
            assert "prompt" not in tags and "workflow" not in tags
        if workflow is None:
            assert "workflow" not in tags
    # 使用解码器处理 MP3/Opus 的首尾填充，不以容器总时长估算 PCM 采样数。
    pcm = subprocess.check_output([
        "ffmpeg", "-v", "error", "-nostdin", "-threads", "1", "-protocol_whitelist", "file",
        "-i", path, "-f", "s16le", "-"], timeout=20)
    assert pcm == bytes(12000 * 2 * 2), (path.name, len(pcm), max(pcm))
    print(f"audio_original file={path.name} bytes={path.stat().st_size} tags={scope} samples=12000", flush=True)


def prepare(root, folder, verify):
    verify()
    assert request("/history") == {}
    catalog = {}
    for kind in ["EmptyAudio", *(k for k, _ in FORMATS.values())]:
        meta = request("/object_info/" + kind)[kind]
        assert meta["python_module"] == "comfy_extras.nodes_audio"
        catalog[kind] = meta
    cases = []
    output = (root / "stage/output").resolve()
    for mode in ("workflow", "prompt"):
        verify()
        prompt, workflow = graphs(mode, catalog)
        job, outputs = submit(prompt, workflow)
        for uid, (_, codec) in FORMATS.items():
            asset, = outputs[uid]["audio"]
            assert asset["type"] == "output"
            disk = (output / asset["subfolder"] / asset["filename"]).resolve(strict=True)
            assert disk.is_relative_to(output) and disk.suffix == "." + codec
            raw = request("/view?" + urlencode(asset))
            assert raw == disk.read_bytes()
            path = folder / f"{mode}.{codec}"
            path.write_bytes(raw)
            assert path.read_bytes() == raw
            probe(path, codec, prompt, workflow)
            cases.append(dict(file=path.name, job=job, output=uid, asset=asset, workflow=workflow, prompt=prompt))
    suite.write_json(folder / "catalog.json", catalog)
    suite.write_json(folder / "cases.json", cases)
    return {case["job"] for case in cases}


def verify_legacy(exe, folder, root):
    """由真实静音原件派生两个格式的 UTF 文本样本，不依赖 FFmpeg 的隐式标签复制。
    通过普通版命令行导出执行图，与提交前保存的期望值比较，不能以解析器自检代替。
    """
    cases = json.loads((folder / "cases.json").read_bytes())
    sources = [c for c in cases if c["file"].endswith(".flac")]
    assert len(sources) == 2
    for case in sources:
        source = folder / case["file"]
        tags = []
        for field in ("prompt", "workflow"):
            if case[field] is not None:
                body = json.dumps(case[field], ensure_ascii=False, separators=(",", ":"))
                tags.extend(["-metadata", field + "=" + body])
        for ext, options in [("ogg", ["-c:a", "libvorbis"]),
                             ("mp3", ["-c:a", "libmp3lame", "-id3v2_version", "3"])]:
            dst = root / f"nonascii-{source.stem}.{ext}"
            out = root / (dst.name + ".json")
            subprocess.run(["ffmpeg", "-nostdin", "-n", "-v", "error", "-protocol_whitelist", "file",
                            "-i", source, "-map_metadata", "-1", *options, *tags, dst], check=True, timeout=20)
            subprocess.run([exe, dst, "--catalog", folder / "catalog.json", "--export-api", out],
                           check=True, timeout=30)
            assert json.loads(out.read_bytes()) == case["prompt"]
    print("audio_legacy vorbis=2 id3v23=2 unicode=match api=exact", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="Windows 上绕过阻塞的 WMI 查询")
    parser.add_argument("--export-dir", type=Path, help="新建目录保存六个原件、cases.json 和 catalog.json")
    parser.add_argument("--exe", type=Path, help="另测普通版从 Vorbis 和 ID3v2.3 恢复中文执行图")
    parser.add_argument("--test-exe", type=Path, help="已构建的 Rust 测试程序")
    args = parser.parse_args()
    if not __debug__ or not (args.test_exe or args.export_dir):
        parser.error("请指定 --export-dir 或 --test-exe，勿使用 Python -O")
    if not (suite.COMFY / "main.py").is_file() or (suite.COMFY / "extra_model_paths.yaml").exists():
        parser.error("需要不含额外模型路径配置的 target/comfy-test")
    if not all(shutil.which(tool) for tool in ("ffmpeg", "ffprobe")):
        parser.error("需要 ffmpeg 和 ffprobe")
    if args.export_dir and args.export_dir.exists():
        parser.error("请提供尚不存在的导出目录")
    suite.PORT = 18239
    suite.URL = f"http://{suite.HOST}:{suite.PORT}"
    WORK.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=WORK, prefix="audio-") as temp:
        root = Path(temp)
        folder = args.export_dir.resolve() if args.export_dir else root / "cases"
        # 仅本进程及其子进程生效。与历史测试共用随机账号、端口占用检查和进程回收。
        for key in list(os.environ):
            if key.upper().startswith("BETTER_CUI_") or key.upper().endswith("_PROXY") or key == "PYTHONPATH":
                del os.environ[key]
        os.environ.update(TEMP=temp, TMP=temp, TMPDIR=temp, PYTHONUTF8="1", NO_PROXY="127.0.0.1,localhost",
                          HF_HUB_OFFLINE="1", CUDA_VISIBLE_DEVICES="-1", HF_HOME=str(root / "hf"),
                          TORCH_HOME=str(root / "torch"), OMP_NUM_THREADS="1", MKL_NUM_THREADS="1")
        if args.test_exe:
            exe = root / ("audio-test.exe" if os.name == "nt" else "audio-test")
            shutil.copy2(args.test_exe, exe)
            tests = subprocess.check_output([exe, "--ignored", "--list"], cwd=root, timeout=20, encoding="utf8")
            if TEST + ": test" not in tests.splitlines():
                parser.error("测试程序缺少 " + TEST)
        with suite.backend(root, args.no_wmi) as (_, verify):
            folder.mkdir(parents=True)
            jobs = prepare(root, folder, verify)
            if args.exe:
                verify_legacy(args.exe.resolve(strict=True), folder, root)
            verify()
            assert len(jobs) == 2 and set(request("/history")) == jobs
            if args.test_exe:
                result = subprocess.run([exe, "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1"],
                                        env={**os.environ, "BETTER_CUI_TEST_SERVER": suite.URL,
                                             "BETTER_CUI_AUDIO_CASES": str(folder)}, cwd=root, timeout=120,
                                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf8", errors="replace")
                print(result.stdout, flush=True)
                result.check_returncode()
                # libtest 的空过滤和某些测试提前返回都可能成功，必须看到六件完整读回。
                assert "test result: ok. 1 passed;" in result.stdout
                assert "audio_metadata_live files=6 graphs=6 submitted=0" in result.stdout
                # 再用禁用外部解码器的新进程走素材请求路径，包括无法本地播放的 Opus。
                asset = subprocess.run([exe, "--ignored", "--exact",
                                        "app::assets::placement::tests::metadata_without_player", "--nocapture"],
                                       env={**os.environ, "BETTER_CUI_TEST_SERVER": suite.URL,
                                            "BETTER_CUI_INTERNAL_ONLY": "1", "BETTER_CUI_AUDIO_CASES": str(folder)},
                                       cwd=root, timeout=90, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                       encoding="utf8", errors="replace")
                print(asset.stdout, flush=True)
                asset.check_returncode()
                assert "test result: ok. 1 passed;" in asset.stdout
                assert "assets_audio graphs=6 external_decoder=disabled submitted=0" in asset.stdout
                verify()
                assert set(request("/history")) == jobs
    print(f"audio_workflow jobs=2 files=6 workflow=3 prompt_only=3 raw=exact rust={int(bool(args.test_exe))} backend=stopped")


if __name__ == "__main__":
    main()
