# 可选的 H3 清单拼接节点

[兼容节点](../integrations/better_cui_compat/h3.py)保留画布中保存的 8 个控件、通用的 `after` 接线和两个字符串输出 `report`、`output_path`。节点归入 `Better-CUI/compat`。它是后端输出节点，入队后会创建视频文件。请先用独立的 ComfyUI 测试目录试用，已有原插件时优先使用原插件。

## 已确认的范围

本地 17 份画布中有 1 份使用该节点。它将导演节点的报告接入 `after`，两项清单输入为空，且勾选了删除源文件。没有找到可核对的原插件实现。画布能匹配端口和编译，不代表可以按保存值安全运行。**默认兼容节点拒绝删源。** 下方配对安装只接受本次导演新写的终稿。两种安装均拒绝跳过流参数校验或根据目录猜测顺序。用户原图只做了离线编译。

## 选择安装方式

希望保留所有源片段时，沿用默认兼容包并关闭 `delete_sources`。旧版和兼容副本的行为保持不变。

需要按原图勾选清理时，在**独立的、只有自己可写的测试环境**安装配对包。使用 Python 3.11 以上、FFmpeg、FFprobe，并准备好上游 Director 的运行依赖。下列命令会读取 `target/director.zip`，缺少时下载固定版 19b6a732，经 SHA-256 验证后写入一个**新目录**。保留上游 Apache-2.0 许可并附带本项目许可。它会加载整个上游插件，包括编辑器和 HTTP 路由，请仅在受信的本地后端使用。

```powershell
$py = '.\target\test-venv\Scripts\python.exe'
& $py -B -s -X utf8 scripts/compat/pair_director.py (Join-Path $env:COMFY_TEST_ROOT 'custom_nodes/paired_h3')
```

环境变量 `COMFY_TEST_ROOT` 指向另备的 ComfyUI 根目录，需已有 `custom_nodes`。不要同时加载其他版本的导演或同名拼接节点。重启服务并刷新节点目录。运行前核对以下条件。

1. 使用 `ComfyMiniMaxH3Director`，只将第 6 个输出 `report` 直连到一个拼接节点的 `after`。选择完整分段导出，不启用选择运行。清空清单路径和正文，片段目录可留空或使用 `minimax_seg_export/latest`。
2. 打开 `verify`，关闭 `skip_signature_check`。勾选 **delete_sources 将删除本轮成功拼接的终稿 MP4**。普通报告、旧报告、VHS、手填 JSON、复制的路径和其他执行图都不能授权清理。清理模式仅对旧图的上述导演类名开放。配对版该类的分段导出会重新执行，避免下次排队复用已清理的片段。
3. 服务端记录独占新建的目录和写入终稿的文件身份、时间、长度及 SHA-256。校验完整报告、逐帧解码、发布成功并复核文件后，只清理本轮终稿。目录、一采、精修副本及其他文件保留。拼接或发布失败时不清理。发布后清理若中断，已清理的文件无法恢复，成片保留，报告给出数量。检查与删除之间仍有时间窗口，不适合不可信进程能并发改写的共享目录。

## 默认用法

1. 在 ComfyUI 进程的 PATH 中提供 `ffmpeg` 和 `ffprobe`，要求支持 MOV/MP4、libx264 和 AAC。输出目录所在卷需支持硬链接。
2. 将片段放入服务端输出目录中的 `clips` 子目录，将 `segment_dir` 设为 `clips`。`output_dir` 可设为 `joined`。两个目录和 `manifest_path` 都相对于 ComfyUI 配置的输出目录，留空目录表示该根目录。路径不得越界。
3. 在 `manifest_json` 填写下方 JSON，或只在 `manifest_path` 指定一份 UTF-8 JSON 文件。格式来自[仓库样例](../examples/saved-controls.json)。如果两项均为空，`after` 可直接传入同格式的 JSON 字符串，或使用下方经过核对的上游输出。已有显式清单时，`after` 只用于等待上游完成。应保证片段已写完，导演报告本身不能保证独立的视频保存分支已完成。
4. 关闭 `delete_sources` 和 `skip_signature_check`，建议打开 `verify`。文件名可用 `daylight.mp4` 或 `daylight_%Y%m%d_%H%M%S`，省略后缀时自动追加 `.mp4`。已有目标不会被覆盖。

```json
{"segments": ["morning.mp4", "evening.mp4"]}
```

清单只支持一个 `segments` 字段，最多 256 KiB，按数组顺序拼接 1 到 64 个 MP4 文件。只支持单路 8 位 yuv420p 视频和可选的单路音频。各段的编解码器、尺寸、像素格式、帧率和音频参数等需一致。FFmpeg 在 CPU 上解码并重新编码为 H.264 和可选的 AAC，可能产生有损压缩。始终按容器声明核对总视频帧数与音轨数量，`verify` 额外对输入和输出逐帧解码计数。此处的流参数检查只覆盖以上媒体属性，未知原插件的额外签名协议未复现。

## 直接连接上游

**导演分段导出。** 将 MiniMax H3 Director 的 `report` 输出接到 `after`，清空两个清单控件。选择完整的分段导出，保存前关闭删源和跳过检查。导演的 `timeline_data` 中，`output.exportMode` 应为 `segments`，不要开启局部运行。该接法使用导演自己保存的 MP4，与其他独立的视频保存节点无关。仅返回图片、普通说明或局部重跑结果时，兼容节点会停止。

