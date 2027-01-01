# GPU 推理与 CPU 实时预览

[SDXL 成图与再次输入](sdxl-reuse.md)检查实时预览、成图缩略图和 1:1 原图实际提交给窗口的像素，并在同一进程中验证原图回传和分支执行。

## 预览交付与窗口提交

网络线程解码后先将消息写入有界队列，再唤醒原生窗口。每轮读取前重置唤醒标志，使处理期间到达的新帧也能安排重绘。同一轮收到多张预览只显示最新一张，进度与任务状态仍按队列顺序处理。普通版继续保留工作期间的定时刷新，前端窗口无需等待下一次轮询才知道新图片到达。

Windows 诊断版的 [tiny_progress.py](../scripts/compat/tiny_progress.py) 使用临时 ComfyUI、CPU 合成小模型及三次推理。运行前按[原版进度对照](progress-reference.md)准备 Python 环境，使用 `cargo build --release --locked --features metrics` 和 `cargo test --release --locked --features metrics --no-run` 获取对应版本。将两个可执行文件路径分别传给脚本的 `--probe-exe` 和 `--test-exe`。三种模式都在隐藏窗口检查八张预览和一张成图，最后独立比较 256×192 成图的全部 RGB 像素。

| 脚本选项 | 镜头与绘制 | DXGI 显存查询 |
| --- | --- | --- |
| 默认 | 持续移动和重绘，测压力下的帧间隔 | 每帧 |
| `--on-demand` | 固定镜头，按消息及定时器重绘 | 每帧 |
| `--latency-only` | 与按需模式相同 | 关闭，不输出显存结果 |

`preview_latency` 从收到完整预览消息开始，记录解码、等待界面处理、界面处理到 softbuffer 提交返回的分段耗时。分段最大值可能来自不同帧。总时延不包含模型运行、网络传输与显示器扫描。一次提交只计最新可见预览，`skipped` 标出未单独提交的数量。同步 DXGI 查询在提交之后，仍可能阻塞下一帧。按需模式的 `submit_intervals` 包含正常空闲时间，不能用来判断掉帧。

`preview_audit` 记录窗口线程复制裁剪区、排队和后台逐像素比对的耗时。串行参考光栅保留原窗口大小和绝对坐标，比较像素前避开边缘和实际覆盖的来源标签。队列最多缓存一份待核对快照，结束前必须收齐结果。普通版没有这些计时和校验线程。

## 早期 GPU 小模型基线

本页记录小型随机网络的回归基线。真实 SDXL 单文件权重另见[实测与复现方法](rgseed.md)。

在本机 NVIDIA GeForce RTX 5060 Laptop GPU 上，ComfyUI 完成了 8 步采样和一次 VAE 解码。Rust 窗口显示了全部 8 张采样预览和最终图。窗口每次提交后查询当前进程的 DXGI 显存，两类峰值均为 **0 B**。[窗口与原版对照日志](inference-test.txt)

| 后端 | 窗口提交次数 | 收到 / 呈现预览 | 本地 / 非本地峰值 | 与原版执行图独立重跑相比 |
| --- | ---: | ---: | ---: | ---: |
| CUDA | 3,894 | 8 / 8 | 0 / 0 B | 49,152 个 RGB 像素，差异 0 |
| CUDA 脚本复测 | 3,269 | 8 / 8 | 0 / 0 B | 49,152 个 RGB 像素，差异 0 |
| CPU | 1,161 | 8 / 8 | 0 / 0 B | 49,152 个 RGB 像素，差异 0 |

![第 4 帧预览在采样节点下方显示](inference-live.png)

![解码后的输出和后端张量所在设备](inference-final.png)

截图来自另一轮 CUDA 测试收包后的 CPU 重放。测试模型使用固定随机权重，结果呈噪声状。左下角 CPU 标记表示界面渲染设备。右下角的设备记录由后端测试节点返回。

三次测量共 8,324 个窗口样本。常规回归 116 项通过，独立推理用例在两种后端上分别通过。17 份本机工作流、28 张画布、495 个节点及 541 条连线通过离线读取与绘制。常规测试目录中 1 份可编译，15 份缺少启用的节点类型，另有 1 份没有可执行输出。未向后端提交这些本机工作流。

## 遮罩变换版本复测

[本轮测试](pen-test.txt)在同一机器上另测 2,534 个窗口帧，前端本地和非本地显存峰值均为 0 字节。采样和解码均由 CUDA 执行，8 张采样预览均已呈现。原版前端保存前后的执行图均与 Rust 一致，独立重跑的 49,152 个 RGB 像素完全相同。此处只验证使用合成权重的固定工作流。

## 如何判断通过

