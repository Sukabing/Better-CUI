"""可选的旧工作流适配器。分段推理由已注册的 MMAudioSampler 执行，混流只用 CPU。"""

import json
import math
import os
from pathlib import Path, PureWindowsPath
import re
import shutil
import subprocess
import tempfile
from typing import NamedTuple
import uuid


_MAX_SEED = (1 << 64) - 1
_MAX_SECONDS = 1024
_RATES = (8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000)


def _number(name, value, low, high):
    # 工作流也能由 API 直接提交，连接端口的值不会经过前端控件限幅。
    if type(value) not in (int, float) or not low <= value <= high:
        raise ValueError(f"{name} 必须在 {low} 到 {high} 之间")


def _flag(**values):
    for name, value in values.items():
        if type(value) is not bool:
            raise ValueError(f"{name} 必须为布尔值")


def _round(value):
    # 时间均非负。Python round 在半帧处取偶数，与 Rust f64::round 不同。
    return math.floor(value + 0.5)


class _Part(NamedTuple):
    start: int
    end: int
    prompt: str


def _plan(timeline, fps, frames, split=8., minimum=0., maximum=8.):
    """对齐 Rust 标准试听图的绝对端点和整数均分算法，推理前一次检查所有时段。"""
    _number("fps", fps, 0.001, 1000)
    _number("auto_split_seconds", split, 0, 60)
    _number("max_segment_seconds", maximum, 0.001, 60)
    _number("min_segment_seconds", minimum, 0, maximum)
    if not isinstance(timeline, str) or len(timeline.encode()) > 256 * 1024:
        raise ValueError("时间线必须是 256 KiB 以内的文字")

    cues = []
    extending = False
    for line_no, line in enumerate(timeline.split("\n"), 1):
        line = line.removesuffix("\r")
        if not line.strip() or line.lstrip().startswith(("#", ";", "//")):
            extending = False
            continue
        head, colon, body = line.partition(":")
        left, sep, right = head.partition("-")
        if colon and sep and re.match(r"^\s*[+.\d-]", head):
            try:
                a, b = float(left), float(right)
            except ValueError:
                raise ValueError(f"第 {line_no} 行时间格式错误") from None
            if not 0 <= a < b <= _MAX_SECONDS:
                raise ValueError(f"第 {line_no} 行时间越界或时段为空")
            cues.append((a, b, [body.strip()]))
            extending = True
        elif extending:
            cues[-1][2].append(line)
        else:
            raise ValueError(f"第 {line_no} 行应为 开始秒-结束秒: 提示词")

    parts = []
    last = 0.
    limit = min(maximum, split or maximum)
    cap = min(4096, math.floor(limit * fps))
    if cap < 1:
        raise ValueError("当前分块时长短于一帧，请检查载入帧率和时长")
    for i, (a, b, lines) in enumerate(cues, 1):
        prompt = "\n".join(lines)
        if abs(a - last) >= 1e-8 or not prompt.strip():
            raise ValueError(f"第 {i} 段需提供提示词并从 0 秒起连续排布")
        last = b
        left, end = _round(a * fps), _round(b * fps)
        if end > frames or left >= end:
            raise ValueError(f"第 {i} 段超出图片批次或不足一帧，请核对载入帧率")
        count = end - left
        n = (count + cap - 1) // cap
        if len(parts) + n > 128 or count // n < minimum * fps:
            raise ValueError("分块超过 128 个或短于指定的最小时长")
        for j in range(n):
            parts.append(_Part(left + count * j // n, left + count * (j + 1) // n, prompt))
    if not parts:
        raise ValueError("时间线没有有效时段")
    return parts


def _sync_duration(frames, fps):
    """避免先除后乘把完整的同步帧向下截断，同时保留真正的小数帧。"""
    duration = frames / fps
    # 例：29 / 25 * 25 得到 28.999…，上游也会对 duration * 25 取整。
    # 只在先乘后除能确认跨过整数边界时上移一个浮点单位，不能只补图像批次。
    if int(duration * 25) < int(frames * 25 / fps):
        return math.nextafter(duration, math.inf)
    return duration


def _sync_frames(images, fps, left, right):
    """标准采样器取前 25 × 秒数帧，输入其他帧率时必须先让时间范围一致。"""
    import torch

    count = int(_sync_duration(right - left, fps) * 25)
    batch = images[left:right]
    if count == len(batch):
        return batch
    indices = torch.arange(count, device=batch.device) * len(batch) // count
    return batch.index_select(0, indices)


def _audio(audio):
    """校验单条 Comfy AUDIO，返回 CPU 上的 C×N 浮点数据，不修改上游共享张量。"""
    import torch

    if not isinstance(audio, dict):
        raise ValueError("需要 AUDIO")
    rate, wave = audio.get("sample_rate"), audio.get("waveform")
    if type(rate) is not int or rate not in _RATES:
        raise ValueError("不支持的 AUDIO 采样率")
    if (not isinstance(wave, torch.Tensor) or not wave.is_floating_point()
            or wave.ndim != 3 or wave.shape[0] != 1 or wave.shape[1] not in (1, 2)
            or not 0 < wave.shape[-1] <= rate * (_MAX_SECONDS + 1)):
        raise ValueError("AUDIO 必须是单条非空单声道或双声道浮点波形")
    data = wave[0].detach().to(device="cpu", dtype=torch.float32)
    if not torch.isfinite(data).all():
        raise ValueError("AUDIO 含有非有限值")
    return rate, data


def _assemble(parts, fps, clips, fade):
    """模型按潜空间步长向上取整，裁去尾部余量。相邻块共享同一个绝对采样点。"""
    import torch

    result = None
    previous = 0
    for part, (left, right, stop, audio) in zip(parts, clips, strict=True):
        rate, wave = _audio(audio)

        def sample(frame):
            return _round(frame * rate / fps)

        if result is None:
            expected_rate = rate
            result = torch.empty((len(wave), sample(parts[-1].end)), device="cpu", dtype=torch.float32)
        if rate != expected_rate or len(wave) != len(result):
            raise ValueError("各块的声道数和采样率必须一致")
        if abs(wave.shape[1] - (sample(right) - sample(left))) > rate * .05:
            raise ValueError("标准采样器输出时长不符，请检查插件版本与模型采样率")
        start, end = sample(part.start), sample(stop)
        offset = start - sample(left)
        block = wave[:, offset:offset + end - start]
        if block.shape[1] != end - start:
            raise ValueError("标准采样器返回的音频不足以覆盖指定时段")
        overlap = previous - start
        if overlap:
            # 交叉淡化只改重叠区，不会让后续提示词逐段提前。
            gain = torch.linspace(0., 1., overlap, device="cpu")
            result[:, start:previous].lerp_(block[:, :overlap], gain)
        result[:, previous:end] = block[:, overlap:]
        previous = end
    edge = min(_round(fade * rate), result.shape[1] // 2)
    if edge:
        gain = torch.linspace(0., 1., edge, device="cpu")
        result[:, :edge] *= gain
        result[:, -edge:] *= gain.flip(0)
    return {"waveform": result.unsqueeze(0), "sample_rate": rate}


class MMAudioTimelineSampler:
    CATEGORY = "Better-CUI/compat"
    RETURN_TYPES = ("AUDIO", "STRING")
    RETURN_NAMES = ("audio", "timeline_info")
    FUNCTION = "sample"

    @classmethod
    def INPUT_TYPES(cls):
        # forceInput 保持旧图的纯端口布局，避免新增默认控件改变 widgets_values 下标。
        return {"required": {
            "mmaudio_model": ("MMAUDIO_MODEL",),
            "feature_utils": ("MMAUDIO_FEATUREUTILS",),
            "images": ("IMAGE",),
            "fps": ("FLOAT", {"default": 25., "min": .001, "max": 1000.}),
            "timeline": ("STRING", {"default": "", "multiline": True}),
            "seed": ("INT", {"default": 0, "min": 0, "max": _MAX_SEED, "control_after_generate": True}),
            "steps": ("INT", {"default": 25, "min": 1, "max": 1000}),
            "cfg": ("FLOAT", {"default": 4.5, "min": 0., "max": 100.}),
        }, "optional": {
            name: (kind, {"forceInput": True}) for name, kind in (
                ("fade_seconds", "FLOAT"), ("auto_split_seconds", "FLOAT"),
                ("negative_prompt", "STRING"), ("mask_away_clip", "BOOLEAN"),
                ("force_offload", "BOOLEAN"), ("same_seed_for_all", "BOOLEAN"),
                ("min_segment_seconds", "FLOAT"), ("max_segment_seconds", "FLOAT"),
                ("overlap_seconds", "FLOAT"), ("trim_context", "BOOLEAN"),
                ("context_seconds", "FLOAT"),
            )
        }}

    def sample(self, mmaudio_model, feature_utils, images, fps, timeline, seed, steps, cfg,
               fade_seconds=0., auto_split_seconds=8., negative_prompt="", mask_away_clip=False,
               force_offload=True, same_seed_for_all=False, min_segment_seconds=0.,
               max_segment_seconds=8., overlap_seconds=0., trim_context=True, context_seconds=0.):
        import nodes
        import torch

        # 自定义节点的加载顺序不固定。只在真正执行时查目录，绝不回退到占位音频。
        sampler = nodes.NODE_CLASS_MAPPINGS.get("MMAudioSampler")
        if sampler is None or getattr(sampler, "RETURN_TYPES", None) != ("AUDIO",):
            raise RuntimeError("请安装提供标准 MMAudioSampler 的 ComfyUI-MMAudio 插件")
        if (not isinstance(images, torch.Tensor) or images.ndim != 4 or images.shape[-1] != 3
                or not images.is_floating_point() or images.numel() == 0):
            raise ValueError("images 应为非空 RGB 图像批次")
        if type(seed) is not int or type(steps) is not int or not isinstance(negative_prompt, str):
            raise ValueError("seed、steps 应为整数，negative_prompt 应为文字")
        _flag(mask_away_clip=mask_away_clip, force_offload=force_offload,
              same_seed_for_all=same_seed_for_all, trim_context=trim_context)
        _number("steps", steps, 1, 1000)
        _number("cfg", cfg, 0, 100)
        _number("fade_seconds", fade_seconds, 0, 60)
        _number("overlap_seconds", overlap_seconds, 0, 8)
        _number("context_seconds", context_seconds, 0, 8)
        parts = _plan(timeline, fps, len(images), auto_split_seconds,
                      min_segment_seconds, max_segment_seconds)
        _number("seed", seed, 0, _MAX_SEED - (0 if same_seed_for_all else len(parts) - 1))
        overlap, context = _round(overlap_seconds * fps), _round(context_seconds * fps)
        if context_seconds and not trim_context:
            raise ValueError("为保留时间线长度，启用上下文时必须裁去上下文")
        windows = []
        for i, part in enumerate(parts):
            # 重叠部分由前一块向后多生成，额外的上下文只用于特征提取。
            stop = part.end
            if i + 1 < len(parts):
                stop += overlap
                if stop > parts[i + 1].end:
                    raise ValueError("重叠时长超过了后续分块")
            left, right = max(0, part.start - context), min(len(images), stop + context)
            if int(_sync_duration(right - left, fps) * 25) < 16:
                raise ValueError("MMAudio 同步特征需要至少 16 帧，请延长时段或增大上下文")
            windows.append((left, right, stop))

        def clips():
            # 边执行边拼接，避免所有块及中间张量同时驻留。支持 ComfyUI 的中断请求。
            run = getattr(sampler(), sampler.FUNCTION)
            for i, (part, (left, right, stop)) in enumerate(zip(parts, windows)):
                nodes.before_node_execution()
                batch = _sync_frames(images, fps, left, right)
                # 用归约检查异常值，避免为高分辨率批次分配整块布尔遮罩。
                low, high = torch.aminmax(batch)
                if not (math.isfinite(low.item()) and math.isfinite(high.item())):
                    raise ValueError(f"第 {i + 1} 块图像含有非有限值")
                audio, = run(
                    mmaudio_model=mmaudio_model, feature_utils=feature_utils, images=batch,
                    duration=_sync_duration(right - left, fps), steps=steps, cfg=cfg,
                    seed=seed if same_seed_for_all else seed + i, prompt=part.prompt,
                    negative_prompt=negative_prompt, mask_away_clip=mask_away_clip,
                    force_offload=force_offload,
                )
                yield left, right, stop, audio

        result = _assemble(parts, fps, clips(), fade_seconds)
        info = {"fps": fps, "frames": [[p.start, p.end] for p in parts],
                "sample_rate": result["sample_rate"], "samples": result["waveform"].shape[-1]}
        return result, json.dumps(info)


def _name(value):
    # 两种平台统一拒绝盘符、设备名、备用数据流和尾点。源文件可以在输入目录的子目录中。
    if (not isinstance(value, str) or not 1 <= len(value) <= 200
            or value.endswith((" ", ".")) or value in (".", "..")
            or re.search(r'[\\/:*?"<>|\x00-\x1f]', value)
            or (os.path.isreserved(value) if hasattr(os.path, "isreserved")
                else PureWindowsPath(value).is_reserved())):
        raise ValueError("需要有效文件名，请勿使用绝对路径、设备名或特殊字符")
    return value


def _source(root, source):
    if not isinstance(source, str):
        raise ValueError("source_video 必须是相对路径")
    root = Path(root).resolve(strict=True)
    current = root
    for piece in re.split(r"[\\/]", source):
        current = current / _name(piece)
        # 逐层拒绝符号链接和 Windows 联接点，避免跟随到其他目录或网络共享。
        if current.is_symlink() or getattr(current, "is_junction", lambda: False)():
            raise ValueError("源视频路径不可通过链接跳转")
    path = current.resolve(strict=True)
    if (not path.is_relative_to(root) or not path.is_file()
            or path.suffix.lower() not in (".mp4", ".mov", ".m4v")):
        raise ValueError("源视频须是输入目录内的 MP4、MOV 或 M4V 文件")
    return path


def _run(program, args, data=None):
    """从服务的 PATH 查找程序，参数始终独立传递，不执行工作流中的命令。"""
    exe = shutil.which(program)
    if not exe:
        raise RuntimeError(f"服务环境中找不到 {program}")
    try:
        return subprocess.run(
            [exe, "-v", "error", *args], input=data, stdout=subprocess.PIPE,
            stdin=subprocess.DEVNULL if data is None else None,
            stderr=subprocess.DEVNULL, check=True, timeout=300,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        ).stdout
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
        raise RuntimeError(f"{program} 处理失败或超时，请检查容器、编码和输出空间") from None


def _mux(audio, source_video, output_name, audio_bitrate, keep_original_audio, inputs, outputs):
    _flag(keep_original_audio=keep_original_audio)
    if (not isinstance(audio_bitrate, str) or not re.fullmatch("[1-9][0-9]{1,2}[kK]", audio_bitrate)
            or not 32 <= int(audio_bitrate[:-1]) <= 512):
        raise ValueError("audio_bitrate 应为 32k 至 512k，例如 192k")
    stem = _name(output_name)
    if stem.lower().endswith(".mp4"):
        stem = _name(stem[:-4])
    source = _source(inputs, source_video)
    output = Path(outputs).resolve(strict=True)
    rate, wave = _audio(audio)

    # 强制 MOV 解复用器并禁用外部引用，拒绝伪装成视频的播放列表和 URL。
    options = ["-protocol_whitelist", "file", "-f", "mov", "-enable_drefs", "0", "-i", str(source)]
    probe = _run("ffprobe", ["-select_streams", "V:0", "-show_entries", "stream=duration,codec_name",
                             "-of", "json", *options])
    streams = json.loads(probe)["streams"]
    if not streams or streams[0].get("duration") in (None, "N/A"):
        raise ValueError("原片须包含时长明确的视频轨道")
    duration = float(streams[0]["duration"])
    if not duration > 0 or abs(duration - wave.shape[-1] / rate) > 0.1:
        raise ValueError("音频和原片时长相差超过 100 毫秒，请核对帧率、裁剪和时间线")

    # 直接通过 stdin 传交错浮点 PCM。视频流复制，不截断原片，不初始化 GPU。
    pcm = wave.transpose(0, 1).contiguous().numpy().astype("<f4", copy=False).tobytes()
    args = ["-nostdin", "-n", "-hwaccel", "none", *options, "-f", "f32le",
            "-ar", str(rate), "-ac", str(len(wave)), "-i", "pipe:0",
            "-map", "0:V:0", "-map", "1:a:0", "-c:v", "copy", "-c:a:0", "aac",
            "-b:a:0", audio_bitrate.lower(), "-disposition:a:0", "default",
            # 非整毫秒的有效长度也要保留。与 Rust 本地混流使用同一 MP4 时基。
            "-movie_timescale", "1000000", "-map_metadata", "-1", "-map_chapters", "-1"]
    if keep_original_audio:
        args.extend(["-map", "0:a:0?", "-c:a:1", "copy", "-disposition:a:1", "0"])

    # 同一文件系统上完成后再发布，硬链接的创建具有排他性，竞态或重名时保留原文件。
    target = output / f"{stem}_{uuid.uuid4().hex}.mp4"
    with tempfile.TemporaryDirectory(dir=output, prefix=".mmaudio-") as work:
        staged = Path(work) / "mux.mp4"
        _run("ffmpeg", [*args, str(staged)], pcm)
        os.link(staged, target)
    # 复用探测到的源编码。视频采用码流复制，其他 MP4 编码不能标作 H.264。
    kind = "video/h264-mp4" if streams[0].get("codec_name") == "h264" else "video/mp4"
    return str(target), kind


class MMAudioMuxToSource:
    CATEGORY = "Better-CUI/compat"
    OUTPUT_NODE = True
    RETURN_TYPES = ("STRING",)
    RETURN_NAMES = ("output_path",)
    FUNCTION = "mux"

    @classmethod
    def INPUT_TYPES(cls):
        return {"required": {
            "audio": ("AUDIO",),
            "source_video": ("STRING", {"default": ""}),
            "output_name": ("STRING", {"default": "mmaudio"}),
            "audio_bitrate": ("STRING", {"default": "192k"}),
        }, "optional": {"keep_original_audio": ("BOOLEAN", {"forceInput": True})}}

    @classmethod
    def IS_CHANGED(cls, **kwargs):
        # 原片可在图外被同名替换，成片也可能已经移动。只让混流重新执行，保留上游缓存。
        return float("nan")

    def mux(self, audio, source_video, output_name, audio_bitrate, keep_original_audio=False):
        import folder_paths

        path, kind = _mux(audio, source_video, output_name, audio_bitrate, keep_original_audio,
                    folder_paths.get_input_directory(), folder_paths.get_output_directory())
        # 和 VHS 一样向前端发布相对输出描述。下游旧工作流仍用 result 里的路径，
        # 库和历史查看器只需 filename 即可通过 ComfyUI 的 /view 读取成片。
        preview = {"filename": Path(path).name, "subfolder": "", "type": "output",
                   "format": kind}
        return {"ui": {"gifs": [preview]}, "result": (path,)}


NODE_CLASS_MAPPINGS = {
    "MMAudioTimelineSampler": MMAudioTimelineSampler,
    "MMAudioMuxToSource": MMAudioMuxToSource,
}
