"""用缩小的原生 MOSS Image、Qwen3.5 与 Flux2 VAE 核对已审核分镜的执行路径。

只提交合成景物、角色及受控文件名。--history 仅做独立的本地拓扑检查，
不会向生成函数传入历史图、提示词、个人路径或任何模型权重。
"""
import argparse
import hashlib
from io import BytesIO
import json
import re
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode

from PIL import Image

from story_page_sampling import COMFY, ROOT, fetch, isolated
from story_page_test import custom_page

SHOW = "ShowText|pysssss"
SWITCH = "CR Text Input Switch"
LAYOUT = "catalog_3_straight_01"


def check(ok, message):
    if not ok:
        raise ValueError(message)


def inputs(page):
    return dict(json_text=json.dumps(page, ensure_ascii=False), layout_override="", seed_override=-1)


def sample():
    # 人物框与发言顺序刻意不同；同时保留旧版“无人物”和缺省构图两种情况。
    body = custom_page()
    body["layout"].update(layout_id=LAYOUT, seed=42, steps=2, cfg=2.5, negative="blur")
    return body


def node(kind, **fields):
    return dict(class_type=kind, inputs=fields)


def graph(branch):
    """保留两路各三段文本和两次连接。受控前缀不含任何用户输入或目录分隔符。"""
    data = {
        "1": node("MossJSONPage", **inputs(sample())),
        "2": node(SHOW, text=["1", 6]),
        "3": node("BCUI_TinyMoss"),
        "7": node("CLIPTextEncode", text=["22", 0], clip=["3", 1]),
        "8": node("CLIPTextEncode", text="blur", clip=["3", 1]),
        "9": node("EmptyFlux2LatentImage", width=["1", 1], height=["1", 2], batch_size=1),
        "10": node("KSampler", seed=["1", 3], steps=["1", 4], cfg=["1", 5], sampler_name="euler",
                   scheduler="sgm_uniform", denoise=1., model=["3", 0], positive=["7", 0],
                   negative=["8", 0], latent_image=["9", 0]),
        "11": node("VAEDecode", samples=["10", 0], vae=["3", 2]),
        "12": node("SaveImage", images=["11", 0], filename_prefix=["29", 0]),
        "13": node("BCUI_DeviceReport", stats=["3", 3], image=["11", 0]),
        "22": node("RegexReplace", string=["1", 0], regex_pattern="Park", replace="Garden",
                   case_insensitive=False, multiline=False, dotall=False, count=1),
        "29": node(SWITCH, Input=branch, text1=["20", 0], text2=["27", 0]),
        "30": node("PreviewAny", source=["22", 0]),
    }
    for a, b, c, mid, end, label in [(15, 16, 17, 18, 20, "left"), (23, 24, 26, 25, 27, "right")]:
        for key, value in [(a, "story"), (b, label), (c, "review")]:
            data[str(key)] = node("PrimitiveStringMultiline", value=value)
        for x, y, key in [(a, b, mid), (mid, c, end)]:
            data[str(key)] = node("StringConcatenate", string_a=[str(x), 0], string_b=[str(y), 0],
                                  delimiter="-")
    return data


def measure(exe, catalog, image):
    """隐藏窗口读取原 PNG 中的分镜。禁止将路径和编辑器中的私有文字写进结果。"""
    before = hashlib.sha256(image.read_bytes()).digest()
    proc = subprocess.run([exe, image, "--catalog", catalog, "--inspect", "1", "--storyboard",
                           "--probe", "--hidden"], capture_output=True, timeout=120)
    matches = re.findall(rb"samples=([1-9][0-9]*) peak_local_bytes=0 peak_nonlocal_bytes=0", proc.stdout)
    check(proc.returncode == 0 and len(matches) == 1, "缺少有效的窗口显存采样")
    check(hashlib.sha256(image.read_bytes()).digest() == before, "历史文件发生变化")
    return int(matches[0])


