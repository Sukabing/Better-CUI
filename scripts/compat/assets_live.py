"""用合成 PNG 测试默认 ComfyUI 文件列表、已完成任务及 Rust 资产预览。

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


def api(path, payload=None):
    req = Request(URL + path)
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


def prepare(verify):
    verify()
    inputs = api("/internal/files/input")
    print("assets_inputs", json.dumps(inputs, ensure_ascii=False), flush=True)
    assert inputs == [f"{name} [input]" for name, _, _ in INPUTS]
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
    print("assets_jobs", json.dumps(page, ensure_ascii=False), flush=True)
    entry, = page["jobs"]
    assert page["pagination"]["total"] == 1 and not page["pagination"]["has_more"]
    assert entry["id"] == job and entry["status"] == "completed"
    assert entry["outputs_count"] == entry["previewable_outputs_count"] == 1
    preview = entry["preview_output"]
    assert preview["nodeId"] == "2" and preview["mediaType"] == "images"
    assert all(preview[k] == v for k, v in OUTPUT.items())
    image, = detail["outputs"]["2"]["images"]
    assert all(image[k] == v for k, v in OUTPUT.items())
    check_png(OUTPUT, SIZE, COLOR)
    return job


def run_test(exe, folder):
    result = subprocess.run(
        [exe, "--exact", CASE, "--ignored", "--nocapture", "--test-threads=1"],
        env={**os.environ, "BETTER_CUI_ASSETS_TEST": URL}, cwd=folder, timeout=120,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf8", errors="replace",
    )
    print(result.stdout, flush=True)
    result.check_returncode()
    # libtest 过滤到 0 项也能返回成功。同时要求真实预览断言的标志和唯一的通过记录。
    if MARKER not in result.stdout or "test result: ok. 1 passed;" not in result.stdout:
        raise RuntimeError(f"{CASE} 未执行或缺少资产预览验证标志")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--test-exe", type=Path)
    modes.add_argument("--prepare-only", action="store_true")
    parser.add_argument("--temp-root", type=Path, default=isolated.ROOT / "target")
    parser.add_argument("--no-wmi", action="store_true", help="Windows 上使用备用系统信息查询")
    args = parser.parse_args()
    if not __debug__:
        parser.error("请勿关闭 Python 断言")
    if args.test_exe and not args.test_exe.is_file():
        parser.error("--test-exe 必须指向已构建的 Rust 单元测试程序")

    # 复用媒体验收的独占绑定、随机用户身份检查和进程清理。使用 CPU、--offline
    # 与内存数据库，保留 ComfyUI 默认的资产 API 关闭状态。仅在此脚本进程中改端口。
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
        with isolated.backend(folder, args.no_wmi) as (_, verify):
            job = prepare(verify)
            verify()
            if args.test_exe:
                run_test(args.test_exe.resolve(), folder)
            # 浏览预览不能额外提交，也不能上传或覆盖输入。
            verify()
            assert list(api("/history")) == [job]
            assert api("/internal/files/input") == [f"{name} [input]" for name, _, _ in INPUTS]
            for name, size, color in INPUTS:
                check_png({"filename": name, "type": "input"}, size, color)
            print("assets_fixture inputs=2 outputs=1 png=exact submitted=1", flush=True)


if __name__ == "__main__":
    main()
