"""离线对照 ComfyUI 1.58.5 的原生视频进度条，不启动 ComfyUI 或访问用户媒体。

GraphView-BwbV8WcU.js 里两个 VideoPreview 都使用 <video controls>。画布节点
(imageUrls, nodeId) 有 loop，桌面 MediaOutputPreview (src, label) 没有。任务
MediaLightbox-CYoXJEOB.js 的 ResultVideo 也没有 loop。这些控件没有自定义拖动回调。
本脚本仅复测 Edge 的同款原生控件。需要 PATH 下的 FFmpeg 和已安装的 Edge、Playwright。
"""
import argparse
import base64
import os
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import Error, sync_playwright


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def silent_clip():
    """仅映射一个合成视频流。测试片在启动浏览器前转入内存并删除临时目录。"""
    with tempfile.TemporaryDirectory(prefix="scrub-reference-") as tmp:
        path = Path(tmp) / "pattern.mp4"
        subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "lavfi", "-i",
            "testsrc2=size=320x180:rate=12:duration=3", "-map", "0:v:0", "-an",
            "-c:v", "libx264", "-threads", "1", "-pix_fmt", "yuv420p", "-bf", "0",
            "-g", "12", "-movflags", "+faststart", str(path),
        ], check=True, timeout=30)
        return base64.b64encode(path.read_bytes()).decode("ascii")


def timeline(page):
    """读取浏览器内部控件的实测矩形，不依赖特定 Edge 版本的进度条纵坐标。"""
    page.mouse.move(480, 510)
    page.wait_for_timeout(150)
    cdp = page.context.new_cdp_session(page)
    cdp.send("DOM.enable")
    root = cdp.send("DOM.getDocument", {"depth": -1, "pierce": True})["root"]

    def walk(node):
        yield node
        for key in ("children", "shadowRoots"):
            for child in node.get(key, []):
                yield from walk(child)

    # 排除音量滑块。没有可见矩形时直接失败，避免退回脚本设置 currentTime 冒充拖动。
    boxes = []
    for node in walk(root):
        if node.get("nodeName") == "INPUT":
            try:
                box = cdp.send("DOM.getBoxModel", {"nodeId": node["nodeId"]})["model"]["border"]
            except Error as exc:
                # 无声视频的音量滑块仍可能出现在 Shadow DOM 中，但没有布局矩形。
                if "Could not compute box model" not in str(exc):
                    raise
                continue
            if box[2] - box[0] > 480:
                boxes.append(box)
    require(len(boxes) == 1, "未找到唯一的原生时间滑块")
    box = boxes[0]
    return lambda fraction: page.mouse.move(box[0] + fraction * (box[2] - box[0]),
                                            (box[1] + box[5]) / 2)


# 用同一解码器读取第 35、36 帧中心。比较整个 RGBA 数组，避免只凭时间戳
# 判断画面已刷新。只有建立参考和准备初态会直接设置时间，四组拖动全部由鼠标执行。
PROBE = """
async () => {
    const v = document.querySelector("video");
    const canvas = document.createElement("canvas");
    canvas.width = v.videoWidth; canvas.height = v.videoHeight;
    const g = canvas.getContext("2d", {willReadFrequently:true});
    const pixels = () => {
        g.drawImage(v, 0, 0);
        return new Uint32Array(g.getImageData(0, 0, canvas.width, canvas.height).data.buffer);
    };
    const same = (a,b) => a.every((x,i) => x === b[i]);
    const events = [];
    for (const name of ["pause","play","playing","seeking","seeked","ended"])
        v.addEventListener(name, () => events.push([name, v.currentTime]));
    const seek = t => new Promise(resolve => {
        v.addEventListener("seeked", resolve, {once:true});
        v.currentTime = t;
    });
    await seek(34.5/12); const previous = pixels();
    await seek(35.5/12); const last = pixels();
    if (same(previous,last)) throw Error("Last two reference frames are identical");
    let old = last;
    window.prepare = async ([loop,playing]) => {
        v.pause(); v.loop = loop;
        await seek(0.25);
        if (playing) await v.play();
        old = pixels(); events.length = 0;
    };
    window.probe = () => {
        const current = pixels();
        const result = {time:v.currentTime, paused:v.paused, ended:v.ended,
            last:same(current,last), previous:same(current,previous),
            changed:!same(current,old), events:events.splice(0)};
        old = current;
        return result;
    };
    window.settled = () => !v.seeking && events.some(([name]) => name === "seeked");
    window.resumed = () => events.some(([name]) => name === "play");
    return [v.duration, v.videoWidth, v.videoHeight, v.muted];
}
"""


