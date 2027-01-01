# Windows 设备消费时钟

预览有声音的视频时，进度条、画面、切轨及暂停位置共用音频时钟。旧实现把塞进回调缓冲区的 PCM 立即算进进度。此时应用甚至还没有把这块数据交回 WASAPI。一个只剩 10 毫秒的片尾可以在写入当轮触发循环或关流。之前的样本总数只能证明解码和提交，不足以证明最后一块离开了设备缓冲区。

## 播放位置如何更新

[CPAL 0.16.0 的 WASAPI 输出实现](https://github.com/RustAudio/cpal/blob/36b9fed079e3d3066acaa58b1ae935caf5c2bfb1/src/host/wasapi/stream.rs)每轮查询[共享渲染端点尚在排队的音频帧数](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-getcurrentpadding)，取得所有可写空间并整块提交。第一次回调时没有上一块。此后每次可写的槽位数等于上次查询以来腾出的帧数。该版本的 playback 时间戳由 callback 时间加本次可写帧时长估算，日志中的 max_cpal_lead_us 不能用作扬声器延迟补偿。

[消费队列](../src/media/audio/output_queue.rs)为每个设备帧记录一个字节。预热和解码断粮时的填充记为 0，成功解码的媒体记为 1，保留音轨自身的静音和软件增益为零的帧。回调先按腾出的槽位数移除旧标记，只把其中的媒体帧计入进度，然后写入本次标记。片尾只需等最后的媒体帧离开队列，尾随的填充静音无需等待。切轨和定位会重置媒体计数。若沿用物理流，已提交的槽位仍保留原顺序，这段缓冲即使整块为静音也会影响新音轨的起算时刻。

以 48 kHz、初始缓冲 1,056 帧、每次腾出 480 帧为例，若设备已经预热，最后 480 帧写入时前方还有 576 帧静音。接下来三轮对进度的贡献分别为 0、384、96 帧。[单元测试](../src/media/audio/output_queue.rs)还覆盖了未预热首块、不同长度的回调、缺数据后恢复以及设备返回异常尺寸。

队列在创建设备流时预留约一秒的标记空间，最少 48,000、最多 384,000 字节。可写帧数超过预留空间时播放器报告音频设备错误并转为静音，回调自身不会为标记扩容。此计数依赖当前锁定的 CPAL 后端，升级时需要复核 get_available_frames 和 process_output。其他平台继续按提交帧数计时。

## 播放中切轨、变速和跳转

启用声音后，播放器可在控件响应的同一帧准备设备。目标画面交付前只允许预读，设备回调输出静音。内置视频解码线程在后台打开源文件，首帧到达或失败会唤醒窗口，由界面线程绘制。

同一播放器在连续播放时切换音轨、改变速度或直接定位，会通知[设备线程](../src/media/audio/handoff.rs)等待下一条请求，最长等 80 毫秒。只有同一原片、相同端点和格式且内部解码成功时才复用共享流。新音轨换用独立的解码队列、读指针和时钟。设备回调只尝试取走新请求，遇到锁竞争先写静音，下一轮重试。设备已缓冲的旧轨尾部仍可能听见，后续不会把它计入新轨。暂停、静音、持续拖动进度条会释放设备，松手后的启动耗时应单独评估。外部 FFmpeg 管道也会重新打开。

下方的 `--startup` 先记录五轮从播放请求到首帧、第二帧与首批音频消费的时间，再在同一进程中交替测量强制重开和正常复用，每种操作六对。计时终点为播放器观察到新音轨消费，未测量扬声器到耳朵的声学延迟。连续三次改速另行检查额外开流次数。设备预热、后台负载和驱动都会影响毫秒数，脚本只约束行为和记录的完整性。

## 跟随 Windows 默认播放设备

播放带音轨的媒体并开启声音后，在 Windows 更改默认播放设备，查看器和视频编辑器会跟随切换。使用当前锁定版本 CPAL 的 WASAPI 默认输出。设备线程每 250 毫秒重新读取默认端点，按设备 ID 核对，同名设备也能区分。这个间隔不包含驱动响应时间。暂停、静音和关闭预览通过通道通知设备线程释放流，无需等待下一次轮询。程序不会修改系统默认设备。

- 端点改变时，先释放旧流，读取最后消费的帧数，按旧采样率和当前倍速换算成媒体位置。新设备按自己的格式从该位置读取，视频继续使用已解码帧。音轨已播完时保持画面时钟，不重复打开已耗尽的音轨。
- 如果系统一时没有返回默认设备，原流还能工作就继续播放。驱动报错后会再核对一次端点，仍无可切换的设备时保留静音重试入口。
- 常规测试 `default_output_change_settles_old_clock_and_respects_short_track` 用受控时钟覆盖 48 kHz 到 44.1 kHz、二倍速、旧回调和短音轨。下方的 `--device-clock` 会让播放器在半速播放中重开同一个真实端点。加上 `--second-output` 后，测试只为该播放器选择系统枚举的首个不同播放端点，沿用程序本身的端点比较逻辑。需要至少两个可用的播放端点。两种设备测试都会核对恢复位置和声卡回调。测试未实际切换系统设置，也无法代替物理拔插或测定扬声器延迟。

## 零增益复测

在 Windows 准备 FFmpeg 和 FFprobe。将 $tests 指向 cargo test --release --features metrics --no-run 产生的测试程序，$exe 指向普通发行版。脚本会创建临时样片并连接默认输出设备，测试始终以零增益播放，回调在交还设备前再次写入静音。不会更改系统音量或采集声音。

~~~powershell
python -B scripts/compat/audio_tracks.py --test-exe $tests --device-clock --startup
python -B scripts/compat/audio_tracks.py --test-exe $tests --device-clock --second-output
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
