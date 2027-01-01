# 兼容副本与小模型的隔离验证

使用 ComfyUI 0.45.0 CPU 后端，监听回环地址，配置独立的输入、输出、模型、用户和临时目录。执行时使用 `--cache-none`，避免后续任务直接复用前一次的节点结果。测试结束关闭服务并删除临时副本。未读取私人工作流，未向现有服务提交任务。

## 文本和图库副本

[测试脚本](../scripts/compat/recovery_live.py)默认只处理两个固定的仓库样例。需要已有的 Windows 测试环境、可执行文件和项目测试目录中的 `better_cui_fixture`、`better_board_fixture`，脚本不会下载插件。端口 18221 需空闲。在仓库根目录运行如下命令。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/recovery_live.py --exe .\target\release\Better-CUI.exe
~~~

脚本从本地夹具提取三个节点类。在临时后端的实时节点目录下，对每个样例执行 `--compat-copy … --catalog … --write-copy …`，再对新副本执行 `--export-api`。这两步都不会提交任务。脚本核对导出图中的所有节点类型、端口和输入值后才发给临时服务，最后从任务历史核对实际输出。

| 场景 | 预期及实测结果 |
| --- | --- |
| [文本草稿](../examples/compat-text.json)，开关选 2 | 4 节点，PreviewAny 收到“午后，木桌上的一枝栀子花。” |
| 互换文本节点在数组中的顺序，开关选 1 | 4 节点，仍按画布高低接线，PreviewAny 收到“清晨，窗边的白瓷杯。” |
| [图库样例](../examples/board-branches.json)改为仅连接上次显示的两行文本 | 2 节点，ShowText 输出 `line one` 和 `line two`，保留中间的换行 |

图库样例与 [Rust 测试](../src/app/recovery.rs)中的 `compatibility_gallery_requires_unique_direct_text` 一致，仅冻结上一次的提示词。空的筛选器和图库控件会保留，选择数据不允许带图片地址。测试不执行抽图、下载或图像预览，历史提示词本身可能过期。

三次成功转换均核对了输入文件字节未变、再次写入同一路径被拒绝。文本框同高、上次显示文本和具名值不一致、图库一次抽取多项三种情形均拒绝生成副本。后端历史恰有三个成功任务。

## 另一次小模型对照

此项单独执行，未包含在上面的文本测试命令中。测试使用 [SesquiLSR 测试环境](batch-io.md)和 [RIFE 测试环境](video-sr.md)中已有的预训练权重。权重摘要均符合 [stage_batch.py](../scripts/compat/stage_batch.py) 和 [stage_video_sr.py](../scripts/compat/stage_video_sr.py) 固定的 SHA-256。

原版前端 1.58.5 在无头 Edge 中调用 `graphToPrompt`。按 [compare.py](../scripts/compat/compare.py) 的方式，用 Rust 分别读取原始样例与浏览器重存图，两次导出的执行图均与原版相同。验证程序向独立 CPU 服务分别提交原版和 Rust 导出的执行图，每个模型各执行两次。四次任务均未复用节点执行结果，模型模块仍可保留已加载的权重。

| 案例 | 权重大小 | 输出对照 |
| --- | ---: | --- |
| [SesquiLSR SDXL](../examples/sesqui-test.json) | 12,293,696 字节 | 3 节点，1.5 倍放大。空潜空间宽高 16×12 → 24×18，输出张量形状 `[1,4,18,24]`，值均有限且非全零，完整张量摘要一致 |
| [RIFE 4.9](../examples/rife.json) | 21,345,274 字节 | 5 节点，4 倍插帧。两帧合成色块生成 5 帧 256×160 的图像，五帧互异，首尾与输入一致。逐帧比较共 204,800 个 RGB 像素，差异为 0 |

本轮 SHA-256 记录如下。

| 对象 | SHA-256 |
| --- | --- |
| 测试用 Better-CUI 程序，启用 metrics | `520e3393e7ff1182e3bf94e1ac4adc56e8b0b1ade3eeadd33e975196b048c2f5` |
| SesquiLSR 输出的连续 float32 张量字节 | `84bd0a7330b39d62dccd5ea8f127b4634ef134bc414b621024f737fbb5ed7f81` |
| RIFE 按帧序拼接的 RGB8 字节 | `229da3d0f7745d484e3cd42f98ff28f5b4206191cf4c4cb02d4a0d0229ea38de` |

这些结果验证了两个前端导出到同一 CPU 后端的执行一致性。SesquiLSR 没有加载完整 SDXL 或 VAE，无法据此评价解码后的图像质量。RIFE 仅使用合成输入。这里没有测量前端显存，也没有评估真实视频运动场景。

## 复测空白开关副本

在上面的命令后追加 `--empty-switch "$env:SWITCH_WORKFLOW"`，将变量指向带两个空输入的兼容副本。若 Windows 设备信息查询阻塞，可另加 `--no-wmi`。脚本从实时目录导出四节点执行图，要求文本框值均为空字符串，拒绝额外输入及节点。仅向本轮 CPU 服务提交去除元数据的执行图。最后检查历史预览仍为空字符串，并核对本机源文件未更改。结果见[实测记录](seek-device-test.txt)。