def exercise(page, move, loop, playing, duration):
    """暂停开始的两组保持片尾。播放开始的两组释放后从零继续，即使未设置循环。"""
    page.evaluate("prepare", [loop, playing])
    states = []
    for n, fraction in enumerate((0.25, 0.60, 0.999)):
        move(fraction)
        if not n:
            page.mouse.down()
        page.wait_for_function("settled()")
        state = page.evaluate("probe()")
        states.append(state)
        require(state["paused"] and state["changed"], f"按住时应暂停并显示新帧 {state}")
        require(abs(state["time"] - duration * fraction) < 0.15, f"拖动位置错误 {state}")
        require(state["last"] == (n == 2), f"片尾像素不符 {state}")
    first, _, end = states
    require(any(k == "pause" for k, _ in first["events"]) == playing, f"按下状态不符 {first}")
    require(abs(end["time"] - duration) < 0.001 and end["ended"] == (not loop), f"片尾状态不符 {end}")
    page.mouse.up()
    if playing:
        page.wait_for_function("!v.paused && !v.seeking && v.currentTime > 0")
    page.wait_for_timeout(180)
    released = page.evaluate("probe()")
    if playing:
        restarts = [t for k, t in released["events"] if k == "seeking"]
        require(restarts and restarts[0] < 0.05 and 0 < released["time"] < 1
                and not released["paused"] and not released["last"], f"播放未从头恢复 {released}")
    else:
        require(released["paused"] and released["last"] and abs(released["time"] - duration) < 0.001
                and not released["events"], f"暂停后未保留末帧 {released}")
    positions = ",".join(f"{s['time']:.3f}" for s in states)
    events = ",".join(k for k, _ in released["events"]) or "none"
    print(f"loop={int(loop)} playing={int(playing)} held={positions} paused=1 last_pixels=match "
          f"ended={int(end['ended'])} released={released['time']:.3f} events={events}", flush=True)
    return first["time"], states[1]["time"]


def frame_boundary(page, move, loop, calibration, audio, duration):
    """以两次已知滑块位置标定可拖动范围。原生控件两端有留白，不能按元素宽度
    直接把时间换算成坐标。用 play 事件时钟区分松手重播与随后自然循环。
    """
    start, middle = calibration
    marks = [(34.5 / 12, "previous"), (35.5 / 12, "last")]
    if duration > 3:
        marks.append((3.75, "last"))
    for target, expected in marks:
        page.evaluate("prepare", [loop, True])
        move(0.25)
        page.mouse.down()
        page.wait_for_function("settled()")
        page.evaluate("probe()")
        move(0.25 + (target - start) * 0.35 / (middle - start))
        page.wait_for_function("settled()")
        held = page.evaluate("probe()")
        require(held["paused"] and held[expected] and abs(held["time"] - target) < 0.5 / 12,
                f"目标 {target} 秒时间或像素不符 {held}")
        page.mouse.up()
        page.wait_for_function("resumed()")
        state = page.evaluate("probe()")
        played = next(t for name, t in state["events"] if name == "play")
        expected_time = 0 if not audio and expected == "last" else held["time"]
        require(abs(played - expected_time) < 0.06, f"片尾恢复起点错误 {held} {state}")
        print(f"boundary loop={int(loop)} audio={int(audio)} held={held['time']:.4f} "
              f"pixels={expected} play_at={played:.4f}", flush=True)


def fixtures(clip, exe):
    """用同一码流生成等长和有尾音的两个容器，测试只解码画面，不打开音频设备。"""
    with tempfile.TemporaryDirectory(prefix="scrub-containers-") as tmp:
        root = Path(tmp)
        source = root / "silent.mp4"
        source.write_bytes(base64.b64decode(clip, validate=True))
        for duration, name in [(3, "equal.mp4"), (4, "long.mp4")]:
            subprocess.run([
                "ffmpeg", "-nostdin", "-v", "error", "-n", "-i", source,
                "-f", "lavfi", "-i", f"anullsrc=r=48000:cl=mono:d={duration}",
                "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", root / name,
            ], timeout=30, check=True)
        # 两边使用逐字节相同的三个容器。浏览器只从内存读取，避免本地文件访问。
        data = [(path.name, base64.b64encode(path.read_bytes()).decode("ascii"))
                for path in (source, root / "equal.mp4", root / "long.mp4")]
        if exe is None:
            return data
        result = subprocess.run([
            exe, "--ignored", "--exact", "media::timing_tests::scrub_reference_containers",
            "--nocapture", "--test-threads=1",
        ], env={**os.environ, "BETTER_CUI_INTERNAL_ONLY": "1", "BETTER_CUI_SCRUB_FIXTURES": tmp},
           stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
        text = result.stdout.decode("utf8", "replace")
        print(text, end="")
        result.check_returncode()
        require("1 passed" in text and "scrub_containers=3 positions=48 audio_device=off" in text,
                "未执行完整的三种 Rust 容器对照")
        return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path, help="同时核对 Rust 的无音轨、等长和尾音容器")
    args = parser.parse_args()
    cases = fixtures(silent_clip(), args.test_exe.resolve(strict=True) if args.test_exe else None)
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True, args=[
            "--disable-gpu", "--disable-accelerated-video-decode", "--disable-audio-input",
            "--disable-audio-output", "--mute-audio", "--disable-background-networking",
            "--disable-extensions", "--disable-component-update",
        ])
        try:
            for name, clip in cases:
                duration = 4 if name == "long.mp4" else 3
                page = browser.new_page(viewport={"width": 1100, "height": 680},
                                        offline=True, service_workers="block")
                page.route("**/*", lambda route: route.abort())
                page.set_default_timeout(5000)
                page.set_content('<body style="margin:0"><video id="v" controls muted playsinline '
                                 f'width="960" height="540" src="data:video/mp4;base64,{clip}"></video>')
                page.wait_for_function("v.readyState >= 2")
                require(page.evaluate(PROBE) == [duration, 320, 180, True], "合成视频时长、尺寸或静音状态异常")
                move = timeline(page)
                print(f"Edge={browser.version} synthetic=320x180@12 frames=36 container={name}", flush=True)
                for loop in (False, True):
                    for playing in (False, True):
                        calibration = exercise(page, move, loop, playing, duration)
                for loop in (False, True):
                    frame_boundary(page, move, loop, calibration, name != "silent.mp4", duration)
                page.close()
        finally:
            browser.close()


if __name__ == "__main__":
    main()
