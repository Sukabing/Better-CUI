"""比较 Rust 导出的 MossJSONPage 参数接线和手填参数在原生 KSampler 上生成的像素。

仅运行固定样例及 CPU 随机小网络。默认固定条件张量，--clip 额外通过原生
CLIPTextEncode 验证正负文本对采样的影响。不测生成质量或原插件的分格算法。
"""
import argparse
from contextlib import contextmanager
from copy import deepcopy
import hashlib
from io import BytesIO
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

from story_page_test import EXAMPLE, FILE, NAME, ROOT, sample

COMFY = ROOT / "target/comfy-test"
HOST, PORT = "127.0.0.1", 18228
BASE = f"http://{HOST}:{PORT}"
HTTP = build_opener(ProxyHandler({}))


def fetch(route, data=None):
    req = Request(BASE + route, data=None if data is None else json.dumps(data).encode(),
                  headers={"Content-Type": "application/json"})
    with HTTP.open(req, timeout=15) as response:
        return response.read()


@contextmanager
def isolated(folder, no_wmi, clip, *, moss_source=None):
    # 只允许临时模块；随机模块名同时标识服务身份。关闭节点缓存让两次
    # 计算都实际经过 U-Net 和 VAE，避免缓存相同结果造成误判。
    with socket.socket() as sock:
        if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        sock.bind((HOST, PORT))
    module = "story_sample_" + uuid4().hex
    base = folder / "base"
    plugin = base / "custom_nodes" / module
    plugin.mkdir(parents=True)
    (plugin / "story.py").write_bytes(FILE.read_bytes())
    # 直接使用仓库中的随机网络定义，避免意外加载另一个后端的同名插件。
    fixture = Path(__file__).with_name("gpu_fixture.py")
    (plugin / "tiny.py").write_bytes(fixture.read_bytes())
    setup = ("from . import tiny, story\n"
             "NODE_CLASS_MAPPINGS = {**tiny.NODE_CLASS_MAPPINGS, **story.NODE_CLASS_MAPPINGS}\n")
    if clip:
        (plugin / "encoder.py").write_bytes(fixture.with_name("story_clip_fixture.py").read_bytes())
        setup += "from . import encoder\nNODE_CLASS_MAPPINGS.update(encoder.NODE_CLASS_MAPPINGS)\n"
    if moss_source is not None:
        from stage_story_layout import stage
        import ast
        stage(plugin, moss_source)
        for name in ("story_moss_fixture.py", "story_vae_fixture.py"):
            (plugin / name).write_bytes(fixture.with_name(name).read_bytes())
        # 沿用 CR 开关和 ShowText 的上游类。只注册这两类，不安装其它路由。
        code = (COMFY / "custom_nodes/better_cui_fixture/__init__.py").read_text("utf8")
        setup += "icons = {'Comfyroll/Utils/Logic': 'Comfyroll/Utils/Logic'}\n"
        for name in ("CR_TextInputSwitch", "ShowText"):
            node, = [n for n in ast.parse(code).body if isinstance(n, ast.ClassDef) and n.name == name]
            setup += ast.get_source_segment(code, node) + "\n"
        setup += ('from . import story_moss_fixture as moss\n'
                  'NODE_CLASS_MAPPINGS.update({"CR Text Input Switch": CR_TextInputSwitch, '
                  '"ShowText|pysssss": ShowText, **moss.NODE_CLASS_MAPPINGS})\n')
    (plugin / "__init__.py").write_text(setup, "utf8")
    env = dict(os.environ, TEMP=str(folder), TMP=str(folder), PYTHONDONTWRITEBYTECODE="1",
               OMP_NUM_THREADS="1", MKL_NUM_THREADS="1", CUDA_VISIBLE_DEVICES="-1",
               HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1")
    python = [sys.executable, "-B", "-s", "-X", "utf8"]
    if os.name == "nt":
        # 直接持有解释器进程，避免 Windows venv 的中间启动器退出后服务残留。
        python[0] = sys._base_executable
        env["PYTHONPATH"] = str(Path(sys.prefix) / "Lib/site-packages")
        if no_wmi:
            python += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                       "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd = [*python, str(COMFY / "main.py"), "--cpu", "--offline", "--disable-dynamic-vram",
           "--listen", HOST, "--port", str(PORT), "--cache-none", "--disable-auto-launch",
           "--base-directory", str(base), "--disable-all-custom-nodes",
           "--whitelist-custom-nodes", module, "--database-url", "sqlite:///:memory:"]
    if moss_source is not None:
        cmd += ["--use-pytorch-cross-attention"]
        env.update(OMP_NUM_THREADS="4", MKL_NUM_THREADS="4")
    logfile = folder / "server.log"
    with logfile.open("xb") as log:
        proc = subprocess.Popen(cmd, cwd=folder, env=env, stdin=subprocess.DEVNULL,
                                stdout=log, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            deadline = time.monotonic() + 120
            while True:
                if proc.poll() is not None:
                    raise RuntimeError("临时服务已退出")
                try:
                    catalog = json.loads(fetch("/object_info"))
                    break
                except OSError:
                    if time.monotonic() >= deadline:
                        raise TimeoutError("分镜 CPU 服务未启动")
                    time.sleep(.5)
            if any(catalog[k]["python_module"] != "custom_nodes." + module
                   for k in [NAME, "BCUI_TinyDiffusion", "BCUI_DeviceReport"]):
                raise RuntimeError("端口上的节点不属于当前服务")
            if clip and (catalog["BCUI_TinyClip"]["python_module"] != "custom_nodes." + module
                         or catalog["CLIPTextEncode"]["python_module"] != "nodes"):
                raise RuntimeError("请使用原生文本编码节点和隔离的小型 CLIP")
            if moss_source is not None and any(catalog[k]["python_module"] != "custom_nodes." + module
                    for k in ("BCUI_TinyMoss", "CR Text Input Switch", "ShowText|pysssss")):
                raise RuntimeError("MOSS 测试节点未注册到本轮服务")
            yield proc, catalog
        except Exception:
            print(logfile.read_text("utf8", errors="replace")[-1600:], file=sys.stderr)
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def landscape(scene, negative):
    """手填对照独立给出期望文本，不能复用被测模板生成的字符串。"""
    return (f"A single comic page with 1 panels in reading order.\nLayout: auto:1\nStyle: ink\n"
            f"\nCharacters:\n- Sun: gold\n\nPanel 1\nScene: {scene}\nComposition: wide\n", negative)


def connect_clip(workflow, page):
    """将原有两条固定条件线换到文本编码输出。保留 PreviewAny，检查分镜输出分叉。"""
    model = workflow["nodes"][0]
    model["outputs"][4]["links"].append(18)
    workflow["links"].append([18, 1, 4, 11, 0, "BCUI_STATS"])
    workflow["nodes"].append(dict(
        id=11, type="BCUI_TinyClip", pos=[-300, 800], size=[240, 80], mode=0, flags={}, order=10,
        inputs=[dict(name="stats", type="BCUI_STATS", link=18)], widgets_values=[],
        outputs=[dict(name="CLIP", type="CLIP", links=[19, 20], slot_index=0)]))
    for i, slot in enumerate((0, 7)):
        node_id = 12 + i
        model["outputs"][1 + i]["links"] = []
        workflow["links"][1 + i][1:3] = [node_id, 0]
        page["outputs"][slot]["links"].append(21 + i)
        workflow["links"].extend([[19 + i, 11, 0, node_id, 0, "CLIP"],
                                  [21 + i, 7, slot, node_id, 1, "STRING"]])
        workflow["nodes"].append(dict(
            id=node_id, type="CLIPTextEncode", pos=[0, 800 + i * 200], size=[260, 150],
            mode=0, flags={}, order=11 + i, widgets_values=["unused"],
            inputs=[dict(name="clip", type="CLIP", link=19 + i),
                    dict(name="text", type="STRING", link=21 + i, widget={"name": "text"})],
            outputs=[dict(name="CONDITIONING", type="CONDITIONING", links=[2 + i], slot_index=0)]))
    workflow.update(last_node_id=13, last_link_id=22)


def linked_workflow(values, override, texts=None):
    """从已有两个公开样例构造画布，五个数值参数直接接到真实控件端口。"""
    workflow = json.loads(Path(__file__).with_name("inference.json").read_bytes())
    page, preview = json.loads(EXAMPLE.read_bytes())["nodes"][:2]
    body = sample()
    width, height, seed, steps, cfg = values
    body["layout"].update(width=width, height=height, seed=7 if override else seed,
                          steps=steps, cfg=cfg, negative="blur")
    if texts:
        scene, negative = texts
        body["characters"] = [{"name": "Sun", "appearance": "gold"}]
        body["panels"] = [{"scene_en": scene, "composition": "wide", "actors": []}]
        body["layout"].update(layout_id="auto:1", negative=negative)
    page.update(id=7, pos=[-620, 0])
    fields = dict(json_text=json.dumps(body, ensure_ascii=False), layout_override="",
                  seed_override=seed if override else -1)
    page.update(widgets_values=list(fields.values()), widgets_values_named=fields)
    # 备用控件故意与测试值不同，接线丢失时像素对照必须失败。
    workflow["nodes"].append(page)
    slots = [(8, "source"), (2, "width"), (2, "height"), (3, "seed"),
             (3, "steps"), (3, "cfg"), (9, "source"), (10, "source")]
    for slot, (node_id, name) in enumerate(slots):
        output = page["outputs"][slot]
        kind = output["type"]
        link = 10 + slot
        if name == "source":
            dest = deepcopy(preview)
            dest.update(id=node_id, pos=[1300, 300 * (node_id - 8)], title=output["name"])
            workflow["nodes"].append(dest)
            port = 0
            dest["inputs"][port]["link"] = link
        else:
            dest = workflow["nodes"][node_id - 1]
            port = len(dest["inputs"])
            dest["inputs"].append({"name": name, "type": kind, "link": link, "widget": {"name": name}})
        output["links"] = [link]
        workflow["links"].append([link, 7, slot, node_id, port, kind])
    workflow.update(last_node_id=10, last_link_id=17)
    if texts:
        connect_clip(workflow, page)
    return workflow, fields


def reference(values, encoded=None):
    """独立按字面值组图，不从导出结果反推对照参数。"""
    width, height, seed, steps, cfg = values

    def node(class_type, **inputs):
        return {"class_type": class_type, "inputs": inputs}

    graph = {
        "1": node("BCUI_TinyDiffusion"),
        "2": node("EmptyLatentImage", width=width, height=height, batch_size=1),
        "3": node("KSampler", model=["1", 0], positive=["1", 1], negative=["1", 2],
                  latent_image=["2", 0], seed=seed, steps=steps, cfg=cfg,
                  sampler_name="euler", scheduler="normal", denoise=1.0),
        "4": node("VAEDecode", samples=["3", 0], vae=["1", 3]),
        "5": node("PreviewImage", images=["4", 0]),
        "6": node("BCUI_DeviceReport", stats=["1", 4], image=["4", 0]),
    }
    if encoded:
        graph["11"] = node("BCUI_TinyClip", stats=["1", 4])
        for i, name in enumerate(("positive", "negative")):
            key = str(12 + i)
            graph[key] = node("CLIPTextEncode", clip=["11", 0], text=encoded[i])
            graph["3"]["inputs"][name] = [key, 0]
    return graph


def export(folder, exe, values, override, texts=None):
    workflow, fields = linked_workflow(values, override, texts)
    # 导出器禁止覆盖已有文件，同一例变更正负文本也要使用新的目标名。
    key = uuid4().hex
    src, dest = folder / f"story-{key}.json", folder / f"api-{key}.json"
    src.write_text(json.dumps(workflow), "utf8")
    subprocess.run([exe, src, "--catalog", folder / "catalog.json", "--export-api", dest],
                   cwd=folder, timeout=60, check=True)
    prompt = json.loads(dest.read_bytes())
    expected = reference([["7", i] for i in range(1, 6)], [["7", 0], ["7", 7]] if texts else None)
    expected["7"] = {"class_type": NAME, "inputs": fields}
    for key, slot in [("8", 0), ("9", 6), ("10", 7)]:
        expected[key] = {"class_type": "PreviewAny", "inputs": {"source": ["7", slot]}}
    # 不允许提交意外的模型加载器、文件写入节点或更大的潜空间。
    if set(prompt) != set(expected):
        raise ValueError("执行图节点编号发生变化")
    for key, node in prompt.items():
        if {k: v for k, v in node.items() if k != "_meta"} != expected[key]:
            raise ValueError(f"节点 {key} 的类型、接线或值与预期不一致")
    return prompt


def pixels(proc, prompt, values, texts=None):
    from PIL import Image
    if proc.poll() is not None:
        raise RuntimeError("临时服务已退出，停止提交")
    job = json.loads(fetch("/prompt", {"prompt": prompt}))["prompt_id"]
    deadline = time.monotonic() + 100
    while time.monotonic() < deadline:
        task = json.loads(fetch("/history/" + job)).get(job)
        if task:
            break
        time.sleep(.15)
    else:
        raise TimeoutError("等待分镜采样超时")
    if task["status"]["status_str"] != "success":
        raise RuntimeError("分镜采样失败")
    outputs = task["outputs"]
    width, height, seed, steps, cfg = values
    if "7" in prompt:
        report = outputs["9"]["text"][0]
        positive, negative = outputs["8"]["text"][0], outputs["10"]["text"][0]
        if texts and (positive, negative) != landscape(*texts):
            raise AssertionError("场景与负面提示词未按预期生成")
        if ((not texts and ("早上好！" not in positive or negative != "blur"))
                or f"{width}×{height}" not in report or f"seed={seed} steps={steps} cfg={cfg}" not in report):
            raise AssertionError("分镜提示词、报告或负面文本不符")
    stats = json.loads(outputs["6"]["text"][0])
    if (stats["shape"] != [1, height, width, 3] or stats["decoder"] != 1
            or not steps <= stats["unet"] <= steps * 2 or stats["cuda_allocated"] != 0
            or any(stats[key] != "cpu" for key in ("unet_device", "decoder_device"))):
        raise AssertionError(stats)
    if "11" in prompt and stats.get("clip") != 2:
        raise AssertionError(f"期望两次原生 CLIP 前向运算，实测 {stats.get('clip')}")
    image, = outputs["5"]["images"]
    if image["type"] != "temp":
        raise AssertionError("预览没有写入临时目录")
    with Image.open(BytesIO(fetch("/view?" + urlencode(image)))) as png:
        if png.format != "PNG" or png.size != (width, height):
            raise AssertionError("临时预览格式或尺寸不符")
        return png.convert("RGB").tobytes()


def verify_clip(folder, exe, proc):
    """固定噪声、模型和采样参数。分别只改变正面场景或负面描述，防止有一条条件被忽略。"""
    values = (128, 64, 7, 3, 2.5)
    baseline = None
    for case, scene, negative in [("base", "green hills and blue sky", "rain"),
                                  ("positive", "ocean waves and sand", "rain"),
                                  ("negative", "green hills and blue sky", "snow")]:
        texts = (scene, negative)
        prompt = export(folder, exe, values, False, texts)
        actual = pixels(proc, prompt, values, texts)
        literal = pixels(proc, reference(values, landscape(*texts)), values)
        if actual != literal:
            raise AssertionError(f"分镜和手填提示词的图像不一致 {case}")
        if baseline is None:
            baseline = actual
        elif actual == baseline:
            raise AssertionError(f"单独改变 {case} 后像素没有变化")
        changed = sum(a != b for a, b in zip(actual, baseline, strict=True))
        print(f"story_clip case={case} rgb_pixels={len(actual)//3} literal=match "
              f"changed_channels={changed} sha256={hashlib.sha256(actual).hexdigest()}")
    if len(json.loads(fetch("/history"))) != 12:
        raise AssertionError("隔离 CLIP 任务数异常")
    print("story_clip jobs=6 cpu clip_forwards=12 positive=different negative=different pretrained=false")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--clip", action="store_true", help="额外用小型随机 CLIP 测试分镜正负文本")
    parser.add_argument("--no-wmi", action="store_true", help="Windows 机器信息查询阻塞时使用后备查询")
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release" /
                        ("Better-CUI.exe" if os.name == "nt" else "Better-CUI"))
    args = parser.parse_args()
    if not (COMFY / "main.py").is_file() or (COMFY / "extra_model_paths.yaml").exists():
        parser.error("需要不含额外模型路径配置的 target/comfy-test")
    with TemporaryDirectory(prefix="story-sampling-") as tmp:
        folder = Path(tmp)
        with isolated(folder, args.no_wmi, args.clip) as (proc, catalog):
            (folder / "catalog.json").write_text(json.dumps(catalog), "utf8")
            for values, override in [((128, 64, 7, 3, 2.5), False), ((96, 80, 0, 4, 4.5), True)]:
                prompt = export(folder, args.exe.resolve(), values, override)
                actual = pixels(proc, prompt, values)
                literal = pixels(proc, reference(values), values)
                if actual != literal:
                    raise AssertionError("分镜接线与手填采样结果出现像素差异")
                # 同一例只换种子作为阳性对照，防止固定图像或缓存掩盖接线问题。
                changed = (*values[:2], values[2] + 1, *values[3:])
                if pixels(proc, reference(changed), changed) == actual:
                    raise AssertionError("换种子后像素没有变化")
                print(f"story_sampling values={values} rgb_pixels={len(actual)//3} changed=0 "
                      f"seed_control=different sha256={hashlib.sha256(actual).hexdigest()}")
            if len(json.loads(fetch("/history"))) != 6:
                raise AssertionError("隔离任务数异常")
            print("story_sampling jobs=6 cpu unet=ok vae=ok prompt_report_negative=ok "
                  "clip=false pretrained=false")
            if args.clip:
                verify_clip(folder, args.exe.resolve(), proc)


if __name__ == "__main__":
    main()
