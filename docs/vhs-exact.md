# 保留 VHS 预览的最后一段声音

在 [VideoHelperSuite 固定版本](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/tree/4ee72c065db22c9d96c2427954dc69e7b908444b) 中，H.264 MP4 预览可能在视频结束前停止发声。原图像与音频等长时也能复现。可选副本只调整后端最后一次混流，不要求修改工作流、节点类型或已有的时间线。

## 生成与使用

1. 按 [准备脚本](../scripts/compat/stage_vhs.py) 获取固定版本的原包。生成器按文件内容和相对路径校验，要求保留原始换行和编码。不要把其他版本、带有本地改动的目录作为源。
2. 在项目根目录运行下面的命令。目标目录须事先不存在，且位于原插件之外。已有插件、模型和输出文件不会改动。
3. 在独立 ComfyUI 实例的 custom_nodes 下只放一份生成的 ComfyUI-VideoHelperSuite。不要在同一实例同时启用两份 VHS。安装原版依赖，确保后端 PATH 中有 FFmpeg 与 FFprobe，然后重启该实例并重新连接。需要回到原版时切回原服务即可。
4. 在 VHS_VideoCombine 中使用 video/h264-mp4、连接音频、关闭 trim_to_audio。该路径保留所有视频帧，短音频补静音，长音频裁尾。打开 trim_to_audio 时仍由原版决定是否裁掉画面。未连接音频或使用其他编码格式也沿用原流程。

~~~powershell
python -B -s -X utf8 scripts/compat/stage_vhs.py
python -B -s -X utf8 scripts/compat/vhs_exact.py --source .\target\comfy-test\custom_nodes\ComfyUI-VideoHelperSuite --destination .\target\ComfyUI-VideoHelperSuite
~~~

生成的副本保留原版 Web 扩展、许可与项目文件。改动落在 videohelpersuite/nodes.py 和新增的 [better_cui_mux.py](../integrations/vhs_exact/mux.py)。[生成器](../scripts/compat/vhs_exact.py) 不会给版本不符的安装套用补丁。后端需要从零开始的 H.264 画面及 AAC 支持的整数采样率。缺少探测工具或时长不明时，本次混流会报错，已编码的中间视频可能保留。

## 原因和对照

原版为保证视频完整，先将声音补到超过视频约一秒，再让 FFmpeg 按最短流结束。在本机 60 秒、25 fps、44.1 kHz 测试中，完整 AAC 帧的截断少了 1,008 个采样点，MP4 默认毫秒时基再少 6 个。仅提高 MP4 的时间精度无法补回缺失的最后一个音频包。

修复版从第一遍已编码的画面读取实际时长，用视频时长刻度、时间基与音频采样率的有理数乘积取最近整数 N。先用 apad=whole_len=N 补到至少 N 点，再用 atrim=end_sample=N 限制到同一个位置。去掉该路径的 -shortest，MP4 电影时基改为每秒一百万刻度。此做法保留原编码器、压缩视频包和元数据路径。单独的 MMAudioMuxToSource 也使用微秒时基，仍校验原片与输入音频的时长差。

### CPU 对照测试

~~~powershell
$py = ".\target\test-venv\Scripts\python.exe"
& $py -B -s -X utf8 scripts/compat/vhs_exact_test.py --no-wmi
& $py -B -s -X utf8 scripts/compat/mmaudio_mux_test.py
~~~

[双服务对照脚本](../scripts/compat/vhs_exact_test.py) 依次在回环端口 18229 启动两次临时 CPU ComfyUI。每次使用全新的用户目录，只加载对应的 VHS。它通过真实队列提交合成图和 WAV，不加载模型。请在 Windows 安装了 ComfyUI 与 VHS 依赖的测试环境中运行。以下是本轮实测结果。

| 测试 | 结果 |
| --- | --- |
| 原版与修复版各 14 条任务 | 压缩视频包哈希逐组一致 |
| 60 秒单声道、尾部脉冲 | 原版短 1,014 点，修复后完整保留 2,646,000 点，尾端信号存在 |
| 37 帧 24 fps、47 帧 30000/1001 fps | 44.1 kHz 与 48 kHz 各测等长、短半秒、长半秒，12 例有效长度均精确，短音频尾部为静音 |
| 主动裁画面 | 两版视频时长、视频包、音频有效长度与解码后音频摘要均一致 |
| 独立的兼容时间线与混流 | 16 项通过，含 37 帧 48 kHz 的 74,000 点等长检查 |

上述计数使用容器编辑列表限定的有效长度，AAC 末包的编码填充不作为有效音频。不同版本的 FFmpeg 和其他封装格式需分别验证。

### 生产插件和播放器的复测命令

按照 [MMAudio 小模型步骤](mmaudio-real.md) 准备离线模型、插件 ZIP、配置和时间线兼容副本。仅在隔离的合成测试中使用下列命令。程序以原件的五段时间边界为条件，改用内置的环境音描述和合成画面，不上传原片或原始工作流。

~~~powershell
& $python scripts/compat/mmaudio_real.py --models $models --plugin-zip $plugin --vocoder-config $config --workflow $timeline --exe $exe --minute --vhs-exact --export-minute $newDir --no-wmi
$env:BETTER_CUI_MINUTE = $newDir
$env:BETTER_CUI_VHS_EXACT = "1"
$env:BETTER_CUI_INTERNAL_ONLY = "1"
$env:BETTER_CUI_DEVICE_CLOCK = "1"
& $tests --ignored --nocapture --test-threads=1 silent_device_minute_tails minute_mmaudio_tracks
~~~

测试程序由 cargo test --release --features metrics --no-run 生成。声卡测试用零增益，不改变系统音量。只在使用修复版生成的样本时设置 BETTER_CUI_VHS_EXACT，复测原版对照组前请清除此变量。

## 一分钟真实验证

2027 年 1 月 1 日在 Windows 上使用 ComfyUI 0.45.0、原版 MMAudio small 44k、CUDA FP16 和 RTX 5060 Laptop GPU。测试由本地兼容副本导出 11 个节点，5 个输出都在历史中出现。原片及私人文本均未用于推理。合成时间线包含 5 个时间段，共 9 次采样，每次 2 步，九块均非静音。两条视频都从 0 开始，帧时间戳逐帧符合 25 fps、1,500 帧。对照是同次生成的 44.1 kHz 单声道 FLAC。

| 结果 | 有效采样点 | 八个切点最大偏移 | 九块最低相似度 | 切点最低相似度 |
| --- | ---: | ---: | ---: | ---: |
| 修复版 VHS 320×480 | 2,646,000 | 0 | 0.93880 | 0.98079 |
| 兼容混流 128×128 | 2,646,000 | 0 | 0.99889 | 0.99943 |

兼容混流的视频包哈希与源片匹配。VHS 会重编码缩放后的画面。相似度由同次无损参考音轨计算，不能用来证明两种 AAC 编码逐字节相等。

Rust 播放器仅使用内置解码器。每路分别用 44.1 和 48 kHz 验证连续播放和 17 次定位，48 kHz 下含 8 个非整数采样位置。真实默认声卡回调以零增益播放，定位到 59、59.96、59.99 秒时两条音轨分别交付 48,000、1,920、480 点。原版 VHS 之前在最后一项只交付 0 点。最终测试程序采得 1,067 个有效进程样本，本地与非本地显存峰值均为 0 B。未测扬声器的物理输出延迟。