[导演执行器](https://github.com/AIMixer/ComfyUI_MiniMaxH3_Director/blob/19b6a7325b1abdd8706b3c2f7d8ecf70a1126181/director/executor_core.py#L1407-L1411)在报告中给出每份终稿的序号、总数和路径。[分段导出代码](https://github.com/AIMixer/ComfyUI_MiniMaxH3_Director/blob/19b6a7325b1abdd8706b3c2f7d8ecf70a1126181/director/segment_mp4_export.py#L32-L65)为每次运行单独建目录。兼容节点要求报告中 1 到 N 的终稿序号完整且唯一，再按编号拼接。文件编号可统一从 0 或 1 开始。初稿、精修轮次和连续性修剪回执不会被当成新片段。仅允许同一个本轮目录，最多 64 段，报告上限 256 KiB。

`segment_dir` 可留空，或填写 `minimax_seg_export`、`minimax_seg_export/latest`、与报告完全一致的本轮相对子目录。斜线和反斜线均可。`latest` 在这里指向本次报告里的目录，不读取磁盘上的同名目录或链接，也不查找时间最近的文件。

**多份 VHS 成片。** 将按片段排序的图像批次列表送入 `VHS_VideoCombine`，选择 H.264 MP4 并开启 `save_output`，然后将 `Filenames` 接到 `after`，清空两项清单。`segment_dir` 可留空，也可设为所有片段共有的输出子目录。需要 2 到 64 份有序输出，其他控件只接受单值。[固定版 VHS](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/4ee72c065db22c9d96c2427954dc69e7b908444b/videohelpersuite/nodes.py#L566-L633)每次会返回封面、视频和可选的带声成片。兼容节点只取每份最后的 MP4，保留外层批次顺序，拒绝单份输出、临时文件和不匹配的同名文件组。

**预览与历史。** 成片发布后通过 `ui.gifs` 返回文件名、相对子目录、输出类型和视频格式。节点自身的预览数据不含绝对路径。`output_path` 字符串端口保留后端绝对路径，连接到文字预览节点会显示该路径。

## 执行限制与中断

- 每次运行共用 **30 分钟** 处理时间，包含清单预检、全部逐帧计数、编码与成片复查。每次启动子进程前、等待其退出期间和发布成片前都会检查剩余时间及 ComfyUI 中断标记。等待子进程时约每 100 毫秒检查一次。超时或中断会停止并回收当前子进程，清理本次临时文件，保留原片及已发布的其他结果。系统文件操作和退出清理可能需要额外时间。
- 各片段按容器与各轨声明的最长时长计入清单，重复片段重复计入。累计播放时长最多 24 小时。先预检所有片段，再按 `verify` 决定是否逐帧解码。关闭逐帧校验仍会检查时长、画面尺寸、流参数和成片帧数。
- 单帧最多 33,554,432 像素。拼接时会同时打开各输入，因此各段宽×高之和最多 134,217,728 像素。超限时可分批处理，每一批都会重新编码。
- 工具标准输出每次最多 64 KiB。工具只打印错误，标准错误出现内容即中止。FFmpeg 和 ffprobe 的单次内存分配限制为 256 MiB。解码器、编码器和滤镜会分别申请缓冲区，进程的总内存占用仍可能超过 256 MiB。

## 独立验证

从仓库根目录运行 `python -B scripts/compat/h3_manifest_test.py`。只使用临时目录中的红蓝色卡、合成音轨和静音短片，逐字节比较所有源文件。测试还覆盖拒绝删除、覆盖、越界和不匹配的输入，并用较小的测试预算检查累计时长、像素上限、子进程超时、超量输出、编码中断和发布前取消。无需启动 ComfyUI，不提交工作流。

在已有[隔离环境](compatibility.md)中可运行 `target/test-venv/Scripts/python.exe -B -s -X utf8 scripts/compat/h3_manifest_test.py --cpu`。请先按[测试环境](vhs.md)准备固定版 VHS。此项独占本机 18199 端口，使用临时用户、内存数据库、仓库兼容插件和校验后的 VHS 测试副本。测试使用合成的导演分段报告和真实 VHS 批次导出，核对历史、任务详情及下载内容，不加载 H3 模型。除拼接、重名与删源拒绝外，还会在清单任务开始处理后按任务编号发送中断，核对历史记录和临时文件清理，再运行独立的音轨替换任务。

### 配对版复测

在[隔离测试环境](compatibility.md)中运行。第一条只用合成片段，覆盖同名导演覆盖注册、伪造报告、动态改线、文件替换、同长度原位改写、硬链接、发布冲突和部分清理失败等 16 项。第二条需准备固定版 Loop、H3 依赖和 FFmpeg，允许下载经摘要验证的 Director 源码。在本地临时目录中使用真实执行器和随机初始化的小模型，模拟文生视频及双参考图分段。两种任务各连续提交两次，复用缓存并核对每次成片。测试不使用私人素材或生产权重，无法评估生成质量。

```powershell
& $py -B -s -X utf8 scripts/compat/h3_paired_test.py
& $py -B -s -X utf8 scripts/compat/h3_director_tiny.py --no-wmi --fetch-code --paired
```
