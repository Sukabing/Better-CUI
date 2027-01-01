# 用真实 MMAudio 采样器复测时间线

[复测脚本](../scripts/compat/mmaudio_real.py)会启动一个独立的 ComfyUI，加载 [Kijai 的标准 MMAudio 节点](https://github.com/kijai/ComfyUI-MMAudio/tree/841b307095f3cdc448d940a5787bc36706e49f1d)和[时间线兼容节点](mmaudio-mux.md)。脚本在本机 18225 端口提交一条合成测试图，也可显式指定本机时间线兼容副本，核对它的连线。只用本地已备妥的模型，无需提供个人工作流、视频或提示词。

## 直接验证原件

指定原件作为 --workflow，另加 --compare-workflow 指向留存的兼容副本。脚本会用本次临时服务的同一份节点声明分别导出两图。比较发生在移除标题、置换文件、提示词和种子之前。只有全图一致，才对第一份图继续执行下文的参数检查。对照图不会排队。不要把两份本地工作流加入公开仓库。

~~~powershell
& $python scripts/compat/mmaudio_real.py --models $models --plugin-zip $plugin --vocoder-config $config --workflow $original --compare-workflow $copy --exe $exe --minute --vhs-exact --no-wmi
~~~

[时间线接线对照](timeline-wired.md)单独测试了断线、编辑参数、重新保存与原版浏览器读回。这里使用真实后端和小模型检查兼容时间线与 VHS，私有插件仍需另行核验。

## 准备环境

先准备项目的 [ComfyUI 隔离环境](compatibility.md)，并让测试进程可以找到 `ffmpeg` 和 `ffprobe`。下面是已跑通的依赖组合。建议使用独立的 Python 环境，在该环境内安装依赖，避免改动常用的 ComfyUI。

| 组件 | 实测版本和用途 |
| --- | --- |
| Python 与后端 | Windows x64、Python 3.12.10、ComfyUI 0.45.0 |
| CUDA 计算 | PyTorch 2.11.0+cu130、torchvision 0.26.0+cu130、torchaudio 2.11.0+cu130 |
| 标准节点 | `841b307`，accelerate 1.10.1、open-clip-torch 2.32.0、timm 1.0.19、torchdiffeq 0.2.5、omegaconf 2.3.0、ftfy 6.3.1 |
| 音频 | librosa 0.11.0、NumPy 2.2.6、Numba 0.61.2、llvmlite 0.44.0、cloudpickle 3.1.3 |
| 模型加载 | huggingface-hub 0.36.0、transformers 4.57.3、tokenizers 0.22.1 |

该版本的 [BigVGAN 加载器](https://github.com/kijai/ComfyUI-MMAudio/blob/841b307095f3cdc448d940a5787bc36706e49f1d/mmaudio/ext/bigvgan_v2/bigvgan.py)要求传入 `proxies` 与 `resume_download`。本次使用 huggingface-hub 2.8.0 时，上游在加载本地文件前即报告缺少这两项参数。换用表中较早的依赖组合后，原版类可直接执行。插件与标准采样函数的代码均保持原样。

将环境变量 `MMAUDIO_MODELS` 指向可信的本地权重目录。实测文件结构如下。

```text
mmaudio/
  mmaudio_small_44k.pth
  mmaudio_synchformer_fp16.safetensors
  mmaudio_vae_44k_fp16.safetensors
  apple_DFN5B-CLIP-ViT-H-14-384_fp16.safetensors
  nvidia/bigvgan_v2_44khz_128band_512x/
    bigvgan_generator.pt
    config.json
```

以上五份权重合计约 4.18 GB。只读原模型目录。脚本将声码器生成器和配置复制到临时目录，使标准插件找到完整的本地声码器。目标盘需要额外留出至少约 500 MB 存放这份副本及测试成片。磁盘文件大小不能用来推算显存峰值。也可以单独传入 `--vocoder-config 配置文件路径`，脚本核对相同的 SHA-256 后将配置放到临时目录，原权重目录无需写权限。测试会用到模型的运行内存和显存，建议与其他模型任务分开执行。

## 运行

在仓库根目录使用装好依赖的 Python。离线模式需提供上述 `config.json`，并将 `MMAUDIO_PLUGIN_ZIP` 指向[对应提交的原版 ZIP](https://codeload.github.com/kijai/ComfyUI-MMAudio/zip/841b307095f3cdc448d940a5787bc36706e49f1d)。

```powershell
python -B -s -X utf8 scripts/compat/mmaudio_real.py --models "$env:MMAUDIO_MODELS" --plugin-zip "$env:MMAUDIO_PLUGIN_ZIP"
```

- 也可以将 `--plugin-zip "$env:MMAUDIO_PLUGIN_ZIP"` 换成 `--fetch-code`，允许脚本下载上游 ZIP 和缺少的 [NVIDIA 声码器配置](https://huggingface.co/nvidia/bigvgan_v2_44khz_128band_512x/blob/main/config.json)。这两份文件均核对 SHA-256，缺少权重会直接停止。MotionFormer 配置来自同一个 ZIP。
- 默认运行 CUDA FP16。`--cpu` 可改用 CPU FP32，耗时与内存需求不同，本轮仅实测了 CUDA。若在 Windows 上连 `python -c "import platform; print(platform.machine())"` 也长时间卡住，可加 `--no-wmi`，让独立后端进程使用 Python 的备用机器信息查询，不改变系统服务设置。
- 脚本会建立随机测试用户、内存数据库和独立的输入输出目录。默认只加载上游与本仓库的两个自定义节点包。确认用户身份和标准节点模块后才提交测试图。结束时停止服务并回收临时目录，结果只打印校验摘要。

## 可选的本机时间线副本

此模式专门验证带有 VHS、两个 PreviewAny、SaveAudio 和兼容混流节点的[时间线副本](compat-copies.md)。先按 [stage_vhs.py](../scripts/compat/stage_vhs.py) 准备固定版本的 VideoHelperSuite，确保隔离环境装有 OpenCV 和 imageio-ffmpeg。脚本核对本机 VHS 后端文件的名称与内容摘要，再把所需文件复制到临时服务中。可在上述命令后附加以下两个参数。

```powershell
--workflow "$env:MMAUDIO_WORKFLOW" --exe ".\target\release\Better-CUI.exe"
```

- 指定的工作流只在本机读取。脚本使用隔离服务的节点声明，调用 Better-CUI 的 `--export-api`，导出 11 个节点，核对五个输出、模型选择、所有输入和连线。不会使用子图分支筛选，未接入输出的 GetImageSize 会随图导出，后端按需执行。
- 导出的临时 JSON 可能含原始参数，读取后立即删除。发送任务前去掉节点标题等元数据，替换输入路径、输出前缀、提示词、种子和步数。测试精度由 CPU 或 CUDA 模式决定。出现额外节点、意外输入或不同的接线时停止提交。原视频不会上传，工作流不会修改。
- 两秒的 128×128 测试片驱动两个输出路径。VHS 读取并缩放到 320×480，实际帧率同时供时间线和视频合并节点使用。兼容混流则复制 128×128 原始码流。脚本从历史读取两份 MP4，核对各自尺寸、50 帧、25 FPS、AAC 音轨与时长，同时检查时间线报告、FLAC 和下游成片路径。即使通过，也只说明该拓扑在替换输入后可执行，未验证个人原片、完整时间线和原定制插件。

### 一分钟的真实模型复测

在上面的本机副本命令中追加 `--minute`。需要指定 `--workflow` 和 `--exe`。默认仍使用两秒样例。如需另选隔离目录，可用 `--temp-root` 指向已有空闲空间的临时父目录。脚本只回收自己创建的子目录。

- Rust 使用后端实时声明导出执行图后，脚本逐段核对副本的五个时间区间，要求从 0 秒连续覆盖至 60 秒。任何边界变化都会停止提交。通过检查后，用合成测试片和脚步、风、雨、海浪、流水五段固定音效描述重新构造时间线。服务接收 11 个节点，原片路径、原提示词、原输出前缀和工作流文档不会传入服务。
- 保留 25 FPS 的实际载入帧率和双路输出。兼容时间线按默认 8 秒上限将五段拆为九块，逐块运行标准采样器，每块两步。测试程序独立列出九块的预期帧边界，检查时间线返回的报告、原生 SaveAudio 写出的 FLAC 采样率和时长。以单声道解码时必须有 2,646,000 个有限采样点，且每块都要有非静音信号。最长等待 40 分钟，不含后端启动时间。
- 通过历史记录分别下载 VHS 预览和兼容混流结果。两路都应为 H.264，包含 1,500 帧，视频及 AAC 轨均从零开始。兼容混流必须保留源视频压缩包且音轨精确持续 60 秒。固定版 VHS 使用 `apad` 和 `-shortest`，按完整 AAC 帧截尾。单独打印相对 FLAC 的偏差，提前达到 1,024 个采样点或晚于参考轨均会失败。轨道时间戳与解码末帧填充分别检查。
- 比较两路 AAC 解码结果和 FLAC 在各分块相同绝对位置上的波形余弦相似度。每块都需有信号，任一分数低于 0.5 即失败。另逐帧核对 PTS，检查八个接缝前后各 100 毫秒的波形，互相关峰必须位于零偏移。此项用于发现错位或错接音源。精确脉冲位置另由[确定性替身测试](mmaudio-mux.md)检查。以上检查不评估音效语义、听感或定制版插件的等价性。

在本机以合成噪声校验测试逻辑时，VHS 参数对应音轨少 1,014 个采样点（约 23 毫秒），兼容混流音轨偏差为 0。两路九个窗口的最低相似度分别为 0.99074 和 0.99975。把参考音轨倒序后检查按预期失败。这组数字只用于测试程序自检，未加载推理权重。

## 实测结果与边界

2027 年 1 月 1 日，先在独立 CUDA 进程调用真实标准加载器，再用兼容时间线处理 25 帧合成图片。单段生成的波形形状为 `1 × 1 × 44100`，峰值约为 0.03537。

随后在独立 ComfyUI 通过 `LoadVideo` 和 `GetVideoComponents` 读取两秒、25 FPS 的合成测试图。时间线的图像和帧率均来自后端实际解码结果。两个连续时段各运行一次标准 `MMAudioSampler`，每段两步。一次执行通过以下检查。

- 两段的帧范围分别为 `[0, 25)` 和 `[25, 50)`。`SaveAudio` 导出的 FLAC 可正常解码，采样率 44,100 Hz，共 88,200 个有限样本，两段均有非零信号。
- `MMAudioMuxToSource` 独立作为输出节点发布 MP4。历史记录中的 `gifs` 采用相对文件名，通过 `/view` 取得的成片与实际文件逐字节一致。
- 该次隔离任务的后端执行耗时约 77 秒。两步测试只核对真实推理、时长、输出和历史读取，不能据此评价音效质量或完整长片的运行性能。没有运行个人图，也没有验证定制原插件的推理等价性。

### 保留副本接线的实测结果

2027 年 1 月 1 日又以本机兼容副本进行一次隔离推理。Rust 导出 11 个节点，五个输出均出现在历史中。保留原有接线，使用两秒合成片、两段固定音效描述和每段两步。真实 CUDA 采样得到 88,200 个样本，两段均有非零信号。通过历史读取的 VHS 预览为 320×480，复用原画面的成片为 128×128，两者均为 25 FPS、50 帧、44.1 kHz AAC。此项未使用私人素材或原始长时间线，详见[实测记录](seek-device-test.txt)。

### 一分钟、五段和九次真实采样

以下记录保留未修改的 VHS 行为。需要消除预览尾差时，可使用[逐采样点混流副本](vhs-exact.md)。隔离测试脚本支持额外传入 --vhs-exact，仅修改临时实例中的 VHS，并对两条音轨都要求零尾差。

2027 年 1 月 1 日用 RTX 5060 Laptop GPU、FP16 和 small 44k 模型，保留兼容副本的接线及时间段。测试输入是合成画面和环境音描述。Rust 导出 11 个节点，五个根输出都进入历史。九次真实采样每次两步，九块均非静音，FLAC 共 2,646,000 点。两路成片都从零开始，每秒 25 帧，共 1,500 帧。兼容混流的压缩视频包与源文件一致。

| 成片 | AAC 相对 FLAC 末尾差值 | 九块最低相似度 |
| --- | ---: | ---: |
| 复用原画面 | 0 个采样点 | 0.99889 |
| 固定版本 VHS 预览 | 少 1,014 个采样点，约 23 毫秒 | 0.93847 |

要测试 Rust 播放器，可在上述一分钟命令中增加 `--export-minute` 和一个尚不存在的目录路径。通过上述检查后，脚本将两个 MP4 和参考 FLAC 写入该目录，需自行保管或清理。把目录路径传给测试程序。

~~~powershell
$env:BETTER_CUI_MINUTE = $exportDir
& $tests --exact media::audio::minute::minute_mmaudio_tracks --ignored --nocapture --test-threads=1
~~~

测试程序直接消费内置解码器的输出，分别按 44.1 和 48 kHz 核对连续解码、各段起点、切点前一帧及片尾。在 48 kHz 额外定位到每个切点前 5 ms，覆盖起点落在两个源采样之间的情况。此项不打开声卡。原版 VHS 的末帧截尾单独计算，保留原始时间轴。

在 Windows 的 metrics 测试版上，还可以用同一目录核对真实声卡的片尾播放。测试覆盖两份视频的第 59、59.96 和 59.99 秒。回调检查播放器零增益后再强制写入静音，不更改系统音量。建议在单独的 PowerShell 窗口运行，避免环境变量影响后续启动的程序。

~~~powershell
$env:BETTER_CUI_INTERNAL_ONLY = "1"
$env:BETTER_CUI_DEVICE_CLOCK = "1"
& $tests --exact media::audio::device_clock::silent_device_minute_tails --ignored --nocapture --test-threads=1
~~~
