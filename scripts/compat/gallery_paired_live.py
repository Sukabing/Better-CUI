"""验证配对图库的十项 API 输入、合成结果、历史和中断。只提交内置公开样例。

--exe 指定普通 Better-CUI。可用 --catalog 旧目录.json --dest 新目录.json
只替换实测的图库声明。目录仅在测试全部通过后写入，绝不以它作为提交来源。
"""
import argparse
import ast
from io import BytesIO
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode
from urllib.request import Request

from PIL import Image

import board_live
from recovery_live import COMFY, ROOT, GALLERY, LOCAL, SHOW, gallery

PORT = 18231
BASE = f"http://127.0.0.1:{PORT}"
FIELDS = ("random_mode", "random_count", "seed", "control_after_generate",
          "selection_data", "filter_data", "search_query", "search_rating",
          "search_categories", "source", "danbooru_gallery_widget")
SKY = "test series, blue sky"
LEAF = r"test series, tree \(leaf\)"


def api(route, data=None, *, binary=False):
    req = Request(BASE + route, data=None if data is None else json.dumps(data).encode(),
                  headers={"Content-Type": "application/json"})
    with LOCAL.open(req, timeout=15) as response:
        body = response.read()
    return body if binary else json.loads(body)


# 复用 board_live 的黑名单、提示词过滤、三页重复项以及内存色卡。仅扩展允许
# 的合成条件。暂停在第一页，直到主进程观察到真实中断回执，不能靠定时猜测。
QUERY = '''
    query = (q["search[tags]"], q["search[rating]"])
    if (q["source"] != "danbooru" or q["limit"] != "40" or query not in (
            ("blue_sky tree_(leaf)", "general"), ("", ""), ("pause", "general"))):
        raise web.HTTPBadRequest()
    page = int(q["page"])
    counts["pages"].append(page)
    if query[0] == "pause":
        counts["waiting"] = True
        await asyncio.wait_for(release.wait(), 30)
'''

# 只替换内存色卡的读取端，原插件的逐图加载、异常处理和返回顺序保持不变。
# 首次读 hold 时暂停执行线程，HTTP 线程仍能接收针对该任务的 /interrupt。
IMAGE_PROBE = '''
import threading
reads = []
release_image = threading.Event()
read_fixture = _fetch_supported_media

def _fetch_supported_media(name):
    label = name.rsplit("/", 1)[-1].split(".", 1)[0]
    reads.append(label)
    if label == "hold":
        if not release_image.wait(25):
            raise TimeoutError("未释放色卡")
        name = "https://cdn.donmai.us/original/leaf.png"
    return read_fixture(name)

@routes.get("/fixture_image_reads")
async def image_reads(request):
    return web.json_response(reads.copy())

@routes.post("/fixture_release_image")
async def unblock_image(request):
    release_image.set()
    return web.json_response(True)
'''


def stage(folder, module, exe, *, landscape=None):
    """只导入固定版类、原版 ShowText 和内存色卡。固定版站点路由完全不加载。"""
    board_live.stage(folder, module)
    plugin = folder / "custom_nodes" / module
    init = plugin / "__init__.py"
    code = init.read_text("utf8")
    begin = code.index('    if (q["source"]')
    end = code.index('    def post(pid,', begin)
    code = code[:begin] + QUERY + code[end:]
    if landscape is not None:
        # Anima 对照只改变第 111 条合成帖的标签，保留分级、过滤、去重和种子选择。
        # 第 1 页第 2 条有效记录仅在不限分级时出现，错误的查询不会得到预期文字。
        tags = " ".join(word.strip().replace(" ", "_") for word in landscape.split(","))
        marker = "    def post(pid, name, tags, rating="
        if code.count(marker) != 1:
            raise RuntimeError("合成图库夹具已变化")
        code = code.replace(marker, "    def original_post(pid, name, tags, rating=")
        hook = "    return web.json_response({\n        1:"
        if code.count(hook) != 1:
            raise RuntimeError("找不到合成图库列表")
        code = code.replace(hook, f"""
    def post(pid, *args):
        row = original_post(pid, *args)
        if pid == 111:
            row.update(tag_string_artist="", tag_string_copyright="", tag_string_general={tags!r})
        return row

""" + hook)
    else:
        code += IMAGE_PROBE
    source = (COMFY / "custom_nodes/better_cui_fixture/__init__.py").read_text("utf8")
    show, = [node for node in ast.parse(source).body
             if isinstance(node, ast.ClassDef) and node.name == "ShowText"]
    shutil.copyfile(ROOT / "integrations/better_cui_compat/paired_gallery.py",
                    plugin / "paired_gallery.py")
    init.write_text(code + "\n" + ast.get_source_segment(source, show) + f"""

import asyncio
from .paired_gallery import pair
release = asyncio.Event()

@routes.post("/fixture_release")
async def unblock(request):
    release.set()
    return web.json_response(True)

NODE_CLASS_MAPPINGS[{SHOW!r}] = ShowText
NODE_CLASS_MAPPINGS[{GALLERY!r}] = pair(NODE_CLASS_MAPPINGS[{GALLERY!r}], {str(exe)!r})
""", "utf8")


