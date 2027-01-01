# Windows 设备消费时钟

预览有声音的视频时，进度条、画面、切轨及暂停位置共用音频时钟。旧实现把塞进回调缓冲区的 PCM 立即算进进度。此时应用甚至还没有把这块数据交回 WASAPI。一个只剩 10 毫秒的片尾可以在写入当轮触发循环或关流。之前的样本总数只能证明解码和提交，不足以证明最后一块离开了设备缓冲区。

## 播放位置如何更新

[CPAL 0.16.0 的 WASAPI 输出实现](https://github.com/RustAudio/cpal/blob/36b9fed079e3d3066acaa58b1ae935caf5c2bfb1/src/host/wasapi/stream.rs)每轮查询[共享渲染端点尚在排队的音频帧数](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-getcurrentpadding)，取得所有可写空间并整块提交。第一次回调时没有上一块。此后每次可写的槽位数等于上次查询以来腾出的帧数。该版本的 playback 时间戳由 callback 时间加本次可写帧时长估算，日志中的 max_cpal_lead_us 不能用作扬声器延迟补偿。

[消费队列](../src/media/audio/output_queue.rs)为每个设备帧记录一个字节。预热和解码断粮时的填充记为 0，成功解码的媒体记为 1，保留音轨自身的静音和软件增益为零的帧。回调先按腾出的槽位数移除旧标记，只把其中的媒体帧计入进度，然后写入本次标记。片尾只需等最后的媒体帧离开队列，尾随的填充静音无需等待。定位和切轨各自重建队列，旧请求的迟到回调无法推进新位置。

以 48 kHz、初始缓冲 1,056 帧、每次腾出 480 帧为例，若设备已经预热，最后 480 帧写入时前方还有 576 帧静音。接下来三轮对进度的贡献分别为 0、384、96 帧。[单元测试](../src/media/audio/output_queue.rs)还覆盖了未预热首块、不同长度的回调、缺数据后恢复以及设备返回异常尺寸。

队列在创建设备流时预留约一秒的标记空间，最少 48,000、最多 384,000 字节。可写帧数超过预留空间时播放器报告音频设备错误并转为静音，回调自身不会为标记扩容。此计数依赖当前锁定的 CPAL 后端，升级时需要复核 get_available_frames 和 process_output。其他平台继续按提交帧数计时。

## 零增益复测

在 Windows 准备 FFmpeg 和 FFprobe。将 $tests 指向 cargo test --release --features metrics --no-run 产生的测试程序，$exe 指向普通发行版。脚本会创建临时样片并连接默认输出设备，测试始终以零增益播放，回调在交还设备前再次写入静音。不会更改系统音量或采集声音。

~~~powershell
python -B scripts/compat/audio_tracks.py --test-exe $tests --device-clock
python -B scripts/compat/mux_sync.py --exe $exe --device-test $tests
~~~

如已有[修复版 VHS 和兼容混流样片](vhs-exact.md)，可对两种封装分别运行片尾测试。

~~~powershell
$env:BETTER_CUI_MINUTE = $newDir
$env:BETTER_CUI_VHS_EXACT = "1"
$env:BETTER_CUI_INTERNAL_ONLY = "1"
$env:BETTER_CUI_DEVICE_CLOCK = "1"
& $tests --ignored --exact media::audio::device_clock::silent_device_minute_tails --nocapture --test-threads=1
~~~

[单次完整播放测试](../src/media/audio/device_clock.rs)要求提交量 submitted、消费量 drained 和播放器最终音频计数三者相等。对非空音轨，最后消费的回调序号 last_drain_callback 必须大于最后写入的序号 last_write_callback。peak_pending 记录排队的媒体帧峰值。暂停和切轨允许丢弃未消费样本，分段核对位置和速度。

这些指标只能覆盖应用和 WASAPI 共享渲染队列。系统混音、驱动、外接音箱、屏幕刷新和声学传播带来的延迟仍需独立仪器验证。
