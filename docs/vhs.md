# VideoHelperSuite 与进程内动图播放

打开[四帧合成示例](../examples/vhs.json)，连接安装了 VideoHelperSuite 的 ComfyUI，点击「运行」。示例把四张渐变图以 4 fps 合成 1 秒 MP4，默认写到后端临时目录。切换最后一个节点的 format 可以输出 GIF 或动态 WebP。悬停查看缓存的画面，点缩略图打开播放器。播放时按空格暂停，点击「上一帧」「下一帧」检查各张画面。

![载入刚生成的 MP4，用实际帧率重新合成的原生窗口](vhs.png)

## 控件与兼容性

本机有三份涉及该插件的工作流，共三个 VHS_VideoCombine、一个 VHS_LoadVideo 和一个 VHS_VideoInfoLoaded。四个节点标记为[本次测试的上游版本](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/tree/4ee72c065db22c9d96c2427954dc69e7b908444b)。另一个 GIF 节点记录了 `4d907bee`，此次未单独启动该旧版本。

- [VHS 控件映射](../src/vhs.rs)读取后端提供的编码器声明，按顺序插入像素格式、压缩选项等控件。改变格式时清理旧编码器选项并恢复新分支默认值。若会破坏已接线端口，保留原图并提示先断开相应输入。
- 工作流保留预览状态和不认识的字段，API 仅提交当前分支有效的控件与连线。合成节点兼容旧版六项数组和 `save_image`。短节点在画布上自动留出结果区，只读打开时不改写已保存的尺寸。
- [原版对照](../scripts/compat/vhs.py)在独立 Edge 实例中加载插件实际的 Web 扩展。从初始工作流切换 GIF、WebP、H.264、FFV1，与 Rust 侧切换后保存的四份工作流、一次真实上传再编码工作流一起比较。共 10 组，原版重开、Rust 读取源文件和原版重存文件后导出的执行图一致。FFV1 只比较执行图。
- 通过隔离 CPU 后端实际生成了 H.264 MP4、GIF 和动态 WebP，最后切回 H.264 并设置 CRF 为 21。每次都检查四个不同画面，按第 4、1、3、2、4 帧跳转并核对重复帧采样点。将生成的 MP4 上传到同一服务，使用 VideoInfoLoaded 的 fps 输出驱动 VideoCombine 的 frame_rate 输入，重新生成 4 帧、4 fps 的短片。
- 本次启用 VHS 的常规回归 105 项全部通过。17 份本机工作流读取、临时回读及绘制通过，未将这些图提交给后端。与之前相比，测试目录缺失的类型由 64 种降到 61 种。三份视频工作流还引用其他未安装的节点，能在此目录完整编译的仍为 1/17。用户模型、完整插件组合和实际 GPU 推理未验证。

## 旧版视频载入节点

连接安装了 VHS 的后端或加载它的节点目录快照。打开旧画布后，在属性面板检查 `custom_width`、`custom_height`。两边都为 0 时沿用原始尺寸，只有一边为 0 时由插件按原始比例计算。以[上游 simple.json](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/tests/simple.json) 为例，原稿的 `Custom Width` 同时保存了宽 304、高 312，恢复后应为宽 304、高 0。修改高度并保存后，重开会保留新高度。

| 节点 | 视频来源 | 时间与抽帧 |
| --- | --- | --- |
| `VHS_LoadVideo`、`VHS_LoadVideoPath` | 前者可上传本地视频，后者把路径交给后端 | `skip_first_frames` 和 `select_every_nth` |
| `VHS_LoadVideoFFmpeg`、`VHS_LoadVideoFFmpegPath` | 前者可上传本地视频，后者把路径交给后端 | `start_time` 以秒计，可保留小数 |

