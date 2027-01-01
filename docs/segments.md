# H3 的分段导出和历史拼接

## 直接拼接本次生成的片段

![导演台时间线上方显示分段，下方可在全部导出与分段导出间切换](director-export.png)

打开[导演台](director.md)，在时间条下面选择 **分段导出**，关闭「选择运行」，按 **应用到节点**。连接导演的 `report` 输出与 [H3ConcatManifest](h3-manifest.md) 的 `after` 端口。留空 `manifest_path` 和 `manifest_json`，确认 `delete_sources` 和 `skip_signature_check` 都已关闭。先核对后端模型、输出路径和生成时长，再运行。

- 兼容节点按本次导演报告中明确列出的最终 MP4 编号拼接。旧图中的 `minimax_seg_export/latest` 只用于识别目录约定。缺段或非完整报告会停止，不会自动检索文件夹。
- **全部导出** 适合单条视频的保存分支。在没有显式清单、兼容拼接节点直接依赖导演报告时，Rust 会在排队前检查能确定的导出方式、报告端口和部分运行开关。直接接到 VHS 时，还会检查是否禁用了保存输出。显式填写的静态清单会提前检查路径格式、片段数量、重复字段和文件类型。仅运行其他输出分支不会被拦截。上游传入的未知时间线仍要在后端检查。
- 编辑器按原版写入 `output.exportMode`。旧图具有 `export_mode` 时同步保留该字段。点击 **取消** 不会提交草稿，应用后按 Ctrl+Z 可一次撤销。

## 单独拼接已有成片

如果生成已经完成，选择 **文件 → 按顺序拼接视频…**。该入口也在兼容拼接节点的属性面板中。请先确认后端已安装[兼容包](../integrations/better_cui_compat/)，或者打开包含该节点的离线目录快照。

1. 联机时点击 **读取最近输出**，从最近 20 项任务的成功记录中取出写入后端输出目录的 MP4。点击文件名加入清单。此操作只读历史，不下载视频，不会上传本地文件。
2. 更多片段可在输入框中填写，一行一个相对于后端输出根目录的路径，例如 `clips/scene_03.mp4`。点击 **加入清单** 后检查列表。支持跨文件夹和重复使用同一片段。临时预览、图片和音频不会自动加入。
3. 通过 **上移**、**下移**、**移除** 调整顺序。选择 **创建拼接工作流**，在新标签中核对清单。新图只有一个输出节点，原工作流不会被改写，也没有模型需要重新推理。
4. 手动运行。默认成片写入后端 `joined` 目录，保留原片，拒绝同名覆盖。编码方式、音轨一致性、资源上限和中断行为见[后端说明](h3-manifest.md)。导出后可从画布和任务历史查看成片。

![从两段合成色卡建立的独立拼接工作流](segments.png)

### 命令行创建

先将后端目录另存为 `object_info.json`，输出文件指定不存在的新路径。以下命令只在本地创建和检查工作流，视频始终从后端输出目录取用。

~~~powershell
$exe = ".\target\release\Better-CUI.exe"
& $exe --join-clips --catalog object_info.json --write-copy target/join.json clips/z-red.mp4 clips/a-blue.mp4
& $exe target/join.json --catalog object_info.json --inspect 1
~~~

### 隔离验证

在项目测试环境中准备 `target/comfy-test`、`target/test-venv` 和 [Director 参考控件](../scripts/compat/stage_director.py)。编译普通版及测试版，把 Cargo 打印的测试程序路径填入 `$tests`。

~~~powershell
cargo build --locked --release
cargo test --locked --release --features metrics --no-run
$python = ".\target\test-venv\Scripts\python.exe"
& $python -B -s -X utf8 scripts/compat/director_export.py --exe $exe --tests $tests
& $python -B -s -X utf8 scripts/compat/segments_live.py --exe $exe --tests $tests
~~~

第一项使用 18224 上的原版前端和固定版本的导演台 JS。第二项使用 18199 上的临时用户、色卡与音频，需要 FFmpeg、FFprobe 和支持硬链接的输出卷。测试不会提交真实用户工作流。

### H3 模型接口测试

在包含 MiniMax H3 的隔离 ComfyUI 环境中运行 `& $python -B -s -X utf8 scripts/compat/h3_tiny.py`。若本机 Windows 系统信息查询卡住，可加 `--no-wmi`，只影响本次进程。测试在 CPU 上构造单层随机参数模型，保留 24 通道视频、32 通道音频和 5120 维文本条件。脚本分别扰动各类条件，核对两路结果、文本预计算和遮罩。它不加载训练权重、VAE 或导演执行器，不能判断成片质量。

