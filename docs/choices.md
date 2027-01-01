# 在画布上切换下拉选项

![缩放算法节点显示可用的左右箭头](choices.png)

打开[缩放示例](../examples/choices.json)，连接带有 `ImageScaleBy` 的 ComfyUI 或加载对应的 `/object_info` 目录。右上节点的 `upscale_method` 初始为 `bilinear`。在本次测试目录下，点左侧变为 `nearest-exact`，点右侧返回 `bilinear`。点击运行即可查看半尺寸预览。示例不需要模型权重。

- 单击参数行中间直接展开候选。上下键移动，回车或单击确认，Esc 或点外部取消。超过 24 项时自动显示搜索框，搜索时忽略大小写。Ctrl+Z 可撤销已确认的修改。
- 箭头在首尾停住。缺失的模型和旧版插件枚举保留原值，箭头不可切换，点中间明确选择后才替换。可用项由当前目录决定。离线时只使用可识别的内置声明，不猜测模型文件。
- 已由连线控制的输入保留断线后的备用值。切换动态分支或视频格式若会破坏已有连线，编辑会被拒绝，工作流及撤销记录保持不变。
- 种子生成策略按原版前端的 `fixed`、`increment`、`decrement`、`randomize` 排列。选择策略不会立即执行生成。插件的专用面板和多选数据不使用单选箭头。

## 用参考图片或遮罩决定缩放尺寸

连接提供 `ResizeImageMaskNode` 的后端，打开[参考缩放 API 样例](../examples/api/resize-reference.json)，按 Ctrl+Enter 运行，在预览中查看 48×32 的纯色图。尝试将参考遮罩的宽改为 80，再次运行后图片会变为 80×32。这个工作流不需要模型。

手动搭建时，把要缩放的图片或遮罩接到 `input`，再把 `resize_type` 切到 `match size`。模式和裁剪选项之间会出现 `resize_type.match` 端口。它只提供尺寸，例如把 96×64 的图片接到主输入、48×32 的遮罩接到参考端口，输出仍是图片，尺寸为 48×32。调换两种输入也可以。离线编辑需读取对应版本的节点目录。

参考端口已接线时，先断开它再切换到其他模式，避免误删连线。切走后空端口会移除。参与执行的节点缺少参考图时，预检会指出具体节点及 `resize_type.match`。只对原版目录声明为 `IMAGE,MASK` 的该分支启用此行为。

[对照脚本](../scripts/compat/resize_reference.py)临时启动 18221 端口的隔离 CPU 服务，用 Edge 调用原版 LiteGraph 的动态菜单回调，检查切入、切出、再切入后的端口，然后分别执行图片和遮罩两组无模型缩放。传入 `--exe` 时，还会让 Rust 导入、导出执行图，由原版重开生成的工作流，再检查输出尺寸。需要项目的 ComfyUI 测试环境、Playwright 和 Pillow。

```powershell
cargo test --locked --release dynamic::resize_tests::
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/resize_reference.py --no-wmi --exe .\target\release\Better-CUI.exe
```

本机 ComfyUI 0.45.0、前端 1.58.5、Edge 159.0.4402.78 对照结果如下。修复前，原版导出的样例在导入时提示「#3 找不到输入 resize_type.match」。修复后，图片主输入的 4 节点 3 条连线和遮罩主输入的 5 节点 4 条连线都通过 Rust 导入、导出和原版重开。两份执行图的节点类型和参数均保持一致，CPU 运行后均得到 48×32 预览。遮罩在预览前经 `MaskToImage` 转换。

## 给 Wan InfiniteTalk 增加第二位说话人

使用 ComfyUI 0.45.0 的 `WanInfiniteTalkToVideo` 节点，将 `mode` 从 `single_speaker` 切换到 `two_speakers`。原有的第一路音频仍接 `audio_encoder_output_1`。模式后会增加三个接线口，宽、高、长度、运动帧数和音频强度等控件保留原值。

| 端口 | 接入内容 |
| --- | --- |
| `mode.audio_encoder_output_2` | 第二路 `AudioEncoderEncode` 的输出 |
| `mode.mask_1` | 第一位说话人的遮罩 |
| `mode.mask_2` | 第二位说话人的遮罩 |

