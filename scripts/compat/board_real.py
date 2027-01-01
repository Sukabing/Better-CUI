"""用本机 Anima 验证固定图库副本的 PreviewImage 分支。只提交合成风景，不访问外部图库，只允许仓库内的可选调度器。"""
import argparse
import hashlib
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
from urllib.request import build_opener, ProxyHandler, Request
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
SERVICE = ROOT / "target/comfy-test/main.py"
PORT = 18226
URL = f"http://127.0.0.1:{PORT}"
UNET = "anima_baseV10.safetensors"
CLIP = "qwen_3_06b_base.safetensors"
VAE = "qwen_image_vae.safetensors"
FILES = {"diffusion_models": UNET, "text_encoders": CLIP, "vae/Qwen": VAE}
LANDSCAPE = "landscape, blue sky, white clouds, green meadow, distant hills, daytime, no humans"
EDGE = 256
STEPS = 3


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read_branch(work, args):
    """只读取 JSON。原始执行图可能带有私有参数，只保存在隔离目录中，绝不发给后端。"""
    workflow = args.workflow.resolve(strict=True)
    require(workflow.suffix.lower() == ".json", "需指定兼容副本 JSON")
    nodes = json.loads(workflow.read_bytes())["nodes"]
    outputs = [n["id"] for n in nodes if n["type"] == "PreviewImage" and n.get("mode", 0) == 0]
    require(len(outputs) == 1 and type(outputs[0]) is int, "只支持单个已启用的 PreviewImage")
    exported = work / "branch.json"
    try:
        result = subprocess.run([args.exe.resolve(strict=True), workflow, "--catalog",
                                 args.catalog.resolve(strict=True), "--only-output", str(outputs[0]),
                                 "--export-api", exported], cwd=work, stdout=subprocess.DEVNULL,
                                stderr=subprocess.DEVNULL, timeout=45)
        require(result.returncode == 0, "导出 PreviewImage 分支失败，请核对本机快照")
        raw = json.loads(exported.read_bytes())
    finally:
        exported.unlink(missing_ok=True)

    # 从输出沿各个已知槽位反向遍历。只处理原图预期的 12 个节点，不执行用户给定的代码。
    seen = set()

    def visit(edge, kind, slot=0):
        require(isinstance(edge, list) and len(edge) == 2 and edge[1] == slot, "分支端口不匹配")
        key = edge[0]
        require(key in raw and key not in seen and raw[key]["class_type"] == kind,
                f"{kind} 连线不匹配")
        seen.add(key)
        return raw[key]["inputs"]

    preview = visit([str(outputs[0]), 0], "PreviewImage")
    decode = visit(preview["images"], "VAEDecode")
    vae = visit(decode["vae"], "VAELoader")
    sample = visit(decode["samples"], "KSampler")
    latent = visit(sample["latent_image"], "EmptyLatentImage")
    pos = visit(sample["positive"], "CLIPTextEncode")
    neg = visit(sample["negative"], "CLIPTextEncode")
    clip = visit(pos["clip"], "CLIPLoader")
    gallery = visit(pos["text"], "DanbooruGalleryNode", 1)
    lora = visit(sample["model"], "Lora Loader (LoraManager)")
    flow = visit(lora["model"], "ModelSamplingAuraFlow")
    unet = visit(flow["model"], "UNETLoader")
    require(seen == set(raw) and neg["clip"] == pos["clip"] and isinstance(neg["text"], str),
            "不支持额外节点、不同文字编码器或外接负提示词")
    require(unet == {"unet_name": UNET, "weight_dtype": "default"}
            and clip == {"clip_name": CLIP, "type": "qwen_image", "device": "default"}
            and vae["vae_name"] in ("Qwen/" + VAE, "Qwen\\" + VAE), "只支持指定的三个本地权重")
    require(flow["shift"] == 3 and flow["sampling"] == "flow" and latent["batch_size"] == 1
            and sample["sampler_name"] == "er_sde" and sample["scheduler"] in ("beta57", "beta")
            and sample["cfg"] == 5 and sample["denoise"] == 1, "不支持此采样配置")
    # 仅允许历史文字已冻结且所有 LoRA 关闭的分支。选择文字和负提示词都不进入测试图。
    selection = json.loads(gallery["selection_data"])["selections"]
    require(len(selection) == 1 and set(selection[0]) == {"prompt"}
            and isinstance(selection[0]["prompt"], str), "只允许一个纯文字选项")
    choices = lora["loras"]["__value__"]
    require(isinstance(choices, list) and all(item.get("active") is False for item in choices),
            "存在已启用或状态未知的 LoRA")
    return sample["scheduler"]


