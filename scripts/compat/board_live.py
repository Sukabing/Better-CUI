"""用独立 CPU 后端回放直接抽取。只接受 Rust 测试程序，不接受工作流和服务器地址。

从已安装的项目夹具提取原节点及内存色卡函数，路由仅接受公开样例的请求。
后端只暴露给本机，本次任务结束时清除工作流、历史、截图和测试程序副本。
"""
import argparse
import ast
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

from recovery_live import COMFY, ROOT, request

TEST = "app::board_dialog::board_draw_direct_live"

# 两张有效色卡分居前两页。第三页只含重复地址，另有黑名单、越级和重复编号。
# 即使错误调用了缩略图接口也只记录次数，绝不转发 URL。
ROUTES = """
from server import PromptServer
from aiohttp import web

routes = PromptServer.instance.routes
counts = {"pages": [], "thumbs": 0, "images": 0}
_original = _fetch_supported_media


def _fetch_supported_media(name):
    counts["images"] += 1
    return _original(name)


@routes.get("/fixture_board_counts")
async def read_counts(request):
    return web.json_response(counts)


@routes.get("/danbooru_gallery/blacklist")
async def blacklist(request):
    return web.json_response({"blacklist": ["skip_me"]})


@routes.get("/danbooru_gallery/filter_tags")
async def filter_tags(request):
    return web.json_response({"filter_enabled": True, "filter_tags": ["omit this"]})


@routes.get("/danbooru_gallery/image_proxy")
async def image_proxy(request):
    counts["thumbs"] += 1
    raise web.HTTPNotFound()


@routes.get("/danbooru_gallery/posts")
async def posts(request):
    q = request.query
    if (q["source"] != "danbooru" or q["search[tags]"] != "blue_sky tree_(leaf)"
            or q["search[rating]"] != "general" or q["limit"] != "40"):
        raise web.HTTPBadRequest()
    page = int(q["page"])
    counts["pages"].append(page)

    def post(pid, name, tags, rating="g"):
        root = "https://cdn.donmai.us/"
        return {"id": pid, "file_ext": "png", "rating": rating, "source_site": "danbooru",
                "preview_file_url": root + "preview/" + name + ".png",
                "file_url": root + "original/" + name + ".png",
                "tag_string_artist": "author", "tag_string_copyright": "test_series",
                "tag_string_general": tags + " omit_this test_series"}

    # 直接运行先测纯文字。第一页有同图但没有有效提示词，必须保留下一页的 102。
    # 只为第一轮合成查询插入，配对插件和接图分支仍使用原来的候选集。
    extra = []
    if PROMPT_DUPLICATE and counts["pages"] == [1]:
        extra.append(dict(post(109, "leaf", ""), tag_string_artist="",
                          tag_string_copyright="", tag_string_general="omit_this"))
    return web.json_response({
        1: [post(101, "sky", "blue_sky"), *extra, post(110, "blocked", "skip_me"),
            post(111, "other", "other", "s")],
        2: [post(101, "duplicate", "duplicate"), post(102, "leaf", "tree_(leaf)")],
        3: [post(112, "leaf", "duplicate_url")],
    }[page])
"""


def stage(folder, module, *, prompt_duplicate=False):
    fixture = COMFY / "custom_nodes/better_board_fixture/__init__.py"
    source = fixture.read_text("utf8")
    wanted = ["_fetch_supported_media", "DanbooruGalleryNode"]
    nodes = [n for n in ast.parse(source).body if getattr(n, "name", "") in wanted]
    assert [n.name for n in nodes] == wanted
    plugin = folder / "custom_nodes" / module
    plugin.mkdir(parents=True)
    code = [f"PROMPT_DUPLICATE = {prompt_duplicate!r}", "import io, json, logging, torch, numpy as np", "from PIL import Image",
            "logger = logging.getLogger(__name__)"]
    code.extend(ast.get_source_segment(source, n) for n in nodes)
    code.extend(['NODE_CLASS_MAPPINGS = {"DanbooruGalleryNode": DanbooruGalleryNode}', ROUTES])
    (plugin / "__init__.py").write_text("\n\n".join(code), "utf8")


def verify_history():
    counts = request("/fixture_board_counts")
    assert counts == {"pages": [1, 2, 3] * 2, "thumbs": 0, "images": 2}, counts
    history = request("/history")
    assert len(history) == 4
    samples = set()
    for job in history.values():
        assert job["status"]["status_str"] == "success"
        graph, extra = job["prompt"][2:4]
        prompts_only = "2" not in graph
        inputs = graph["1"]["inputs"]
        assert not ({"random_mode", "random_count", "seed"} & inputs.keys())
        item, = json.loads(inputs["selection_data"])["selections"]
        workflow = extra["extra_pnginfo"]["workflow"]
        node, = [n for n in workflow["nodes"] if n["type"] == "DanbooruGalleryNode"]
        seed = node["widgets_values"][2]
        all_items = json.loads(node["widgets_values"][4])["selections"]
        assert [x["post_id"] for x in all_items] == ["101", "102"]
        assert all(("image_url" not in x) == prompts_only for x in all_items)
        assert item == all_items[{42: 1, 43: 0}[seed]]
        samples.add((prompts_only, seed))
    assert len(samples) == 4
    print("board_direct tasks=4 queries=2 pages=6 thumbnails=0 synthetic_images=2 histories=match prompt_duplicate=filtered")


def run(folder, binary):
    # 单独复制测试程序，运行时不占用构建目录的文件锁。
    test = folder / "board-test.exe"
    shutil.copyfile(binary, test)
    module = "better_board_draw_" + os.urandom(8).hex()
    stage(folder, module, prompt_duplicate=True)
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", 18221))
    env = {**os.environ, "PYTHONPATH": str(ROOT / "target/test-venv/Lib/site-packages"),
           "TEMP": str(folder), "TMP": str(folder), "PYTHONDONTWRITEBYTECODE": "1",
           "TORCH_HOME": str(folder), "CUDA_VISIBLE_DEVICES": "-1", "BETTER_CUI_BOARD_LIVE": module}
    (folder / "user").mkdir()
    cmd = [sys._base_executable, "-B", "-s", "-X", "utf8", str(COMFY / "main.py"),
           "--cpu", "--cache-none", "--listen", "127.0.0.1", "--port", "18221",
           "--disable-all-custom-nodes", "--whitelist-custom-nodes", module,
           "--disable-auto-launch", "--database-url", "sqlite:///:memory:",
           "--base-directory", str(folder), "--user-directory", str(folder / "user"),
           "--input-directory", str(folder / "input"), "--output-directory", str(folder / "output"),
           "--temp-directory", str(folder / "temp")]
    log = folder / "backend.log"
    with log.open("xb") as stream:
        proc = subprocess.Popen(cmd, cwd=folder, env=env, stdout=stream, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            deadline = time.monotonic() + 180
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(log.read_text("utf8", errors="replace")[-1200:])
                try:
                    nodes = request("/object_info")
                except OSError:
                    time.sleep(.25)
                    continue
                if nodes["DanbooruGalleryNode"]["python_module"] != "custom_nodes." + module:
                    raise RuntimeError("图库服务不是本次启动的夹具")
                subprocess.run([test, "--ignored", "--exact", TEST, "--nocapture"],
                               cwd=folder, env=env, timeout=110, check=True)
                verify_history()
                return
            raise TimeoutError("隔离服务启动超时")
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=30)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("需要启用 Python 断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", required=True, type=Path)
    exe = parser.parse_args().test_exe.resolve(strict=True)
    with TemporaryDirectory(prefix="better-cui-board-") as tmp:
        run(Path(tmp), exe)