这三个端口在后端目录中标记为可选。按 `nodes_wan.py` 的执行逻辑，接入第二路音频时需要同时接入两个遮罩，两个遮罩都已接线时也需要第二路音频。Better-CUI 会在执行前指出缺少的端口。若要切回单人模式，先断开上述三条线，避免切换时丢失接线。

[隔离脚本](../scripts/compat/wan_talk.py)在 18221 端口启动 CPU 服务。使用本机 Edge 调用原版 LiteGraph 的动态菜单回调，依次切换单人、双人、单人、双人模式，在原版连接两路音频和两份遮罩，导出执行图。加 `--exe` 后，还会由 Rust 恢复画布、重新导出，再让原版重开并比对所有节点类型和参数。临时模型目录只有供菜单选择的空文件，脚本禁止提交，不验证 Wan 模型推理。

```powershell
cargo test --locked --release dynamic::talk::tests::
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/wan_talk.py --no-wmi --exe .\target\release\Better-CUI.exe
```

本机 ComfyUI 0.45.0、前端 1.58.5 和 Edge 159.0.4402.78 实测，端口数依次为 15、18、15、18，控件始终为 6 个，预先接到宽度的整数连线未丢失。旧版在导入双人模式时报「#1 找不到输入 mode.audio_encoder_output_2」。修复后，单人模式 13 节点 13 条连线、双人模式 13 节点 16 条连线，均通过 Rust 导入、导出和原版重开。分别断开三个专属端口中的任意一个时，预检均指出对应缺项。三口全空或只接一个遮罩时均通过预检。

## 给 UltraTex 增加多视角参考图

在 `UltraTexConditioning` 节点里，正面参考图始终接到 `reference`，可选的正面遮罩接到 `reference_mask`。使用 ComfyUI 0.45.0 的节点目录，将 `extra_views` 从 `off` 改为 `on`，就能分别为其他视角接入不同图片。

| 视角 | 端口名 |
| --- | --- |
| 右 | `extra_views.right` |
| 后 | `extra_views.back` |
| 左 | `extra_views.left` |
| 顶 | `extra_views.top` |
| 底 | `extra_views.bottom` |

五个输入都可以留空。按上游 `nodes_ultratex.py` 的视角顺序，四视图只用到正面和右、后、左三个侧向参考，六视图还会读取顶、底两张。切回 `off` 前请先断开额外参考图的普通连线，并移除对应的悬空线。固定输入的连线无需断开。

[离线对照脚本](../scripts/compat/ultratex.py)直接读取本地 ComfyUI 核心类的节点声明，用 Playwright 在 Edge 中加载已安装的原版 1.58.5 前端。页面请求全部在测试进程中拦截。输入与输出使用两个合成节点，把五张图分别接到不同来源槽，检查原版切换模式时新增的端口及实际执行图。指定 `--exe` 后，脚本将节点目录按键名排序，让 Rust 导入、导出，再由原版重开，核对视角与图源的对应关系。无需启动后端，不加载模型或提交推理。

```powershell
cargo test --locked --release dynamic::ultratex::
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/ultratex.py --exe .\target\release\Better-CUI.exe
```

本机 Edge 159.0.4402.78 在原版 LiteGraph 中依次切换关闭、开启、关闭、开启，输入数依次为 7、12、7、12，控件始终只有一个。旧版导入原版生成的工作流时报告「#2 找不到输入 extra_views.right」。修复后，3 个节点、12 条连线的执行图经 Rust 还原、导出和原版重开，五个参考视角与其余参数均一致。

## 复测

在项目根目录执行。浏览器对照需要 Playwright、本机 Edge 和项目的 18189 隔离服务。下列命令中的 `--execute-gradient` 仅向隔离服务提交内置缩放示例三次，比较修改前、Rust 修改后和原版修改后的 RGB 数据。去掉此参数即可只比较编辑、导出和重开。带采样器的用例只构造执行图。

```powershell
cargo test --release --locked -- app::choice_tests --nocapture
python -B -X utf8 scripts/compat/numeric_widgets.py --choices --execute-gradient
```

`choice_local_graphs` 需要设置 `BETTER_CUI_TEXT_WORKFLOWS` 指向本机工作流目录，可设置 `BETTER_CUI_TEST_SERVER` 读取隔离后端的节点声明。只在内存副本中逐个切换并撤销。详见[验收记录](choices-test.txt)。

