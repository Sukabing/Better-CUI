"""用合成 PNG 测试默认文件列表和 --indexed 独立资产索引中的 Rust 预览。

使用 target/test-venv 的 Python。--prepare-only 只核对隔离服务，--test-exe 指向
已编译的 Rust 单元测试程序。--reuse 在普通模式之后追加原件复用测试，需 ffmpeg。
退出时停止本轮后端并清理临时素材。
"""
import argparse
from io import BytesIO
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode
from urllib.request import Request, urlopen

from PIL import Image

import media_history_suite as isolated


PORT = 18236
URL = f"http://127.0.0.1:{PORT}"
CASE = "app::assets::tests::local_asset_browser"
MARKER = "assets_live inputs=2 outputs=1 preview=ok"
INPUTS = (("样片 A.png", (96, 64), "#E24C36"), ("blue.png", (64, 96), "#2563EB"))
OUTPUT = {"filename": "card_00001_.png", "subfolder": "gallery", "type": "output"}
SIZE, COLOR = (128, 80), "#20C080"
NESTED = "nested/blue.png"
NESTED_SIZE, NESTED_COLOR = (96, 64), "#B08020"


def api(path, payload=None, *, owner=None):
    req = Request(URL + path)
    if owner:
        req.add_header("Comfy-User", owner)
    if payload is not None:
        req.add_header("Content-Type", "application/json")
        req.data = json.dumps(payload).encode()
    with urlopen(req, timeout=10) as response:
        return json.load(response)


def check_png(desc, size, color):
    """核对服务实际返回的完整 PNG，覆盖空格、中文路径以及输出子目录。"""
    with urlopen(URL + "/view?" + urlencode(desc), timeout=10) as response:
        data = response.read()
    with Image.open(BytesIO(data)) as im:
        assert im.format == "PNG" and im.size == size
        assert im.convert("RGB").tobytes() == Image.new("RGB", size, color).tobytes()


def prepare(verify, indexed=False):
    verify()
    inputs = api("/internal/files/input")
    print("assets_inputs", len(inputs), flush=True)
    assert inputs[:2] == [f"{name} [input]" for name, _, _ in INPUTS]
    for name, size, color in INPUTS:
        check_png({"filename": name, "subfolder": "", "type": "input"}, size, color)

    # 此处只提交一次预设图。已完成任务的列表接口仅返回代表图，另取详情核对输出。
    graph = {
        "1": {"class_type": "EmptyImage", "inputs": {
            "width": SIZE[0], "height": SIZE[1], "batch_size": 1, "color": int(COLOR[1:], 16),
        }},
        "2": {"class_type": "SaveImage", "inputs": {
            "images": ["1", 0], "filename_prefix": "gallery/card",
        }},
    }
    if indexed:
        graph["3"] = {"class_type": "EmptyImage", "inputs": {
            "width": 80, "height": 64, "batch_size": 1, "color": 0xA03070}}
        graph["4"] = {"class_type": "SaveImage", "inputs": {
            "images": ["3", 0], "filename_prefix": "gallery/extra"}}
    verify()
    assert not api("/history")
    job = api("/prompt", {"prompt": graph})["prompt_id"]
    deadline = time.monotonic() + 45
    while True:
        detail = api("/api/jobs/" + job)
        if detail["status"] == "completed":
            break
        if detail["status"] not in ("pending", "in_progress") or time.monotonic() >= deadline:
            raise RuntimeError(f"隔离服务的色卡任务未完成，状态为 {detail['status']}")
        time.sleep(.15)
    page = api("/api/jobs?status=completed")
    entry, = page["jobs"]
    assert page["pagination"]["total"] == 1 and not page["pagination"]["has_more"]
    assert entry["id"] == job and entry["status"] == "completed"
    assert entry["outputs_count"] == entry["previewable_outputs_count"] == (2 if indexed else 1)
    preview = entry["preview_output"]
    if not indexed:
        assert preview["nodeId"] == "2" and preview["mediaType"] == "images"
        assert all(preview[k] == v for k, v in OUTPUT.items())
    image, = detail["outputs"]["2"]["images"]
    assert all(image[k] == v for k, v in OUTPUT.items())
    check_png(OUTPUT, SIZE, COLOR)
    return job


