"""H3ConcatManifest 的保守兼容实现。只接受显式的有序 MP4 清单。

节点接口来自保存的画布，清单格式来自 examples/saved-controls.json。
没有原插件的私有协议，因此不从目录、时间戳或普通报告文本推断片段顺序。
"""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
import json
import os
from pathlib import Path, PureWindowsPath
import re
import subprocess
from tempfile import TemporaryDirectory
import time

_LIMIT = 256 * 1024
_TIMEOUT = 1800  # 整单共享，不能因片段数或额外校验而延长
_MAX_SECONDS = 24 * 60 * 60
_PROBE_BYTES = 64 * 1024
_MAX_PIXELS = 32 * 1024 * 1024
_MAX_INPUT_PIXELS = 128 * 1024 * 1024
_MAX_ALLOC = 256 * 1024 * 1024  # FFmpeg 单次分配，并非整个进程的内存上限


def _require(ok, message):
    if not ok:
        raise ValueError(f"H3 拼接：{message}")


def _path(root, name):
    """所有工作流路径均相对于服务端输出目录。不接受盘符、网络路径或上跳。"""
    _require(isinstance(name, str), "路径需要字符串")
    parts = name.replace("\\", "/").split("/")
    for part in parts:
        _require(part and not part.endswith((" ", ".")) and
                 not re.search(r'[<>:"|?*\x00-\x1f]', part) and
                 not PureWindowsPath(part).is_reserved(), "请使用输出目录内的相对路径")
    resolved = root.joinpath(*parts).resolve()
    _require(resolved.is_relative_to(root), "路径超出允许目录")
    return resolved


def _manifest(root, manifest_path, manifest_json, after):
    # after 是通用依赖端口。显式填写清单时只用它控制依赖顺序，
    # 两项都为空时，只接受上游明确返回的同格式 JSON，不将报告解释为路径。
    _require(not (manifest_path and manifest_json), "清单路径和正文只能填写一项")
    if manifest_path:
        source = _path(root, manifest_path)
        _require(source.suffix.lower() == ".json" and source.is_file(), "需要本地 JSON 清单")
        with source.open("rb") as stream:
            raw = stream.read(_LIMIT + 1)
        _require(len(raw) <= _LIMIT, "清单过大")
        manifest_json = raw.decode("utf-8-sig")
    text = manifest_json or after
    _require(isinstance(text, str) and 0 < len(text) <= _LIMIT and
             len(text.encode("utf-8")) <= _LIMIT, "需要不超过 256 KiB 的 JSON 清单")

    def unique(pairs):
        _require(len(pairs) == 1 and pairs[0][0] == "segments", "清单仅支持一个 segments 字段")
        return dict(pairs)

    try:
        doc = json.loads(text, object_pairs_hook=unique)
    except (json.JSONDecodeError, RecursionError):
        raise ValueError("H3 拼接需要显式 JSON 清单，不能从报告或目录猜测片段顺序") from None
    clips = doc.get("segments") if isinstance(doc, dict) else None
    _require(isinstance(clips, list) and 1 <= len(clips) <= 64 and
             all(isinstance(s, str) and s.lower().endswith(".mp4") for s in clips),
             "segments 需要 1 至 64 个 MP4 相对路径")
    return clips


def _check(deadline):
    """执行线程检查 ComfyUI 中断标记。保留原异常，让后端正确标记为中断。"""
    import nodes
    nodes.before_node_execution()
    _require(time.monotonic() < deadline, "整个任务处理超时，已停止拼接")