def wait_for(read, timeout=25):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        if value := read():
            return value
        time.sleep(.08)
    raise TimeoutError("隔离图库没有在期限内返回预期状态")


def submit(folder, exe, case, seed, *, images=False, items=None, count=1, random=True, colors=None):
    """以 Rust 实际导出的 API 为唯一提交来源。首轮、后续轮和取消都经过严格检查。"""
    if images:
        doc = json.loads((ROOT / "examples/board-branches.json").read_bytes())
        doc["nodes"] = doc["nodes"][:3]
        doc["links"] = doc["links"][:2]
    else:
        doc = gallery()
    node = doc["nodes"][0]
    values = node["widgets_values"]
    values[:3] = [random, count, seed]
    if case == "empty":
        values[3] = "randomize"
        values[6:9] = ["", "general,sensitive,questionable,explicit", "artist,copyright,character,general"]
    if case == "interrupt":
        values[6] = "pause"
    if items is not None:
        values[4] = json.dumps({"selections": items})
    expected = dict(zip(FIELDS, values, strict=True))
    node["widgets_values_named"] = expected.copy()
    del expected["control_after_generate"]
    workflow, output = folder / (case + ".json"), folder / (case + "-api.json")
    workflow.write_text(json.dumps(doc), "utf8")
    subprocess.run([exe, workflow, "--server", BASE, "--check", "--export-api", output],
                   cwd=folder, timeout=45, check=True)
    graph = json.loads(output.read_bytes())
    assert graph["1"]["inputs"] == expected and graph["1"]["class_type"] == GALLERY
    assert {n["class_type"] for n in graph.values()} == (
        {GALLERY, "PreviewImage", "PreviewAny"} if images else {GALLERY, SHOW})
    job = api("/prompt", {"prompt": graph, "extra_data": {"extra_pnginfo": {"workflow": doc}}})
    pid = job["prompt_id"]
    if case == "image_interrupt":
        try:
            wait_for(lambda: api("/fixture_image_reads")[-1:] == ["hold"])
            api("/interrupt", {"prompt_id": pid}, binary=True)
        finally:
            api("/fixture_release_image", {})
        entry = wait_for(lambda: api("/history/" + pid).get(pid))
        assert any(m[0] == "execution_interrupted" for m in entry["status"]["messages"])
        assert not entry["outputs"]
        return
    if case == "interrupt":
        try:
            wait_for(lambda: api("/fixture_board_counts").get("waiting"))
            api("/interrupt", {"prompt_id": pid}, binary=True)
            entry = wait_for(lambda: api("/history/" + pid).get(pid), 12)
            assert any(m[0] == "execution_interrupted" for m in entry["status"]["messages"])
            assert not entry["outputs"]
        finally:
            api("/fixture_release", {})
        return
    entry = wait_for(lambda: api("/history/" + pid).get(pid))
    assert entry["status"]["status_str"] == "success", (case, entry["status"])
    saved, extra = entry["prompt"][2:4]
    assert saved["1"]["inputs"] == expected
    nodes = extra["extra_pnginfo"]["workflow"]["nodes"]
    assert nodes[0]["widgets_values"] == values
    assert nodes[0]["widgets_values_named"] == node["widgets_values_named"]
    outputs = entry["outputs"]
    if images:
        if colors is None:
            colors = [{42: "leaf", 43: "sky"}[seed]]
        for desc, label in zip(outputs["2"]["images"], colors, strict=True):
            data = api("/view?" + urlencode(desc), binary=True)
            with Image.open(BytesIO(data)) as im:
                # 固定版读取失败时保留原位置，用黑色 1×1 占位，不能把后续图文对前移。
                color = {"leaf": "#4b9664", "sky": "#508dcc", "missing": "#000000"}[label]
                size = (1, 1) if label == "missing" else (64, 48)
                assert im.size == size and im.convert("RGB").tobytes() == Image.new("RGB", size, color).tobytes()
                assert json.loads(im.info["prompt"])["1"]["inputs"] == expected
        return outputs["3"]["text"]
    # PromptQueue.get 在执行前就深拷贝队列项，历史的 extra_pnginfo 保留入队
    # 草稿。ShowText 写到运行时画布的结果应从 outputs 验证，不能信任旧控件。
    assert nodes[1]["widgets_values"] == doc["nodes"][1]["widgets_values"]
    return outputs["2"]["text"]