[载入逻辑](../src/vhs/load.rs)对照 VHS 1.7.11 的[控件迁移规则](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/web/js/VHS.core.js#L33-L168)、[上传入口](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/web/js/VHS.core.js#L1941-L1985)和[节点声明](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/videohelpersuite/load_video_nodes.py#L424-L604)。四种节点均按名称保存。前两种节点还识别旧版六项数组。

导入含 `force_size` 的画布或 API 时，按[旧版尺寸模式](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/ad7255ae0b60715673b4231d70fe45ed98389164/videohelpersuite/load_video_nodes.py#L359-L367)还原宽高，支持 `Disabled`、`Custom Width`、`Custom Height`、`Custom`、`512x?`、`?x256` 和双边数字。若后端仍声明旧尺寸控件，保留旧字段。已有宽高连线优先，过期的 `force_size` 连线、缺项数组或无法识别的尺寸会报错。

只读打开和导出 API 不会改写画布。编辑控件后再保存，旧尺寸会更新为具名宽高。更换视频会清除旧预览参数，保留暂停和隐藏状态。预览、上传按钮和插件私有字段不会进入执行图。

用 `cargo test --locked vhs` 运行[离线回归](../src/ui_tests/vhs.rs)，其中还参考了[路径和连线示例](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/tests/converted-input.json)与[批处理示例](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/tests/batch4x4.json)。这组测试只核对控件、编辑历史、文件回读和执行图，不启动插件，也不读取或上传示例视频。下文的真实后端测试记录属于此前的固定版本。

## 动图解码与显存

[动图解码器](../src/media/animation.rs)在进程内用 Rust image 解码 GIF 和动画 WebP。保留每帧时长和透明通道，零延迟按 100 ms 处理。定位时从头重建合成状态，前后逐帧按真实起点定位。回归覆盖 80、380、40 ms 的不等长 GIF 以及静态 WebP。原文件留在临时目录，逐帧通道至多缓存两帧，播放器默认循环。很长的动画首次探测和跳转会耗时。

GIF 和 WebP 文件上限 64 MiB。动图单边上限 8192 像素，每帧最多 16,777,216 像素，最多 8192 帧、累计 512,000,000 像素。达到限制时返回错误。静态 WebP 仍然走图片查看器。

下表使用真实插件的合成输出，独立运行 2160×1350 原生窗口，每次约 12 秒，禁用外部解码器。播放帧数是新解码画面数，窗口帧数包含平移、缩放及控件重绘。

| 场景 | 播放帧数 | 窗口帧数 | 平均重绘 fps | 帧间隔 P50 / P95 / P99 毫秒 |
| --- | ---: | ---: | ---: | ---: |
| GIF 查看器 | 48 | 3778 | 314.8 | 2.70 / 5.77 / 7.10 |
| WebP 查看器 | 47 | 2904 | 241.9 | 3.04 / 7.30 / 10.35 |
| H.264 查看器 | 48 | 3329 | 277.3 | 3.10 / 5.98 / 7.86 |
| GIF 节点 | 47 | 2373 | 197.7 | 4.80 / 7.29 / 9.96 |
| WebP 节点 | 48 | 2580 | 215.0 | 4.31 / 7.14 / 9.22 |

共 14,964 次逐帧 DXGI 采样，前端进程在各硬件适配器节点 0 的本地与非本地显存合计峰值均为 0 B。只覆盖采样时刻，未计入 Windows 桌面合成和后端编码、推理。资料见[逐项测试输出](vhs-test.txt)。同一批次另有 24 组原版执行图对照通过。这些结果不能证明任意编码格式、超长素材或正在进行 GPU 推理的整机表现。

## 复测条件

Windows x64。隔离 ComfyUI v0.45.0 和前端 1.58.5。先按[兼容性说明](compatibility.md)准备独立测试副本、测试环境和校准节点。只在目标目录的专用副本安装插件。需要后端可用的 FFmpeg 和 H.264 编码器。以下命令在项目根目录运行。

```powershell
uv pip install --python target/test-venv/Scripts/python.exe --no-deps opencv-python-headless==4.11.0.86 imageio-ffmpeg==0.6.0
python -X utf8 scripts/compat/stage_vhs.py
.\target\test-venv\Scripts\python.exe -s target/comfy-test/main.py --cpu --listen 127.0.0.1 --port 18189 --disable-all-custom-nodes --whitelist-custom-nodes better_cui_fixture ComfyUI-VideoHelperSuite --disable-auto-launch
```

[安装脚本](../scripts/compat/stage_vhs.py)固定了上游提交和下载归档的 SHA-256。若已有文件与归档不同会中止，避免覆盖本地改动。插件测试会提交内置渐变图、向测试服务上传生成的 MP4，并写入临时输出。浏览器对照仅处理合成数据，不排队。测试服务启动后在另一个 PowerShell 窗口执行。

```powershell
.\scripts\verify.ps1 -TestServer http://127.0.0.1:18189 -Compat -Vhs -PaintBrowser -WorkflowDir .\examples
.\target\test-venv\Scripts\python.exe -X utf8 scripts/compat/vhs.py
$env:BETTER_CUI_INTERNAL_ONLY = '1'
cargo build --release --locked --features metrics
foreach ($ext in 'gif','webp','mp4') {
    .\target\release\Better-CUI.exe --preview "target/vhs-four.$ext" --viewer --probe
}
foreach ($ext in 'gif','webp') {
    .\target\release\Better-CUI.exe --preview "target/vhs-four.$ext" --probe
}
cargo build --release --locked
Remove-Item Env:BETTER_CUI_INTERNAL_ONLY
```

将 `-WorkflowDir` 替换为画布 JSON 所在目录可以核对本机工作流。未使用 `-Vhs` 时，常规验证会跳过需要真实 VHS 的测试。
