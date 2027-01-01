# 图库工作流的放大、保存与通知回执

[board_finish.py](../scripts/compat/board_finish.py) 先检查 04 的全部 16 个节点，再用合成输入验证实际执行。原图中 `PreviewImage` 接收 VAE 的原尺寸图，`SaveImage` 和 `SystemNotification|pysssss` 并列接收 RTX 放大结果。收到通知只表示放大图已送到该节点，保存成功还要单独验证文件。第四个显示输出是图库文字的 `ShowText|pysssss`。

## 执行方式

从仓库根目录运行，复用 [Anima 预览测试](board-real.md) 的解释器、工作流副本、目录快照与可选权重。先按[保存测试](save.md)准备隔离的 `better_save_fixture`。Anima 路径还需 [stage.py](../scripts/compat/stage.py) 的本地源码缓存和 [stage_board.py](../scripts/compat/stage_board.py) 的固定图库实现。脚本只读取这些本地文件。建议将 `--temp-root` 指向本机已有的临时目录，默认使用项目下的 `target`。

```powershell
$py = ".\target\test-venv\Scripts\python.exe"
$test = @("-B", "-s", "-X", "utf8", "scripts/compat/board_finish.py",
    "--workflow", $env:BOARD_WORKFLOW, "--catalog", $env:BOARD_CATALOG,
    "--exe", ".\target\release\Better-CUI.exe", "--no-wmi")
& $py @test --check-only
& $py @test --save-only
```

- `--check-only` 用 Rust 导出本机完整执行图，核对上游模型、关闭的 LoRA、固定文字、2 倍 ULTRA 放大和并行输出。含个人参数的导出仅在本机临时目录解析，随后删除。用新编号和合成参数重建 16 个节点，经过 Rust 画布往返后逐字段比对。随后用 Rust 的 `--only-output` 穷举四个显示输出全部 15 种非空组合，与手写依赖集合逐字段比较。此模式不启动服务，不读取权重。
- `--save-only` 单独验证保存和通知。默认使用本地生成的 256 × 256 色卡和核心 LoadImage，直连预览、保存和通知。两张 PNG 解码后像素须完全相同。此模式未运行 RTX。
- `--models` 用原图同名三份本地权重生成固定风景，替代色卡。保留 er_sde、beta57、CFG 5，固定种子 42，尺寸 256 × 256，步数 3。图库只输出一个纯文字选项。保留关闭状态的 LoRA 节点，使用项目固定版本 6d3f829 的加载逻辑，空列表不访问索引。副本的 LoRA 节点将 5ec45fd 标在另一包名下，无法确认它对应的 Lora Manager 版本。未验证开启 LoRA 的结果。

## 配对图库与 CPU 放大对照

`--paired` 直接核对原工作流，要求空候选、空查询、全部分级、四类标签和 beta57。准备[配对图库测试环境](board-real.md)，将 `BOARD_ORIGINAL` 指向该 JSON 或恰好含一份图库原件的目录，将 `BOARD_PAIRED_CATALOG` 指向已配对的本地节点快照。在前文的隔离解释器和 CUDA 依赖环境中执行。

```powershell
$paired = @("-B", "-s", "-X", "utf8", "scripts/compat/board_finish.py",
    "--paired", "--workflow", $env:BOARD_ORIGINAL, "--catalog", $env:BOARD_PAIRED_CATALOG,
    "--exe", ".\target\release\Better-CUI.exe", "--no-wmi")
& $py @paired --check-only
& $py @paired --cpu-upscale --models $env:COMFY_MODELS
```