def verify(folder, exe):
    assert not api("/history")
    assert submit(folder, exe, "text", 42) == [LEAF]
    # 全分级允许第 1 页原本会被排除的第 2 个有效帖子。种子 42 在三项中正好抽中它。
    assert submit(folder, exe, "empty", 42) == ["author, test series, other"]
    assert api("/fixture_board_counts") == {"pages": [1, 2, 3] * 2, "thumbs": 0, "images": 0}
    for seed, expected in [(42, LEAF), (43, SKY)]:
        assert submit(folder, exe, f"rgb{seed}", seed, images=True) == [expected]
    before = api("/fixture_board_counts")
    assert before == {"pages": [1, 2, 3] * 4, "thumbs": 0, "images": 2}
    submit(folder, exe, "interrupt", 42)
    # 中断后继续执行离线列表，核对抽取顺序、固定模式及下一任务未继承取消状态。
    items = [{"post_id": "1", "prompt": "A"}, {"post_id": "2", "prompt": "B"}]
    # 有原图地址的本地列表若只连提示词，仍需保持图片读取次数为零。
    media = [dict(item, image_url=f"https://cdn.donmai.us/original/{name}.png")
             for item, name in zip(items, ("sky", "leaf"), strict=True)]
    assert submit(folder, exe, "list", 42, items=media, count=2) == ["B", "A"]
    assert submit(folder, exe, "fixed", 42, items=items, random=False) == ["A", "B"]
    assert api("/fixture_board_counts") == {**before, "pages": before["pages"] + [1], "waiting": True}
    assert len(api("/history")) == 7
    print("paired_gallery inputs=10 success=6 interrupted=1 histories=match text=match "
          "empty_query=match rgb=2 list=match fixed=match thumbnails=0", flush=True)
    verify_image_batch(folder, exe)


def verify_image_batch(folder, exe):
    """比较固定版和配对版相同选择顺序的像素与文本，抽样次序仅针对 Better-CUI。"""
    def row(name):
        return dict(prompt=name, image_url=f"https://cdn.donmai.us/original/{name}.png")

    before = api("/fixture_image_reads")
    submit(folder, exe, "image_interrupt", 42, items=[row("sky"), row("hold")], images=True, count=2)
    actual = api("/fixture_image_reads")[len(before):]
    print(f"gallery_image_interrupt attempted={len(actual)} remaining_started={len(actual) - 1}", flush=True)
    assert actual == ["hold"], actual

    # 回放同一候选两次，再改变种子；固定版直接按预期顺序输入，作为像素基准。
    start = len(api("/fixture_image_reads"))
    before_counts = api("/fixture_board_counts")
    expected_reads = []
    for case, seed, first, random in [
            ("list_1", 42, "leaf", True), ("list_2", 42, "leaf", True),
            ("fixed_pair", 42, "leaf", False), ("reversed", 43, "leaf", True),
            ("missing_pair", 42, "missing", True), ("missing_fixed", 42, "missing", False)]:
        names = ["sky", first]
        colors = list(reversed(names)) if seed == 42 else names
        items = [row(k) for k in (names if random else colors)]
        text = submit(folder, exe, case, seed, items=items, images=True, count=2, random=random, colors=colors)
        assert text == colors, (case, text)
        expected_reads.extend(colors)
    assert api("/fixture_image_reads")[start:] == expected_reads
    assert api("/fixture_board_counts") == {**before_counts, "images": before_counts["images"] + 12}
    assert submit(folder, exe, "search_pair", 42, images=True, count=2, colors=["leaf", "sky"]) == [LEAF, SKY]
    assert api("/fixture_image_reads")[-2:] == ["leaf", "sky"]
    assert len(api("/history")) == 15
    print("gallery_image_pairs tasks=7 ordered=match fixed_reference=match seed_replay=match "
          "missing_placeholder=match search=match", flush=True)


