# 用真实 MMAudio 采样器复测时间线

[复测脚本](../scripts/compat/mmaudio_real.py)会启动一个独立的 ComfyUI，加载 [Kijai 的标准 MMAudio 节点](https://github.com/kijai/ComfyUI-MMAudio/tree/841b307095f3cdc448d940a5787bc36706e49f1d)和[时间线兼容节点](mmaudio-mux.md)。脚本在本机 18225 端口提交一条合成测试图，也可显式指定本机时间线兼容副本，核对它的连线。只用本地已备妥的模型，无需提供个人工作流、视频或提示词。

## 准备环境

先准备项目的 [ComfyUI 隔离环境](compatibility.md)，并让测试进程可以找到 `ffmpeg` 和 `ffprobe`。下面是已跑通的依赖组合。建议使用独立的 Python 环境，在该环境内安装依赖，避免改动常用的 ComfyUI。

| 组件 | 实测版本和用途 |
| --- | --- |
| Python 与后端 | Windows x64、Python 3.12.10、ComfyUI 0.45.0 |
| CUDA 计算 | PyTorch 2.11.0+cu130、torchvision 0.26.0+cu130、torchaudio 2.11.0+cu130 |
| 标准节点 | `841b307`，accelerate 1.10.1、open-clip-torch 2.32.0、timm 1.0.19、torchdiffeq 0.2.5、omegaconf 2.3.0、ftfy 6.3.1 |
| 音频 | librosa 0.11.0、NumPy 2.2.6、Numba 0.61.2、llvmlite 0.44.0 |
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

## 实测结果与边界

2027 年 1 月 1 日，先在独立 CUDA 进程调用真实标准加载器，再用兼容时间线处理 25 帧合成图片。单段生成的波形形状为 `1 × 1 × 44100`，峰值约为 0.03537。

随后在独立 ComfyUI 通过 `LoadVideo` 和 `GetVideoComponents` 读取两秒、25 FPS 的合成测试图。时间线的图像和帧率均来自后端实际解码结果。两个连续时段各运行一次标准 `MMAudioSampler`，每段两步。一次执行通过以下检查。

- 两段的帧范围分别为 `[0, 25)` 和 `[25, 50)`。`SaveAudio` 导出的 FLAC 可正常解码，采样率 44,100 Hz，共 88,200 个有限样本，两段均有非零信号。
- `MMAudioMuxToSource` 独立作为输出节点发布 MP4。历史记录中的 `gifs` 采用相对文件名，通过 `/view` 取得的成片与实际文件逐字节一致。
- 该次隔离任务的后端执行耗时约 77 秒。两步测试只核对真实推理、时长、输出和历史读取，不能据此评价音效质量或完整长片的运行性能。没有运行个人图，也没有验证定制原插件的推理等价性。

### 保留副本接线的实测结果

2027 年 1 月 1 日又以本机兼容副本进行一次隔离推理。Rust 导出 11 个节点，五个输出均出现在历史中。保留原有接线，使用两秒合成片、两段固定音效描述和每段两步。真实 CUDA 采样得到 88,200 个样本，两段均有非零信号。通过历史读取的 VHS 预览为 320×480，复用原画面的成片为 128×128，两者均为 25 FPS、50 帧、44.1 kHz AAC。此项未使用私人素材或原始长时间线，详见[实测记录](seek-device-test.txt)。
