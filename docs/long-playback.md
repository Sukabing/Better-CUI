# 解码延迟下的暂停和逐帧定位

下方保留原版 OpenH264 路径的测量结果。较新的 [Windows 4K 长片解码测试](windows-playback.md)对照了同一段 64 秒样片。

在 [带帧号的变帧率视频](../examples/timing.mp4) 中，编号 4 的画面持续 0.46 到 0.72 秒。把时钟推到 0.72 秒，同时暂缓接收下一张图，旧版点一次「下一帧」会直接显示编号 6。本文和日志使用从 0 开始的编号，界面从 1 开始计数。

有逐帧时间表时，播放器从已交付画面的结束时间反查帧号。解码跟不上时，帧号和单步操作跟随画面。暂停释放预读队列前，如果时钟已经越过该帧，就把恢复位置放在这张画面的开头。正常暂停保留帧内播放进度。拖动或等待定位时，连续单步从上一次请求的位置累加。没有逐帧时间表的视频仍按帧率估算。

## 从同步点开始精确定位

OpenH264 跳到长同步段靠后位置时，先按 MP4 显示顺序计算目标帧，再用全片最大重排跨度限定可以省略的包。只省去本来就不会显示、整个包都由非参考普通切片组成的画面。含参数集、附加信息、参考切片或不完整长度前缀的包仍交给正常解码流程。同步点和目标前至少 16 帧保留，正常从头播放不省略任何包。

[逐帧脚本](../scripts/compat/seek_matrix.py)生成五种 96 帧的短片，分别覆盖参考 B 帧、普通 B 帧、多切片、变帧率与无 B 帧。每个起点都一直核对到片尾，并逐帧比对 2、3、6、8 倍缩放。无 B 帧的测试片没有任何符合省略条件的包。长片计时用相同的文件分别从同步点完整解码和直接定位，两组都只转换目标画面。结果见[实测记录](seek-device-test.txt)。

## 如何复测

在项目目录下的 PowerShell 运行。短片测试直接读取仓库样例。长片测试需要 FFmpeg 生成无声样片，使用随机名称避免覆盖已有文件。解码、缩放和窗口绘制均在前端进程内完成。

```powershell
$env:BETTER_CUI_INTERNAL_ONLY = '1'
$env:BETTER_CUI_OPENH264_ONLY = '1'
cargo test --locked --release --features metrics -- stalled_visible_frame --nocapture
$env:BETTER_CUI_LONG_VIDEO = Join-Path ([IO.Path]::GetTempPath()) ("better-cui-" + [guid]::NewGuid() + ".mp4")
ffmpeg -nostdin -hide_banner -loglevel error -n -f lavfi -i "testsrc2=size=3840x2160:rate=30:duration=64" -an -c:v libx264 -preset veryfast -crf 22 -threads 4 -pix_fmt yuv420p -bf 2 -g 120 -keyint_min 120 -sc_threshold 0 -movflags +faststart $env:BETTER_CUI_LONG_VIDEO
cargo test --locked --release --features metrics -- long_gop_pause_seek --ignored --nocapture
cargo run --locked --release --features metrics -- --video-probe-hidden $env:BETTER_CUI_LONG_VIDEO --full
cargo build --locked --release
Remove-Item Env:BETTER_CUI_OPENH264_ONLY
```

运行后可删除 `$env:BETTER_CUI_LONG_VIDEO` 指向的测试片。最后一步重新生成日常使用的版本。

## 验证范围

样片每秒 30 帧，每 4 秒一个关键帧。当前测试按顺序检查 1,920 个显示时间和预览图，只保存 6 张缩小到 1920×1080 的定位参考图。早期记录仅逐帧检查显示时间。播放器在每次定位前启动并取消另一次读取，核对首尾、第一段末尾、60 秒关键帧及其相邻画面。模拟时钟超前时暂停并前进一步，再检查播放器关闭后临时副本是否释放。

全片回放另用隐藏窗口测量。末帧通过独立定位逐像素比对。交付数量只统计播放器交给界面的新画面，窗口绘制次数包含复用同一画面的刷新。显存采样只覆盖前端进程，无法排除采样间隙的瞬时分配，也不包含桌面合成器和模型后端。这段合成样片不覆盖外部解码器、声卡同步或可见窗口的显示器刷新。

## 本机结果

[原始读数与测试汇总](long-playback-test.txt)来自 2026 年 12 月 31 日的 Windows x64 发行构建。启用了 OpenH264 的汇编优化。顺序解码与随机定位的 8 次画面对照全部逐像素一致，关闭播放器后临时副本已释放。定位测试与编译并行，直接定位到 60 秒关键帧用了 234 毫秒，定位到它之前的一帧用了 10,094 毫秒。后者需要从前一个同步点开始解码。本次定位时间包含资源竞争。

停止编译、回归和隔离服务后，单独在 2160×1350 隐藏窗口回放一次，持续执行窗口重绘。64 秒长片用了 **171.28 秒**。播放器交付 1,918 张画面，跳过 2 张，末帧与独立定位一致。平均每秒交付 **11.2 张新画面**，没有达到源片每秒 30 帧的速度。累计等待解码而回调播放时钟 106.97 秒，最大交付间隔 490.9 毫秒。窗口每秒重绘 292.5 次，包含大量重复画面。50,095 次前端进程采样的本地与非本地显存峰值均为 **0 字节**。后续需单独测量解码、预读、缩放以及重复重绘的开销。不同测试片和不同负载的结果不能直接比较。

另将仓库短片用 [film.py](../scripts/compat/film.py) 的 `mux` 生成无声 VP9 WebM、H.264 MKV，在独立测试进程允许 FFmpeg 软件解码。两种容器的 21 帧顺序、各 41 次单步、21 次区间中点定位和恢复播放通过。WebM 首帧、暂停和播放的外部进程可读样本中未观察到显存分配。启动阶段部分计数器尚不可读，退出时也有跳过的采样，见记录中的 `starting_unavailable` 和 `terminating_skipped`。