def run(folder, binary, no_wmi):
    exe = folder / "Better-CUI.exe"
    shutil.copyfile(binary, exe)
    module = "paired_gallery_" + os.urandom(8).hex()
    stage(folder, module, exe)
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", PORT))
    (folder / "user").mkdir()
    env = {**os.environ, "PYTHONPATH": str(ROOT / "target/test-venv/Lib/site-packages"),
           "TEMP": str(folder), "TMP": str(folder), "PYTHONDONTWRITEBYTECODE": "1",
           "TORCH_HOME": str(folder), "HF_HOME": str(folder), "CUDA_VISIBLE_DEVICES": "-1"}
    cmd = [sys._base_executable, "-B", "-s", "-X", "utf8"]
    if no_wmi:
        cmd += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd += [str(COMFY / "main.py"), "--offline", "--cpu", "--cache-none",
            "--listen", "127.0.0.1", "--port", str(PORT), "--disable-all-custom-nodes",
            "--whitelist-custom-nodes", module, "--disable-auto-launch", "--database-url", "sqlite:///:memory:",
            "--base-directory", str(folder), "--user-directory", str(folder / "user"),
            "--input-directory", str(folder / "input"), "--output-directory", str(folder / "output"),
            "--temp-directory", str(folder / "temp")]
    log = folder / "backend.log"
    with log.open("xb") as stream:
        proc = subprocess.Popen(cmd, cwd=folder, env=env, stdout=stream, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            def ready():
                if proc.poll() is not None:
                    raise RuntimeError("隔离图库启动失败")
                try:
                    return api("/object_info")
                except OSError:
                    return None

            nodes = wait_for(ready, 180)
            assert all(nodes[k]["python_module"] == "custom_nodes." + module for k in (GALLERY, SHOW))
            assert [d["type"] for d in api("/system_stats")["devices"]] == ["cpu"]
            verify(folder, exe)
            return nodes
        except Exception:
            print(log.read_text("utf8", errors="replace")[-1800:], file=sys.stderr)
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def main():
    if not __debug__:
        raise RuntimeError("需要启用 Python 断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--catalog", type=Path)
    parser.add_argument("--dest", type=Path)
    parser.add_argument("--no-wmi", action="store_true")
    args = parser.parse_args()
    if args.catalog and not args.dest:
        parser.error("--catalog 需要 --dest 指定新的 JSON 文件")
    if args.dest and (args.dest.exists() or args.dest.suffix.lower() != ".json"):
        parser.error("--dest 只允许新建 JSON 文件")
    original = json.loads(args.catalog.read_bytes()) if args.catalog else None
    if args.catalog and (not isinstance(original, dict) or GALLERY not in original):
        parser.error("原目录中没有待替换的图库节点")
    with TemporaryDirectory(prefix="paired-gallery-", dir=ROOT / "target") as tmp:
        nodes = run(Path(tmp), args.exe.resolve(strict=True), args.no_wmi)
    if args.dest:
        if original is not None:
            original[GALLERY] = nodes[GALLERY]
        with args.dest.open("x", encoding="utf8") as output:
            json.dump(original if original is not None else nodes, output, ensure_ascii=False)


if __name__ == "__main__":
    main()
