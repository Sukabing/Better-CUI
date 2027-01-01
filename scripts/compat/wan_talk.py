"""在原版 LiteGraph 实测 Wan InfiniteTalk 的单双人端口。只构图、断接和重开，不加载模型或提交。"""
import argparse
from copy import deepcopy
from importlib.metadata import version
import json
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import sync_playwright

from port_disconnect import backend, get
from resize_reference import roundtrip


CLASS = "WanInfiniteTalkToVideo"
DUET = ["mode.audio_encoder_output_2", "mode.mask_1", "mode.mask_2"]
KIND = ["AUDIO_ENCODER_OUTPUT", "MASK", "MASK"]


def exercise(page):
    """先切换三次以检查重复插口，再分别接两路音频和两个不同来源的遮罩。"""
    data = page.evaluate("""async () => {
        const g = app.graph
        g.clear()
        function add(type) {
            const n = LiteGraph.createNode(type)
            g.add(n)
            return n
        }
        function wire(from, output, to, name) {
            const i = to.inputs.findIndex(p=>p.name===name)
            if(i<0 || !from.connect(output,to,i)) throw new Error(name)
        }
        const talk = add('WanInfiniteTalkToVideo')
        const mode = talk.widgets.find(w=>w.name==='mode')
        // 宽度位于三个新端口之后。先接线再切换，检查旧目标槽会跟随控件移动。
        const width = add('PrimitiveInt')
        width.widgets.find(w=>w.name==='value').value = 832
        wire(width,0,talk,'width')
        const names = () => talk.inputs.map(p=>p.name)
        const fields = () => talk.widgets.map(w=>w.name)
        const history = [[names(),fields()]]
        for(const v of ['two_speakers','single_speaker','two_speakers']) {
            mode.value = v
            mode.callback(v)
            history.push([names(),fields()])
        }
        const model = add('CheckpointLoaderSimple')
        const text = add('CLIPTextEncode')
        wire(model,1,text,'clip')
        wire(model,0,talk,'model')
        wire(model,2,talk,'vae')
        wire(text,0,talk,'positive')
        wire(text,0,talk,'negative')
        wire(add('ModelPatchLoader'),0,talk,'model_patch')
        const encoder = add('AudioEncoderLoader')
        const sources = {width:[String(width.id),0]}
        for (const i of [1,2]) {
            const audio = add('AudioEncoderEncode')
            const mask = add('SolidMask')
            wire(encoder,0,audio,'audio_encoder')
            wire(add('EmptyAudio'),0,audio,'audio')
            const name = i===1 ? 'audio_encoder_output_1' : 'mode.audio_encoder_output_2'
            wire(audio,0,talk,name)
            wire(mask,0,talk,'mode.mask_'+i)
            sources[name] = [String(audio.id),0]
            sources['mode.mask_'+i] = [String(mask.id),0]
        }
        wire(talk,3,add('SaveLatent'),'samples')
        const result = await app.graphToPrompt()
        const ports = talk.inputs.slice(10,13).map(p=>[p.type,!!p.widget])
        // 保留宽度和第一路音频的原连接，先断掉双人专属端口再切回单人模式。
        for (const name of ['mode.audio_encoder_output_2','mode.mask_1','mode.mask_2']) {
            talk.disconnectInput(talk.inputs.findIndex(p=>p.name===name))
        }
        mode.value = 'single_speaker'
        mode.callback(mode.value)
        const single = await app.graphToPrompt()
        return {history,ports,sources,id:String(talk.id),api:result.output,single:single.output}
    }""")
    initial, duet, restored, repeated = data["history"]
    assert restored == initial and repeated == duet
    assert len(initial[0]) == 15 and initial[0][9] == "mode"
    assert duet[0] == initial[0][:10] + DUET + initial[0][10:]
    assert initial[1] == duet[1] == ["mode", "width", "height", "length", "motion_frame_count", "audio_scale"]
    assert data["ports"] == [[kind, False] for kind in KIND]
    inputs = data["api"][data["id"]]["inputs"]
    assert inputs["mode"] == "two_speakers"
    assert all(inputs[k] == pair for k, pair in data["sources"].items())
    expected = {k: v for k, v in inputs.items() if k not in DUET}
    expected["mode"] = "single_speaker"
    assert data["single"][data["id"]]["inputs"] == expected
    print("WanInfiniteTalkToVideo ports=15/18/15/18 widgets=6 audio=2 masks=2", flush=True)
    return data


def preflight(exe, url, folder, data):
    """逐个移除输入时必须报出准确的缺项。全空及单个遮罩仍属合法可选组合。"""
    for i, removed in enumerate([[k] for k in DUET] + [DUET, DUET[:2]]):
        draft = deepcopy(data["api"])
        for k in removed:
            del draft[data["id"]]["inputs"][k]
        src = folder / f"draft-{i}.json"
        src.write_text(json.dumps(draft), encoding="utf8")
        r = subprocess.run([exe, src, "--check", "--server", url], capture_output=True, timeout=90)
        if len(removed) == 1:
            assert r.returncode != 0 and removed[0].encode() in r.stderr, (removed, r)
        else:
            assert r.returncode == 0, (removed, r)
    print("preflight missing=3 optional=2", flush=True)


def verify(url, folder, exe):
    meta = get("/object_info/" + CLASS, url)[CLASS]
    options = meta["input"]["required"]["mode"][1]["options"]
    branch, = [o for o in options if o["key"] == "two_speakers"]
    assert [branch["inputs"]["optional"][k[5:]][0] for k in DUET] == KIND
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page()
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(url + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(url + "/", wait_until="domcontentloaded")
        page.wait_for_function("()=>!!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.WanInfiniteTalkToVideo")
        page.wait_for_timeout(1700)
        assert not page.evaluate("() => LiteGraph.vueNodesMode")
        data = exercise(page)
        if exe:
            roundtrip(page, exe, url, folder / "single", {"api": data["single"]})
            dest = folder / "rust"
            roundtrip(page, exe, url, dest, data)
            canvas = json.loads((dest / "canvas.json").read_bytes())
            node, = [n for n in canvas["nodes"] if n["type"] == CLASS]
            assert [p["name"] for p in node["inputs"]] == data["history"][-1][0]
            assert len(node["widgets_values"]) == 6
            print("rust_reopen nodes", len(canvas["nodes"]), "links", len(canvas["links"]), flush=True)
            preflight(exe, url, dest, data)
        browser.close()
    assert not get("/history", url)
    print("submitted=0", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true")
    parser.add_argument("--exe", type=Path, help="同时核对 Rust 导入、导出及在原版重开")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="wan-talk-") as tmp:
        root = Path(tmp)
        # 隔离目录只提供下拉候选名。空文件不能当作权重使用，浏览器禁用提交。
        for category in ("checkpoints", "model_patches", "audio_encoders"):
            directory = root / "models" / category
            directory.mkdir(parents=True)
            (directory / "fixture.safetensors").touch()
        with backend(root, args.no_wmi, port=18221) as base:
            verify(base, root, args.exe.resolve(strict=True) if args.exe else None)
