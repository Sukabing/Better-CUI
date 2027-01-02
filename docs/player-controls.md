# 播放速度、音量和时钟

在结果查看器或视频编辑器的播放条上，点击当前倍速即可选择 **0.5×、1×、2×**。普通预览有音轨时，同一菜单提供 **0 至 10** 的整数音量。任务历史中的音视频结果使用 **0 至 100** 的音量刻度。视频在倍速菜单里调节，纯音频宽度足够时直接显示音量条，窄窗收进倍速菜单。播放条还保留独立的静音按钮。较窄的面板会收起帧号、逐帧按钮或时间文本，逗号和句号仍可逐帧定位。

首次从任务历史打开音频或视频时，播放器停在开头，不自动循环。回看最近三个视频会[恢复上次位置和播放参数](job-gallery.md#请求和缓存)，保持暂停。打开和暂停状态下定位或切轨都不会启动声卡。点「播放」后默认有声，需要安静预览时先点「静音」。普通画布、悬停、独立素材索引与动图仍按原有策略静音循环播放。纯音频任务在宽度足够时显示「回到开头」与「跳到结尾」。回到开头保留播放或暂停状态，跳到结尾会暂停。再次点「播放」可从头重播。

各入口默认满音量、原速。手动静音保留当前音量。任务历史中的音视频可在静音时调整音量，需再点「开启声音」才会解除静音。其他入口调到正音量会解除静音。音量降至零不改变静音开关，播放时仍消费采样并推进时钟。设置只作用于当前播放器，关闭预览后释放音频设备，不修改系统音量或原文件。

播放有声视频时，设备初始化与首帧解码并行。等待首帧期间音频队列可以预读，设备回调只发送静音，不推进声音位置。目标帧就绪后放行声音。等待期间暂停、重新定位或切换文件，会取消旧请求。

## 任务历史的播放对照

原版前端 1.58.5 的 `ResultVideo.vue` 使用原生视频控件，`ResultAudio.vue` 选择展开的 `WaveAudioPlayer`。两者都未设置自动播放、静音或循环。音频的首尾按钮分别对应 `useWaveAudioPlayer.ts` 的 `seekToStart` 与 `seekToEnd`。展开音频控件的音量每步为 1%，与静音开关分别绑定。Better-CUI 仍使用自己的播放条样式。

[原版弹层对照](../scripts/compat/history_video_reference.py)在静音 Edge 中加载四个不同地址的同一段 [H.264 测试片](../examples/timing.mp4)。在第 0 项暂停到 0.75 秒，静音、音量 37%、2 倍速。按方向键依次切换到 1、2、1、0 后应恢复上述状态。再切到 1、2、3、0 后应回到初始值。关闭并重新打开弹层也应回到默认值。原版使用 `KeepAlive`，Rust 仅保存播放参数，重新定位时按需取回原件。

运行 `cargo test --release --locked history_video_keep_alive_navigation`，用同样的按键顺序核对 Rust 任务查看器。测试用本地文件模拟每次下载，检查前一项的临时文件已释放、暂停的播放器没有音频设备或解码队列，还会检查重复地址和正在播放时翻页。下文的 [audio_tracks.py](../scripts/compat/audio_tracks.py) 另以实际混流片运行相同流程，要求第二条音轨也能恢复。

运行 `cargo test --release --locked history_video_waits_for_playback`，使用带 AAC 的合成 H.264 片检查暂停首帧、定位、解码器释放和设备状态。运行 `cargo test --release --locked history_audio_transport_buttons`，使用单脉冲 WAV 模拟点击任务播放条。播放前先切换静音。运行 `cargo test --release --locked history_audio_volume_and_mute_are_independent`，拦截设备请求，检查静音时拖动音量、解除静音后的实际 PCM 增益和零音量时钟。运行 `cargo test --release --locked speed_gain_changes_inside_pcm_block_without_clock_reset` 可核对 101 个刻度的双声道增益。隔离后端双轨历史结果另见 [media_history_suite.py](../scripts/compat/media_history_suite.py)。

## 拖动中查看画面

在进度条上按住鼠标，左右移动即可预览目标画面。内置 H.264、GIF 和动画 WebP 按实际帧时间定位。同一帧内的移动不会反复解码。按住期间播放时钟停止，松手后按最终位置恢复，原先暂停的播放器仍暂停。

看动作细节时，可以暂停播放后按住进度条，在同一位置附近来回拖动。内置 H.264 会保留这次拖动中刚解出的几帧。命中时立即取图，暂停松手时也会沿用准确的目标帧。继续播放时会重新建立解码和声音时钟。

[拖动预览](../src/media/scrub.rs)每次只接收一组画面，启动下一组解码至少间隔 80 毫秒。命中缓存无需等这个间隔。每组最多 8 张，缩放后的 CPU 像素合计最多 64 MiB，解码器参考帧和当前显示画面另计。1920×1080 可放 8 张，2560×1440 可放 4 张。放不下 3 张或播放动图时按单帧请求。松手即释放邻帧并取消未完成的请求。

[解码器](../src/media/avc.rs)按实际显示顺序取图，最多往前保留 3 张，不为补前面的帧回到更早的同步段。首次定位或跳到缓存范围外时，长关键帧间隔、大尺寸素材和慢盘仍可能让画面暂时落后于指针。依赖外部 FFmpeg 的视频只更新位置指示，松手再启动管道。

### 松手后从哪里播放

暂停时松手会留在选定位置。拖到最右端会显示最后一帧，时间保留为媒体完整时长。原先正在播放时，拖到最右端松手会从头继续，这一操作与循环开关无关。正常播放经过片尾仍按循环开关决定停止或重播。

- 纯视频有帧表时，播放中拖入最后一帧就按片尾处理。判断依据是最后一帧的实际起点。没有帧表时仅用媒体终点判断。动画继续按时长计算。
- 视频含音轨时，即使已经静音、画面已是最后一帧，也会在所选位置续播直到整个媒体结束。这样可以单独定位较长的旁白。逐帧操作和导演台使用原有的画面时标。

### 复测原生进度条

原版前端 1.58.5 的桌面 VideoPreview 和任务 ResultVideo 使用浏览器的视频控件，画布节点还设置了循环。[离线对照](../scripts/compat/scrub_reference.py)用 Edge 的同款控件，测试播放和暂停、启用和关闭循环的四种组合。按住时检查暂停、定位和末帧整图 RGBA，松手后检查是否重播。另测倒数两帧。此对照不包含完整 ComfyUI 页面或可听音频。

在仓库根目录执行下列命令。省略 --test-exe 时只跑浏览器。提供 Rust 测试程序后，共用这段 320×180、12 fps、36 帧的 H.264 码流，分别用无音轨、等长静音 AAC 和多一秒尾音的封装核对 48 个位置和状态组合。测试不打开声卡。

~~~powershell
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/scrub_reference.py --test-exe $tests
~~~

## 对照原声和新音轨

用[合并视频与音轨](compat-copies.md)导出时，勾选保留原声。打开成片，点击播放条右侧的倍速按钮，在 **视频音轨** 下切换。Better-CUI 导出的双轨 MP4 里，音轨 1 是新的默认声音，音轨 2 是原声。其他视频以文件中的音频顺序和默认标记为准。每次只听一轨，切换不会改写文件或工作流。

- 播放中切换会从当前位置重新打开声音，不重置画面和倍速。暂停、静音时切换不启动声卡。第一次打开静音预览，需要点 **开启声音**。
- 菜单展开时仍显示当前视频帧或波形播放头。重复点击当前缩略图会保留缩放、播放位置和选轨。关闭预览或切换文件后，按新文件的默认轨重新初始化。
- H.264 MP4 中的单声道或立体声 AAC-LC 优先在 Rust 进程内解码。遇到其他编码，可使用支持该音轨的 FFmpeg 软件解码。若设置 `BETTER_CUI_INTERNAL_ONLY=1`，不支持的音轨会提示错误，不会悄悄换成第一轨。
- MP4 中声音比画面长时，预览停留在最后一帧直到媒体时间结束。导演时间线和帧率仍按画面计算。单独导入的音频文件仅显示首轨波形，不提供多轨混音。

[双轨、历史任务和显存复测](media-playback-test.txt)同时检查两条声音的实际频率、延迟和播放位置。已知边界是兼容解码器在没有逐帧表时按平均帧率定位。此时仅当音视频从零开始且容器提供独立的视频时长，才可确定音频尾部从何处开始。

## 声卡启动和错误恢复

首次打开声音时，每个播放器会启动一个设备线程。设备线程负责打开、关闭和释放音频流，并在切轨时准备新的解码队列。Windows 下，首帧显示后，进度随媒体样本离开[设备缓冲区](device-output.md)而前进。驱动初始化较慢时第一张画面会停留稍久，期间仍可操作界面。快速切换时，已取消请求的迟到回调会交付静音，旧时钟和错误不会接管新轨。

Windows 下，播放中切换系统默认输出时，查看器会自动跟随。旧设备缓冲区已消费的样本用于确定接续位置，保持选轨、倍速、音量和画面。检测和打开新设备需要时间，声音可能短暂停顿。暂停或静音时无需打开设备，下次启用声音再使用当时的默认输出。详见[设备切换和复测方法](device-output.md#跟随-windows-默认播放设备)。

新设备打不开，或原设备报告错误且没有可切换的端点时，播放器会显示错误并从当前位置继续静音播放。设备恢复后点击 **开启声音** 重试。实际拔插时系统可能暂时没有默认输出。

在下方的 `mux_sync.py` 设备检查命令后加 `--uhd` 可验证 62.5 秒的双轨 4K 动态画面。封装和独立对照使用 FFmpeg。播放器测试要求 MF 进程内软件解码，每帧按实际中心标记和序号校验，音频增益固定为零并在回调末尾再次清零。记录首帧到第二帧的间隔、后续最大间隔和全片峰值。[本轮数据](flow-verification-test.txt)

## 批量预览

在结果查看器或[任务输出查看器](job-gallery.md)中，按 **Home** 直达当前批次第一项，按 **End** 直达最后一项。**←** 和 **→** 循环切换相邻文件。点击上方「上一项」「下一项」有同样的翻页效果。长批次的缩略图栏会跟随键盘选中项滚动。

这些键切换文件，逐帧定位仍用逗号和句号。已经在首项时按 Home、在末项时按 End，或只有一个文件时按方向键，当前缩放和播放位置保持不变。弹出菜单打开时或按住修饰键时，查看器不接管这些键。

对照本机 ComfyUI 前端 1.58.5 源码映射中的 `VideoPreview.vue` 和 `ImagePreview.vue`，单项预览使用首尾直达和左右循环。Better-CUI 的音频及混合任务输出沿用同一组按键。

## 实现与边界

- `src/media.rs` 按源时间定位、查帧和显示进度。启用声音时，Windows 以设备已消费的媒体帧数除以采样率，乘以速度，再加上本次播放起点。其他平台使用已提交的媒体帧数。静音或音轨提早结束时采用同一倍率的单调时钟。等待首帧期间不计时。变速从当前位置重建音频队列，保留已解码的视频画面。Windows 在连续播放中切轨、变速或直接跳转时可复用同一设备流，暂停、静音和跨轮循环时释放。拖动期间的设备保留条件见[设备消费时钟](device-output.md)。
- `src/media/audio.rs` 让进程内和 FFmpeg 的输出共用音量和变速路径。每次回调读取一次增益，系数为档位除以 10。零增益仍消费音轨帧，缺数据的补零不计时。音频回调不执行波形搜索。
- `src/media/stretch.rs` 对原速直接传递 PCM。另两档在后台按波形相似性重叠相加（WSOLA），所有声道共用偏移，时间位置按累计输出帧计算。半速输出两倍帧数，双速输出输入帧数的一半并向上取整。短于一步的半速素材按完整多声道帧复用本段样本，不借用下一轮音频。相隔约 5 ms 安静区、持续不超过约 5 ms 的孤立瞬态按目标时间保留一次。连续复杂音效仍可能出现重叠或相位伪影。

## 离线复测

在仓库根目录运行以下命令。Rust 测试使用随仓库提供的合成 VFR 视频、AAC 音轨和内存 PCM。浏览器对照依赖项目已有的隔离 ComfyUI、固定前端包、Playwright 和 Edge。它会先检查本机 18199 端口可用，创建临时用户和内存数据库，终止时清理服务。浏览器限制为本地测试服务，并拦截 `/prompt`。

```powershell
cargo test --release --features metrics --offline --locked media:: -- --test-threads=1
cargo test --release --offline --locked viewer_batch_home_end_wrap_and_keep_view
& target/test-venv/Scripts/python.exe -B scripts/compat/player_playback.py
```

[原版对照脚本](../scripts/compat/player_playback.py)在隔离的 ComfyUI 前端挂载 Vue 音频预览组件，用无头 Edge 加载 24 秒、8 kHz、单声道的静音 WAV。2027 年 1 月 1 日复测时禁用 GPU 和音频输出。新账户可能延迟显示模板窗口，脚本等窗口实际出现并按 Esc 关闭，再操作播放器。

- 鼠标点击滑轨、键盘调整滑块分别覆盖 0 至 10 的全部 11 个刻度。浏览器媒体元素的音量逐档等于刻度除以 10。
- 从静音和非静音状态分别调到零，两次都保留原静音标志。改为正音量会解除静音。音量 0.4 时先静音再解除，音量仍为 0.4。
- 实际按 0.5×、2×、1× 的顺序点击菜单。切换后等 300 ms 再测约 1.2 秒，用媒体时间增量除以实际墙钟增量，要求与所选倍率的差小于 0.10。最后暂停 250 ms 核对时钟停止，再定位到开头并恢复播放。

| 选择 | 首测媒体秒 / 墙钟秒 | 复测媒体秒 / 墙钟秒 | 浏览器 `preservesPitch` |
| --- | ---: | ---: | --- |
| 0.5× | 0.496 | 0.496 | true |
| 1× | 1.013 | 0.997 | true |
| 2× | 1.985 | 1.999 | true |

浏览器数据只描述原版控件与媒体时钟。静音样例只能验证 `preservesPitch` 属性保持开启，无法判断可听音高。Rust 侧音高用合成正弦波的过零次数和均方根幅度验证。常规回调测试不打开系统声卡。下方另外提供连接默认声卡的零增益测试。它能验证播放器如何跟随提交给设备的样本数，无法测量实际扬声器延迟、听感或带声 4K 视频的长期同步。

## 早期单轨播放验证

媒体模块默认运行 31 项通过，另 6 项在准备合成夹具后显式运行通过。新增 8 项测试覆盖实际 egui 点击、音量、时钟、定位、暂停、循环、短片段、声道相位和保音高变速。48 kHz 反相立体声 480 帧在半速下得到 960 帧，尾部补零为 0 帧。12 个单帧瞬态分别检查位置、幅度和次数。44.1 和 48 kHz 的 AAC 在 0 和 0.982 秒起播，三档速度共 12 组，脉冲与画面源时标的偏差均小于 2 ms。

显式测试覆盖 [Opus、VP9 和外部变帧率解码](timing.md)、Windows 变帧率循环及[无声 4K 长 GOP 定位](long-playback.md)。64 秒样片的 1,920 帧按各自解码器的参考路径比较，预览像素与时间戳均匹配。OpenH264 与 FFmpeg 两条参考路径之间有 2,486 个像素的舍入差异。本轮没有强制使用 Media Foundation。外部解码计量中的 8 个子进程共取得 583 个有效样本，本地和非本地峰值均为 0 B。该计量不覆盖桌面合成器、采样间隙和启动及退出时暂时无法读取的区间。


## 双轨和历史复测方法

使用独立 Windows x64 环境，准备 FFmpeg、FFprobe、可读的进程显存计数器和已安装依赖的 ComfyUI 测试副本。联机部分沿用项目的 `target/comfy-test`、`target/test-venv`、Playwright 和 Edge。测试需要空闲的 18189 和 18199 回环端口。脚本会为临时后端建立随机账号，结束后回收服务和文件。准备条件不齐时可先只跑本地混流。

~~~powershell
$python = ".\target\test-venv\Scripts\python.exe"
cargo build --release --locked --features metrics
$exe = ".\target\release\Better-CUI.exe"
& $python -B -s -X utf8 scripts/compat/local_mux.py --exe $exe --measure
& $python -B -s -X utf8 scripts/compat/mux_sync.py --exe $exe --play

# 从 Cargo 的 JSON 消息取得实际的测试程序。它可能和桌面程序位于不同盘符。
$build = cargo test --locked --release --features metrics --no-run --message-format=json
if ($LASTEXITCODE) { throw "测试程序编译失败" }
$tests = $build | ForEach-Object { $_ | ConvertFrom-Json } |
    Where-Object { $_.reason -eq "compiler-artifact" -and $_.profile.test -and $_.executable } |
    Select-Object -ExpandProperty executable -First 1
& $python -B -s -X utf8 scripts/compat/audio_tracks.py --test-exe $tests
& $python -B -s -X utf8 scripts/compat/seek_matrix.py --test-exe $tests
& $python -B -s -X utf8 scripts/compat/media_decode_suite.py --test-exe $tests --long-decoder both
& $python -B -s -X utf8 scripts/compat/media_history_suite.py --test-exe $tests
& $python -B -s -X utf8 scripts/compat/canvas_live_suite.py --test-exe $tests
~~~

如需在 Windows 上用实际输出设备复测，请保留前面的 `$tests` 和 `$exe`，另行执行下列命令。第一条核对两条音轨、暂停、定位和三档倍速，第二条把 62.5 秒双轨成片播到结束。两项测试都将播放器设为零增益，并在交付前检查并覆写静音样本。不会改动系统音量或录音。设备不可用时会报告失败。详见[实测记录](seek-device-test.txt)。

```powershell
& $python -B -s -X utf8 scripts/compat/audio_tracks.py --test-exe $tests --device-clock
& $python -B -s -X utf8 scripts/compat/mux_sync.py --exe $exe --device-test $tests
```

混流需要允许外部工具。运行前请确认当前终端未设置 `BETTER_CUI_INTERNAL_ONLY=1`。长片播放的子进程会自行启用该限制。需要缩短测试时，去掉 `--play` 可只验封装和同步，解码套件可将 `--long-decoder both` 换成 `--skip-long`。若 Windows 的 Python 系统查询卡住，可给两个联机脚本追加 `--no-wmi`，仅影响当前测试进程。

画布套件默认运行 24 项。要测取消第二项时保留第一项，在命令后加 `--only cancel_second_keeps_first_output`。另可用 `--extended` 单独测双窗口取消、动态提示、两种布局框和节点目录顺序。扩展组依赖 [stage.py](../scripts/compat/stage.py) 指定版本的 TextToList 源文件和[本地等待节点](../scripts/compat/queue_fixture.py)。运行前请确认 `target/reference` 中已准备好该源码，脚本会核对摘要。

如需只读检查本机 JSON 工作流，请用 `--audit-workflows` 指定目录。这一模式只运行报错跳转和输出分支检查，采用隔离 CPU 后端的最小节点目录。它会再次检查历史为空，只打印数量，不能替代用完整节点快照运行的 `--audit --check`。

```powershell
& $python -B -s -X utf8 scripts/compat/canvas_live_suite.py --test-exe $tests --no-wmi --audit-workflows $env:WORKFLOWS
```

## 跳转与音频边界

在内置 AAC 解码路径，定位先回到输入、输出采样时刻重合的位置，再跳过指定数量的重采样帧。44.1 kHz 转 48 kHz 时，每 147 个原始音频帧对应 160 个输出帧。这样即使跳转到两个原始采样之间，也能延续从头播放时的相位。若音轨先于画面结束，剩余画面继续按单调时钟播放。见[一分钟混流与声卡回归](sync-live-test.txt)。