def check_index(owner, job, verify):
    """核实当前后端的真实游标、分组和原件，绝不使用服务返回的任意预览 URL。"""
    from uuid import UUID

    def page(tags, cursor=None):
        params = dict(include_public="false", limit=100, sort="created_at", tags_any=tags,
                      tags_none="missing")
        if cursor:
            params["after"] = cursor
        return api("/api/assets?" + urlencode(params), owner=owner)

    # 服务启动后的文件扫描和任务结束后的入库都可能延后。
    end = time.monotonic() + 45
    while True:
        verify()
        inputs, outputs = page("input"), page("output,temp")
        if inputs["total"] == 102 and outputs["total"] == 2:
            break
        if time.monotonic() >= end:
            raise RuntimeError(f"索引不完整 inputs={inputs['total']} outputs={outputs['total']}")
        time.sleep(.2)
    assert len(inputs["assets"]) == 100 and inputs["has_more"] and inputs["next_cursor"]
    tail = page("input", inputs["next_cursor"])
    assert len(tail["assets"]) == 2 and not tail["has_more"]
    assert len({v["id"] for v in inputs["assets"] + tail["assets"]}) == 102
    assert {v["name"] for v in tail["assets"]} == {"fixture-001.png", "fixture-000.png"}
    same_name = [record for record in inputs["assets"] if record.get("loader_path") in ("blue.png", NESTED)]
    assert len(same_name) == 2 and {v["loader_path"] for v in same_name} == {"blue.png", NESTED}
    # /view 把 filename 取 basename，必须单独给 subfolder，才能对照真正的子目录文件。
    check_png({"filename": "blue.png", "type": "input", "subfolder": "nested"}, NESTED_SIZE, NESTED_COLOR)
    assert not outputs["has_more"] and all(v["job_id"] == job for v in outputs["assets"])
    expected = {"card_00001_.png": (SIZE, COLOR), "extra_00001_.png": ((80, 64), "#A03070")}
    expected["blue.png"] = INPUTS[1][1:]
    expected[NESTED] = (NESTED_SIZE, NESTED_COLOR)
    for record in outputs["assets"] + same_name:
        file_id = UUID(record["id"])
        size, color = expected.pop(record["loader_path"] if "input" in record["tags"] else record["name"])
        req = Request(URL + f"/api/assets/{file_id}/content?disposition=inline",
                      headers={"Comfy-User": owner})
        with urlopen(req, timeout=10) as response:
            with Image.open(BytesIO(response.read())) as image:
                assert image.size == size
                assert image.convert("RGB").tobytes() == Image.new("RGB", size, color).tobytes()
    assert not expected
    print("assets_index_fixture pages=2 inputs=102 outputs=2 content=exact", flush=True)


def check_placement(export, verify, original_job):
    """只读取拖放生成的单节点图，严格核对后用两个公开内置节点验证实际输入像素。"""
    if export is None:
        # 准备模式独立检查本版本后端允许在 LoadImage 中使用子目录路径。
        path = NESTED
    else:
        data = json.loads(export.read_bytes())
        loader, = data.values()
        assert loader["class_type"] == "LoadImage" and loader["inputs"] == {"image": NESTED}
        path = loader["inputs"]["image"]
    graph = {
        "1": {"class_type": "LoadImage", "inputs": {"image": path}},
        "2": {"class_type": "PreviewImage", "inputs": {"images": ["1", 0]}},
    }
    verify()
    assert list(api("/history")) == [original_job]
    job = api("/prompt", {"prompt": graph})["prompt_id"]
    deadline = time.monotonic() + 45
    while True:
        detail = api("/api/jobs/" + job)
        if detail["status"] == "completed":
            break
        if detail["status"] not in ("pending", "in_progress") or time.monotonic() >= deadline:
            raise RuntimeError("拖入子目录后的预览没有完成")
        time.sleep(.15)
    image, = detail["outputs"]["2"]["images"]
    assert image["type"] == "temp"
    check_png(image, NESTED_SIZE, NESTED_COLOR)
    assert set(api("/history")) == {original_job, job}
    print(f"assets_nested from_rust={export is not None} same_name=2 pixels=exact", flush=True)


