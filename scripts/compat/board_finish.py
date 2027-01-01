"""检查图库完整连线，用合成风景或色卡测试保存、通知回执及可选放大。

不执行用户输入的脚本、提示词、路径或通知。仅本机回环，无浏览器和系统通知客户端。
"""
import argparse
import ast
from copy import deepcopy
from hashlib import sha256
import io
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
from urllib.request import build_opener, HTTPRedirectHandler, ProxyHandler, Request
from uuid import uuid4
from zipfile import ZipFile

import board_real as base
from board_real import ROOT, SERVICE, require

PORT = 18229
RTX = "RTXVideoSuperResolution"
NOTIFY = "SystemNotification|pysssss"
NOTICE = "Local image ready"
SAVE = "Landscape"
UPSCALE = {"resize_type": "scale by multiplier", "resize_type.scale": 2, "quality": "ULTRA"}
FIXTURES = SERVICE.parent / "custom_nodes"


def cli(work, args, source, action, target, catalog, roots=()):
    selected = [s for root in roots for s in ("--only-output", str(root))]
    proc = subprocess.run([args.exe.resolve(strict=True), source, "--catalog", catalog, *selected, action, target],
                          cwd=work, capture_output=True, timeout=60)
    require(proc.returncode == 0, f"Rust {action} 失败")


def check_source(work, args):
    """先核对预览上游，配对时同时核对 ShowText。完整导出再检查并行保存与通知。"""
    scheduler = base.read_branch(work, args)
    # 导出的 API 不带版本信息。直接检查副本，避免新版强度、编码参数被静默丢弃。
    nodes = json.loads(args.workflow.read_bytes())["nodes"]
    versions = {n["type"]: n.get("properties", {}).get("ver") for n in nodes}
    require(versions.get(RTX) == "0.1.3" and versions.get(NOTIFY) == "1.2.5"
            and versions.get("ShowText|pysssss") == "1.2.5"
            and versions.get("DanbooruGalleryNode") == "bd310af9b292da7a5b491c7b3c485d560a4857cf",
            "原图插件版本与测试环境不符")
    path = work / "source.json"
    try:
        cli(work, args, args.workflow.resolve(strict=True), "--export-api", path,
            args.catalog.resolve(strict=True))
        raw = json.loads(path.read_bytes())
    finally:
        path.unlink(missing_ok=True)

    def one(kind):
        key, = [k for k, n in raw.items() if n["class_type"] == kind]
        return key, raw[key]["inputs"]

    require(len(raw) == 16, "需要完整的 16 节点工作流")
    dec, _ = one("VAEDecode")
    gallery, _ = one("DanbooruGalleryNode")
    up, fields = one(RTX)
    _, save = one("SaveImage")
    _, notify = one(NOTIFY)
    require(fields == {**UPSCALE, "images": [dec, 0]} and
            save == {"images": [up, 0], "filename_prefix": save["filename_prefix"]} and
            isinstance(save["filename_prefix"], str) and isinstance(notify["message"], str) and
            notify == {"mode": "always", "message": notify["message"], "any": [up, 0]} and
            one("ShowText|pysssss")[1] == {"text": [gallery, 1]}, "放大、保存、文字或通知分支不符")
    return scheduler


def graph(scheduler, anima, rtx, *, paired=False, cpu_upscale=False):
    """从白名单重新建图。CPU 对照只显式替换 14 号节点，绝不改名冒充 RTX。"""
    def node(kind, **fields):
        return {"class_type": kind, "inputs": fields}

    if anima:
        g = base.prompt(scheduler, paired)
        if not paired:
            g["11"] = node("DanbooruGalleryNode", selection_data=json.dumps(
                {"selections": [{"prompt": base.LANDSCAPE}]}, separators=(",", ":")),
                filter_data="", danbooru_gallery_widget="")
            g["4"]["inputs"]["text"] = ["11", 1]
            g["12"] = node("ShowText|pysssss", text=["11", 1])
        g["13"] = node("Lora Loader (LoraManager)", model=["2", 0], text="",
                       loras={"__value__": []},
                       __lm_autocomplete_meta_text={"version": 1, "textWidgetName": "text"})
        g["7"]["inputs"]["model"] = ["13", 0]
    else:
        g = {"9": node("LoadImage", image="chart.png"), "10": node("PreviewImage", images=["9", 0])}
    if rtx:
        g["14"] = node(RTX, images=["9", 0], **UPSCALE)
    elif cpu_upscale:
        g["14"] = node("ImageScaleBy", image=["9", 0], upscale_method="lanczos", scale_by=2.)
    output = ["14" if rtx or cpu_upscale else "9", 0]
    g["15"] = node("SaveImage", images=output, filename_prefix=SAVE)
    g["16"] = node(NOTIFY, any=output, message=NOTICE, mode="always")
    return g


