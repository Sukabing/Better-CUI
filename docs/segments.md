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

[分段验收记录](segments-test.txt) · [真实 MMAudio 小模型测试](mmaudio-real.md) · [图库测试](board.md)