- 离线检查导出原件，比较检查前后的文件摘要，保留原 RTX 节点的 2 倍 ULTRA 设置。脱敏图中的 5 个可执行输出是图库、文字显示、原图预览、保存、通知。脚本穷举 31 个非空组合，逐项对比 Rust 实际导出的上游依赖和字段。此步骤不启动服务器。
- `--cpu-upscale` 明确将脱敏图的 14 号节点换成 ComfyUI 核心的 `ImageScaleBy`，采用 Pillow 的 CPU Lanczos 路径放大 2 倍。其余节点保持相同的脱敏配置。配对图库只查询三页合成标签，产生的风景提示词直接进入正向 CLIP 编码器和 ShowText。Anima 使用 GPU 采样。脚本从历史下载 256 × 256 预览，独立用 Pillow 放大并与保存的 512 × 512 结果逐像素比较。
- 历史中有 5 个执行目标。图库向下游输出数据，不另附界面回执，因此 `outputs` 中应有 4 项。脚本核对 ShowText 正文、通知回执、保存文件和下载内容，并用 Rust 重开两份 PNG，确认导出的 API 仍与提交时一致。后端验证输入时会将关闭的 LoRA 列表从 `{"__value__":[]}` 拆成 `[]`，脚本分别检查两种存储形式。重开之后应仍只有一项排队历史。

原件内容不提交给测试服务。配对模式的 `--save-only` 和 `--rtx` 也需显式提供 `--models`。CPU 对照不能验证 RTX SDK、驱动或 RTX 放大质量。

## 另存可编辑的 CPU 放大副本

[board_cpu_copy.py](../scripts/compat/board_cpu_copy.py) 适用于上面核对过的 16 节点随机图库原件。它只调用 Rust 离线导出，**默认只检查**。它不会连接服务器、排队、安装组件或发送通知。CPU Lanczos 替换的只有放大运算，模型仍可使用 GPU。两种放大的算法和结果不同。

需要包含原 RTX 声明、配对图库和核心 ImageScaleBy 的快照。沿用上文的 `BOARD_ORIGINAL` 和 `BOARD_PAIRED_CATALOG`。第一条命令只检查。确认要改用 CPU 放大时，第二条命令才会另存新文件。

```powershell
$copyArgs = @("-B", "-s", "-X", "utf8", "scripts/compat/board_cpu_copy.py",
    "--workflow", $env:BOARD_ORIGINAL, "--catalog", $env:BOARD_PAIRED_CATALOG,
    "--exe", ".\target\release\Better-CUI.exe")
& $py @copyArgs
& $py @copyArgs --write-copy ".\gallery-lanczos-2x.json"
```

保存目录需要支持硬链接，例如本地 NTFS。工具先在同一目录内暂存完整文件，再用硬链接独占创建指定文件名并移除暂存目录。即使同名文件在检查期间被其他程序创建，也会保留该文件并停止。原件、已有副本和目录快照不会被覆盖。

**副本包含原件中的私人数据**，包括提示词、模型名、站点条件、保存前缀与通知设置。请在本地保管。可以用以下命令离线打开副本，核对放大节点、保存位置和通知内容。

```powershell
& .\target\release\Better-CUI.exe ".\gallery-lanczos-2x.json" --catalog $env:BOARD_PAIRED_CATALOG
```

实际运行仍需后端支持其余节点、beta57 和原模型。配对图库如果启用了站点查询，手动提交后可能联网。上面的副本工具与合成测试均不会执行原件中的查询。

工具只接受一处 RTX 0.1.3、2 倍 ULTRA，且从 VAE 解码直连放大，再分别接保存和通知。原图预览仍直接接 VAE。动态控件需要位置值与具名副本一致且没有外接输入。检查包含双向边索引、自动接线和线性布局引用。任何偏差都会停止转换。转换时保留节点 ID、几何、样式和连线，重建核心节点的端口、控件与可连标记。Rust 用原快照导出原件，用移除 RTX 声明的临时快照导出候选副本。完整图和五个单独输出都必须只出现预期的放大节点变化。

使用合成样例运行回归。该命令不读取私人工作流。

```powershell
& $py -B -s -X utf8 scripts/compat/board_cpu_copy_test.py --catalog $env:BOARD_PAIRED_CATALOG --exe ".\target\release\Better-CUI.exe"
```

本机验证了 21 种异常变体，另行验证重复 JSON 字段、目录不支持 2 倍、同名文件、并发抢占、以及双向索引一致却互换了预览和保存的错误接线。对真实原件另存过一次临时副本，原件字节未变，副本只改了一个节点，另外 15 个节点、全部 16 条边和其余画布字段一致。测试副本已清理。

## RTX 分支

