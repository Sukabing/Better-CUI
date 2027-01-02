# Better-CUI

> [!WARNING]
> **开发中，整体验收尚未通过。** 见[阶段验收记录](docs/validation.md)和[工作流交接报告](docs/project-handoff.md)。
>
> 当前公开的是开发版源码，并非稳定发行版。部分第三方节点和浏览器插件尚未完全兼容。现支持[创建兼容副本、本地 MP4 混流](docs/compat-copies.md)与[可选的后端时间线节点](docs/mmaudio-mux.md)。建议先用工作流副本测试，运行前核对节点参数和输出路径。

支持[按参考图或遮罩缩放](docs/choices.md#用参考图片或遮罩决定缩放尺寸)、[ShowText 历史文字核对](docs/embedded.md#核对-showtext-的两份记录)、[Ctrl+Alt 断线和分支重接](docs/port-disconnect.md)、[逐图编辑图库标签](docs/board.md#逐图编辑和复制标签)与[可选的 VHS 尾音修复](docs/vhs-exact.md)。

用 Rust 实现的 ComfyUI 桌面前端。节点画布、文字、控件、预览解码和光栅化走 CPU。模型加载、采样和出图由你已有的 ComfyUI 服务负责，继续使用原来的显卡配置。

![无模型示例在真实 ComfyUI 后端执行后显示的预览](docs/gradient.png)

## 项目状态

本项目是独立开发的 ComfyUI 客户端，主要在 Windows x64 上验证。可离线编辑工作流，生成图片时需要连接已有的 ComfyUI 后端。仓库提供源码、合成示例和测试脚本，不包含模型权重或后端安装包。

已测场景中前端进程的本地和非本地显存峰值均为 0 B。测量范围不含桌面合成、模型推理和采样间隙。部分第三方插件的浏览器控件和定制节点仍有差异。详见[测试环境、测量方法与兼容性记录](docs/validation.md)。

## 开始使用

在项目根目录打开 PowerShell。从源码构建需要 Rust 1.95 或更高版本和 MSVC 工具链。OpenH264 会随程序在本地编译，需安装 C++ 桌面开发工具。

```powershell
cargo build --release --locked
.\target\release\Better-CUI.exe
```

要把编译缓存放到其他盘，可在本机项目的 `.cargo/config.toml` 中配置 [Cargo 的 build-dir](https://doc.rust-lang.org/cargo/reference/config.html#buildbuild-dir)。例如在 `[build]` 下设置 `build-dir = "G:/Cache/Better-CUI/cargo"`。在项目目录运行 `cargo metadata --format-version 1 --locked --no-deps --offline`，检查 `build_directory` 和 `target_directory`。只调整前者即可保留上面的程序路径。请给每个项目使用独立的缓存目录。

在 Windows x64 上播放 4K 视频，推荐用 `.\scripts\build-video.ps1 -FetchNasm` 构建。它校验临时汇编工具并检查 OpenH264 的 CPU 优化。已安装 NASM 时可省略开关。[4K 播放测量与复测](docs/uhd.md)。[4K 循环播放对比](docs/loop-playback.md)记录了无声样片的逐帧结果和隐藏窗口测量方法。

1. 无参数启动会打开 [渐变示例](examples/gradient.json)。离线可查看、编辑和保存画布。
2. 按原来的方式启动 ComfyUI。默认地址是 `http://127.0.0.1:8188`。如有不同，在「文件 → 后端地址」修改，或用 `--server` 指定。支持 HTTP/WS 和 [HTTPS/WSS](docs/backend-history.md)，地址仅本次生效。请只连接可信服务。
3. 点「连接后端」读取节点目录。在线编辑画布时按 **R** 可刷新节点定义，按 **Ctrl+Enter** 运行示例，预览节点应显示从深蓝过渡到青色的图像。这个示例不需要模型。
4. 按 **Ctrl+O** 多选或拖入工作流 JSON、PNG、WebP、MP4、MOV、M4V、WebM 或 MKV。如果只有 API 节点表或媒体内的 `prompt`，请先连接后端或打开[离线节点目录](docs/missing.md)。每份工作流在独立标签中打开。首次编辑第三方工作流建议按 **Ctrl+Shift+S** 另存。打开媒体中的画布后，只将工作流另存为 JSON。
5. 按 **W** 或点击[工作流库](docs/workflow-library.md)可搜索子目录、收藏工作流并在新标签中打开。多用户模式下先选择用户，同名文件按用户分开。后端画布按 **Ctrl+S** 保存至来源用户目录，**Ctrl+Shift+S** 可另存到本地。

**离线编辑定制节点**时，先在装有对应插件的机器上连接后端，点「文件 → 另存节点目录…」。把保存的 JSON 带到本机，点「文件 → 打开离线节点目录…」。底栏显示「离线目录」时可以编辑、添加节点和导出 API。需要运行时点「连接后端」并确认地址。程序不会自动保存目录。目录经过 JSON 键排序时，请保留 [input_order 和控件顺序](docs/missing.md#恢复被排序的输入字段)。

运行时会发送执行图和原工作流元数据。选择 LoadImage 节点的「上传图片」会将所选文件发送至当前服务。打开本地工作流不会自动执行。

## 旧工作流与原片配音

- **文件 → 按顺序拼接视频…** 从历史记录或相对路径创建独立拼接图，保留原片。导演台可切换全部导出和分段导出。详见[导演报告和历史拼接](docs/segments.md)。
- **文件 → 创建兼容副本…** 可检查旧版时间线、分段拼接、分镜、空图库和未接线的文本开关。在线单次运行遇到可修复的问题时，可以核对变更和输出，再选择 **在新标签运行一次**。原件和撤销记录保留。详见[兼容范围、可选节点与示例](docs/compat-copies.md)。
- [UltraTex](docs/choices.md) 开启额外视角后可接入右、后、左、顶、底五张参考图。
- [Wan InfiniteTalk](docs/choices.md) 切换到双人模式时，节点展开第二路音频和两张遮罩的输入端口。
- **文件 → 合并视频与音轨…** 可离线给视频换音轨，导出新的 MP4。支持保留原声作为第二轨、裁切或补静音。需要本机 FFmpeg 和 FFprobe。
- [拖动标签、右键批量关闭](docs/tab-interactions.md) · [数值框计算](docs/numbers.md) · [批量预览首尾跳转](docs/player-controls.md) · [Windows 播放设备自动切换](docs/device-output.md#跟随-windows-默认播放设备) · [RIFE 与 SesquiLSR 小模型实测](docs/recovery-live.md)

## 从图片和视频打开工作流

打开含工作流的 PNG 或 WebP 后，选择「文件 → 查看工作流原图」。图片按需从当前文件读取，在查看器中可缩放、平移、保存原文件，按 Esc 返回画布。这不会运行或上传图片。已另存为 JSON 时，也可用「文件 → 打开本地图片或音视频…」选择源图。仅看图时支持 PNG、JPEG 和 WebP，无需包含工作流。

静图查看器可用滚轮围绕鼠标位置缩放，左键或中键拖动平移，点击左右箭头切图，点击背景退出。也支持[复制图片](docs/job-gallery.md)或 Ctrl+C。只复制当前选中图的像素，保留原始尺寸，不包含工作流。切换图片或关闭查看器会取消仍在解码的复制请求。

在查看器里点[用作输入](docs/preview-input.md)，可以上传当前静态原图并新建 LoadImage，或替换单选的 LoadImage，保留连线。上传会把原文件连同内嵌元数据发送到菜单所示的后端，Ctrl+Z 只撤销画布修改。

查看 PNG 或 WebP 原图时，点击「打开工作流」可将这张图的画布恢复到新标签。试用 [PNG](examples/api/gradient.png) 和 [WebP](examples/api/gradient.webp) 两张只带执行图的样例。

拖入含工作流的 MP4、MOV、M4V、WebM 或 MKV 可以恢复画布。也可打开 [FLAC、MP3、Ogg、Opus 工作流音频](docs/audio-workflow.md)，在「文件 → 查看工作流原音频」中核对来源。读取视频中的工作流不依赖 FFmpeg，播放 WebM 和 MKV 需要 FFmpeg 与 FFprobe。只含执行图时需先连接后端或提供节点目录快照。选择「文件 → 查看工作流原视频」可播放来源文件。只想播放时，直接用「文件 → 打开本地图片或音视频…」。详见[从媒体和历史任务恢复工作流](docs/embedded.md)。

[SDXL 静物示例与嵌套工作流的实测结果](docs/progress.md)

查看器与遮罩的缩放、透明混合和笔刷轮廓由 CPU 分区处理。画面未变时可复用窗口已有像素，移动笔刷时只更新受影响的行。[性能与像素对照](docs/overlay.md)

## 清理缓存

选择 **文件 → 清理预览缓存… → 清理前端缓存**。需要导出的预览请先保存。清理会关闭所有标签的媒体预览，保留种子回执，释放前端临时原图、视频、任务缩略图及模型缩略图，保留文本、工作流、撤销记录和后端文件。运行或编辑遮罩期间不可清理。可见的输入图与侧栏会按需重新加载，解码线程结束后才会删除其持有的临时文件。此操作不会卸载后端模型。

## 升级旧节点

选择 **文件 → 升级旧节点…**，悬停「映射」核对后端规则，再逐个升级、按来源升级或跨图勾选。共享子图的所有实例同步更新，Ctrl+Z 可整批撤销。升级不会执行或保存工作流。[双图示例](examples/upgrades.json) · [升级说明与兼容范围](docs/upgrades.md)

## 试用循环节点

打开[逐项累加示例](examples/loop-sums.json)，连接支持 StartLoop、EndLoop 和 ComfyMathExpression 的后端，按 Ctrl+Enter。两个预览分别显示输入序列 2、5、8 和累计结果 2、7、15。该示例使用内置节点，无需模型。[三种循环模式和接线说明](docs/loop-sums.md)

## 检查并运行输出分支

点「分支 → 检查输出分支…」。窄窗口可从「文件」进入。列表按实例显示当前画布和子图中每个输出能否编译。可[跨实例勾选输出](docs/branches.md#组合不同实例的输出)，也可从失败项直接定位到出错的上游节点。打开检查窗口不会提交任务。[缺插件的双路示例与离线用法](docs/branches.md#先检查哪些输出能运行)

打开[双输出示例](examples/branches.json)，连接后端。点工具栏「分支」选择要运行的输出，或右键输出节点选「只运行选中的输出」。可同时选多个输出。窄窗口请用右键。Ctrl+Enter 仍然运行整图。

工作流没有可执行输出时，点击「运行」会列出可接预览的端口。可勾选多路，选「只接上预览」或「接上并运行」。也可从「分支 → 为多个端口接上预览…」进入。[四路示例](examples/preview-ports.json) · [操作与测试记录](docs/preview-ports.md)

只接单个端口时，右键来源节点，选「添加预览」和具体端口。新节点会自动接线并选中，按 Ctrl+Z 可一次撤销。添加预览本身不会运行。执行分支仍会把完整工作流放入历史元数据，也会执行必要的上游依赖。[使用说明、只读检查与原版对照](docs/branches.md)

## 采样预览

选中子图后，可以直接修改公开的参数。长列表支持搜索，只有一个多行文本参数的实例可在画布内输入。[缩放示例](examples/bindings.json) · [控件匹配与验证](docs/bindings.md)

在父画布选中子图，点「属性 → 子图预览」，可选择显示内部采样帧或最终图片。每个实例单独匹配来源，点击缩略图可打开对应批次。[双路示例](examples/exposed.json) · [嵌套预览、离线查看与实测](docs/exposed.md)

执行时，节点和所在的父实例会显示当前步骤的进度。底栏的[全图进度](docs/progress-reference.md)按缓存和后端明确报告的完成节点计数，悬停可查看完成数与总数。分支运行按实际提交的输出和上游计数。部分节点不报告完成，成功时可能未到 100%。底栏另显示当前节点的步数，并在收到足够的进度消息后估算当前节点的剩余时间。点底栏「定位执行节点」可进入对应实例，按 Esc 逐层返回。旧图二次打包后若预览丢失，可在「属性 → 子图预览」检查是否有「修复嵌套预览」。[定位、修复与测试说明](docs/progress.md)

启用 ComfyUI 的采样预览后，例如启动后端时带上 `--preview-method latent2rgb`，KSampler 节点会随进度刷新。解码后的预览到达时会[直接唤醒窗口](docs/inference.md#预览交付与窗口提交)，同一轮刷新可合并多张图。点击打开查看器，缩放和平移会随刷新保留。紧凑采样节点收到图片时才扩大显示区域，保存工作流时保留原尺寸。未开启预览时仍可查看执行进度和最终输出。

[模型在 GPU 上运行时的实测](docs/inference.md)包含窗口截图、显存采样、与原版的执行图和像素对照。该测试使用隔离的小型随机模型。

## 画布操作

| 操作 | 方法 |
| --- | --- |
| [工作流标签](docs/tabs.md) | Ctrl+N 新建，Ctrl+Tab 切到下一页，Ctrl+Shift+Tab 切到上一页，Ctrl+W 关闭。入队后可以切页，结果回到原标签 |
| [中键点击端口](docs/viewport.md#中键点击端口) | 在端口旁添加转接节点。点击输出保留原线，点击已接入的输入会替换原线。Ctrl+Z 一次撤销，拖动仍平移 |
| 平移、缩放、适应 | 默认拖空白平移、滚轮缩放。[标准模式](docs/viewport.md#画布导航)改为空白左拖框选、滚轮平移、Ctrl+滚轮缩放。两种模式都支持中键或空格拖动。触摸屏支持[双指平移和捏合](docs/pinch.md)，[重叠线头](docs/reroute-branches.md#触摸重叠线头)可从[端口](docs/port-layout.md)反向接线。英文句号 [适应选区](docs/viewport.md#适应选区与键盘缩放)，F 适应整图。Alt+= 放大，Alt+- 缩小，也可点击底栏倍率 |
| [画面设置](docs/viewport.md#画面设置) | Ctrl+, 打开设置，可搜索连线样式、滚轮速度、网格、小地图、松线操作、搜索添加后跟随光标等 25 项本地偏好。拖动到画布边缘会自动平移，速度设为 0 可关闭 |
| [快捷键速查与改键](docs/viewport.md#快捷键速查) | Ctrl+Shift+K 切换速查面板。点击「管理快捷键」或在设置中选择「快捷键」，可为 24 个命令添加、改键、覆盖冲突或恢复默认 |
| [手形工具](docs/viewport.md#手形工具) | H 切到手形，V 返回选择。拖动节点、分组或控件可平移画布。Ctrl 单击和拖框仍可选择，Delete 等键盘命令仍生效 |
| [子工作流蓝图](docs/blueprints.md) | 按 N 后点「蓝图」，可加载本机或账号蓝图，拖入画布或从端口搜索接线。选中子图后可导出或保存到当前账号 |
| [节点库](docs/node-library.md) | 按 N 浏览分类、搜索节点或同步账号收藏。右键星标选择文件夹，右键文件夹可改名、删除或设置图标和颜色。单击条目后在画布放置，也可直接拖入。按 M 切换模型库，W 切换工作流库 |
| [小地图](docs/minimap.md) | 按 Alt+Shift+M 或点底栏「小地图」。点按和拖动定位，滚轮缩放，左上角三个点调整显示选项。可打开[示例](examples/minimap.json)练习 |
| [多选、框选与拖动缩放](docs/clipboard.md#追加选区与拖动缩放) | Shift 或 Ctrl 单击切换成员，Ctrl 拖框，Ctrl+A 全选。按住 Shift 拖动可追加节点或分组，Ctrl+Shift 上下拖动缩放画布 |
| [对齐和均匀分布](docs/layout.md) | 选中多个节点，右击已选节点以它为基准，右击空白处以选区外沿为准。可以按水平或垂直方向均匀分布。用[练习图](examples/layout.json)试用 |
| [按内容调整尺寸](docs/layout.md#按内容调整尺寸) | 右击已选节点选「按内容调整节点尺寸」，或右击组标题选「分组贴合内容」。在「网格与微移」中调整分组边距 |
| 网格与微移 | 拖动时按住 Shift 松手吸附。右键「网格与微移」可调整间距、开启自动吸附、将所选节点向指定方向移动一格。对齐、分布和微移会移动固定节点，普通拖动会跳过它们 |
| [收藏常用参数](docs/parameter-favorites.md) | 点参数旁的星标，在「属性 → 收藏」中跨图编辑、搜索、拖动排序或定位。顺序随工作流保存 |
| 跨节点查找与编辑 | 「属性 → 已选」按选区顺序显示多选节点。「全部节点」按当前画布顺序显示。输入关键词展开匹配项，点击「定位」保留选区。[三段场景示例](docs/parameter-groups.md) |
| 查找当前节点的参数 | 「属性 → 查找参数」按名称、标签、类型或当前值筛选。搜索框内按 Esc 退出并保留节点选区。[示例与原版对照](docs/parameter-search.md) |
| [素材侧栏](docs/assets.md) | 在线画布按 A 打开「生成」和「导入」。按类型、日期或名称筛选，单击选择，双击或点「查看」打开。拖到空白处优先打开嵌入图，无图的生成素材会复制到后端 input。已有图片和视频加载器可直接引用服务确认的输出路径。撤销只还原画布 |
| 查找已有节点 | Ctrl+F 或文件菜单「定位节点」，支持中文标题、类型、图名、精确 #编号和多个关键词。↑ ↓ 选择，Enter 跳转，Esc 取消。无需连接后端 |
| [检查模型路径](docs/model-paths.md) | 「文件 → 检查模型路径」对照加载器当前可选的相对路径。勾选后批量替换，Ctrl+Z 整组撤销，可使用离线目录 |
| [运行错误定位](docs/failures.md) | 点击底栏「节点错误」进入对应实例并选中出错节点。悬停查看原因和受影响的输出。部分输出通过校验时仍可查看有效结果 |
| [节点兼容性](docs/missing.md) | 连接后端后按 Ctrl+Shift+F 或点底栏缺失或不兼容计数。按插件、状态和图名筛选，Enter 定位。红色标题只影响显示 |
| 添加节点 | 双击空白、右键菜单或工具栏「节点」。支持[错拼、别名、分类、类型和来源筛选](docs/picker.md#搜错字按名称查找和显示旧节点)，例如 `ksamplr` 和 `i:IMAGE o:MASK`。宽窗口可预览默认节点。按 Ctrl+, 搜索「跟随光标」可改为直接放置。普通执行节点需要后端目录 |
| [拖线添加节点](docs/picker.md) | 从输出或空输入拖到空白处，默认打开搜索框。↑ ↓ 选择，Enter 新建并接线，移动光标后左击放置。Esc 取消放置，移动旧线后要按 Ctrl+Z 恢复原线 |
| [动态分支](docs/picker.md#动态分支) | 搜索 `BranchNode` 添加分支。接入多路同类型输入后，从下拉框选择要使用的一路。断线会调整端口编号，请重新核对选择 |
| [松线菜单](docs/viewport.md#松线操作) | 先拉出线，再按住 Shift 在空白处松手。可按分类添加节点、添加分线点或转到搜索。按 Ctrl+, 搜索「松线」，可分别设置普通松线、Shift 松线和节点建议数量 |
| [便签与 Markdown](docs/notes.md) | 右击空白添加便签，离线可用。点击正文编辑，Esc 返回阅读。长便签内滚轮滚动正文 |
| 编辑 | 点控件行或提示词区，双击节点标题打开属性。拖[任意一角](docs/layout.md#四角调整尺寸)调整大小，按 Shift 吸附网格 |
| [边界框布局](docs/boxes.md) | 在节点中画框，放大编辑文字、配色与顺序。运行后自动载入背景，输入框未变时保留手动调整 |
| [动态提示词](docs/dynamic-prompts.md) | 在支持动态提示词的控件中用 {海边\|山间} 选择文本。导出 API 前可查看结果和重新抽取，画布保留模板 |
| [共用参数](docs/primitive.md) | 双击未连接控件左侧的输入圆点，提取 Primitive。将输出拖给更多同类控件，编辑一次同步更新，Ctrl+Z 撤销 |
| [画布下拉选项](docs/choices.md) | 点两侧箭头切换，点中间展开。长列表可搜索，上下键移动，回车选择。缺失模型保留原值 |
| [画布数值微调](docs/numbers.md) | 点数值行两侧箭头单步调整，左右拖动预览，松手确认，Esc 取消。单击中间精确输入。拖标题移动节点 |
| [拼接文本与正则替换](docs/port-layout.md#多行文本与动态控件) | 用[四节点示例](examples/text-layout.json)修改替换规则，Ctrl+Enter 查看结果。拖高节点可以同时扩大多个文本框 |
| [画布内编辑文本](docs/text.md) | 点提示词或多行文本区，Enter 换行，Esc 完成。框内滚轮滚动文本。缩得太小或字段被遮挡时打开参数窗口 |
| 调整权重 | 选中文字或把光标放到词内，Ctrl+↑ 增加 0.05，Ctrl+↓ 减少 0.05。回到 1 时去掉外层权重括号 |
| [连线显示](docs/link-modes.md) | 右击画布或点底栏缩放百分比，进入「连线显示」。可选曲线、斜折线、直角线，或临时隐藏主画布连线 |
| 连线 | 从输出或空输入拖到对端圆点、参数行或目标节点。落在节点上优先选空闲且类型相符的端口。橙环表示替换已有输入 |
| [框选多条连线](docs/link-modes.md#框选多条连线) | 按住 Ctrl 拖框划过线段，避开节点和分线圆点。松手后可隐藏或断开白色高亮线，Esc 取消，Ctrl+Z 一次撤销 |
| [创建音频试听副本](docs/audio-standard.md) | 将时间线的全部连续时段或选中段转换到新标签。可离线检查取帧和拼接，不自动提交。见[三段示例](examples/audio-standard.json) |
| [编辑音频时段](docs/timeline-recovery.md#编辑音频时段) | 在「属性」中拖动、增删、复制或拆分时段，编辑多行提示词。应用后可一次撤销。见[多行示例](examples/audio-blocks.json) |
| [单条连线标签](docs/link-modes.md#单独隐藏连线) | 右击靠近输入的一段，选择「隐藏此连线」。悬停标签查看路径，双击重命名，右击恢复。标签随工作流保存 |
| [移动连线](docs/relink.md) | 将已连接输入拖到另一个输入，或按住 Shift 从已有输出拖到新输出，批量更换上游。移动已有线到空白处时，**关闭搜索框会断开移动中的旧线**，Ctrl+Z 可恢复。[菜单与取消规则](docs/viewport.md#松线操作)。单击已连接输入可断线。启用[反向接线扩展](docs/viewport.md#反向接线扩展)后，可按住 Ctrl+Alt+Shift 拖已连接输入另选上游。此扩展默认关闭 |
| [悬空连线](docs/floating.md) | 从输出或空输入拖到空白处，在搜索框点「保留线头」或在上下文菜单点「添加分线点」。启用[Ctrl 留线头](docs/viewport.md#保留线头扩展)后，也可以先拉出线再按住 Ctrl 松开鼠标。此扩展默认关闭。默认模式先按 Ctrl 再从[端口](docs/port-drag.md)拖动会框选，标准模式可直接接线。拖动小圆环续接，大圆点移动线头，选中按 Delete 删除。详见[手柄与遮挡](docs/occlusion.md) |
| [旧版分线节点](docs/routes.md#旧版分线节点的类型联动) | 双击空白或从端口拖到空白处，搜索 Reroute 或「分线节点」。右键切换类型文字。更换上游会断开不兼容的支路，可一次撤销 |
| 分线点 | Alt 单击或拖动可见连线，也可右击选择「添加分线点」。拖动圆点调整走向，选中后按 Delete 删除，原连线保留 |
| [接通后的分线点](docs/reroute-branches.md) | 靠近圆点后，从左手柄拖到输出以更换经过该点的上游，从右手柄拖到输入以接出新支路。也可从节点输出或空闲输入拖到圆心。Ctrl+Z 一次撤销整组改线 |
| [删除中间节点](docs/clipboard.md#删除中间节点并接回上下游) | Delete、Backspace 或右键删除时，尝试将类型兼容的上下游直接相连。Ctrl+Z 可一次撤销。Ctrl+X 剪切不重接 |
| 选区和历史 | Ctrl+Z 撤销，Ctrl+Y 重做。保留同一画布中 ID 和类型一致的已选节点及选中顺序 |
| 多选分线点 | Shift 或 Ctrl 单击点与节点，或从空白处拖框。拖动选区中的点或节点一起移动。Ctrl+Shift+G 一同转为子图 |
| 新分支 | 按住 Shift 从圆点或曲线拖到输入端口，或拖到空白处搜索下游。已有输入将在确认接线时被替换。旧版 Reroute 胶囊可右击切换类型文字 |
| [配色](docs/colors.md) | 右击选中的节点或分组标题换色。多选节点可以同时更改，恢复默认色可撤销。可用[配色示例](examples/colors.json)练习 |
| [分组](docs/layout.md#拖动嵌套分组) | Ctrl+G 包围选区。拖标题移动整组，按下标题后再按 Ctrl 只移动外框。拖右下角调整边框，双击标题修改或解散 |
| 转换与展开 | Ctrl+Shift+E 或 Ctrl+Shift+G 将选区转为子图。Ctrl+Alt+G 展开选中的子图，解除外层禁用或旁路，内部各节点保留自身模式。[悬空线](examples/floating-instance.json)随节点迁移。[一对多输入](examples/floating-fanout.json)会拆成可分别接回的线头 |
| 子图导航 | 双击实例标题进入，按 Esc 或点「上一级」回到父图视口。底栏可以直接选择定义 |
| 子图端口 | 拖动边界卡片，拖线到「新增输入」或「新增输出」的加号。编辑共享定义会影响所有实例 |
| 编辑端口 | 右击边界卡片上的端口行，或点击子图底栏「端口」。可改显示名、上移、下移、断开内部连线或删除共享端口。关闭面板后用 Ctrl+Z 撤销 |
| 检查连线 | 「文件 → 检查并修复当前图连线」按连线表同步输出引用。可撤销，不会自动保存 |
| 固定位置 | 选中节点或单击分组标题后按 P。金色图钉表示已固定。节点仍可修改参数与连线 |
| 节点状态 | Alt+C 折叠或展开，Ctrl+B 旁路，Ctrl+M 禁用。点标题圆点只折叠当前节点。也可以右击选区选择操作 |
| [Alt 拖动复制](docs/clipboard.md#按住-alt-复制节点) | 按住 Alt 用左键拖动节点标题或端口，只复制指针下的节点。外部连线留在原图，Ctrl+Z 撤销整个手势 |
| [跨标签与原版复制](docs/clipboard.md) | Ctrl+C/X/V 复制、剪切和粘贴，Ctrl+Shift+V 保留可用的上游连接，Ctrl+D 偏移复制。按住 Ctrl 或 Shift 单击可[混选节点和分组](docs/clipboard.md#同时选择节点和分组)。Windows 支持与原版交换节点或[单独的分组框](docs/clipboard.md#单独复制分组框)。新粘贴的子图拥有独立定义。Ctrl+Z/Y 一次撤销或重做 |
| 运行与预览 | Ctrl+Enter 提交，Ctrl+Shift+Enter 优先排队。单击批量缩略图在节点内展开，再点图像或「查看预览」进入图库 |
| 中断本窗口任务 | Ctrl+Alt+Enter 只中断本窗口正在执行的唯一任务，需要后端支持按 ID 取消 |

打开[便签示例](examples/notes.json)可对照普通文本、标题、列表、表格、代码块和任务清单。点击网页链接会先显示目标地址。内嵌图片只显示替代文字。

打开[节点状态示例](examples/states.json)，按 Ctrl+Enter 生成渐变图。选中「反相」按 Ctrl+B，再选中「对照预览」按 Ctrl+M，重新运行可同时看到反相和水平镜像。混选时会统一设为目标模式，再按一次全部恢复正常。[查看快捷键、子图影响和原版对照](docs/states.md)。

打开[分线示例](examples/reroutes.json)可以试用新旧两种分线方式。复制相连节点时会带上选区内部的分线点。子图接口可以断开或删除带分线点的普通连线。打开[悬空示例](examples/floating.json)可练习两种方向的续接。路径引用异常时按直连显示，并在画布上提示。

### 试用子图

打开渐变示例，按住 Shift 依次点「羽化」和「遮罩合成」标题，按 **Ctrl+Shift+G**，双击新子图标题。将羽化节点的 `left` 端口拖到左侧「新增输入」的加号，将它的 MASK 输出拖到右侧「新增输出」。按 Esc 回到父图，在实例上把 `left` 设为 120。运行后可看到左侧渐变范围改变。按 **Ctrl+Alt+G** 展开后，这个值会写回内部节点。

![子图边界、提升到父图的羽化参数与额外的遮罩输出](docs/subgraph.png)

打开[画幅与文字示例](examples/boundary-fields.json)，可在同一子图实例中直接编辑多行文字、宽度和高度。[子图控件定位与测试](docs/ports.md)。

底栏 **子图** 会列出完整的实例编号、标题和预览状态。选择具体实例后，预览和分支运行按该实例定位。修改内部节点仍会影响共享同一定义的所有实例。按 Esc 逐层返回。[双实例示例](examples/instances.json) · [操作说明](docs/instances.md)

普通输入要先断开原连线才能新增为子图接口。已连线的基础控件在画布显示「来自上游」，属性面板保留断线后使用的默认值。可打开[带分线点的子图](examples/routed-subgraph.json)，选中子图后按 Ctrl+Alt+G，检查入线、内部线和出线的路径。转换规则见[跨图分线点迁移](docs/route-transfer.md)。[旧版代理控件](docs/proxy-widgets.md)可以转换为普通子图输入，支持编辑和展开。数组和对象可以在父图的「编辑 JSON…」中修改，点「应用 JSON」后生效。已支持固定值 PrimitiveNode 的直接控件代理。动态策略、含未知附加数据的边及拆开同名 SetNode/GetNode 仍有限制。转换失败会保留原图。查看[子图验证记录](docs/subgraph.md)。

## 模型库

点工具栏的「模型」或在加载节点的属性里点「在模型库中选择」。模型目录来自当前 ComfyUI 服务。搜索框支持多个关键词，能按名称、最近修改或大小排序。支持 LoRA、主模型、扩散模型、文本编码器、VAE、ControlNet、放大模型、视觉编码器和 ReCaVSR 视频放大模型。可用选项取决于后端目录和安装的节点。

- 单击卡片选中模型，拖到画布上创建指定类型的加载器。多个 CLIP 输入可在加载器下拉框里选择目标字段。
- 选中已有加载器后，点「应用到选中节点」替换参数。LoRA Manager 使用「追加 LoRA」。双击卡片会应用到选中的兼容节点，否则新建加载器。Ctrl+Z 撤销。
- 已提升到子图接口的模型参数需要从父图双击实例进入。选中内部加载器后再应用模型，只更新所进入的实例。
- LoRA 卡片显示「重名」时，先核对目录。Manager 可能按短名称取错文件，请改用原生加载器选择后端列出的完整相对路径。
- [外接 LoRA 栈](docs/lora-stack.md)支持从模型库向 Stacker 追加条目、合并多路栈和跨子图同步触发词。可在[示例](examples/lora-stack.json)中试用重复接线、分组及撤销。
- 「刷新」重新读取目录和节点声明。没有预览的模型仍可选择。权重留在后端，前端只读取目录、节点定义和缩略图。
- 命令行加 `--models` 直接展开模型库。首次加载默认打开 LoRA 分类。详见[验证记录](docs/models.md)。

![模型库、合成预览和两个实际输出](docs/model-library.png)

## 插件控件与执行图

- **批量读图、文本保存与调色** 单击带箭头的路径、文件名或标签模型参数可定位上游。WAS 文本保存的编号位数为 0 时会覆盖同名文件。运行前核对服务端路径。支持 ColorMatchV2、SesquiLSR 等常用控件的离线编辑。[示例与验证](docs/batch-io.md)。
- **图库与选图列表** 单击图库正文，编辑已保存的提示词、调整顺序、移除条目或添加文字。固定模式下点「打开图库选图…」可组合分级、按时间或起始页筛选、翻页、多选和预览提示词。时间范围和起始页可以单独保存。打开工作流不会访问外部图库。可选的[中英文标签补全](docs/board.md#中英文标签补全)默认关闭。启用后输入当前词、点击搜索或运行时，后端可能会访问外部站点。扩展版可[载入搜索条件并用本页替换抽取候选](docs/board.md#载入搜索条件与整页抽取)。随机版和固定版不兼容时在底栏提示。支持[从执行图恢复随机图库](docs/board.md#从执行图恢复随机图库)和离线转换已有列表。根画布按 Ctrl+Enter 可[仅为这批任务选定抽取页](docs/board.md#运行时临时抽取)，无需改写原列表。[只运行图库的部分输出](docs/board.md#只运行图库的部分输出)时只核对所选分支依赖的图库。若希望每次只从自选候选中抽取，可在属性点[启用列表抽取](docs/board.md#按种子从列表抽取)，画布会标出本次抽中的条目。根画布上可点「选图并转为固定版…」，核对列表后确认，Ctrl+Z 可还原随机参数。详见[图库示例与验证](docs/board.md)。
- **提示词助手与标签** 在画布中分别编辑自定义规则和用户提示词，已接线的字段由上游提供。服务或规则失效时标黄。支持 PixAI 阈值设置、排除标签及新旧版 TagCombiner 端口转换。[示例与验证](docs/assistant.md)使用测试服务及模型占位值，运行前按本地配置选择。正式的扩写和图片描述节点可能向所选服务发送文本或图片。
- **保存与通知** 核心保存节点、LoRA Manager 和 VHS 组合视频支持文件名前缀中的日期和节点参数。LoRA Manager 可选择 PNG、JPEG、WebP。SystemNotification 支持每次执行提示和仅队列清空时提示。见[保存示例与验证](docs/save.md)。
- **已有随机图库工作流** 可用[配对版图库](docs/gallery-pair.md)直接保留随机模式、数量、种子与筛选条件。空候选的站点查询需要在服务端单独启用。另见[导演分段拼接](docs/h3-manifest.md)和[空白文本草稿预览](docs/compat-copies.md)。
- **MiniMax H3 模型控件** [打开示例](examples/h3-controls.json)，在属性中检查 Sol-Attn 的层范围、Spectrum 的历史缓存位置和后端显存预留。加上 `--inspect 4` 可直接查看示例第 4 号节点。[控件说明和原版对照](docs/h3.md)。
- **MiniMax H3 分段导演台** [打开示例](examples/director.json)，单击分段时间条即可修改时长和提示词、拖动排序、选择运行片段。[源视频示例](examples/director-video.json)支持按帧切分与合并。[视频裁剪示例](examples/director-reel.json)可配合 `--director --preview examples/timing.mp4` 在 CPU 上逐帧查看、循环选中的片段、保留或删除选区。[多源示例](examples/director-multi.json)演示追加视频、跨素材播放和拖动排序。[自动分镜示例](examples/director-shots.json)可离线检测硬切，也可使用原版插件的后端分析。[首尾帧示例](examples/director-stills.json)可上传和交换首尾图片，支持仅设置尾帧。详见[七种模式和外部接线限制](docs/director.md)。
- **rgthree 种子** [示例](examples/rgseed.json)支持每次随机、生成固定值、恢复上次入队值和连续递增递减。可查看[控件与独立 SDXL 验证](docs/rgseed.md)。
- **MMAudio 旧版时间线** 现在能在接线和节点声明可核对时[直接读取帧率与现稿](docs/timeline-wired.md)。点击属性中的[查看帧率来源](docs/timeline-recovery.md#先核对帧率接线)检查上游。Windows 播放时按[声卡缓冲区的实际消费进度](docs/device-output.md)推进音视频时钟。
- **MMAudio** [六节点示例](examples/mmaudio.json)可离线切换精度和 16k / 44k，编辑正负提示词。示例未附带权重。标准采样器和定制时间线使用不同接口，详见[原版控件与执行图对照](docs/mmaudio.md)。
- **循环视频与音频时间线** [循环示例](examples/loop-video.json)可查看含末帧到首帧过渡的插帧结果。MiniMax H3 参考节点会保留同号视频与配音的对应关系。旧时间线若出现控件错位，可在属性中[比较两份稿件并恢复正文](docs/timeline-recovery.md)。未选的稿件会保存为普通便签。详见[说明与验证边界](docs/loop-video.md)。
- **遮罩切换和提示词** 打开 [Impact 示例](examples/impact.json)切换整幅遮罩和矩形选区，或用 [WeiLin 示例](examples/weilin.json)编辑两段提示词。详见[接线、标签和原版重存限制](docs/impact.md)。
- **视频插帧和放大** [RIFE 示例](examples/rife.json)可在画布中查看两帧之间插入的三帧。[ReCaVSR 示例](examples/recavsr.json)展示模型、视频和帧率接线。节点底部会提示空输出、互斥输入及解码器要求。见[模型要求和验证范围](docs/video-sr.md)。
- **缺少插件时编辑已有节点** [示例](examples/saved-controls.json)展示合并清单、系统提示词和自定义提示词。支持 12 种已核对的控件布局，具名字段排序后也能按位置同步。[支持范围和测试](docs/saved-controls.md)。
- **MossJSONPage** 可在[离线示例](examples/json-page.json)中点击 JSON 正文编辑。解析失败时标题提示行号，保存和撤销保留原始文本。选中[分镜示例](examples/storyboard.json)的节点，在参数面板打开[分镜编辑](docs/json-page.md#分镜编辑)，可新增、复制和删除分镜，调整对白顺序，给角色改名并同步出场名单和说话人引用。应用后可一次撤销。旧稿带页码、标题或备注时，可先[逐格核对附注并创建执行副本](docs/json-page.md#核对附注并创建执行副本)，原标签保留。缺少插件时，可[创建原生分镜副本](docs/json-page.md#创建原生分镜副本)，核对 Rust 生成的整页提示词和固定参数，在新标签里继续工作。
- **图像对比和 MOSS 合并预设** 在 ImageCompare 节点拖动分隔线并切换两侧批次。在 MOSS 节点查看每层的 SFT 权重，切换到 Custom 可编辑 51 个系数。支持 V3 动态输入的自动增减和重新编号。见[示例与验证](docs/moss.md)。
- **DaSiWa 状态开关** 单击未接线的布尔值即可切换。支持按条件禁用、旁路、开关级联及子图提升。若外层开关或 LoRA 参数类型错位，可在属性面板检查并选择「按内部值修复」。见[示例与验证](docs/status-switch.md)。

- **RTX 视频超分和 Easy Use 种子** 打开[控件示例](examples/controls.json)即可离线编辑倍数、目标宽高和质量。已连接并识别 Easy Use 时，「随机种子并运行一次」会提交整份工作流一次，忽略工具栏的批次数。离线按钮只修改种子。见[版本、保护规则与测试](docs/controls.md)。
- **KJNodes 动态输入** 支持 8 种多输入节点。修改 `inputcount` 后点「更新输入端口」，Ctrl+Z 可恢复被删除的插槽及连线。打开[三色批量示例](examples/multi.json)即可离线检查和编辑。运行需要已安装对应 KJNodes 的后端。详见[插件版本、测试与过渡帧限制](docs/kj.md)。

- **LoRA Manager** 载入已有的 Lora Loader 节点后，点 LoRA 行左侧的圆点切换启用状态。拖动行名调模型权重，拖动表头成比例调节整组，拖动六点手柄改变加载顺序。表头圆点可[启用或关闭全部条目](docs/lora-stack.md#拖动排序与批量开关)。点蓝色箭头调模型权重，点 **C** 展开独立 CLIP 控件，再点一次让 CLIP 跟随模型。点行名或打开属性可以增删和排序。在标签框输入模型名，用 ↑ ↓ 和 Tab [自动补全](docs/lora-completion.md)，或粘贴 `<lora:名称:0.75:0.5>`，点「应用标签」同步列表。连接后可开启[插件搜索和推荐权重](docs/lora-online.md)，默认使用本地目录。将 trigger_words 输出连接到 TriggerWord Toggle 后点「同步」，可从 LoRA Manager 读取触发词。点画布上的词组切换启用状态，点词组右端按钮编辑子项。开启 `allow_strength_adjustment` 后在词上滚动即可[调整强度](docs/lora-stack.md#触发词与分组)。模型库中的「修改 LoRA 时联动」默认关闭，开启后只在本次连接内生效。支持直连、Reroute 和跨子图同步。共享触发词节点的各个启用实例必须使用相同的 LoRA 列表和顺序。外接文本、模型列表或 LoRA 栈需要在执行时解析。
- **Easy Use 与 ShowText** [多段提示词示例](examples/prompts.json)需要后端提供 easy promptList 和 ShowText|pysssss。五个文本区可分别在画布上编辑，[缩放时的预览和编辑](docs/zoom-fonts.md)共用同一字号规则。两个列表串联后按原顺序输出十行文字。输出节点的缓存只读。
- **子图** [无模型子图示例](examples/subgraph.json)在外部设置宽度、旁路反相节点，并在内部缩放。运行应得到 384×256 的纯色预览，种子在排队后递增一次。

![两组提示词和实际返回的十行结果](docs/prompts.png)

连接后端后，用 Ctrl+O 打开 [API 渐变样例](examples/api/gradient.json)，也可以把 API JSON 拖进窗口或直接粘贴到画布。打开文件会新建未保存的标签页，粘贴会插入当前画布并支持一次撤销。详见[从 API JSON 恢复画布](docs/api-import.md)。

读取在线或离线节点目录后，打开「文件 → [导出 API 格式](docs/api-draft.md)…」可查看节点清单，复制完整 JSON 或保存为新文件。支持无输出的草稿。命令行也可使用本地节点目录快照。加上 `--check` 时仍要求至少一个启用的输出。文件含提示词、输入文件名及节点参数，分享前请检查内容。API 格式缺少可编辑画布的布局信息。

```powershell
.\target\release\Better-CUI.exe examples\subgraph.json --export-api target\subgraph.api.json --server http://127.0.0.1:8188
```

## 遮罩编辑

在 LoadImage 节点上点「编辑遮罩」，也可以右键打开。节点属性里的「从本地图片绘制遮罩」支持离线编辑。连接后端后，当前画布前八个 LoadImage 节点可自动预览目录中已有的图片。

![图层缩略图与彩绘星群，红色区域为遮罩预览](docs/paint.png)

| 操作 | 方法 |
| --- | --- |
| 切换图层 | B 编辑遮罩，P 编辑彩绘。左侧缩略图可以切换当前层，复选框只控制可见性。原图不接受笔刷，旋转和翻转作用于全部图层 |
| 彩绘取色 | P 后点色块或调整 RGB 数值。Alt 单击取色，忽略遮罩预览颜色。清空彩绘可撤销 |
| 画笔和橡皮 | E 擦除当前层，B 或 P 选回画笔。左键拖动，右键临时擦除。`[` 和 `]` 调节半径，左侧可调整硬度、强度 |
| 压感 | 默认开启「笔压控制半径和强度」。笔压由设备提供，鼠标沿用滑块值 |
| 整图变换 | R 右转 90°，Shift+R 左转 90°，H 水平翻转，V 垂直翻转。导出和应用保留新方向，Ctrl+Z 可撤销 |
| 填充或按色选区 | G 按现有遮罩值填充，W 按原图 RGB 选取。容差对照点击像素。默认只选连通区域，右键减选 |
| 视图 | M 切换叠加和黑白，左侧可看原图或选择红、黑、白、反色叠加。滚轮缩放，中键或空格拖动，F 适应，100% 对应物理像素 |
| 修改记录 | Ctrl+Z、Ctrl+Y 或 Ctrl+Shift+Z。编辑器内的笔画和画布的修改分别撤销 |
| 导出 | 「导出 PNG」将彩绘和原图合并保存到本地。选中区域写入透明通道，黑白视图的白色对应完全透明。导出不改节点 |
| 应用 | Ctrl+S 上传到当前后端。纯遮罩上传一张 PNG，有彩绘时上传四张 PNG，成功后更新节点，原文件保留。回画布后再次 Ctrl+S 才保存工作流 |

隐藏图层不影响保存。应用彩绘会上传带遮罩的原图、独立彩绘、彩绘合成图和最终透明图。透明区域的原始 RGB 仍可读取，**遮罩和涂色都不能用于隐私打码**。失败时节点保持原值，已上传的辅助文件可能留在后端。详见[分层文件、原版互通与测量](docs/paint.md)。

[遮罩示例](examples/mask.json)把 LoadImage 的两个输出分别连到 RGB 和遮罩预览。可直接运行下列任一命令。未应用时不会向后端发送本地图片。应用后按 Ctrl+Enter 运行示例，无需模型。

```powershell
.\target\release\Better-CUI.exe --mask-demo
.\target\release\Better-CUI.exe --mask "D:\Pictures\input.png"
```

遮罩编辑按静态图片处理，支持 PNG、JPEG、WebP。输入最多 64 MiB、单边 16,384 像素、总计 25,165,824 像素。输出为 8 位 RGBA PNG，保留透明区的 RGB，不保留源文件元数据或动画帧。撤销按 64×64 像素图块保存，最多 80 步，像素数据预算 64 MiB，单次操作超出时仍保留最后一步。

## 连续提交和恢复历史

在「运行」左边拖动或输入次数，再按 Ctrl+Enter。每次运行保存一份工作流快照，服务确认排队后才推进种子。后续编辑不会改写这批请求。单个窗口最多跟踪 16 项，每项独立接收预览。

- **优先排队** 按住 Shift 点「运行」或按 Ctrl+Shift+Enter。不会中断正在执行的任务。整批逐项插入队首，所以同批多项都在等待时，后提交的先执行。松开 Shift 后下一批仍按普通方式提交。
- 打开「任务」查看当前后端上的排队、执行、耗时、历史缩略图和输出数量。关闭面板后停止刷新列表，继续跟踪本窗口已提交的任务。
- 切换到「执行队列」查看后端实际调度顺序。历史支持筛选已完成、失败、已取消，按创建时间或执行耗时升降序查看。列表排序不会修改服务器队列。详见[排队和预览顺序](docs/priority.md)。
- 在任务列表勾选「仅当前工作流」可按当前图的 ID 筛选。点击任务短编号可展开详情，复制完整编号或错误摘要。[任务详情与筛选](docs/backend-history.md#当前工作流与任务详情)
- 本机后端安装[等待任务调序扩展](docs/queue-move.md)后，在「任务 → 执行队列」点本窗口等待项的「移动」，可以置顶、置底或指定跨页位置。移动保留原任务编号。
- 「停止追加」只停止尚未发出的请求。对已排队的任务，可逐项点「取消」，也可在「执行队列」勾选本页任务后[批量取消](docs/priority.md#批量取消)。该操作仅适用于本窗口仍在跟踪的 ID，需要服务支持按 ID 取消。没有全局中断回退。
- [单击任务缩略图、「预览」或「文本」](docs/job-gallery.md)可直接查看这次任务的图片、音视频和文本，用左右键跨输出节点切换，按 Esc 返回任务列表。长文本可分页阅读、复制全文或保存。当前画布保持不变。
- 在「任务 → 管理历史…」勾选已结束的任务，点「删除所选」并核对 ID。「清空全部历史」会影响整个后端，包括其他客户端、其他页及筛选外的任务。两种操作都要再次确认，均不删除输出文件。[操作范围和保护措施](docs/backend-history.md#管理历史)
- 历史条目点「打开」会在新标签中读回画布和可用的图片、音视频及文本，不触发推理。未附画布时尝试用任务的 API 节点表重建画布。恢复结果没有绑定原路径，Ctrl+S 会要求选择保存位置。后端已清理的输出无法重新下载。
- 当前接口每页 20 条。旧服务在任务列表返回 404 时改读队列和最近 20 条历史。切换后端需等本窗口任务全部结束。关闭程序不会取消已排队的计算。

![四图示例与任务面板](docs/jobs.png)

## 查看输出

运行 [四图示例](examples/batch.json) 后，[输出节点](docs/batch.png)显示原图、反相、镜像和镜像反相。单张预览下方默认显示图片宽高，可在工具栏的缩放百分比菜单中关闭。单击缩略图进入[节点内单图预览](docs/batch-grid.md)，左右键循环切换，Esc 回到网格。再点展开的图像进入查看器，滚轮围绕光标缩放，拖动平移，双击复位，Esc 返回。顶部下拉框可切换输出节点，底部缩略图条可以横向滚动。查看器内 Ctrl+S 保存当前原图，返回画布后 Ctrl+S 保存工作流。

![四图批次的 CPU 查看器](docs/gallery.png)

### 按原始像素查看细节

点静态图片上方的「1:1」或按数字键 `1`。一个图片像素对应一个屏幕物理像素，即使 Windows 显示缩放设为 150% 也是如此。拖动检查画面边缘，滚轮以光标位置为中心继续缩放。点「适应」或双击图片复位。采样过程中只能看到后端传来的预览分辨率，最终图片返回后可查看成图细节。

普通查看器按最长边 4096 像素解码。更大的图片在请求实际像素时才载入全尺寸，加载完成前仍显示临时预览。单张全尺寸 RGBA 缓冲上限为 256 MiB，切回适应、换图或关闭查看器会释放额外的大图缓冲。原文件仍可无损保存。

```powershell
.\target\release\Better-CUI.exe --preview .\output.png --viewer --actual-size
```

[查看 1024×1024 SDXL 图片的实际像素截图](docs/sdxl-pixels.png) · [复核显示区域与出图的逐像素对比](docs/sdxl-pixels-test.txt)

PreviewAny 等节点返回的文本可以在画布查看。双击输出节点标题或点「文本输出」查看全文，支持选择与复制。图片、文本和进度状态不写入工作流的输入值。

## 音频与视频

[剪辑和裁剪示例](examples/video-edit.json)只生成临时预览。点击 VideoTrim 的「剪辑」行可按帧选择起止位置，点击 VideoCrop 的「裁剪」行可在原片上拖动选框。支持直接填写参数、预览、还原和撤销。没有完整参考画面时，可点「生成原片预览…」，确认后只运行当前分支一次。上游可能执行模型或写入文件。见[操作说明与验证](docs/video-edit.md)。

打开[视频示例](examples/video.json)并运行，后端会用四张渐变图生成 MP4。将鼠标停在[输出节点](docs/video-canvas.png)的缩略图上可静音预览已缓存的 H.264、GIF 和动态 WebP，移开即停止。点击缩略图进入查看器。示例会在后端输出目录的 Better-CUI 子目录中创建文件。

安装 VideoHelperSuite 后，可运行[四帧视频合成示例](examples/vhs.json)。连接后端后，在 Video Combine 节点切换 format，编码选项会随格式更新。结果默认写入后端临时目录。详见[真实插件测试、画面与测量记录](docs/vhs.md)。

![CPU 视频查看器](docs/video.png)

手机拍摄的 H.264 MP4 如果用轨道矩阵记录方向，Rust 会在 CPU 上按显示方向绘制封面、悬停预览、播放器和分镜扫描画面。支持 90°、180°、270° 和正交镜像，保存原文件时保留原始视频流和方向信息。[竖屏预览与全片测试](docs/portrait.md)

| 操作 | 方法 |
| --- | --- |
| 打开本地媒体 | 「文件 → 打开本地图片或音视频…」。拖入 PNG 时优先按工作流打开。只预览时不上传 |
| 使用后端输入 | LoadVideo、LoadAudio、VHS_LoadVideo 节点的「上传文件」会发送至当前后端。「播放预览」按需读取已选文件 |
| 播放中切轨和调速 | Windows 内置解码时可[复用当前输出设备](docs/device-output.md)，短时间拖动可直接接续，暂停和静音时释放设备 |
| 播放 | 空格暂停或继续，默认循环、静音。带音轨时点「开启声音」或调整到正音量可启用系统默认输出设备 |
| [音量和速度](docs/player-controls.md) | 点击播放条的倍速按钮，选择 0.5×、1× 或 2×。可调 0 至 10 档音量，双轨视频可在同一菜单切换新声音和原声 |
| 定位 | 拖动进度条可预览内置 H.264、GIF 和 WebP 的目标帧。内置 H.264 支持[来回查看邻帧](docs/player-controls.md#拖动中查看画面)，暂停松手后停在所选位置。视频用按钮或英文逗号、句号逐帧查看。带帧表的视频在解码延迟时从[当前画面](docs/long-playback.md)单步，连续按键可累加。左右键切换图库作品。音频可点波形跳转 |
| 导出 | Ctrl+S 保存缓存的原文件，保留实际格式。Esc 返回画布 |

```powershell
# 只在当前 PowerShell 会话限定为进程内解码，便于核对前端显存
$env:BETTER_CUI_INTERNAL_ONLY = '1'
.\target\release\Better-CUI.exe --preview "D:\Clips\input.mp4" --viewer

# 只提交内置视频示例，需要带 CreateVideo 和 SaveVideo 的 ComfyUI 后端
.\target\release\Better-CUI.exe --video-smoke --viewer --server http://127.0.0.1:8188
```

- 常见固定和变帧率 H.264 MP4 由 Rust 解析容器、按显示时间逐帧调度并合成画面，进程内使用 OpenH264 软件解码。Windows x64 下符合条件的 4K 长视频会优先使用[系统 CPU 解码](docs/windows-playback.md)，可用 `BETTER_CUI_OPENH264_ONLY=1` 停用这条路径。单声道或双声道 AAC-LC 通过 Symphonia 解码，支持前导静音和剪辑起点。可用[变帧率样片](examples/timing.mp4)核对[定位和音画时序](docs/timing.md)。WAV、FLAC 等音频优先使用 Symphonia。一般音视频文件最多 1 GiB，时长上限 24 小时，视频查看器长边最多 1920 像素。
- 默认允许其他格式回退到 FFmpeg 软件解码。将 `ffmpeg` 和 `ffprobe` 放到 PATH，或用 `BETTER_CUI_FFMPEG_DIR` 指定两者所在目录。常见 WebM 和 MKV 短片按[实际显示时间](docs/timing.md#webm-和-mkv-逐帧定位)播放和逐帧定位。没有完整可用时间表的外部视频仍按平均帧率采样。[VP9 静音播放复测](docs/timing.md)中，FFmpeg 播放子进程的有效样本均为 0 B。另见[探测和首帧进程独立测量](docs/embedded.md#视频探测和首帧显存)。[Opus 音频管道](docs/timing.md#音频子进程测量)单独检查波形、播放和跳转。采样间隙、其他编码和声卡设备仍有测量空白。设置 `BETTER_CUI_INTERNAL_ONLY=1` 后，无法在进程内解码的媒体会显示错误。清除此变量可恢复兼容模式。
- GIF 与动态 WebP 通过 Rust image 在进程内解码。定位及前后逐帧使用各帧的起始时间。GIF 和 WebP 单个文件上限 64 MiB，动图的尺寸、时长和累计像素限制见[动图说明](docs/vhs.md)。
- 读取后端的 images、gifs、videos、audio 结果，按路径去重。已用隔离后端验证 SaveVideo 动态编码选项、LoadVideo 上传回读与 LoadAudio → PreviewAudio。真实 VideoHelperSuite 测试已覆盖上传、读取帧率、重新合成和预览。

## 检查与复测

```powershell
# 打开子图定义并显示端口编辑器，序号从 0 开始
cargo run --release -- examples/subgraph.json --subgraph 0 --ports

# 单个工作流离屏绘制，输出文件必须尚不存在
cargo run --release -- examples/gradient.json --render target/sample.png

# 仅读取服务端节点目录，在本地检查执行图
cargo run --release -- examples/gradient.json --check

# 打开缺失节点面板，仅用合成图演示，示例中的四个类型故意未注册
cargo run --release -- scripts/compat/missing.json --missing

# 使用已保存的 /object_info JSON 离线编辑，第二份 API 图在新标签打开
cargo run --release -- examples/gradient.json --catalog target/object_info.json --tab examples/api/gradient.png

# 使用同一快照离线检查
cargo run --release -- examples/gradient.json --check --catalog target/object_info.json

# 只读检查指定目录顶层的 JSON，回读校验使用系统临时目录
cargo run --release -- --audit "D:\ComfyUI\user\default\workflows"

# 按同一份节点目录分别统计整图、可导出草稿和单个输出分支。不会提交任务
cargo run --release -- --audit "D:\ComfyUI\user\default\workflows" --check --catalog target/object_info.json

# 用同一个窗口测量目录下所有主图和子图。仅本机显示，需 Windows。每张 7 秒
.\scripts\profile-workflows.ps1 -WorkflowDir "D:\ComfyUI\user\default\workflows" -Verbose | Sort-Object Fps

# 离线复核随附的逐帧采样汇总，按窗口帧间隔 P95 排序
.\scripts\profile-workflows.ps1 -Log docs\motion-window.txt -Stages |
    Sort-Object P95ms -Descending |
    Format-Table File,Scope,UiP95ms,TessellateP95ms,RasterP95ms,PresentP95ms,P95ms

# 对照发布版光栅器和当前版本，检查分行接缝、字体、缩放、透明预览和窗口颜色
cargo test --release --locked native::checks

# 比较同一目录的旧背景完整绘制和当前绘制，按阶段打印耗时。只读取 JSON
$previousTrace = $env:BETTER_CUI_WORKFLOW_TRACE
try {
    $env:BETTER_CUI_WORKFLOW_TRACE = "D:\ComfyUI\user\default\workflows"
    cargo test --release --locked --features metrics retained_workflow_window_trace -- --test-threads=1 --nocapture
} finally {
    $env:BETTER_CUI_WORKFLOW_TRACE = $previousTrace
}

# 带两个外部线头的内置子图，每轮展开、撤销、重做和再次撤销，检查端口与显存
cargo run --release --locked --features metrics -- --unpack-probe
cargo run --release --locked --features metrics -- --fanout-probe

# 在合成画布上反复输入并调权，报告复用帧、重绘行数和显存
cargo run --release --locked --features metrics -- --text-probe

# Windows 诊断版在窗口内连续平移缩放 12 秒并逐帧报告显存
cargo run --release --features metrics -- --probe

# 用隐藏窗口平移缩放半透明预览节点，只使用内存中的合成纹理
cargo run --release --locked --features metrics -- --preview-probe-hidden

# Windows 可见窗口，12 秒内抽检 6 帧客户区 RGB。读数说明见 docs/desktop-preview.md。
cargo run --release --locked --features metrics -- --preview-probe-visible

# 在同一进程内对照旧算法与优化版，检查裁剪、透明度、4K 缩放及播放线
cargo test --release --locked --features metrics blit:: -- --test-threads=1 --nocapture

# 半透明测试图的原生窗口计量，图像只在本机打开
cargo run --release --locked --features metrics -- --preview examples/alpha-check.png --viewer --probe

# 离线遮罩测试，连续绘制、擦除、缩放及平移
cargo run --release --features metrics -- --mask-demo --probe

# 如已启动隔离测试后端，额外执行示例并测包含预览的窗口
cargo run --release --features metrics -- --probe --smoke --server http://127.0.0.1:18189

# 在四图查看器中切图、平移、缩放，并测量显存
cargo run --release --features metrics -- --batch-smoke --viewer --probe --server http://127.0.0.1:18189

# 仅读取队列和历史，在启动时展开任务面板
cargo run --release -- --jobs --server http://127.0.0.1:8188

# 计量期间向隔离后端提交三次内置四图示例，检查结果和历史缩略图
cargo run --release --features metrics -- --queue-probe --server http://127.0.0.1:18189

# 合成画布压测，不访问后端
cargo run --release --features metrics -- --stress 1000
cargo run --release --features metrics -- --stress 1000 --crossings
# 跨多行的长线，隐藏窗口平移缩放并采集进程显存。含小地图对照见 docs/viewport.md
cargo run --release --features metrics -- --stress 1000 --long-crossings --hidden

# 导出同一套合成图或离屏画面供其他渲染器对照，指定新文件名
cargo run --release -- --stress 1000 --crossings --stress-json crossed.json
cargo run --release -- --stress 1000 --crossings --render crossed.png

# 脚本默认运行离线测试。TestServer 需支持按 ID 取消，会上传合成图片与音视频，提交和取消示例任务
.\scripts\verify.ps1
.\scripts\verify.ps1 -TestServer http://127.0.0.1:18189 -Measure -Stress

# 单独测量普通发行版的静止和运动占用，使用合成图，不发网络请求
.\scripts\profile-window.ps1
```

`--audit` 加 `--check` 会报告本地编译成功数和目录缺失的类型，并在内存副本中检查模型替换和子图编辑。详见[目录快照、缺失节点分类和复测](docs/missing.md)。批量检查的 PASS 只表示文件回读和绘制通过。单文件 `--check` 的编译错误会返回非零退出码。模型文件、权重、插件运行条件仍需由原后端验证。

## 当前范围

- 已覆盖常见 v0.4 工作流、v1 对象连线和现有子图。支持常规控件、旁路、Reroute、PrimitiveNode 和同一画布内的 SetNode/GetNode。保留未编辑的扩展字段。
- 还没有完整复刻原版界面。浏览器插件的 JavaScript 和 DOM 不会在客户端执行。动态端口、特殊序列化控件、插件自定义媒体控件、数位笔实机适配、远程后端的等待任务调序仍需补齐。共享子图可从[底栏选择具体实例](docs/instances.md)查看预览和运行分支。「仅编辑定义」不绑定实例。
- 每个输出节点保留当前批次，[节点预览](docs/batch-grid.md)和图库均可浏览整个批次。后端静态输出在临时目录缓存原文件，替换批次、关闭文档或正常退出时释放。图片查看器显示最长边至多 4096 像素，保存原图不重新编码。单张静态图片下载上限 64 MiB，解码受尺寸和内存限制。任务列表只取静态代表图，单张缩略图的来源下载上限 8 MiB，以最长边 160 像素缓存。点击后按需载入原件。
- 本机主要验证 Windows x64。中文默认回退至微软雅黑，可用环境变量 `BETTER_CUI_FONT` 指定本机字体文件。

详见[平移缩放的分阶段计时和高 DPI 网点](docs/motion.md)、[窗口局部重绘与像素对照](docs/rows.md)、[提示词与中文编辑](docs/text.md)、[CPU 并行光栅化与逐像素对照](docs/raster.md)、[本机工作流逐图测量](docs/workflows.md)、[CPU 缩放与合成实测](docs/blit.md)、[分线点实测](docs/routes.md)、[子图端口与原版对照](docs/ports.md)、[大图性能与原版前端对照](docs/viewport.md)、[验收记录与后续目标](docs/validation.md)。格式和接口参照 [ComfyUI 工作流规范](https://docs.comfy.org/specs/workflow_json)、[服务端路由](https://docs.comfy.org/development/comfyui-server/comms_routes)和[官方 WebSocket 示例](https://github.com/Comfy-Org/ComfyUI/blob/v0.45.0/script_examples/websockets_api_example.py)。

## 许可证

Better-CUI 自有代码采用 [GNU 通用公共许可证第 3 版](LICENSE)（SPDX 标识为 `GPL-3.0-only`）。第三方代码保留上游许可，来源和修改说明见[第三方声明](THIRD_PARTY.md)。
