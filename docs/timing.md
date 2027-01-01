# 变帧率视频、音轨和显存验证

[样片](../examples/timing.mp4)长 2.49 秒，共 21 帧。上方方格从左到右按低位到高位编码从 0 开始的帧号，青色条随帧号增长。查看器底栏按习惯从 1 开始计数。空格暂停，英文逗号回退一帧，句号前进一帧。保留左右键在批次内切换作品。画面最下方的橙条与合成音频脉冲用于时间校准，默认静音。

![首帧及播放控件](timing.png)

## 快速复测

在项目目录运行。第一组命令不需要后端、外部解码器、声卡或模型。

```powershell
$env:BETTER_CUI_INTERNAL_ONLY = '1'
.\target\release\Better-CUI.exe examples/video.json --preview examples/timing.mp4 --viewer
cargo test --release --locked vfr_ -- --nocapture --test-threads=1
cargo run --release --locked --features metrics -- examples/video.json --preview examples/timing.mp4 --viewer --probe
```

可选独立对照需要 Python、FFmpeg 和 ffprobe。第一行只检查随附文件。第二行生成三份新样片，目标目录必须尚未存在。最后三行复测外部软件解码路径，默认在静音下运行。

```powershell
python scripts/compat/vfr.py
python scripts/compat/vfr.py --generate target/timing-generated
ffmpeg -v error -n -hwaccel none -i examples/timing.mp4 -an -vf fps=25 -c:v libvpx-vp9 -threads 2 target/timing-generated/check.webm
$env:BETTER_CUI_INTERNAL_ONLY = $null
cargo run --release --locked --features metrics -- examples/video.json --preview target/timing-generated/check.webm --viewer --probe
```

## 进程内播放

关于最新的 4K H.264 分段解码、时间轴等待和预读缓存上限，见[4K 视频测试](uhd.md)。

