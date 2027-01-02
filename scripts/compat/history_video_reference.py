"""原版 MediaLightbox 的视频保留范围。用真实键盘翻页，仅读取合成片的媒体状态。"""
import argparse
import json
import subprocess
from urllib.request import urlopen
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import sync_playwright

from node_stars import ROOT, URL, check


def mount(page):
    # 固定 1.58.5 的导出名。直接使用运行中的 Vue 应用上下文，让原组件决定缓存和卸载。
    assets = ROOT / "target/test-venv/Lib/site-packages/comfyui_frontend_package/static/assets"
    vue, = assets.glob("vendor-vue-core-*.js")
    page.evaluate("""async vue => {
        const {J:h, v:render} = await import("/assets/"+vue)
        const {t:Box} = await import("/assets/MediaLightbox-CYoXJEOB.js")
        const root = document.body.appendChild(document.createElement("div"))
        const context = document.querySelector("[data-v-app]").__vue_app__._context
        const items = Array.from({length:4}, (_,i)=>({
            filename:"clip"+i+".mp4", type:"input", subfolder:"",
            mediaType:"video", format:"video/h264-mp4", nodeId:String(i+1)
        }))
        function open(index) {
            const node = h(Box,{allGalleryItems:items, activeIndex:index, "onUpdate:activeIndex":open})
            node.appContext=context
            render(node,root)
        }
        window.reopen = () => open(0)
        open(0)
    }""", vue.name)


def exercise(user, account, env):
    # 不访问用户目录。四个不同 URL 共享同一份短片，确保只按内容去重的实现会失败。
    for i in range(4):
        (user.parent / "input" / f"clip{i}.mp4").write_bytes((ROOT / "examples/timing.mp4").read_bytes())
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
            args=["--disable-gpu", "--mute-audio", "--disable-background-networking"])
        page = browser.new_page(viewport={"width": 1440, "height": 900}, locale="zh-CN")
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(URL+"/")
                   and "/prompt" not in r.request.url else r.abort())
        page.add_init_script(f"localStorage['Comfy.userId']={json.dumps(account)};localStorage['Comfy.userName']='镜头组'")
        page.goto(URL, wait_until="domcontentloaded")
        page.wait_for_function("()=>Boolean(window.app?.graph && window.LiteGraph?.registered_node_types?.EmptyImage)")
        page.wait_for_timeout(750)
        page.keyboard.press("Escape")
        mount(page)
        page.set_default_timeout(6000)

        def video(index, key=None):
            if key:
                page.keyboard.press(key)
            page.wait_for_function("""i=>{
                const v=document.querySelector("[data-mask] video")
                return v && v.currentSrc.includes("clip"+i+".mp4") && v.readyState>=2 && !v.seeking
            }""", arg=index)
            return page.locator("[data-mask] video")

        def state(el):
            return el.evaluate("v=>[v.currentTime,v.paused,v.loop,v.muted,v.volume,v.playbackRate]")

        start = video(0)
        initial = [0, True, False, False, 1, 1]
        assert state(start) == initial
        start.evaluate("v=>{v.currentTime=0.75; v.muted=true; v.volume=0.37; v.playbackRate=2}")
        marked = [0.75, True, False, True, 0.37, 2]
        assert state(video(0)) == marked
        for i in [1, 2]:
            assert state(video(i, "ArrowRight")) == initial
        for i in [1, 0]:
            item = video(i, "ArrowLeft")
        assert state(item) == marked
        # 再走一圈，第四个不同 URL 应淘汰最早的视频。关闭弹层后所有记录释放。
        for i in [1, 2, 3, 0]:
            item = video(i, "ArrowRight")
        assert state(item) == initial
        item.evaluate("v=>{v.currentTime=0.75}")
        assert state(video(0))[0] == 0.75
        page.keyboard.press("Escape")
        page.wait_for_selector("[data-mask] video", state="detached")
        page.evaluate("()=>window.reopen()")
        assert state(video(0)) == initial
        print("history_video urls=4 retained=3 paused=true muted=false loop=false "
              "position=0.75 volume=0.37 speed=2 evicted=ok close=reset", flush=True)
        browser.close()


def measure(folder, exe, probe):
    """可选实测仅向刚创建的本机隔离服务提交一个合成任务。"""
    from job_gallery import submit

    graph = {}
    for i in range(4):
        graph[str(i + 1)] = {"class_type": "LoadVideo", "inputs": {"file": f"clip{i}.mp4"}}
        graph[str(i + 5)] = {"class_type": "SaveVideo", "inputs": {
            "video": [str(i + 1), 0], "filename_prefix": f"navigation{i}",
            "format": "mp4", "format.codec": "auto"}}
    job = submit(graph)
    args = ["--job-output", job, "--server", URL]
    for binary, name in [(exe, "ordinary.png"), (probe, "metrics.png")]:
        subprocess.run([binary, *args, "--render", folder / name], check=True, timeout=60)
    assert (folder / "ordinary.png").read_bytes() == (folder / "metrics.png").read_bytes()
    subprocess.run([probe, *args, "--probe-hidden"], check=True, timeout=90)
    with urlopen(URL + "/history", timeout=10) as response:
        history = json.load(response)
    assert list(history) == [job], "历史中出现额外任务"
    # LoadVideo 也可能记录预览信息。只核对四个 SaveVideo 的实际输出文件。
    outputs = history[job]["outputs"]
    files = [entry["filename"] for i in range(5, 9)
             for group in outputs[str(i)].values() if isinstance(group, list)
             for entry in group if isinstance(entry, dict) and entry.get("filename", "").endswith(".mp4")]
    assert len(files) == len(set(files)) == 4, (len(files), len(set(files)))
    print("history_video_output_nodes", sorted(outputs))
    print("history_video_cpu videos=4 snapshots=match resubmitted=0", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请开启 Python 断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, help="普通版，配合 --probe-exe 测量 Rust 窗口")
    parser.add_argument("--probe-exe", type=Path, help="使用 metrics 构建的诊断版")
    args = parser.parse_args()
    if bool(args.exe) != bool(args.probe_exe):
        parser.error("普通版和诊断版需要一起提供")

    def compare(user, account, env):
        exercise(user, account, env)
        if args.exe:
            measure(user.parent, args.exe.resolve(strict=True), args.probe_exe.resolve(strict=True))

    with TemporaryDirectory(prefix="better-cui-history-video-") as tmp:
        check(Path(tmp), compare)
