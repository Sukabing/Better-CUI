"""用合成 PNG 测试默认文件列表和 --indexed 独立资产索引中的 Rust 预览。

使用 target/test-venv 的 Python。--prepare-only 只核对隔离服务，--test-exe 指向
已编译的 Rust 单元测试程序。两种模式都在退出时停止本轮后端并清理临时素材。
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


def run_test(exe, folder, indexed, account):
    case = "app::assets::tests::indexed_asset_browser" if indexed else CASE
    marker = "assets_indexed inputs=102 pages=2 outputs=2 groups=1 pixels=ok owner_reset=ok" if indexed else MARKER
    export = folder / "placement.api.json"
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
    parser.add_argument("--indexed", action="store_true", help="开启独立素材索引，额外检查分页和多输出")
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


if __name__ == "__main__":
    main()