def prompt(scheduler):
    """用固定编号重建核对过的边。图库文字改为常量，跳过关闭的 LoRA，无标题、路径或额外参数。"""
    require(scheduler in ("beta", "beta57"), "调度器不在白名单")

    def node(kind, **inputs):
        return {"class_type": kind, "inputs": inputs}

    return {
        "1": node("UNETLoader", unet_name=UNET, weight_dtype="default"),
        "2": node("ModelSamplingAuraFlow", model=["1", 0], shift=3., sampling="flow"),
        "3": node("CLIPLoader", clip_name=CLIP, type="qwen_image", device="default"),
        "4": node("CLIPTextEncode", clip=["3", 0], text=LANDSCAPE),
        "5": node("CLIPTextEncode", clip=["3", 0], text=""),
        "6": node("EmptyLatentImage", width=EDGE, height=EDGE, batch_size=1),
        "7": node("KSampler", seed=42, steps=STEPS, cfg=5., sampler_name="er_sde", scheduler=scheduler,
                  denoise=1., model=["2", 0], positive=["4", 0], negative=["5", 0], latent_image=["6", 0]),
        "8": node("VAELoader", vae_name=VAE),
        "9": node("VAEDecode", samples=["7", 0], vae=["8", 0]),
        "10": node("PreviewImage", images=["9", 0]),
    }


def stage(work, models):
    """只为本轮后端添加三个本地模型路径，VAE 映射到 Qwen 子目录以避免平台分隔符差异。"""
    models = models.resolve(strict=True)
    require(not str(models).startswith(("\\\\", "//")), "权重需位于本地盘")
    paths = {"is_default": True}
    for folder, name in FILES.items():
        path = models / folder / name
        require(path.resolve(strict=True) == path and path.is_file() and path.stat().st_size > 0,
                f"{name} 缺失、为空或被重定向")
        require("\n" not in str(path) and "\r" not in str(path), "路径含换行")
        paths[folder.split("/")[0]] = str(path.parent)
    (work / "paths.yaml").write_text(json.dumps({"board": paths}), "utf8")
    for name in ("input", "output", "tmp", "user", "custom_nodes"):
        (work / name).mkdir()
    user = "test_" + uuid4().hex
    (work / "user/users.json").write_text(json.dumps({user: "Landscape"}), "utf8")
    (work / "user" / user).mkdir()
    return user


def roundtrip(work, exe, catalog, scheduler):
    """让 Rust 重新生成测试画布并导出。严格核对每个输入，用核对过的 Rust 结果提交。"""
    expected = prompt(scheduler)
    src, canvas, dst, info = (work / name for name in ("in.json", "canvas.json", "out.json", "catalog.json"))
    src.write_text(json.dumps(expected), "utf8")
    info.write_text(json.dumps(catalog), "utf8")
    for source, action, target in [(src, "--import-api", canvas), (canvas, "--export-api", dst)]:
        result = subprocess.run([exe, source, "--catalog", info, action, target],
                                cwd=work, capture_output=True, timeout=45)
        require(result.returncode == 0, f"脱敏图 {action} 失败")
    actual = json.loads(dst.read_bytes())
    for node in actual.values():
        node.pop("_meta", None)
    require(actual == expected, "脱敏执行图与预期参数、连线不符，未提交")
    return actual


def execute(work, args, proc, user, original):
    # 不使用系统代理。随机用户验证端口归属，禁止给已有服务提交任务。
    opener = build_opener(ProxyHandler({}))

    def api(route, data=None, binary=False):
        req = Request(URL + route, data=None if data is None else json.dumps(data).encode(),
                      headers={"Content-Type": "application/json", "Comfy-User": user})
        with opener.open(req, timeout=45) as stream:
            return stream.read() if binary else json.load(stream)

    deadline = time.monotonic() + 240
    while time.monotonic() < deadline:
        require(proc.poll() is None, "隔离后端启动失败，请核对测试环境")
        try:
            users = api("/users")["users"]
        except OSError:
            time.sleep(.5)
            continue
        require(user in users, "本机端口不属于本轮服务")
        break
    else:
        raise TimeoutError("隔离后端启动超时")

    catalog = api("/object_info")
    for kind, field, name in [("UNETLoader", "unet_name", UNET), ("CLIPLoader", "clip_name", CLIP),
                              ("VAELoader", "vae_name", VAE)]:
        require(name in catalog[kind]["input"]["required"][field][0], f"{kind} 未找到预期权重")
    schedulers = catalog["KSampler"]["input"]["required"]["scheduler"][0]
    # 默认保持副本选择。只有显式测量核心 beta 的基线时才改变调度参数。
    scheduler = "beta" if args.baseline_beta else original
    require(scheduler in schedulers, "当前后端缺少要求的调度器")
    graph = roundtrip(work, args.exe.resolve(strict=True), catalog, scheduler)
    require(proc.poll() is None and user in api("/users")["users"], "提交前服务已变化")
    print(f"board_real original={original} scheduler={scheduler} prompt=landscape api=10 "
          f"side={EDGE} steps={STEPS} batch=1", flush=True)
    key = api("/prompt", {"prompt": graph})["prompt_id"]
    deadline = time.monotonic() + 900
    while time.monotonic() < deadline:
        require(proc.poll() is None, "后端意外退出，请检查可用内存")
        job = api("/history/" + key).get(key)
        if job is not None:
            break
        time.sleep(.5)
    else:
        raise TimeoutError("等待合成风景超时")
    if not job["status"]["completed"]:
        for kind, event in job["status"]["messages"]:
            if kind == "execution_error":
                raise RuntimeError(f"节点 {event['node_id']} 执行失败，{event['exception_type']}")
        raise RuntimeError("执行未完成")

    # 仅下载本轮历史中唯一的临时 PNG，验证解码后的内容。不会打开用户输入目录。
    entry, = job["outputs"]["10"]["images"]
    name = entry["filename"]
    require(entry["type"] == "temp" and not entry["subfolder"] and Path(name).name == name
            and name.endswith(".png"), "历史中缺少临时预览")
    result = api("/view?" + urlencode({"type": "temp", "filename": name}), binary=True)
    from PIL import Image
    with Image.open(io.BytesIO(result)) as image:
        require(image.format == "PNG" and image.size == (EDGE, EDGE), "预览格式或尺寸异常")
        rgb = image.convert("RGB")
        require(any(hi > lo for lo, hi in rgb.getextrema()), "解码结果是纯色")
        digest = hashlib.sha256(rgb.tobytes()).hexdigest()
    print(f"board_real queued=1 preview=1 size={EDGE}x{EDGE} non_uniform=true rgb_sha256={digest}")


