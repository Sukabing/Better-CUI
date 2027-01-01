# 旧工作流的兼容副本与本地混流

VHS 输出的 H.264 预览如果在最后一帧提前静音，可以使用[可选的 VHS 逐采样点混流](vhs-exact.md)并保留原工作流。

## 保留原图，逐份检查

当旧版音频时间线的帧率输入具备[可验证的上游接线](timeline-wired.md)时，主图可保留两份稿件直接编译。需要整理参数或改用旧稿时，仍可手动[比较和恢复](timeline-recovery.md)。

[逐分支报告](direct-matrix.md)列出了直接运行的限制、重建副本对照和新标签的提交验证。

新版离线快照可补齐 [H3 的四类旁路节点声明](h3-missing.md)，属性面板会提示未验证插件和来源冲突。图库副本可分开验证[预览、保存和通知回执](board-finish.md)。离线编译不会确认模型、GPU 内核或在线插件已安装。

读取后端节点目录或[离线快照](missing.md)，打开工作流，选择 **文件 → 创建兼容副本…**。确认列表后点击 **在新标签创建副本**。原标签、文件、撤销历史都保留。新标签还未保存，也没有排队。检查下表中的差异，再另存或运行。仅有输出索引过期时，会先交叉核对所有边和目标输入，再从边表重建索引。

### 从原件发起运行

连接后端后，在根画布按 **Ctrl+Enter** 运行一次整图。若本地编译失败且能生成有效副本，窗口会显示要执行的输出节点、接线及参数变更。没有可用方案的无输出图仍可手动选择预览端口。局部执行和多次批量任务不会被替换为一次整图。

- **关闭** 会放弃方案。**在新标签创建副本** 只打开未保存的副本，可继续填写参数。
- **在新标签运行一次** 会重新读取后端目录，复核原图推导的方案、新标签执行图及用到的插件模块名。复核失败会留下新标签供检查。通过后提交一次完整副本，保存、通知、文件输出等节点也会运行。用 **Ctrl+Shift+Enter** 发起的单次任务保留队首优先级。离线目录下没有运行按钮。
- 图库优先打开临时抽取窗口。满足下表条件时，点击 **核对上次文字…** 可放弃抽取并查看固定文字方案，仍要单独确认运行。取消、搜索失败均不会改用旧文字。

![文本开关的接线方案与副本确认按钮](compat-text.png)

| 旧图 | 副本处理 | 运行前要核对 |
| --- | --- | --- |
| H3 分段拼接 | 使用兼容包时关闭删源，保留原连线 | [分段导出](segments.md)可按本次导演报告的编号拼接。其它来源请核对[支持的 VHS 输出或显式清单](h3-manifest.md)。确认片段和输出目录均位于测试后端的输出根目录内 |
| MMAudio 时间线 | 保留接线帧率和时间线正文。备用帧率填 24，种子模式固定。另一稿留作便签 | [模型与混流](mmaudio-mux.md)需要标准 MMAudio 插件、模型与输入原片。分享前检查便签。想只试听可用[标准节点副本](audio-standard.md) |
| MossJSONPage | 保留原始 JSON、端口与下游，使用[分镜文字模板](story-page.md) | 检查输出提示词、种子、画幅。原插件的版式算法未核对 |
| 空图库 | 仅在图片输出未使用、一次抽一项、直接下游有唯一有效的 ShowText 记录时，允许把文字冻结成固定提示词 | 核对弹窗里的完整文字。它可能已经过期。希望重新抽取时请在原图使用[按条件抽取并运行](board.md)，该操作可访问配置的图库服务 |
| 两个独立文本框和一个开关 | 按画布从上到下接到 text1、text2，保留原选项，追加 PreviewAny | 填写空白文本，核对开关选中的内容。两框同高、已有未知连线等情况需手动处理 |

### 可选后端节点

仅在缺少相应节点时，把 [better_cui_compat](../integrations/better_cui_compat/) 整个目录复制到独立 ComfyUI 环境的 `custom_nodes/zz_better_cui_compat`，重启并刷新节点目录。已有同名类会被跳过。以服务实际返回的 `/object_info` 为准，类别 `Better-CUI/compat` 标识本包。该包只包含 H3ConcatManifest、MMAudioTimelineSampler、MMAudioMuxToSource、MossJSONPage 四项。其他插件、权重和输入文件仍需单独准备。桌面程序只在 CPU 上绘图，后端可使用 GPU。

### 离线试用

在仓库根目录执行下列命令。第一条打开确认界面，第二条直接写入新的 JSON，第三条只导出执行图。指定输出路径前请确认文件不存在。示例目录只供这份文本示例使用。

~~~powershell
$exe = ".\target\release\Better-CUI.exe"
$info = "scripts/compat/compat-text-catalog.json"
& $exe --compat-copy examples/compat-text.json --catalog $info
& $exe --compat-copy examples/compat-text.json --catalog $info --write-copy target/switch-copy.json
& $exe target/switch-copy.json --catalog $info --export-api target/switch-api.json
~~~

对本地目录使用 `--audit DIR --check --catalog object_info.json`。其中 `compiled` 仅统计原图，`original_or_copy` 还包括能建立并编译副本的文件。巡检不会生成副本或发送任务。编译成功说明本地节点声明、参数和连线能组成执行图，不能证明具体模型或文件可用。

## 从本机视频和音频导出 MP4

选择 **文件 → 合并视频与音轨…**。指定视频、音频和一个新的 MP4 文件。无需连接 ComfyUI，无上传。请将 FFmpeg 和 FFprobe 放入 PATH，或设置 `BETTER_CUI_FFMPEG_DIR`。设置 `BETTER_CUI_INTERNAL_ONLY=1` 会禁用此功能。

- 复制第一路非封面视频码流。新音轨转为默认的 AAC 192 kb/s。可保留第一条原声作为播放器可切换的第二轨，两条声音不会叠加。打开成片后，在[播放条的倍速菜单](player-controls.md)中切换音轨。字幕、章节和附件不导出。原始编码需能装入 MP4。
- 对零起点、有明确采样时基且包数与有效长度相符的 AAC-LC，重新编码前去除尾部填充，保留原声时仅修正跨过尾端的包时长。缺少可靠时基时不猜测有效长度。复测可运行 [mux_sync.py](../scripts/compat/mux_sync.py)，短片覆盖 39 帧双音轨的精确时长和原声包，以及 24 fps 和 30000/1001 fps 的 WAV 等长、补静音、裁尾。MP4 文件使用微秒时基，减少毫秒取整造成的片尾误差。长片覆盖 1500 帧。
- 默认拒绝音画时长相差超过 100 毫秒的输入。可选择按画面长度裁去声音末尾或补静音。裁切不会修复录制起点偏差或漂移，请先在原片上对齐起点。
- 单轨时长上限 24 小时，普通导出限时 30 分钟。可点击 **取消导出**。校验视频、声音和时长后才发布新文件，同名时停止，避免覆盖。混流期间不要移动输入文件。

~~~powershell
& $exe --mux video.mp4 sound.wav result.mp4 --keep-original-audio --fit-audio
python -B -X utf8 scripts/compat/local_mux.py --exe $exe
~~~

[本轮验收记录](compat-copies-test.txt) · [后端小模型与文本实测](recovery-live.md) · [工作流标签](tab-interactions.md) · [数值输入](numbers.md) · [批量查看器](player-controls.md)