def history(directory, probe=None, catalog=None):
    """确认实图有这一整条路径。按标识重建期望边集，不把历史值传给服务。"""
    seen, branches, samples = set(), [0, 0], 0
    for path in directory.rglob("*.png"):
        if path.is_symlink() or not path.is_file():
            continue
        state = path.stat()
        identity = (state.st_dev, state.st_ino)
        if identity in seen:
            continue
        check(state.st_ino and state.st_size <= 128 << 20, "文件身份或尺寸不符")
        seen.add(identity)
        with Image.open(path, formats=["PNG"]) as image:
            api = json.loads(image.text.get("prompt", "{}"))
            size = image.size
        if not any(v.get("class_type") == "MossJSONPage" and
                   "page_no" in json.loads(v["inputs"]["json_text"]) for v in api.values()):
            continue
        check(size == (1024, 1536), "历史画幅不符")
        branch = api["29"]["inputs"]["Input"]
        check(type(branch) is int and branch in (1, 2), "文件名分支不符")
        expected = graph(branch)
        # 生产图保留全部加载器和 LoRA。合成图用一个受控节点返回小模型，
        # 增加两个仅用于测量的输出。文件名子图在测试画布中按原子节点展平。
        del expected["13"], expected["30"]
        expected.update({
            "3": node("CLIPLoader", type="moss_image"),
            "4": node("UNETLoader"), "5": node("LoraLoaderModelOnly", model=["4", 0]),
            "6": node("VAELoader"),
            "14": node("Lora Loader (LoraManager)", model=["5", 0], clip=["3", 0]),
        })
        for key in ("7", "8"):
            expected[key]["inputs"]["clip"] = ["14", 1]
        expected["10"]["inputs"]["model"] = ["14", 0]
        expected["11"]["inputs"]["vae"] = ["6", 0]
        names = {k: ("21:" if 15 <= int(k) <= 20 else "28:" if 23 <= int(k) <= 27 else "") + k
                 for k in expected}
        check(set(api) == set(names.values()), "历史执行节点集合已变化")
        for key, n in expected.items():
            original = api[names[key]]
            check(original["class_type"] == n["class_type"], "历史节点类型不符")
            edges = {k: [names[v[0]], v[1]] for k, v in n["inputs"].items() if isinstance(v, list)}
            current = {k: v for k, v in original["inputs"].items()
                       if isinstance(v, list) and len(v) == 2 and isinstance(v[0], str)
                       and v[0] in api and type(v[1]) is int}
            check(edges == current, "历史接线不符")
            for k in ("type", "sampler_name", "scheduler", "denoise", "batch_size"):
                if k in n["inputs"]:
                    check(original["inputs"][k] == n["inputs"][k], "采样或模型配置不符")
        if probe is not None:
            samples += measure(probe, catalog, path)
        branches[branch - 1] += 1
    check(all(branches), "需要覆盖两个文件名分支")
    if probe is not None:
        print(f"story_windows samples={samples} peaks=0,0 original=unchanged", flush=True)
    print(f"story_source files={sum(branches)} nodes=25 left={branches[0]} right={branches[1]} "
          "topology=match submitted=0", flush=True)


def clean(api):
    for value in api.values():
        value.pop("_meta", None)
    return api


def exported(folder, exe, path, stem):
    dest = folder / (stem + ".api.json")
    subprocess.run([exe, path, "--catalog", folder / "catalog.json", "--export-api", dest],
                   cwd=folder, timeout=50, check=True)
    return clean(json.loads(dest.read_bytes()))


def roundtrip(folder, exe, branch):
    expected = graph(branch)
    path = folder / f"source{branch}.json"
    canvas = folder / f"canvas{branch}.json"
    path.write_text(json.dumps(expected), "utf8")
    subprocess.run([exe, path, "--catalog", folder / "catalog.json", "--import-api", canvas],
                   cwd=folder, timeout=50, check=True)
    actual = exported(folder, exe, canvas, f"roundtrip{branch}")
    check(expected == actual, "执行图参数或连线已变化，未提交")
    return actual, json.loads(canvas.read_bytes())


def run_job(proc, job):
    check(proc.poll() is None, "临时服务已退出")
    key = json.loads(fetch("/prompt", job))["prompt_id"]
    deadline = time.monotonic() + 180
    while time.monotonic() < deadline:
        check(proc.poll() is None, "临时服务已退出")
        row = json.loads(fetch("/history/" + key)).get(key)
        if row:
            check(row["status"]["completed"], "执行失败")
            check(clean(row["prompt"][2]) == job["prompt"], "服务端历史与提交图不符")
            return row["outputs"]
        time.sleep(.25)
    raise TimeoutError("分镜图执行超时")