def _run(args, deadline):
    """两个管道同时限长读取。任何异常都先停止进程再等待读线程，防止管道死锁。"""
    _check(deadline)
    try:
        child = subprocess.Popen(
            args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
    except OSError:
        raise RuntimeError("无法启动 FFmpeg 或 ffprobe") from None

    # -v error 下 stderr 只要有一个字节即拒绝，不把路径或元数据回传给客户端。
    # 不能先等待进程退出再读取。大量错误或超长 JSON 都可能写满系统管道。
    with child, ThreadPoolExecutor(max_workers=2) as readers:
        try:
            out = readers.submit(child.stdout.read, _PROBE_BYTES + 1)
            err = readers.submit(child.stderr.read, 1)
            while True:
                _check(deadline)
                if out.done():
                    _require(len(out.result()) <= _PROBE_BYTES, "媒体探测输出过大")
                if err.done():
                    _require(not err.result(), "媒体探测或拼接失败")
                try:
                    status = child.wait(timeout=0.1)
                    break
                except subprocess.TimeoutExpired:
                    continue
            _check(deadline)
            _require(status == 0 and not err.result(), "媒体探测或拼接失败")
            data = out.result()
            _require(len(data) <= _PROBE_BYTES, "媒体探测输出过大")
            return data
        finally:
            # ComfyUI 中断继承 BaseException，超时、取消、读管道异常均须回收子进程。
            if child.poll() is None:
                child.kill()
            child.wait()


def _input():
    # 在工具读取任何数据之前限制单帧像素和流数。每个输入要单独传入。
    return ["-protocol_whitelist", "file", "-f", "mov", "-enable_drefs", "0",
            "-max_streams", "2", "-max_pixels", str(_MAX_PIXELS), "-threads", "2"]


def _probe(path, deadline):
    """只读流信息，先完成全清单预检，再允许耗时的逐帧计数。"""
    fields = ("codec_type,codec_name,width,height,pix_fmt,sample_aspect_ratio,"
              "avg_frame_rate,sample_rate,channels,channel_layout,nb_frames,duration")
    data = json.loads(_run(["ffprobe", "-v", "error", "-max_alloc", str(_MAX_ALLOC), *_input(),
                            "-show_entries", f"stream={fields}:format=duration", "-of", "json",
                            "-i", str(path)], deadline))
    streams = data["streams"]
    video = [s for s in streams if s["codec_type"] == "video"]
    audio = [s for s in streams if s["codec_type"] == "audio"]
    _require(len(video) == 1 and len(audio) <= 1 and len(streams) == 1 + len(audio),
             "仅支持单视频轨与可选的单音轨")
    v = video[0]
    _require(v.get("pix_fmt") == "yuv420p" and v.get("width", 0) > 0 and v.get("height", 0) > 0,
             "仅支持 8 位 yuv420p 视频")
    pixels = v["width"] * v["height"]
    _require(pixels <= _MAX_PIXELS, "单帧像素超出上限")
    frames = v.get("nb_frames", "")
    _require(frames.isdigit() and int(frames) > 0, "无法核实视频帧数")
    # 容器和各轨时长可能不同，按最长者累计，重复片段也每次计入。
    durations = [float(item["duration"]) for item in [*streams, data.get("format", {})]
                 if item.get("duration") not in (None, "N/A")]
    _require(durations and all(0 < x <= _MAX_SECONDS for x in durations), "媒体时长无效或超限")
    signature = tuple({k: val for k, val in s.items() if k not in ("nb_frames", "duration")}
                      for s in [v, *audio])
    return signature, int(frames), max(durations), pixels


def _verify_frames(path, expected, deadline):
    result = _run(["ffprobe", "-v", "error", "-max_alloc", str(_MAX_ALLOC), *_input(),
                   "-count_frames", "-show_entries", "stream=codec_type,nb_read_frames",
                   "-of", "json", "-i", str(path)], deadline)
    actual = [s.get("nb_read_frames") for s in json.loads(result)["streams"]
              if s["codec_type"] == "video"]
    _require(actual == [str(expected)], "解码帧数与容器声明不符")


def _concat(clips, dst, verify, deadline):
    """逐个输入解码。路径永不写入滤镜表达式或 concat 列表，避免转义歧义。"""
    signature = None
    counts = []
    total_pixels = 0
    total_seconds = 0.
    args = ["ffmpeg", "-v", "error", "-max_alloc", str(_MAX_ALLOC),
            "-xerror", "-nostdin", "-n", "-filter_complex_threads", "1"]
    for path in clips:
        current, count, duration, pixels = _probe(path, deadline)
        if signature is None:
            signature = current
        _require(signature == current, "各片段的流参数不一致")
        total_seconds += duration
        total_pixels += pixels
        _require(total_seconds <= _MAX_SECONDS, "清单累计播放时长超限")
        # concat 会同时打开所有输入。除逐帧上限外，限制多个解码器共同持有的画面规模。
        _require(total_pixels <= _MAX_INPUT_PIXELS, "同时打开的片段总像素超限，请分批拼接")
        counts.append(count)
        args.extend([*_input(), "-hwaccel", "none", "-i", str(path)])
    if verify:
        for path, count in zip(clips, counts):
            _verify_frames(path, count, deadline)
    frames = sum(counts)
    audio = len(signature) == 2
    filters, inputs = [], []
    for i in range(len(clips)):
        filters.append(f"[{i}:v:0]setpts=PTS-STARTPTS[v{i}]")
        inputs.append(f"[v{i}]")
        if audio:
            filters.append(f"[{i}:a:0]asetpts=PTS-STARTPTS[a{i}]")
            inputs.append(f"[a{i}]")
    filters.append("".join(inputs) + f"concat=n={len(clips)}:v=1:a={int(audio)}[v]" +
                   ("[a]" if audio else ""))
    args.extend(["-filter_complex", ";".join(filters), "-map", "[v]", "-c:v", "libx264",
                 "-threads", "2", "-crf", "18", "-fps_mode", "passthrough"])
    if audio:
        args.extend(["-map", "[a]", "-c:a", "aac"])
    _run([*args, "-map_metadata", "-1", "-movflags", "+faststart", str(dst)], deadline)
    output, actual, _, _ = _probe(dst, deadline)
    _require(actual == frames and len(output) == len(signature), "拼接结果的帧数或音轨不符")
    if verify:
        _verify_frames(dst, frames, deadline)
    return frames


class H3ConcatManifest:
    CATEGORY = "Better-CUI/compat"
    RETURN_TYPES = ("STRING", "STRING")
    RETURN_NAMES = ("report", "output_path")
    OUTPUT_NODE = True
    FUNCTION = "concat"

    @classmethod
    def INPUT_TYPES(cls):
        return {"required": {
            "manifest_path": ("STRING", {"default": ""}),
            "manifest_json": ("STRING", {"default": "", "multiline": True}),
            "output_dir": ("STRING", {"default": ""}),
            "filename": ("STRING", {"default": "concat_%Y%m%d_%H%M%S"}),
            "delete_sources": ("BOOLEAN", {"default": False}),
            "verify": ("BOOLEAN", {"default": True}),
            "skip_signature_check": ("BOOLEAN", {"default": False}),
            "segment_dir": ("STRING", {"default": ""}),
        }, "optional": {"after": ("*", {"forceInput": True})}}

    @classmethod
    def IS_CHANGED(cls, **kwargs):
        # 清单、片段或输出路径可在图外变更，不能沿用上次运行的输出。
        return float("nan")

    def concat(self, manifest_path, manifest_json, output_dir, filename, delete_sources,
               verify, skip_signature_check, segment_dir, after=None):
        _require(delete_sources is False, "不支持删除源文件，请先关闭 delete_sources")
        _require(skip_signature_check is False, "不允许跳过流参数检查，请关闭 skip_signature_check")
        _require(type(verify) is bool, "verify 必须为布尔值")
        deadline = time.monotonic() + _TIMEOUT
        _check(deadline)
        import folder_paths
        root = Path(folder_paths.get_output_directory()).resolve(strict=True)
        names = _manifest(root, manifest_path, manifest_json, after)
        base = _path(root, segment_dir) if segment_dir else root
        clips = [_path(base, name) for name in names]
        _require(all(p.is_file() and p.suffix.lower() == ".mp4" for p in clips),
                 "找不到指定的 MP4 片段")
        dest = _path(root, output_dir) if output_dir else root
        _require(isinstance(filename, str) and filename and not re.search(r"[/\\]|%(?![YmdHMS])", filename),
                 "文件名仅支持叶文件名及 %Y %m %d %H %M %S")
        name = datetime.now().strftime(filename)
        _require(Path(name).suffix.lower() in ("", ".mp4"), "文件名只支持 MP4 或省略后缀")
        if not name.lower().endswith(".mp4"):
            name += ".mp4"
        target = _path(dest, name)
        # 不跟随最后一个文件名上的悬空符号链接，避免改写目标扩展名。
        _require(target == dest / name and not target.exists(), "输出已存在或被重定向，不会覆盖")
        dest.mkdir(parents=True, exist_ok=True)
        # 仅清理本次创建的临时目录。硬链接发布保证并发同名写入时不会覆盖旧文件，
        # 不支持硬链接的文件系统直接报错，不回退到有覆盖风险的替换操作。
        with TemporaryDirectory(prefix=".better-cui-", dir=dest) as temp:
            staged = Path(temp) / "result.mp4"
            frames = _concat(clips, staged, verify, deadline)
            _check(deadline)  # 最后一次检查通过之前，不发布任何可见结果。
            try:
                os.link(staged, target)
            except OSError:
                raise RuntimeError("发布失败，请检查重名、目录权限和硬链接支持") from None
        return f"已拼接 {len(clips)} 段，共 {frames} 帧，保留所有源文件", str(target)


NODE_CLASS_MAPPINGS = {"H3ConcatManifest": H3ConcatManifest}