def reuse_outputs(folder, verify, original_job, account, exe):
    """只处理本轮服务真实写出的三个新文件。原色卡及两个输入在测试前后须逐字节一致。"""
    def node(kind, **fields):
        return {"class_type": kind, "inputs": fields}

    output = folder / "stage/output/gallery"
    inputs = folder / "stage/input"
    originals = {path.name: path.read_bytes() for path in inputs.iterdir() if path.is_file()}
    assert set(originals) == {row[0] for row in INPUTS}
    original = output / OUTPUT["filename"]
    with Image.open(original) as im:
        assert "prompt" in im.info
    jobs = {original_job}
    files = [
        ("plain_00001_.png", {
            "1": node("EmptyImage", width=96, height=64, batch_size=1, color=0x7080F0),
            "2": node("SaveImage", images=["1", 0], filename_prefix="gallery/plain")}),
        ("silent_00001.flac", {
            "1": node("EmptyAudio", duration=1.0, sample_rate=44100, channels=2),
            "2": node("SaveAudio", audio=["1", 0], filename_prefix="gallery/silent")}),
        ("clip_00001_.mp4", {
            "1": node("EmptyImage", width=128, height=80, batch_size=4, color=0x3090D0),
            "2": node("CreateVideo", images=["1", 0], fps=4.0),
            "3": node("SaveVideo", video=["2", 0], filename_prefix="gallery/clip",
                      **{"format": "mp4", "format.codec": "auto"})}),
    ]
    for name, graph in files:
        verify()
        target = output / name
        assert not target.exists()
        job = api("/prompt", {"prompt": graph})["prompt_id"]
        jobs.add(job)
        deadline = time.monotonic() + 45
        while True:
            detail = api("/api/jobs/" + job)
            if detail["status"] == "completed":
                break
            if detail["status"] not in ("pending", "in_progress") or time.monotonic() >= deadline:
                raise RuntimeError(f"{name} 任务失败，状态为 {detail['status']}")
            time.sleep(.15)
        assert target.is_file() and not target.is_symlink()
        # 仅在独立目录里移除额外样本内嵌的图。保留原色卡的提示词以测试节点替换优先级。
        clean = folder / name
        if name.endswith(".png"):
            with Image.open(target) as im:
                Image.frombytes("RGB", im.size, im.convert("RGB").tobytes()).save(clean)
        else:
            stream = "0:a:0" if name.endswith(".flac") else "0:v:0"
            subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-n", "-protocol_whitelist", "file",
                            "-i", target, "-map", stream, "-map_metadata", "-1", "-map_metadata:s", "-1",
                            "-c", "copy", clean], check=True, timeout=20)
        clean.replace(target)
    expected = [output / files[0][0], original, output / files[1][0], output / files[2][0]]
    content = [path.read_bytes() for path in expected]
    assert len(jobs) == 4 and set(api("/history")) == jobs
    page = api("/api/jobs?status=completed")
    assert {job["preview_output"]["filename"] for job in page["jobs"]} == {p.name for p in expected}
    for path, data in zip(expected, content):
        with urlopen(URL + "/view?" + urlencode({**OUTPUT, "filename": path.name}), timeout=10) as response:
            assert response.read() == data
    print("assets_reuse_fixture png=2 flac=1 mp4=1 submitted=4", flush=True)
    if exe is None:
        return
    verify()
    # 提供一份带提示词的输入，和生成结果分别验证引用、复制及空白处读图。
    originals["embedded-card.png"] = original.read_bytes()
    with (inputs / "embedded-card.png").open("xb") as f:
        f.write(originals["embedded-card.png"])
    export = run_test(exe.resolve(), folder, False, account, reuse=True)
    verify()
    # 按加载器真正返回的名字逐一读取目录。撤销只回退节点，三份上传应还在，两个注解不得增加文件。
    attached = json.loads(export.read_bytes())
    assert len(attached) == len(set(attached)) == 5
    video_path = attached.pop()
    image_path = attached.pop(1)
    assert video_path == "gallery/clip_00001_.mp4 [output]"
    assert image_path == "gallery/card_00001_.png [output]"
    assert all(Path(name).name == name for name in attached)
    after = {path.name: path.read_bytes() for path in inputs.iterdir() if path.is_file()}
    assert set(after) == set(originals).union(attached)
    assert not set(originals).intersection(attached)
    assert all(after[name] == data for name, data in originals.items())
    assert [after[name] for name in attached] == [content[i] for i in (0, 2, 3)]
    assert [path.read_bytes() for path in expected] == content
    assert set(api("/history")) == jobs
    print("assets_reuse_verified files=3 references=2 bytes=exact originals=unchanged resubmitted=0", flush=True)
    # 先证明拖放本身没有提交，再单独验证已核对的两个注解被原版加载器正确识别。
    verify()
    graph = {
        "1": node("LoadImage", image=image_path),
        "2": node("LoadVideo", file=video_path),
        "3": node("GetVideoComponents", video=["2", 0]),
        "4": node("PreviewImage", images=["1", 0]),
        "5": node("PreviewImage", images=["3", 0]),
    }
    job = api("/prompt", {"prompt": graph})["prompt_id"]
    deadline = time.monotonic() + 45
    while True:
        detail = api("/api/jobs/" + job)
        if detail["status"] == "completed":
            break
        if detail["status"] not in ("pending", "in_progress") or time.monotonic() >= deadline:
            raise RuntimeError("后端未能加载带目录注解的原件")
        time.sleep(.15)
    image, = detail["outputs"]["4"]["images"]
    check_png(image, SIZE, COLOR)
    frames = detail["outputs"]["5"]["images"]
    assert len(frames) == 4
    for frame in frames:
        with urlopen(URL + "/view?" + urlencode(frame), timeout=10) as response:
            with Image.open(BytesIO(response.read())) as im:
                assert im.size == (128, 80)
                # 源是有损 H.264 色卡。限定每个通道的误差，不要求 YUV 转换可逆。
                for (lo, hi), target in zip(im.convert("RGB").getextrema(), (48, 144, 208), strict=True):
                    assert target - 8 <= lo <= hi <= target + 8
    assert set(api("/history")) == jobs | {job}
    print("assets_annotated png=exact video_frames=4 submitted=1", flush=True)


