# 旧版 MMAudio 时间线与原片混流

[可选节点](../integrations/better_cui_compat/mmaudio.py) 让旧图继续使用 `MMAudioTimelineSampler` 和 `MMAudioMuxToSource` 的端口与组件顺序。已查到的 [ComfyUI-MMAudio 版本一](https://github.com/kijai/ComfyUI-MMAudio/blob/841b307095f3cdc448d940a5787bc36706e49f1d/nodes.py)和[版本二](https://github.com/kijai/ComfyUI-MMAudio/blob/8eaeb72edc3aaf2059b57f2d96a1f6f689f19ae2/nodes.py)只提供标准节点。两种定制节点的原实现未知，本文明确列出 Better-CUI 采用的行为。

## 启用

1. 在独立的 ComfyUI 环境中安装标准插件和匹配的模型、特征提取器与声码器。需要混流时，让启动后端的进程能通过 `PATH` 找到 `ffmpeg` 和 `ffprobe`。
2. 将仓库的 `integrations/better_cui_compat` 整个目录复制到该环境的 `custom_nodes` 下，建议命名为 `zz_better_cui_compat`。重启后端并刷新节点目录。检查 `/object_info` 中的类别是否为 `Better-CUI/compat`。已有的同名节点优先，此时本文的行为不一定适用。
3. 用副本检查[旧版时间线字段](timeline-recovery.md)。`fps` 应为这一批图像实际的载入帧率，可连接视频信息节点。`timeline` 保留完整正文，`seed` 后的生成策略使用前端控件。若旧图把另一份文本放进帧率栏，先确认哪一份才是要用的正文。
4. 先将 `audio` 连到 `PreviewAudio` 试听。确认和原片时长一致后再连接混流节点。**`MMAudioMuxToSource` 是输出节点，入队就会写入成片**，无需另接 `PreviewAny`。执行历史的 `gifs` 字段只含输出目录相对文件信息，可在前端预览和任务历史中打开。需要把成片路径传给其他节点时再连接 `output_path`。

## 时间线如何对齐

```text
0-2: wind
2-5: footsteps
soft impacts
```

每个时段占一行，紧接其后的普通文字作续行。空行和以 `#`、`;`、`//` 开始的行结束续写。支持小数秒，按时间先后从 0 秒连续排布。重叠、留白、空提示词、时段不足一帧或超出图像批次都会报错。时间线限 256 KiB、1024 秒和 128 块。

- 和[标准试听副本](audio-standard.md)一样，先按绝对时间取最近帧，恰好半帧时向后取，再按整数帧均分长段。`auto_split_seconds` 和 `max_segment_seconds` 均默认 8 秒，前者设 0 时只使用后者。每块至多 4096 帧。`min_segment_seconds` 可指定最短时长。
- 每块从原图像批次取帧，以 25 FPS 重采后交给标准采样器。这样可避免上游直接从批次开头截取同步帧造成的时长变化。[上游同步特征](https://github.com/kijai/ComfyUI-MMAudio/blob/841b307095f3cdc448d940a5787bc36706e49f1d/mmaudio/model/sequence_config.py)每段至少需要 16 个同步帧。若浮点运算使整帧时长略低于整数边界（如 25 FPS 下的 29 帧），适配器会同步校正传入的时长与图像数量，避免标准采样器少取一帧。标准模型负责特征处理和推理，仍可占用 GPU。缺少标准节点时会中止。
- `seed` 默认逐块加一，`same_seed_for_all` 可固定种子。`negative_prompt`、`mask_away_clip`、`force_offload` 分别默认为空、关闭、开启，直接传给标准采样器。
- `context_seconds` 在块两侧增加上下文，受图像批次边界限制。启用时必须保持 `trim_context` 开启。`overlap_seconds` 让前一块向后多生成一段，与后一块线性交叉淡化。`fade_seconds` 只处理整条音频的首尾。这三个时长都默认 0。
- 用同一组绝对采样点裁掉上下文和模型帧取整产生的尾部余量。波形不足、时长误差大于 50 毫秒、声道数或采样率中途变化均停止，防止后续段落错位。`timeline_info` 给出左闭右开的帧区间、帧率、采样率和总采样点数。

## 原片混流的边界

`source_video` 填 ComfyUI 输入目录内的相对文件名，可以含子目录。仅支持有明确视频轨时长的 MP4、MOV、M4V。拒绝绝对路径、目录跳转、符号链接、网络地址和外部媒体引用。音频须为单条单声道或立体声，长度与原片视频轨相差不超过 100 毫秒。混流不校正裁剪、起始偏移、变速或变帧率引起的错位，应使用同一份从零开始的完整原片。

FFmpeg 在 CPU 上将新音频编码为默认 AAC 轨，`audio_bitrate` 取 32k 至 512k。直接复制首条非封面视频轨。开启 `keep_original_audio` 时，会把原片首条音轨另存为可切换的第二轨。原片没有音轨时仍只有新音频。源编码必须支持封装到 MP4。成片保持源视频编码，预览描述只在 H.264 时使用 VHS 的 `video/h264-mp4`，其它编码标为 `video/mp4`。其他音轨、字幕、附件和章节不随片导出。

`output_name` 只填文件名，可带 `.mp4` 后缀。成片写入后端输出目录，自动追加随机标识，通过硬链接发布，文件系统需支持硬链接。为应对同名原片被替换或成片被移动，每次请求混流都会生成新文件。原片和已有结果保持不变。`output_path` 返回后端本机的绝对路径，分享任务记录前请注意隐私。

## 合成媒体回归

在具备 PyTorch、NumPy、FFmpeg 和 ffprobe 的环境中运行以下脚本。测试文件在系统临时目录创建并清理。

```powershell
python -B -s -X utf8 scripts/compat/mmaudio_mux_test.py
```

[测试](../scripts/compat/mmaudio_mux_test.py)核验帧边界、上下文裁剪、采样点位置、视频包摘要、左右声道脉冲、双音轨、文件冲突和非法输入。测试不启动服务、不加载模型，不验证真实模型输出质量或旧版定制插件的推理一致性。

单独运行 02 的整分钟回归可用下面的命令。

```powershell
python -B -s -X utf8 scripts/compat/mmaudio_mux_test.py Timeline.test_minute_mux Timeline.test_sync_roundoff
```

- 测试仅沿用载入帧率和五段时间边界，使用 FFmpeg 生成 25 FPS、60 秒的合成片。默认 8 秒上限将它分成 9 块，逐块比对解码后的输入帧、提示词编号、种子与采样点数。测试替身在左右声道放置不同位置的脉冲，并在每块末尾多返回 512 个非零采样点。
- 拼接后逐点比较每声道 2,646,000 个采样点（44.1 kHz）。混流后校验 1,500 帧视频的压缩包摘要，使用轨道时间基核对视频和 AAC 轨均从零开始、精确持续 60 秒。再解码核对 18 个峰值的位置，允许偏差小于 5 个采样点。AAC 解码器可能保留最后一帧的填充，允许额外返回不足 1,024 个采样点。
- 短段回归单独覆盖 29、57、58、113 至 116 帧这七种浮点取整边界，同时验证非整帧时长仍按标准采样器的规则截取。
