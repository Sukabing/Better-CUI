# 从原版 ComfyUI 音频恢复工作流

[复测脚本](../scripts/compat/audio_workflow.py)启动独立的 ComfyUI CPU 服务，监听 `127.0.0.1:18239`。它向 `/prompt` 提交两份四节点图。输入是原生 `EmptyAudio` 生成的 0.25 秒、48 kHz、双声道静音，不读取文件或模型。输出使用原生 `SaveAudio`、`SaveAudioMP3` 和 `SaveAudioOpus`。后两项选 128k。虽然这三个保存节点在当前测试版中标有弃用标记，仍实际调用原节点，以覆盖旧工作流。

- 第一次附带 `extra_data.extra_pnginfo.workflow`。画布采用 0.4 格式，包含四个节点、三条连线、中文标题、整页分组和画布视图。每份原件应同时含完整画布及 API 执行图。
- 第二次完全省略 `extra_data`，只发送 API 图。更换文件名前缀，确保重新编码。每份原件应含 `prompt`，且不存在 `workflow` 键。仅凭执行图能恢复节点和连线，无法还原原来的布局和分组。

## 本机原件检查

ComfyUI 0.45.0 CPU 环境在 2027 年 1 月 1 日的实测结果如下。字节数用于标识本轮样本，其他编码器版本可能不同。

| 保存节点 | 扩展名 | ffprobe 标签位置 | 带画布的字节数 | 仅执行图的字节数 |
| --- | --- | --- | ---: | ---: |
| SaveAudio | .flac | 容器 | 12,281 | 9,138 |
| SaveAudioMP3 | .mp3 | 容器 | 9,002 | 5,851 |
| SaveAudioOpus | .opus | 音频流 | 4,172 | 1,017 |

执行图附带节点标题 _meta.title，与编辑器导出的字段一致。两条历史记录的执行图和画布字段均与请求相符。`/history` 与 `/api/jobs` 中的音频文件描述一致。六个 `/view` 原件、服务落盘文件和测试导出的文件逐字节相同。ffprobe 读到的 JSON 内容均与提交值相同。以 FFmpeg 解码为 16 位有符号 PCM 后，每声道各 12,000 个零值。按解码后样本数核对，避免将有损编码的首尾填充误计入静音长度。这些检查不涉及实际声卡或听感。

## 运行

在项目根目录操作，需要已准备好的 `target/test-venv` 和 `target/comfy-test`，且可直接调用 ffmpeg 与 ffprobe。脚本使用[历史测试服务](../scripts/compat/media_history_suite.py)的进程管理和临时账号校验，拒绝接入已占用的端口。测试结束后关闭服务，删除临时工作区。只导出原件和期望值时，传入一个尚不存在的目录。

~~~powershell
$python = ".\target\test-venv\Scripts\python.exe"
& $python -B -s -X utf8 scripts/compat/audio_workflow.py --no-wmi --export-dir ".\target\parity-0101\sound\originals"
~~~

导出目录中的 `workflow.*` 和 `prompt.*` 分别对应两次提交。`catalog.json` 是这四个原生节点的实时声明。`cases.json` 为六项数组，每项记录相对文件名 `file`、任务号 `job`、输出节点号 `output`、历史文件描述 `asset`、期望画布 `workflow` 和执行图 `prompt`。第二组的 `workflow` 在期望文件中为 null，在实际音频中没有对应标签。

也可以将 `$testExe` 设为已编译的 Rust 单元测试程序路径，在服务仍运行时调用[原件查看器测试](../src/app/original_tests.rs)并检查历史记录未增加。此模式只在额外传入 `--export-dir` 时保留样本。

~~~powershell
& $python -B -s -X utf8 scripts/compat/audio_workflow.py --no-wmi --test-exe $testExe
~~~

脚本设置 `BETTER_CUI_AUDIO_CASES` 并精确筛选 `app::original_tests::audio_metadata_live`。该测试要求从六份音频打开工作流，核对画布或重建 API 连线，重新导出执行图并检查原件未被改写。只有出现 `audio_metadata_live files=6 graphs=6 submitted=0` 并且一项测试通过，脚本才报告 `rust=1`。只导出样本时报告 `rust=0`。

同一脚本还通过第二个 Rust 进程执行 `app::assets::placement::tests::metadata_without_player`。该进程设置 `BETTER_CUI_INTERNAL_ONLY=1`，直接读取六个服务端原件的嵌入图，不依赖 FFmpeg 播放。FLAC 另经两次实际拖入、文件菜单查看原音频及查看器点击恢复，核对重复打开只聚焦原标签。

可选参数 `--exe $exe` 额外将两份原版 FLAC 静音样本分别封装为 Ogg Vorbis 和 ID3v2.3 MP3，写入未经 ASCII 转义的中文元数据。普通版离线导出四份执行图并逐字段比较。此项要求 FFmpeg 支持 libvorbis 和 libmp3lame。口径与原版三种格式的六份原件分开记录。