def inspect(folder, out, prefix, expected_text):
    stats = json.loads(out["13"]["text"][0])
    check(stats["decoder"] == 1 and stats["decoder_device"] == "cpu"
          and stats["latent_shape"] == [1, 128, 96, 64] and stats["shape"] == [1, 1536, 1024, 3]
          and len(stats["text_lengths"]) == 2 and max(stats["text_lengths"]) > 100
          and stats["moss"] == 4, "没有观察到完整的 MOSS 采样与解码")
    if expected_text is not None:
        check(out["30"]["text"] == [expected_text], "正则替换输出与上游几何编译不一致")
        report, = out["2"]["text"]
        check("1024×1536" in report and LAYOUT in report and "seed=42 steps=2 cfg=2.5" in report,
              "报告与执行参数不符")
    entry, = out["12"]["images"]
    name = entry["filename"]
    check(entry["type"] == "output" and not entry["subfolder"] and Path(name).name == name
          and name.startswith(prefix + "_") and name.endswith(".png"), "分支文件名错误")
    path = folder / "base/output" / name
    data = fetch("/view?" + urlencode({"filename": name, "type": "output"}))
    check(data == path.read_bytes(), "PNG 下载与落盘不一致")
    with Image.open(BytesIO(data), formats=["PNG"]) as image:
        check(image.size == (1024, 1536) and image.convert("RGB").getcolors(1) is None, "无效图像")
        return path, hashlib.sha256(image.convert("RGB").tobytes()).hexdigest()


def execute(folder, exe, proc, catalog):
    (folder / "catalog.json").write_text(json.dumps(catalog), "utf8")
    sys.path.insert(0, str(next((folder / "base/custom_nodes").glob("story_sample_*"))))
    try:
        # 使用已核过摘要的目录编译器手填独立条件，既不从生成结果反推，也不复用兼容模板。
        from _panel_dataset import dataset
        template = dataset.load_layout(LAYOUT)
        text = dataset.compile_prompt(template, cast={"A": "blue", "B": "red"}, panels=[
            dict(scene="Garden", actors=[], dialogue=[]),
            dict(scene="Sky", actors=[], dialogue=[]),
            dict(scene="Bus", actors=["A", "B"], dialogue=[dict(speaker="B", text="Hi")],
                 composition_boxes=[[.02, .27, .48, .97], [.57, .26, .94, .9]])])
    finally:
        sys.path.pop(0)
    hashes = []
    for branch, name in [(1, "left"), (2, "right")]:
        api, workflow = roundtrip(folder, exe, branch)
        response = run_job(proc, dict(prompt=api, extra_data={"extra_pnginfo": {"workflow": workflow}}))
        path, digest = inspect(folder, response, f"story-{name}-review", text)
        check(exported(folder, exe, path, f"saved{branch}") == api, "保存的 PNG 无法还原工作流")
        hashes.append(digest)
    # 第三次直接喂入同一份 MOSS JSON 和期望尺寸，排除某条参数连线失效。
    reference = {k: v for k, v in graph(1).items() if k in {"3", "7", "8", "9", "10", "11", "12", "13"}}
    reference["7"]["inputs"]["text"] = text
    reference["9"]["inputs"].update(width=1024, height=1536)
    reference["10"]["inputs"].update(seed=42, steps=2, cfg=2.5)
    reference["12"]["inputs"]["filename_prefix"] = "direct"
    _, digest = inspect(folder, run_job(proc, dict(prompt=reference)), "direct", None)
    check(hashes == [digest, digest], "分镜接线与直接条件生成的 RGB 不一致")
    check(len(json.loads(fetch("/history"))) == 3, "任务数量不符")
    print(f"story_moss cpu=true jobs=3 size=1024x1536 paths=2 reopened=2 reference=match "
          f"rgb_sha256={digest} pretrained=false", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--history", type=Path, help="本机历史分镜 PNG 子目录，仅核对拓扑")
    parser.add_argument("--probe-exe", type=Path, help="用 Windows metrics 程序逐页测量历史画面")
    parser.add_argument("--catalog", type=Path, help="历史窗口使用的离线目录")
    parser.add_argument("--check-only", action="store_true", help="只读核对历史，不启用服务")
    parser.add_argument("--layout-source", type=Path)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/Better-CUI.exe")
    parser.add_argument("--no-wmi", action="store_true")
    args = parser.parse_args()
    if bool(args.probe_exe) != bool(args.catalog) or (args.probe_exe or args.check_only) and not args.history:
        parser.error("--probe-exe 与 --catalog 必须一同使用。窗口或只读检查需提供 --history")
    if not args.check_only and not args.layout_source:
        parser.error("推理需要指定 --layout-source")
    if args.history:
        try:
            history(args.history.resolve(strict=True), args.probe_exe, args.catalog)
        except Exception as error:
            raise SystemExit("历史分镜输入不符 " + type(error).__name__) from None
    if args.check_only:
        raise SystemExit(0)
    if not (COMFY / "main.py").is_file() or (COMFY / "extra_model_paths.yaml").exists():
        parser.error("需要没有外部模型路径的隔离版 ComfyUI")
    with TemporaryDirectory(prefix="moss-tiny-") as tmp:
        root = Path(tmp)
        with isolated(root, args.no_wmi, False, moss_source=args.layout_source) as (server, info):
            execute(root, args.exe.resolve(strict=True), server, info)