def run_test(exe, folder, indexed, account, *, reuse=False):
    case = "app::assets::tests::indexed_asset_browser" if indexed else CASE
    marker = "assets_indexed inputs=102 pages=2 outputs=2 groups=1 pixels=ok owner_reset=ok" if indexed else MARKER
    if reuse:
        case = "app::assets::tests::reuse_asset_outputs"
        marker = "assets_reuse copied=3 references=2 rejected=1 input_graph=ok undo=ok"
    export = folder / ("reuse.json" if reuse else "placement.api.json")
    assert not export.exists()
    result = subprocess.run(
        [exe, "--exact", case, "--ignored", "--nocapture", "--test-threads=1"],
        env={**os.environ, "BETTER_CUI_ASSETS_TEST": URL, "BETTER_CUI_ASSETS_OWNER": account,
             "BETTER_CUI_ASSETS_EXPORT": str(export)}, cwd=folder, timeout=120,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf8", errors="replace",
    )
    print(result.stdout, flush=True)
    result.check_returncode()
    # libtest 过滤到 0 项也能返回成功。同时要求真实预览断言的标志和唯一的通过记录。
    if marker not in result.stdout or "test result: ok. 1 passed;" not in result.stdout:
        raise RuntimeError(f"{case} 未执行或缺少资产预览验证标志")
    return export


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--test-exe", type=Path)
    modes.add_argument("--prepare-only", action="store_true")
    scenario = parser.add_mutually_exclusive_group()
    scenario.add_argument("--indexed", action="store_true", help="开启独立素材索引，额外检查分页和多输出")
    scenario.add_argument("--reuse", action="store_true", help="普通模式后检查生成的图片、音视频拖放与撤销")
    parser.add_argument("--temp-root", type=Path, default=isolated.ROOT / "target")
    parser.add_argument("--no-wmi", action="store_true", help="Windows 上使用备用系统信息查询")
    args = parser.parse_args()
    if not __debug__:
        parser.error("请勿关闭 Python 断言")
    if args.test_exe and not args.test_exe.is_file():
        parser.error("--test-exe 必须指向已构建的 Rust 单元测试程序")

    # 复用媒体验收的独占绑定、随机用户身份检查和进程清理。使用 CPU、--offline
    # 与隔离数据库。默认保持原版关闭资产 API 的配置，--indexed 仅在临时目录建库。
    isolated.PORT, isolated.URL = PORT, URL
    os.environ.update(CUDA_VISIBLE_DEVICES="-1", OMP_NUM_THREADS="1", MKL_NUM_THREADS="1",
                      HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1")
    with TemporaryDirectory(prefix="better-cui-assets-", dir=args.temp_root.resolve()) as temp:
        folder = Path(temp)
        inputs = folder / "stage/input"
        inputs.mkdir(parents=True)
        # /internal/files/input 只列顶层且按修改时间倒排。固定时间差消除文件系统精度影响。
        for i, (name, size, color) in enumerate(INPUTS):
            path = inputs / name
            Image.new("RGB", size, color).save(path)
            stamp = 1700000000 - i * 60
            os.utime(path, (stamp, stamp))
        if args.indexed:
            # 同名不同图。子目录输入位于索引首屏，不属于传统 /internal/files/input 顶层清单。
            nested = inputs / NESTED
            nested.parent.mkdir()
            Image.new("RGB", NESTED_SIZE, NESTED_COLOR).save(nested)
            os.utime(nested, (1699999800, 1699999800))
            for i in range(99):
                path = inputs / f"fixture-{i:03}.png"
                Image.new("RGB", (32, 32), (i, 31, 60)).save(path)
                os.utime(path, (1600000000 + i, 1600000000 + i))
        with isolated.backend(folder, args.no_wmi, indexed=args.indexed) as (account, verify):
            assert api("/api/features")["assets"] == args.indexed
            job = prepare(verify, args.indexed)
            if args.indexed:
                check_index(account, job, verify)
            original = api("/internal/files/input")
            assert len(original) == (101 if args.indexed else 2)
            verify()
            export = None
            if args.test_exe:
                export = run_test(args.test_exe.resolve(), folder, args.indexed, account)
            # 浏览预览不能额外提交，也不能上传或覆盖输入。
            verify()
            assert list(api("/history")) == [job]
            assert api("/internal/files/input") == original
            for name, size, color in INPUTS:
                check_png({"filename": name, "type": "input"}, size, color)
            if args.indexed:
                check_placement(export, verify, job)
            print(f"assets_fixture inputs={102 if args.indexed else 2} outputs={2 if args.indexed else 1} "
                  f"png=exact submitted={2 if args.indexed else 1}", flush=True)
            if args.reuse:
                reuse_outputs(folder, verify, job, account, args.test_exe)


if __name__ == "__main__":
    main()