若已用 [stage_loop.py](../scripts/compat/stage_loop.py) 在隔离副本中准备了固定版插件，可运行 `& $python -B -s -X utf8 scripts/compat/h3_loop_tiny.py`。该项直接调用插件的循环包装器和单层 H3 模型，以 39 帧场景分别核对单视角、双视角的填充、回卷、关键帧位置和音频接缝权重。使用随机小网络，无需模型文件。详见[联合测试记录](media-playback-test.txt)。

### H3 导演采样、续接与解码

在上述 Loop 测试环境中运行 [h3_director_tiny.py](../scripts/compat/h3_director_tiny.py)。它从 [Director 固定版本](https://github.com/AIMixer/ComfyUI_MiniMaxH3_Director/tree/19b6a7325b1abdd8706b3c2f7d8ecf70a1126181) 读取原版节点、采样和续接代码，按 `stage_director.py` 的 SHA-256 校验后在临时目录中加载。已有 `target/director.zip` 时可省略 `--fetch-code` 离线运行。

~~~powershell
& $python -B -s -X utf8 scripts/compat/h3_director_tiny.py --no-wmi --fetch-code
~~~

CPU 实测通过以下三组接口检查。

- 导演的 `sample_single_stage` 在单视角 Euler、CFG 1 和双视角 res_multistep、CFG 2 下各去噪四步。检查每步预览、关键帧回卷与实际模型调用次数，两路最终潜变量均与独立搭建的 ComfyUI 官方节点链逐值相同。
- 先采样 56 帧，按上一段导出 41 帧续接到下个 39 帧窗口。对照接缝下限 0 和 0.1，逐步检查遮罩、视频 22 帧上下文和前段 2 帧裁切。40 个音频时间步中前 32 个锁定，最后 8 个逐渐释放。ComfyUI 将 56 帧的音频长度取整为 93 步，导演会提示 `unexpected audio grid`，本例实测截取的区间仍为第 25 至 64 步（从 0 开始）。
- 使用缩小的原生 MiniMax H3 视频和音频 VAE 解码，续接窗口裁切前为 39 帧、每声道 52,000 个采样点。LoopDecode 单独检验三种长度，逐值核对解码前的回卷、输出的首尾裁切和音频归一化。视频为 64×64、24 fps，音频为双声道 32 kHz。音频按 40 Hz 的潜变量时间步取整，单侧填充和整圈各自取整。

| 输入帧数 | 每侧填充帧数 | 原版 LoopDecode 输出帧数 | 每声道采样点 | 音频时长减画面时长 |
| ---: | ---: | ---: | ---: | ---: |
| 22 | 34 | 17 | 22,400 | −8.33 ms |
| 39 | 17 | 34 | 45,600 | +8.33 ms |
| 56 | 17 | 51 | 68,000 | 0 ms |

同一脚本还直接调用原版 `MiniMaxH3Director.execute`，用三个文生视频片段测试「全部导出」。输入分别为 41、39、35 帧，开启「引导+重绘」，上下文为 22 帧。每段去噪四步，解码前的采样长度分别为 56、73、73 帧。第一段按相位裁去末尾 2 帧，后两段均去掉开头 22 帧。实际导出长度会随「保完整」和相位对齐变化。

| 运行模式 | 实际拼接帧数 | 合计帧数 | 每声道采样点 |
| --- | --- | ---: | ---: |
| 保完整，全部运行 | 39 + 51 + 51 | 141 | 188,000 |
| 保完整，修改第二段提示词并只重跑第二段 | 39 + 51 + 51 | 141 | 188,000 |
| 关闭保完整，全部运行 | 39 + 34 + 39 | 112 | 149,333 |

关闭「保完整」后第二段还要裁去尾部 5 帧。测试读取临时缓存中的交接记录，核对每段采样、裁切和导出帧数。上游会调整段首亮度，逐像素比较从每段第 17 帧开始，一直比到该段末帧。选择运行时第一、三段从 8 位缓存恢复，只重新解码第二段。三轮都从原始解码结果独立重建音频并与合并输出逐个采样点比较，全部相同。

全程使用随机小模型和合成的 5120 维文本条件，分段缓存写入临时目录并在脚本结束时清理。测试覆盖原版导演的三段文生视频执行路径，未加载训练权重和文本编码器，未提交用户工作流、封装媒体或实际播放，无法评估成片质量和设备同步。

[分段验收记录](segments-test.txt) · [真实 MMAudio 小模型测试](mmaudio-real.md) · [图库测试](board.md)