def run(work, args, scheduler):
    user = stage(work, args.models)
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", PORT))
    # 使用基础解释器以便可靠地回收实际服务进程。低显存模式下编码器及 VAE 使用 CPU。
    cmd = [sys._base_executable if os.name == "nt" else sys.executable, "-B", "-s", "-X", "utf8"]
    if args.no_wmi:
        cmd += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd += [str(SERVICE), "--base-directory", str(work), "--offline", "--disable-all-custom-nodes",
            "--listen", "127.0.0.1", "--port", str(PORT), "--disable-auto-launch", "--cache-none",
            "--database-url", "sqlite:///:memory:", "--multi-user", "--user-directory", str(work / "user"),
            "--temp-directory", str(work / "tmp"), "--extra-model-paths-config", str(work / "paths.yaml"),
            "--lowvram", "--disable-dynamic-vram", "--reserve-vram", "1.0", "--cpu-vae",
            "--disable-pinned-memory", "--disable-async-offload", "--disable-cuda-malloc",
            "--disable-smart-memory"]
    if scheduler == "beta57" and not args.baseline_beta:
        # 只暂存本仓库的独立调度器。不给服务访问日常 custom_nodes 的权限。
        module = "better_cui_beta57"
        shutil.copytree(ROOT / "integrations" / module, work / "custom_nodes" / module,
                        ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
        cmd.extend(["--whitelist-custom-nodes", module])
    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1", "HF_HUB_OFFLINE": "1",
           "TRANSFORMERS_OFFLINE": "1", "TORCH_FORCE_WEIGHTS_ONLY_LOAD": "1",
           "HF_HOME": str(work / "hf"), "TORCH_HOME": str(work / "torch"),
           "TEMP": str(work / "tmp"), "TMP": str(work / "tmp")}
    if os.name == "nt":
        libs = [env.get("PYTHONPATH", ""), str(Path(sys.prefix) / "Lib/site-packages")]
        env["PYTHONPATH"] = os.pathsep.join(filter(None, libs))
    with (work / "backend.log").open("xb") as log:
        proc = subprocess.Popen(cmd, cwd=work, env=env, stdin=subprocess.DEVNULL,
                                stdout=log, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            execute(work, args, proc, user, scheduler)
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
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--workflow", required=True, type=Path)
    parser.add_argument("--catalog", required=True, type=Path)
    parser.add_argument("--models", type=Path, help="可信的本地 ComfyUI 模型根目录")
    parser.add_argument("--no-wmi", action="store_true", help="仅对隔离服务关闭 Python 的 WMI 查询")
    parser.add_argument("--baseline-beta", action="store_true", help="对照实验，明确改用核心 beta")
    parser.add_argument("--check-only", action="store_true", help="只核对分支与脱敏图，不访问模型或启动服务")
    args = parser.parse_args()
    if not args.check_only and not args.models:
        parser.error("推理需要显式指定 --models")
    with TemporaryDirectory(prefix="board-real-", dir=ROOT / "target") as folder:
        work = Path(folder)
        original = read_branch(work, args)
        print("board_real branch=12 gallery=fixed loras=off source_images=0", flush=True)
        if args.check_only:
            # 仅本地模拟隔离目录中映射后的 VAE 叶名，不得把静态检查计入推理。
            info = json.loads(args.catalog.read_bytes())
            info["VAELoader"]["input"]["required"]["vae_name"][0] = [VAE]
            roundtrip(work, args.exe.resolve(strict=True), info, "beta" if args.baseline_beta else original)
            print("board_real api=10 roundtrip=match submitted=0")
        else:
            run(work, args, original)


if __name__ == "__main__":
    main()