1. [测试节点](../scripts/compat/gpu_fixture.py)在内存中创建小型 U-Net、常量条件和 VAE。由原生 KSampler、VAEDecode、PreviewImage 执行[六节点工作流](../scripts/compat/inference.json)。禁止复用历史执行结果。权重不从磁盘或网络读取。每次前向计算结束都检查张量设备。解码结果须包含有限数值和非零方差。
2. [窗口测量](../src/probe/inference.rs)只提交内置图，固定回环端口 18190。收到 8 条带任务和节点信息的二进制帧，采样进度到达 100%。窗口必须实际提交至少两次不同序号的预览和 256×192 最终图片。检查裁剪后的图片网格与窗口提交结果，允许极快后端在两次刷新间送到多帧。另有软件帧缓冲测试验证新帧替换旧像素。常规使用也支持旧版事件 1，损坏的预览不会中断最终结果下载。
3. 独立重跑 Rust 任务，保存原图和两个界面快照，核对工作流未被修改。再用[原版前端对照脚本](../scripts/compat/inference.py)在隔离 Edge 中装载、保存和重开工作流。对比原版 graphToPrompt 与 Rust 读取前后两份文件生成的执行图。把原版执行图提交到同一后端，比较 PNG 解码后的 RGB 像素。每组只在同一设备上比较两个前端的结果。没有要求 CUDA 与 CPU 数值完全相同。
4. Windows 物理窗口 2160×1350。DXGI 在每个硬件适配器的节点 0 上读取当前进程的 CurrentUsage。测量不覆盖两帧之间的瞬态分配、其他进程、桌面合成器与链接多 GPU 的其他节点。后端日志的 cuda_allocated 是 PyTorch 各前向钩子观测到的最大已分配字节数，未统计 CUDA 上下文与缓存池的全部开销。

小模型用于检验设备分工与数据传输。仅凭这一组数据无法判断大型权重加载、用户插件、显存紧张时的流畅性或实际画质。采样预览采用后端传来的图片，客户端在 CPU 上解码、缩放和绘制。这里后端将 32×24 潜空间转换成 512×384 预览。预览尺寸可能随后端设置而变化。

## 一次性 CPU 复测

已有下述 Python 环境与 ComfyUI 源码时，可用 [tiny_progress.py](../scripts/compat/tiny_progress.py) 自动启动临时服务并清理。需要空闲回环端口 18190。普通推理窗口的手工操作方式保持不变。以下命令使用 PowerShell 7，从 Cargo 消息取得本轮测试程序路径。

```powershell
$python = '.\target\test-venv\Scripts\python.exe'
cargo build --locked --release --features metrics --target-dir target/probe
$artifacts = cargo test --locked --release --features metrics --no-run --message-format=json |
    ForEach-Object { $_ | ConvertFrom-Json } | Where-Object { $_.profile.test -and $_.executable }
& $python -B -s -X utf8 scripts/compat/tiny_progress.py --no-wmi --probe-exe target/probe/release/Better-CUI.exe --test-exe $artifacts.executable
```

脚本依次运行隐藏窗口、Rust 离屏回放和 Edge 原版独立重跑。核对 8 个采样步、6 个节点中 2 个明确回报的完成事件、结束复位、原生窗口的进程显存采样与 49,152 个成图像素。三份任务和截图保存在临时目录，不会覆盖手工复测文件。

## 复测步骤

在 Windows 项目根目录操作。使用独立的 ComfyUI v0.45.0 副本 `target/comfy-test` 和已安装其依赖的 Python 3.12 环境 `target/test-venv`。本机前端包为 1.58.5。另需 Playwright、Edge 和 Rust 工具链。服务仅监听本机，测试会提交三次固定任务并在测试目录写入临时文件。请勿将测试节点复制到日常后端。

```powershell
$python = '.\target\test-venv\Scripts\python.exe'
$fixture = '.\target\comfy-test\custom_nodes\better_gpu_fixture'
New-Item -ItemType Directory -Force -Path $fixture | Out-Null
Copy-Item -LiteralPath scripts/compat/gpu_fixture.py -Destination "$fixture\__init__.py"
$server = @('-s','target/comfy-test/main.py','--listen','127.0.0.1','--port','18190',
    '--disable-all-custom-nodes','--whitelist-custom-nodes','better_gpu_fixture',
    '--preview-method','latent2rgb','--disable-auto-launch','--disable-dynamic-vram')
```

选用 CPU 后端可直接运行 `& $python @server --cpu`。若测试环境已有适配的 CUDA 版 PyTorch，可运行 `& $python @server --disable-cuda-malloc --disable-async-offload`。本机使用如下独立包目录，仅供测试后端进程加载。首次安装需要数 GB 空间，已准备好依赖时跳过 uv 命令。

```powershell
$layer = Join-Path ([System.IO.Path]::GetTempPath()) 'Better-CUI-gpu-2.11-cu130'
uv pip install --target $layer --python $python --no-cache --no-deps --index-url https://download.pytorch.org/whl/cu130 --system-certs 'torch==2.11.0+cu130' 'torchaudio==2.11.0+cu130' 'torchvision==0.26.0+cu130'
$prior = $env:PYTHONPATH
try {
    $env:PYTHONPATH = $layer
    & $python @server --disable-cuda-malloc --disable-async-offload
} finally {
    $env:PYTHONPATH = $prior
}
```

看到服务就绪后在另一 PowerShell 运行以下命令。CPU 后端将 cuda 改为 cpu。完成后在服务窗口按 Ctrl+C 停止测试服务。

```powershell
.\scripts\inference.ps1 -Device cuda
```

脚本在窗口测量结束后恢复普通发行版。原图与界面保存在 `target/tiny-设备-result.png`、`target/tiny-设备-live.png` 和 `target/tiny-设备-final.png`。