- [时间线](../src/media/timeline.rs)从 [MP4 轨道](https://docs.rs/mp4/0.14.0/mp4/struct.Mp4Track.html)展开每个包的解码时刻，叠加[显示偏移](https://developer.apple.com/documentation/quicktime-file-format/composition_offset_atom)，在整数时间基上按显示顺序排序。根据[剪辑表](https://developer.apple.com/documentation/quicktime-file-format/edit_list_atom)处理开头裁剪。解码器仍按包顺序读取，跳转时从可安全重建参考帧的同步点恢复。
- [播放器](../src/media.rs)按每帧的实际结束时间调度。长保持区间中逐帧按序号移动。进度条最右侧对应最后一帧起点，本例为 2.48 秒。窗口刷新卡顿时可以跳过迟到的帧。
- [AAC-LC](../src/media/aac.rs)用源采样率去除编码前导和补齐空段。跳转时预解码最多两个包，再连续转换到设备采样率。[Windows 设备时钟](device-output.md)按离开 WASAPI 缓冲区的媒体帧数推进，其他平台按提交帧数计时。缺数据时填充的静音不计入进度。声音提前结束时，播放器保留最终样本数再切换到系统计时。
- 进程内 H.264 适用范围为单视频轨、常速单段的常见 MP4，支持[直角旋转和镜像](portrait.md)，最大 100 万帧，平均帧率 0.1 到 240，单边最多 4096 像素。AAC-LC 为单轨单声道或立体声。多段剪辑、分片视频等需要兼容解码器。原生 MP4 播放器以视频时长为界，音轨超出视频的部分不会单独续播。

## WebM 和 MKV 逐帧定位

![普通发行版的 WebM 播放器，显示 01/21 和平均 8.37 fps](timing-webm.png)

静音预览在 Rust 中按画面显示时间排序和调度，FFmpeg 只负责软件解码与像素转换。播放器有完整时间表时显示帧号。暂停后用逗号或句号分别回退或前进一帧。拖动进度条至某帧的中段时，播放器取回该帧，继续播放时只显示剩余的时长。例如第 13 张画面从 1.65 秒开始，至 1.94 秒切换，从 1.90 秒恢复后仅需再显示 40 毫秒。

- [探测](../src/media/decode.rs)在同一次 FFprobe 调用中取所选视频轨的显示时间戳。按[读取区间](https://ffmpeg.org/ffprobe.html#Main-options)限制探测工作量，所有轨道合计达到 32,768 个包即放弃建表，探测输出仍有 4 MiB 硬限制。
- [时间表](../src/media/decode/packets.rs)仅尝试 VP8、VP9、H.264、HEVC 和 AV1，依赖一个带时间戳的视频包对应一张画面。时间缺失、重复、超出时长、前导超过 100 ms 或达到包数上限时回退至按平均帧率采样。启用时间表后通过 [FFmpeg passthrough](https://ffmpeg.org/ffmpeg.html#Advanced-options) 避免恒帧率同步增删画面。播放时发现帧数与时间表不符会报错。
- 内置编号视频在两种容器里都只有 21 张画面。原先按平均帧率采样的 WebM 输出了 151 帧，MKV 输出了 21 帧但间隔固定。现在两者都交付 21 帧，尾帧从 2.48 秒显示到容器结束的 2.51 秒。原版 MP4 的尾帧只有 10 毫秒。
- [浏览器对照](../scripts/compat/video_timing.py)在 Edge 空白页使用 HTML 视频元素。每个显示区间取一个中点，读取画面上的二进制编号。原封装有帧时长相互重叠的情况，Edge 在 WebM 的 7 处和 MKV 的 4 处显示了较早的画面。另做只改包时长的对照，用 SHA-256 和时间戳逐包核实压缩画面和显示起点未变，Edge 两种容器各 21 处均匹配。Rust 对相互冲突的时长优先采用下一帧的显示起点。此差异保留在[验证记录](timing-external-test.txt)中。
- 本轮只对照了 VP9 WebM 和带 B 帧的 H.264 MKV 静音轨。没有验证其余编码、所有浏览器插件或外部音频管道的音画同步。原版工作流导入另见[媒体恢复测试](embedded.md)。

在安装好 Edge、Playwright、FFmpeg、FFprobe 和 Rust 的项目测试环境中运行。临时样片放在独立目录，测试结束自动删除。脚本只对子测试进程取消进程内解码限制。

```powershell
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/video_timing.py --rust
```

## 测试口径

[回归日志](timing-test.txt)包含三份样片的时间与内容检查。无 B 帧、B 帧重排和音轨晚起三种文件各校验 9 次跳转及 41 次单步。两种显示顺序均检查 21 段保持区间。另测长保持帧的按键、越过剪辑起点的参考帧、不可独立定位的同步点和声卡回调的缺数据、尾块及跨块情况。

橙色标记位于 0.30、1.00、1.65、2.24 秒。未延迟音轨在 48 kHz 的四次脉冲首次越过阈值的样本序号为 14410、48010、79210、107530。延迟音轨整体增加 9568 个样本，由 178 毫秒空段和 1024 个编码前导样本组成。两组结果均与独立解码逐个吻合。两种音轨以 44.1 和 48 kHz、五个不同起点测试，允许与标记相差少于 30 个样本。没有打开声卡，未测系统混音器、扬声器和显示器造成的实际延迟。

## 音频子进程测量

当音频需要外部解码时，Windows 测量版可分别检查 FFprobe、波形、播放和跳转四个进程。使用 [audio_decoder.py](../scripts/compat/audio_decoder.py) 在临时目录生成三次脉冲和无声 VP9 测试片。需要 FFmpeg 和 FFprobe，并需要 FFmpeg 支持 libopus 与 libvpx-vp9 编码。脚本不访问模型或用户工作流。

~~~powershell
python -B -X utf8 scripts/compat/audio_decoder.py
~~~

已安装 Playwright 和 Edge 时可加 `--edge` 对照浏览器。该样例中，Edge 的媒体元素和 FFprobe 都报告 3.2565 秒，Rust 界面按百分之一秒显示 3.26 秒。Edge 解码和 FFmpeg 输出的有效音频均为 3.25 秒，共 156,000 帧。

![含三个脉冲的 Opus 样例在 CPU 查看器中的波形](audio-decoder.png)

普通预览和诊断使用相同的软件解码命令。音频波形按块归约到 1024 列，保留不满一个样本的余数，末尾仍有余数则拒绝显示。测试比较两份 1024 × 320 的波形，并在三个指定时间检查峰值。播放测试使用真实的 FFmpeg 管道和播放器的取样逻辑，每次读取 480 帧。生产端每块 1024 帧，最后一块不满时仍须全部交付。

| 48 kHz 音频 | 每声道帧数 | 脉冲所在帧 |
| --- | ---: | --- |
| 从头读取 | 156,000 | 12,000、84,000、155,000 |
| 从 1 秒开始 | 108,000 | 36,000、107,000 |

[本机测量记录](audio-decoder-test.txt)单列每次启动、退出和活跃期的读数。短进程可能在管道读线程处理完缓冲区前退出。只在已经得到有效样本、进程句柄或驱动确认终止时排除退出期读数。若复查时读数恢复、超时或此前没有完整样本，均无法据此通过验收。不会将未读到的值当作零。

这项测试不打开声卡，未覆盖设备、系统混音、桌面合成、采样间隙或全部格式。合成样片、普通预览对照和后端执行都在计量范围之外。

## Windows 测量

前端通过 DXGI 测节点 0 的本地和非本地内存。外部视频通过 [D3DKMTQueryVideoMemoryInfo](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/nf-d3dkmthk-d3dkmtqueryvideomemoryinfo)传入正在播放的[子进程句柄与内存组](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_queryvideomemoryinfo)。每轮必须读完所有硬件适配器。日志中的两组峰值来自逻辑适配器合计，多个逻辑适配器可指向同一物理设备。非零对照只检查能否发现分配，不推算物理显存总量。

- 早期分段查询无法得到有效样本。更换接口后，实测在首帧前遇到参数无效，播放末端还会遇到[进程正在退出](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-erref/596a1078-e883-4972-9bbc-49e60bebca55)。保留这两类计数。只有该进程还没成功采样且还没交付首帧，才允许暂记启动期不可用，之后必须在同一进程取到有效样本。只有已经取到过样本才允许跳过退出期。其余错误会使诊断失败。
- 本次 WebM 静音复测共 5 个 FFmpeg 播放进程，取得 3,659 个完整样本，两组峰值均为 0 B。启动期 24 次、退出期 6 次没有读数，均排除在样本数之外。未覆盖短暂的探测、首图进程、声音兼容管道、桌面合成器及采样间隙。不能据此宣称所有外部进程全程为零。
- 另起一个 Python 进程在 CUDA 上分配 32 MiB，核对实际 PID 后成功读到非零值。下列命令只适合已配好 CUDA 版 PyTorch 的实际 Python 解释器。Windows 虚拟环境启动器会创建另一个 PID，需要提供实际解释器并让其能够导入 PyTorch。

```powershell
$env:BETTER_CUI_CUDA_PYTHON = (python -c "import sys; print(sys._base_executable)")
cargo test --release --locked --features metrics decoder_memory_positive_control -- --ignored --nocapture
```

### 短进程的启动和退出

FFmpeg 解码管道各自记录首次有效采样和退出状态。即使系统复用进程编号，也要重新确认新管道的有效读数。单帧回归在启动子进程之前打开计量句柄并预热 DXGI，前端的读数不计入解码器样本。诊断版在交付首帧后遇到参数无效或设备移除时，仅对已经取得完整读数的子进程复核退出。最多用 16 ms 检查相同的句柄与驱动状态。系统确认退出才单独记录，读数恢复或复核超时仍判为缺测。普通发布版不执行诊断逻辑。

[搜索及短进程复测记录](picker-search-test.txt)列出了修订前的异常和最终测试数据。

### 最后一轮窗口复测

| 场景 | 前端采样 | 本地 / 非本地峰值 | 窗口帧耗时 P95 |
| --- | ---: | --- | ---: |
| H.264 变帧率 | 3,101 | 0 B / 0 B | 6.49 ms |
| H.264 带延迟音轨，静音 | 4,640 | 0 B / 0 B | 3.39 ms |
| WebM 外部 VP9 | 3,896 | 0 B / 0 B | 4.73 ms |
| CUDA 合成推理 | 2,508 | 0 B / 0 B | 6.16 ms |

每个窗口为 2160 × 1350，测量 12 秒。两次 MP4 各显示 97 帧并回绕 4 次，窗口采样频率独立于媒体帧率。合成推理实际展示了 8 次预览，浏览器重存后执行的 49,152 个 RGB 像素与对照一致。未运行用户工作流。