def roundtrip(work, args, expected, info):
    """只将已逐字段核对的 Rust 导出结果用于提交，额外参数亦会触发失败。"""
    src, canvas, dst, catalog = [work / n for n in ("in.json", "canvas.json", "out.json", "info.json")]
    src.write_text(json.dumps(expected), "utf8")
    catalog.write_text(json.dumps(info), "utf8")
    cli(work, args, src, "--import-api", canvas, catalog)
    cli(work, args, canvas, "--export-api", dst, catalog)
    actual = json.loads(dst.read_bytes())
    for n in actual.values():
        n.pop("_meta", None)
    require(actual == expected, "Rust 往返不符，未提交")
    return actual


def check_outputs(work, args, expected):
    """图库也是可执行输出。它自身不产生 UI 回执，不能依赖 history.outputs 识别。"""
    decode = {*range(1, 10), 11, 13}
    branches = {10: decode | {10}, 12: {11, 12}, 15: decode | {14, 15}, 16: decode | {14, 16}}
    if args.paired:
        branches[11] = {11}
    combinations = (1 << len(branches)) - 1
    for mask in range(1, combinations + 1):
        roots = [k for i, k in enumerate(branches) if mask & (1 << i)]
        target = work / f"branch-{mask}.json"
        cli(work, args, work / "canvas.json", "--export-api", target, work / "info.json", roots)
        actual = json.loads(target.read_bytes())
        for n in actual.values():
            n.pop("_meta", None)
        ids = set().union(*(branches[k] for k in roots))
        require(actual == {str(i): expected[str(i)] for i in ids}, f"输出 {roots} 的依赖不符")
    print(f"board_finish selections={combinations} independent_save_notice=match")


def checked(path, digest):
    # 部分 Windows 工作目录自动将检出时的 LF 改为 CRLF。
    data = path.read_bytes().replace(b"\r\n", b"\n")
    require(sha256(data).hexdigest() == digest, f"{path.name} 校验失败")
    return data