需要 GPU 版 PyTorch、支持的显卡及已获准使用的 [NVIDIA VFX Python 库](https://pypi.org/project/nvidia-vfx/0.2.1.0/)。请先查阅随库提供的 [NVIDIA 软件协议](https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-software-license-agreement/)及适用产品条款。脚本不安装 SDK，不处理许可。将 `RTX_NODE_ZIP` 指向 Comfy 注册表发布的 [0.1.3 原始归档](https://cdn.comfy.org/comfyui/comfyui_nvidia_rtx_nodes/0.1.3/node.zip)，后端需能导入 `nvvfx`。这里只在临时插件目录写入经 SHA-256 固定的原版入口文件。隔离服务已有的同名控件声明不参与推理。

```powershell
# 下面三项分别验证 Anima 的保存与通知、色卡放大、完整 16 节点链路。
& $py @test --save-only --models $env:COMFY_MODELS
& $py @test --rtx $env:RTX_NODE_ZIP
& $py @test --rtx $env:RTX_NODE_ZIP --models $env:COMFY_MODELS
```

服务使用回环端口 18229，随机测试用户，禁用代理与重定向。只有本轮服务通过身份检查、实时目录往返一致后才提交合成图。仅加载固定 Python 插件，不启动浏览器或桌面提醒。校验预览与保存的 PNG、输出尺寸、非纯色、文件名前缀、历史下载与磁盘字节一致，并核对通知正文和模式。使用 Anima 时还要验证显示的图库文字。RTX 放大结果须为 512 × 512。程序结束后关闭后端并清理本次临时目录。

[Custom Scripts 1.2.5](https://cdn.comfy.org/pythongosssss/comfyui-custom-scripts/1.2.5/node.zip) 中的通知和文字显示 Python 文件与测试所用源码内容一致，比较前统一换行符。测试覆盖 Python 通知节点的历史回执。Windows 通知中心、在线图库搜索、原提示词效果与超分视觉质量不在此项验收范围内。RTX 运算在后端运行，不能用它的显存占用推断 Rust 前端的显存占用。

## 2027 年 1 月 1 日本机结果

使用 ComfyUI 0.45.0 和 Python 3.12.10。以下两项执行测试都用了 `--save-only`。色卡与原尺寸预览逐像素一致。Anima 测试使用 PyTorch 2.11.0+cu130，文字编码器与 VAE 在 CPU 上，采样在 RTX 5060 Laptop GPU 上。两次保存结果均与各自预览逐像素一致。

```text
board_finish source=16 roundtrip=16 scheduler=beta57 mode=2x_ULTRA
board_finish selections=15 independent_save_notice=match
board_finish submitted=0
board_finish submitted=4 preview=256 saved=256 notice=receipt desktop=0 disk=match rgb_sha256=17555e76052a2a91830c51c51177805ff7bec80d453f34e75ac9c3dbb8a33499
board_finish submitted=15 preview=256 saved=256 notice=receipt desktop=0 disk=match rgb_sha256=7df6bb3370316bd6c9b6f95c518b2f602f08a6f424f81de12dda47cb60c03184
```

使用配对原件另做一次离线检查和一次 Anima + CPU 放大对照。两份 PNG 重开通过，原图摘要与前面的固定文字对照相同。测试没有发送桌面通知，临时输出和服务已清理。

```text
board_finish source=16 roundtrip=16 scheduler=beta57 source_unchanged=1 declared_rtx=2x_ULTRA
board_finish selections=31 independent_save_notice=match
board_finish submitted=0
board_finish paired=1 scheduler=beta57 upscale=ImageScaleBy
board_finish upscale=cpu_lanczos_2x rgb_reference=match rtx_executed=0
board_finish jobs=1 targets=5 ui=4 reopened=2 text=match source_sha256=7df6bb3370316bd6c9b6f95c518b2f602f08a6f424f81de12dda47cb60c03184
board_finish submitted=16 preview=256 saved=512 notice=receipt desktop=0 disk=match rgb_sha256=2f4136e2b22052454a5af8b72ad5df497a13d423cf131afc17c42edfbdd52093
```

GPU 测试环境中没有安装 `nvidia-vfx`，无法导入 `nvvfx`。本轮没有下载 SDK 或接受协议。原版 RTX 0.1.3 分支已核对控件、连线和序列化，尚未实际执行 RTX 放大。
