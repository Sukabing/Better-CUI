# 图库副本的放大、保存与通知回执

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

本次没有安装或执行 NVIDIA VFX SDK。RTX 0.1.3 归档中的图像工作流和视频工作流各附一张 400 × 400 封面，缺少可逐像素复核的输入与放大结果对。完整 16 节点已验证序列化及分支，尚缺 2 倍放大与并行输出的一次实际执行。