def install(work, args, scheduler):
    """在一次性插件路径注册固定 Python 实现。通知只返回 UI 字段，不复制任何 JS。"""
    custom = work / "custom_nodes"
    plugins = []

    def plugin(name, source):
        (custom / name).mkdir()
        (custom / name / "__init__.py").write_bytes(source)
        plugins.append(name)

    plugin("finish_notice", checked(FIXTURES / "better_save_fixture/notification.py",
           "7f83dfbab98528e86fe7742a2367c33081deb8f4e32d2bd7ab4ab55c20c5d0c9"))
    if args.rtx:
        with ZipFile(args.rtx) as z:
            body = z.read("__init__.py")
        require(sha256(body).hexdigest() == "185aa7648151904a1741237f54a186bd19647172d78cdfe4e598aef726314252",
                "需要 RTX 0.1.3 的原始入口")
        plugin("finish_rtx", body)
    if args.models:
        import stage
        if scheduler == "beta57":
            name = "better_cui_beta57"
            shutil.copytree(ROOT / "integrations" / name, custom / name,
                            ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
            plugins.append(name)
        # 两种实现均来自本地校验过的固定图库。配对模式只安装进程内的合成路由。
        src = checked(FIXTURES / "better_board_fixture/__init__.py",
                      "76a3d4dd8e1cff4d15ae4a344fbfff9887c6e93dd5881c210bed1baf452b5167")
        if args.paired:
            import gallery_paired_live
            module = "finish_paired_" + uuid4().hex
            gallery_paired_live.stage(work, module, args.exe.resolve(strict=True), landscape=base.LANDSCAPE)
            plugins.append(module)
        else:
            cls, = [n for n in ast.parse(src).body if getattr(n, "name", "") == "DanbooruGalleryNode"]
            plugin("finish_gallery", ("import json, torch\n" + ast.unparse(cls)
                   + "\nNODE_CLASS_MAPPINGS = {'DanbooruGalleryNode': DanbooruGalleryNode}\n").encode())
            plugin("finish_show", checked(ROOT / "target/reference/show_text.py",
                   "fb4182f541caed98621fd30cf4ad87d7a7deb2680cfafbcfbeb769355570cc8e"))
        # 仅提取已固定的原版加载器和辅助函数，不注册索引或缩略图请求。
        lm = ["from typing import Any, List", "import logging, os, re", "logger=logging.getLogger(__name__)"]
        for name in ("/nodes/utils.py", "/nodes/lora_loader.py"):
            spec, = [s for s in stage.SOURCES if s[0].endswith(name)]
            require((ROOT / "target/reference" / Path(name).name).is_file(), "缺少已校验的 LoRA 源码")
            lm.append(stage.definitions(*spec))
        lm.extend(['any_type = AnyType("*")', 'NODE_CLASS_MAPPINGS = {LoraLoaderLM.NAME: LoraLoaderLM}'])
        plugin("finish_lora", "\n".join(lm).encode())
    return plugins


class Loopback(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        raise RuntimeError("隔离后端不能重定向")


def execute(work, args, user, proc, expected):
    opener = build_opener(ProxyHandler({}), Loopback())

    def api(route, data=None, binary=False):
        req = Request(f"http://127.0.0.1:{PORT}" + route, data=None if data is None else json.dumps(data).encode(),
                      headers={"Content-Type": "application/json", "Comfy-User": user})
        with opener.open(req, timeout=45) as r:
            return r.read() if binary else json.load(r)

    deadline = time.monotonic() + 240
    while time.monotonic() < deadline:
        require(proc.poll() is None, "后端启动失败")
        try:
            require(user in api("/users")["users"], "测试端口不属于当前服务")
            break
        except OSError:
            time.sleep(.5)
    else:
        raise TimeoutError("服务未就绪")
    info = api("/object_info")
    missing = {n["class_type"] for n in expected.values()} - set(info)
    require(not missing, f"缺少节点 {sorted(missing)}")
    # CLI 故意拒绝覆盖已有文件，实时目录和静态目录的两次往返必须分开。
    live = work / "live"
    live.mkdir()
    submitted = roundtrip(live, args, expected, info)
    require(proc.poll() is None and user in api("/users")["users"], "提交前服务发生变化")
    payload = {"prompt": submitted}
    if args.paired:
        require(any(d["type"] == "cuda" for d in api("/system_stats")["devices"]), "未启用 CUDA 推理")
        require(info[base.GALLERY]["python_module"].startswith("custom_nodes.finish_paired_")
                and info[base.GALLERY]["python_module"] == info[base.SHOW]["python_module"],
                "合成图库和 ShowText 不是本次配对夹具")
        payload["extra_data"] = {"extra_pnginfo": {"workflow": json.loads((live / "canvas.json").read_bytes())}}
        print(f"board_finish paired=1 scheduler=beta57 upscale={submitted.get('14', {}).get('class_type', 'none')}",
              flush=True)
    key = api("/prompt", payload)["prompt_id"]
    deadline = time.monotonic() + 900
    while time.monotonic() < deadline:
        require(proc.poll() is None, "服务提前退出")
        job = api("/history/" + key).get(key)
        if job:
            break
        time.sleep(.5)
    else:
        raise TimeoutError("等待输出超时")
    if not job["status"]["completed"]:
        for kind, msg in job["status"]["messages"]:
            if kind == "execution_error":
                raise RuntimeError(f"节点 {msg['node_id']} 执行失败，{msg['exception_type']}")
        raise RuntimeError("任务未完成")
    outputs = job["outputs"]
    require(set(outputs) == ({"10", "12", "15", "16"} if args.models else {"10", "15", "16"}),
            "历史输出节点不符")
    if args.models:
        require(outputs["12"]["text"] == [base.LANDSCAPE], "图库文字回执不符")
    if args.paired:
        # ComfyUI validate_inputs 在原地拆开列表控件的 __value__，所以后端历史
        # 与 PNG 的 prompt 应保留空列表，画布重开后 Rust 则必须重新包好再导出。
        validated = deepcopy(submitted)
        lora = validated["13"]["inputs"]
        lora["loras"] = lora["loras"]["__value__"]
        require(set(job["prompt"][4]) == {"10", "11", "12", "15", "16"}, "五个输出目标不符")
        changed = [k for k, node in validated.items() if job["prompt"][2].get(k) != node]
        require(job["prompt"][2] == validated, f"入队历史执行图不符，变更节点 {changed}")
        require(api("/fixture_board_counts") == {"pages": [1, 2, 3], "thumbs": 0, "images": 0},
                "图库未按原条件只取三页文字")
    require(outputs["16"]["message"] == [NOTICE] and outputs["16"]["mode"] == ["always"],
            "通知回执不符")

    # 比较磁盘落地与历史下载。检查实际像素，禁止仅凭文件名和上游状态判断成功。
    from PIL import Image
    pixels = []
    scale = 2 if args.rtx or args.cpu_upscale else 1
    for node, kind, side in [("10", "temp", base.EDGE), ("15", "output", base.EDGE * scale)]:
        entry, = outputs[node]["images"]
        name = entry["filename"]
        require(entry["type"] == kind and not entry["subfolder"] and name.endswith(".png")
                and Path(name).name == name, "历史图片路径不符")
        data = api("/view?" + urlencode({"type": kind, "filename": name}), binary=True)
        if node == "15":
            require(name.startswith(SAVE + "_") and (work / "output" / name).read_bytes() == data,
                    "保存输出与下载不一致")
        with Image.open(io.BytesIO(data)) as img:
            require(img.format == "PNG" and img.size == (side, side), "输出 PNG 尺寸不符")
            if args.paired:
                require(json.loads(img.info["prompt"]) == validated, "PNG 中的执行图不符")
                canvas = json.loads(img.info["workflow"])
                require(len(canvas["nodes"]) == len(submitted), "PNG 中的工作流缺失节点")
                # 保存节点和原图预览并行完成，两份 PNG 都要能以画布方式重开。
                # 使用 Rust 的本地导出路径，不会启动通知客户端或重新排队。
                embedded = live / f"output-{node}.png"
                embedded.write_bytes(data)
                restored = live / f"restored-{node}.json"
                cli(live, args, embedded, "--export-api", restored, live / "info.json")
                again = json.loads(restored.read_bytes())
                for item in again.values():
                    item.pop("_meta", None)
                require(again == submitted, "重开 PNG 后的参数或连线变化")
            rgb = img.convert("RGB")
            require(any(a < b for a, b in rgb.getextrema()), "输出纯色")
            pixels.append(rgb.tobytes())
    if args.cpu_upscale:
        # 核心 ImageScaleBy 的 Lanczos 路径先量化为 RGB 字节，再调用 Pillow 的 CPU 重采样。
        # 与原图的独立重采样逐像素比较，防止错误的插值、比例或保存分支悄悄通过。
        source = Image.frombytes("RGB", (base.EDGE, base.EDGE), pixels[0])
        reference = source.resize((side, side), resample=Image.Resampling.LANCZOS)
        require(reference.tobytes() == pixels[1], "CPU Lanczos 与独立原图重采样结果不符")
        print("board_finish upscale=cpu_lanczos_2x rgb_reference=match rtx_executed=0")
    elif not args.rtx:
        require(pixels[0] == pixels[1], "未放大时预览与保存像素不同")
    if not args.models:
        with Image.open(work / "input/chart.png") as chart:
            require(pixels[0] == chart.tobytes(), "原尺寸预览与输入色卡不符")
    if args.paired:
        require(list(api("/history")) == [key], "重开文件时发生额外提交")
        print(f"board_finish jobs=1 targets=5 ui=4 reopened=2 text=match source_sha256={sha256(pixels[0]).hexdigest()}")
    print(f"board_finish submitted={len(submitted)} preview={base.EDGE} saved={side} "
          f"notice=receipt desktop=0 disk=match rgb_sha256={sha256(pixels[1]).hexdigest()}")


def run(work, args, scheduler):
    gpu = args.rtx or args.models
    if args.models:
        user = base.stage(work, args.models)
    else:
        from PIL import Image
        for name in ("input", "output", "tmp", "user", "custom_nodes"):
            (work / name).mkdir()
        user = "test_" + uuid4().hex
        (work / "user/users.json").write_text(json.dumps({user: "Chart"}), "utf8")
        (work / "user" / user).mkdir()
        image = Image.new("RGB", (base.EDGE, base.EDGE))
        image.putdata([(x, y, (x ^ y)) for y in range(base.EDGE) for x in range(base.EDGE)])
        image.save(work / "input/chart.png")

    plugins = install(work, args, scheduler)
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", PORT))
    cmd = [sys._base_executable if os.name == "nt" else sys.executable, "-B", "-s", "-X", "utf8"]
    if args.no_wmi:
        cmd.extend(["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                    "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"])
    cmd += [str(SERVICE), "--base-directory", str(work), "--offline", "--disable-all-custom-nodes",
            "--listen", "127.0.0.1", "--port", str(PORT), "--disable-auto-launch", "--cache-none",
            "--database-url", "sqlite:///:memory:", "--multi-user", "--user-directory", str(work / "user"),
            "--temp-directory", str(work / "tmp"), "--whitelist-custom-nodes", *plugins]
    if args.models:
        cmd.extend(["--extra-model-paths-config", str(work / "paths.yaml")])
    cmd += (["--lowvram", "--disable-dynamic-vram", "--reserve-vram", "1.0", "--cpu-vae",
             "--disable-pinned-memory", "--disable-async-offload", "--disable-cuda-malloc",
             "--disable-smart-memory"] if gpu else ["--cpu"])
    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1", "HF_HUB_OFFLINE": "1",
           "TRANSFORMERS_OFFLINE": "1", "TORCH_FORCE_WEIGHTS_ONLY_LOAD": "1",
           "HF_HOME": str(work / "hf"), "TORCH_HOME": str(work / "torch"),
           "TEMP": str(work / "tmp"), "TMP": str(work / "tmp")}
    if os.name == "nt":
        env["PYTHONPATH"] = os.pathsep.join(filter(None, [env.get("PYTHONPATH", ""),
                                                       str(Path(sys.prefix) / "Lib/site-packages")]))
    with (work / "backend.log").open("xb") as log:
        proc = subprocess.Popen(cmd, cwd=work, env=env, stdin=subprocess.DEVNULL,
                                stdout=log, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            execute(work, args, user, proc, graph(scheduler, args.models, args.rtx,
                                                 paired=args.paired, cpu_upscale=args.cpu_upscale))
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for k in ("workflow", "catalog", "exe"):
        parser.add_argument("--" + k, type=Path, required=True)
    parser.add_argument("--temp-root", type=Path, default=ROOT / "target")
    parser.add_argument("--models", type=Path, help="提供时使用本地 Anima，默认使用合成色卡")
    parser.add_argument("--check-only", action="store_true")
    parser.add_argument("--paired", action="store_true", help="核对空候选原件，以配对图库执行合成条件")
    parser.add_argument("--no-wmi", action="store_true")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--rtx", type=Path, help="官方 0.1.3 node.zip，需已具备可使用的 nvidia-vfx")
    mode.add_argument("--save-only", action="store_true", help="跳过 RTX，仅验证保存和通知")
    mode.add_argument("--cpu-upscale", action="store_true", help="显式对照，使用核心 ImageScaleBy 的 Lanczos 2 倍放大")
    args = parser.parse_args()
    if not (args.check_only or args.rtx or args.save_only or args.cpu_upscale):
        parser.error("请指定 --check-only、--rtx、--cpu-upscale 或 --save-only")
    if args.paired and not (args.check_only or args.models):
        parser.error("配对图库实际执行需要 --models 指定本机 Anima")
    if args.paired and args.workflow.is_dir():
        folder = args.workflow.resolve(strict=True)
        found = []
        for path in folder.glob("*.json"):
            if path.resolve() != path:
                continue
            data = json.loads(path.read_bytes())
            if isinstance(data, dict) and any(isinstance(n, dict) and n.get("type") == base.GALLERY
                                              for n in data.get("nodes", [])):
                found.append(path)
        require(len(found) == 1, "需要唯一的图库工作流")
        args.workflow, = found
    with TemporaryDirectory(dir=args.temp_root.resolve(strict=True), prefix="finish-") as folder:
        work = Path(folder)
        if args.paired:
            before = sha256(args.workflow.read_bytes()).digest()
        scheduler = check_source(work, args)
        if args.paired:
            require(sha256(args.workflow.read_bytes()).digest() == before, "只读检查期间原件发生变化")
        info = json.loads(args.catalog.read_bytes())
        info["VAELoader"]["input"]["required"]["vae_name"][0] = [base.VAE]
        expected = roundtrip(work, args, graph(scheduler, True, True, paired=args.paired), info)
        declared = "source_unchanged=1 declared_rtx=2x_ULTRA" if args.paired else "mode=2x_ULTRA"
        print(f"board_finish source=16 roundtrip=16 scheduler={scheduler} {declared}", flush=True)
        if args.check_only:
            check_outputs(work, args, expected)
            print("board_finish submitted=0")
        else:
            run(work, args, scheduler)


if __name__ == "__main__":
    main()
