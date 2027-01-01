# 从媒体和历史任务恢复工作流

## 试用

1. 启动 Better-CUI，点击「连接后端」。将 [PNG 渐变图](../examples/api/gradient.png) 或 [无损 WebP](../examples/api/gradient.webp) 拖入窗口。这两张图都只有执行参数，图像尺寸为 768 × 512。
2. 新标签应显示六个节点、五条连接。打开「文件 → 查看工作流原图」，可以核对图片和预览。
3. 在图片查看器中点击「打开工作流」，把当前选中的原图恢复到另一个标签。查看器读取原文件的元数据，缩略图和仅有像素的实时采样帧不提供此按钮。
4. 按 Ctrl+S 将新画布另存为 JSON。如果需要重新生成，手动按 Ctrl+Enter。以上打开操作均不提交推理。

![查看器中的打开工作流按钮](embedded-viewer.png)

## 从音频恢复

拖入 FLAC、MP3、Ogg Vorbis 或 Opus 时优先恢复 workflow，缺少画布时才恢复 prompt。选择「文件 → 查看工作流原音频」调出波形和播放控件。也可先从本地或历史打开音频预览，再点「打开工作流」。从查看器恢复的标签需要另存 JSON，清理临时预览不会删除已恢复的节点。纯音频拖入时进入播放器，元数据损坏时显示错误，不自动提交。

Rust 仅读取 FLAC 注释、首个 Ogg 音频流的注释包和常见 ID3v2.3/2.4 文本帧。头部预算为 64 MiB，单个注释表最多 65,536 项。封面、歌词和音频载荷里的相似文本不参与解析。读取工作流无需解码整段音频。Opus 的播放需要软件解码工具，详见[真实 ComfyUI 音频原件核对](audio-workflow.md)。

## 同一张 PNG 中的两份记录

拖入 PNG 时，程序先读保存的画布。若想核对当时传给后端的节点、参数和连线，选择「文件 → 打开原图执行图」。查看器中的「打开执行图」也会读取同一份 `prompt`。两种入口都需要先连接后端获取节点目录，或在「文件」中打开离线节点目录。恢复结果自动排版到新标签，按 Ctrl+S 另存 JSON。

两份记录可以不同。例如画布可能保存了图库编辑状态，执行记录则保存实际提交的随机开关。程序不会用其中一份改写另一份。若画布损坏，可用「文件 → 打开本地图片或音视频…」查看 PNG，再点「打开执行图」。没有有效执行记录时保留当前页面并显示原因。

精简画布可能省略未接线的控件端口。分镜和合并清单会核对字段、类型和输出版本。图库还会核对具名副本和边表。缺少插件时可查看已识别的表单，加载匹配目录后需重新导入执行图才能用该插件运行。旧版 ShowText 的历史预览按序显示，重新导出只提交输入连线。

### 兼容旧执行记录

- 部分后端在节点的运行缓存标记 `is_changed` 中写入 `NaN` 或 `[NaN]`。媒体导入只在标准解析失败时将这两种标记在内存中视作空值。正文、嵌套的输入参数和源文件均保持原样。输入字段中非法的数值仍会阻止导入。
- 旧版 LoRA Manager 直接保存对象列表。导入器在确认节点、字段和列表项后将列表按字面值读取，保留权重、启用状态和原有顺序。两个列表项也不会被误解为一条连线。
- 要复测本地 PNG 目录，设置 `BETTER_CUI_PNG_HISTORY` 指向图片目录，`BETTER_CUI_IMPORT_CATALOG` 指向匹配的节点目录 JSON。执行 `cargo test --release --locked --offline --features metrics -- png_history_archive --ignored --nocapture --test-threads=1`。测试递归读取 PNG，每张图只扫描一次，再分别验证执行图与画布。对执行图检查节点总数、连线和指定表单，使用 CPU 离屏绘制。测试不保存图像，不提交任务。

### 核对 ShowText 的两份记录

[ShowText 插件](https://github.com/pythongosssss/ComfyUI-Custom-Scripts/blob/609f3afaa74b2f88ef9ce8d939626065e3247469/py/show_text.py)会在生成 PNG 时把本次结果列表写进工作流的 widgets_values。具名字段 widgets_values_named.text_0 可能仍保留另一次的结果。打开 PNG 时，画布继续显示位置值。两处内容不同时，图库和分镜不会自行挑选一份。

1. 在画布选中相连的 ShowText 节点并打开属性。检查「画布文字」和「具名副本」。预览最多显示 240 个字符，点「复制全文」可检查完整内容。
2. 选 **采用画布文字** 或 **采用具名副本**。两处将保留所选全文和各自原有的保存格式。可用 Ctrl+Z 撤销，操作不会排队或改写图片。需要保存时可另存为 JSON。
3. 重新打开[分镜的整页版式](story-page.md)或[图库的文字核对](board.md)。仍需检查连线、格数、画幅和图库参数。多条结果不会被当作同一个候选。没有文字时不会自动生成提示词。

### 用固定插件复测

将固定提交 609f3af 的 [show_text.py](https://raw.githubusercontent.com/pythongosssss/ComfyUI-Custom-Scripts/609f3afaa74b2f88ef9ce8d939626065e3247469/py/show_text.py) 原始字节保存在 target/reference/show_text.py。[离线验证脚本](../scripts/compat/show_cache.py)先核对摘要，再用原插件把一条、不同的一条、批量或空白记录写入合成画布。脚本只使用本机 Pillow 和 Rust 程序，不要求在线服务。常规测试中的 show_cache_pick_undo_and_reopen 还会实际点击两种按钮并核对结构。

~~~powershell
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/show_cache.py
~~~

### 本机 PNG 复测

运行 `cargo test --locked --offline graph::png_metadata` 可用程序生成的 PNG 检查跨缓冲区的后置工作流、损坏的 IDAT、截断的 IEND、文件大小上限和两种打开方式的一致性。无需后端或个人图片。

以下旧批次按目录路径统计，共 934 条 PNG 路径。本次按文件系统的设备号和文件编号复查，实际对应 910 个文件。部分目录的大小写别名让同一文件出现两次。下列节点与连线总数均为按路径回放的次数。

逐一路径检查执行记录。其中 372 张含执行图，全部通过导入、连线索引检查和 CPU 离屏绘制，合计 7,043 个节点、8,401 条连线。266 张另含能解析为画布的记录，2 张另有不含节点数组的 `workflow` 对象。执行图中有 833 个节点实例因隔离服务缺少插件而保持占位。上述数字只统计查看和恢复能力，未提交实际工作流。

| 类型 | 执行参数与还原表单相符 | 原画布检查 |
| --- | ---: | --- |
| MossJSONPage | 46 / 46 | 两版输出，均可识别分镜控件 |
| H3ConcatManifest | 6 / 6 | 保留 after 接线，按原顺序识别 8 项控件 |
| DanbooruGalleryNode | 31 / 31 | 12 份通过固定版转换前置检查，另有 19 份选图字段含分类名称 |

19 份图库记录中的分类字符串不能推断出选中过哪些图片。程序会保留此值并提示格式异常，需在属性中修复后才能提交选图列表。另有 4 份画布的随机模式与执行记录不同，查看任一记录都不会覆盖另一份。[聚合测试记录](png-history-test.txt)

### 有两份文字时的恢复结果

同一目录共 934 条 PNG 路径。先只读原画布，再在内存副本逐个模拟点击「采用画布文字」，没有写回文件或排队。共处理 207 处 ShowText 记录差异，包含下表以外的其他用途。

| 直连节点 | 记录数 | 无冲突时可读 | 在副本中选择画布文字后 |
| --- | ---: | ---: | ---: |
| MossJSONPage | 46 | 10 | 46 份均唯一匹配上次报告，共 3 种版式，格数及尺寸均可用 |
| DanbooruGalleryNode | 31 | 3 | 23 份有唯一非空文字，8 份的画布输出为空 |

其中分镜的 46 次访问来自 23 个不同的 PNG。按文件去重后有 5 个可以直接读出报告，在内存副本中选择画布文字后 23 个都能匹配。

这只说明可读取上次显示的报告或文字。报告可能早于当前正文，无法据此确认原插件的自动选版规则。图库文字不包含所选图片的完整信息，也不保证该图能编译通过。

将 BETTER_CUI_PNG_HISTORY 指向本机历史目录，将 BETTER_CUI_STORY_CATALOG 指向带版式的 object_info 快照。测试程序由 cargo test --release --features metrics --no-run 生成。只输出聚合计数。

~~~powershell
& $tests --ignored --nocapture historical_show_text
~~~

## 视频

- 拖入 MP4、MOV、M4V、WebM 或 MKV。含完整画布时可离线打开。若只保存了执行图，先连接后端或用 `--catalog` 提供本地节点目录。未保存工作流的普通视频会进入播放器。
- 想同时核对原视频，选择「文件 → 查看工作流原视频」。只希望播放时，使用「文件 → 打开本地图片或音视频…」。播放仍受支持的编码、解码器及预览文件大小限制。也可在播放器中选择「打开工作流」，新画布与临时视频缓存相互独立。
- 支持 ComfyUI、VideoHelperSuite 等通过 FFmpeg `use_metadata_tags` 写入的 `mdta` 标签。按盒子边界定位 `keys`、`ilst`、`data`，跳过音视频数据。所选 UTF-8 字段最多 64 MiB，文件整体不受图片的 128 MiB 上限限制。仅恢复工作流无需启动 FFmpeg。字幕或普通注释中的文本不作为工作流。
- WebM / MKV 支持 ComfyUI 的 SaveWEBM、SaveVideo 写入的全局文本标签。Rust 按 [EBML 变长字段](https://www.rfc-editor.org/rfc/rfc8794.html)和 [Matroska 标签层级](https://www.matroska.org/technical/elements.html)定位工作流，跳过视频块、附件和带轨道或章节目标的标签。字段名忽略大小写。重复的工作流或执行图字段会报错。选中文本最大 64 MiB，最多检查 262,144 个元素。
- 仅恢复 WebM / MKV 画布时可启用 `BETTER_CUI_INTERNAL_ONLY=1`。在播放器看这些视频还需提供 FFmpeg 和 FFprobe，并允许外部软件解码。程序使用 `-hwaccel none`，由 Rust 在 CPU 上绘制解码后的画面。
- 旧版 LoadVideo 的上传按钮占位值 `"upload": "image"` 保存在画布中。当前节点目录只声明文件控件时，导出只包含 `file`。缺失插件仍会显示占位节点。

![从带画布的 MP4 文件恢复六节点示例](embedded-video.png)

## 恢复规则

- 完整的 `workflow` 优先，保留原有位置、分组和子图。没有画布时才尝试用 `prompt` 的节点表[按依赖恢复](api-import.md)。只含文本提示词的图片无法推断完整工作流。若元数据存在但 JSON 无效，保留当前文档并报告错误。
- PNG 支持 tEXt、iTXt 和 zTXt，包括像素数据之后写入的文本。读取工作流时，程序通过最多 256 KiB 的输入缓冲区顺序扫描到 IEND，跳过像素解压。为校验关键块 CRC，仍需读取 IDAT 的全部压缩数据。文本、解码器状态和解析后的工作流另占内存。
- WebP 支持 ComfyUI 的 EXIF Make 与 Model 字段，以及 LoRA Manager 的 ImageDescription 画布。读取图片工作流的文件上限为 128 MiB。拖入没有工作流元数据的 PNG 或 WebP 时进入媒体预览。
- 通过文件打开带执行图的图片或视频，会保留只读路径用于查看原件。通过查看器打开时，画布独立于缓存。清理原标签的预览不会删除或修改新画布。
- 在「任务 → 历史」点击「打开」，可以恢复 API 客户端生成的任务。遇到只存了执行图的记录时，程序按需读取该后端的节点目录。历史预览按导入后的节点编号匹配。缺失的历史文件、未安装的节点和模型不会自动补齐。
- API 中没有原始布局、旁路前的节点或子图定义。自动排版的画布可编辑，无法还原这些信息。图片不会自动上传。

## 验证方法

命令行转换只写新文件，输入为仅有执行图的图片。需要与源任务匹配的本地节点目录快照。

```powershell
$exe = '.\target\release\Better-CUI.exe'
& $exe examples/api/gradient.png --catalog object_info.json --import-api restored.json
& $exe examples/api/gradient.webp --catalog object_info.json --export-api recovered-api.json
```

[隔离服务](compatibility.md)运行时可执行以下验证。浏览器脚本只加载本地样例并读取执行图。Rust 集成测试只向隔离服务提交内置渐变图，第一次故意省略画布，第二次明确运行恢复的画布。隐藏窗口回放使用本地文件，整个过程不需要连接服务。

```powershell
$env:BETTER_CUI_TEST_SERVER = 'http://127.0.0.1:18189'
cargo test --release --locked -- embedded_ --test-threads=1 --nocapture
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/embedded.py
$env:BETTER_CUI_INTERNAL_ONLY = '1'
cargo run --release --locked --features metrics -- --embedded-probe-hidden examples/api/gradient.png object_info.json
cargo run --release --locked --features metrics -- --embedded-probe-hidden examples/api/gradient.png object_info.json --execution
cargo run --release --locked --features metrics -- --embedded-probe-hidden examples/api/gradient.webp object_info.json
cargo build --release --locked
```

合成短片来自项目自带的计时样例，仅复制视频轨。以下命令使用测试目录生成四个临时文件。浏览器对照及短片生成需要本机 FFmpeg。诊断构建使用隐藏窗口，最后一条命令恢复常规构建。

```powershell
python -B scripts/compat/film.py
cargo test --release --locked -- embedded_video_drag_play_and_restore --ignored --nocapture
cargo run --release --locked --features metrics -- --embedded-probe-hidden target/filmqa-both.mp4 object_info.json
cargo run --release --locked --features metrics -- --embedded-probe-hidden target/filmqa-api.mp4 object_info.json
cargo build --release --locked
```

若需对照本机 MP4，设置环境变量 `BETTER_CUI_TEST_VIDEO_HISTORY` 指向输出目录，`BETTER_CUI_TEST_VIDEO_CATALOG` 指向节点目录快照，执行 `cargo test --release --locked -- embedded_video_history --ignored --nocapture`。测试通过 FFprobe 核对元数据，在内存中绘制，不导出截图或提交任务。

### WebM 与 MKV

使用隔离环境的 Python 运行 [原版保存节点对照](../scripts/compat/ebml.py)。脚本会在 127.0.0.1 的 18193 端口启动独立 CPU 服务，提交四份内置色块样例，分别用 SaveWEBM 和 CreateVideo → SaveVideo 写入只含执行图或同时含画布的视频。FFprobe 核对文件标签与帧数，Rust 核对执行图参数和画布渲染。退出时清理临时服务及文件。其余回放复用本地节点目录，不提交任务。若要额外核对真实画布，可在测试前将环境变量 `BETTER_CUI_TEXT_WORKFLOWS` 指向本地 JSON 目录。样本只在内存中封装、读取和绘制。

```powershell
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/ebml.py
python -B scripts/compat/film.py --ebml
Remove-Item Env:\BETTER_CUI_INTERNAL_ONLY -ErrorAction SilentlyContinue
cargo test --release --locked --features metrics -- embedded_ebml --include-ignored --test-threads=1 --nocapture
cargo run --release --locked --features metrics -- --embedded-probe-hidden target/ebmlqa-both.webm object_info.json --allow-software-decoder
cargo run --release --locked --features metrics -- --embedded-probe-hidden target/ebmlqa-api.mkv object_info.json --allow-software-decoder
cargo build --release --locked
```

`--allow-software-decoder` 仅用于 WebM 和 MKV 的诊断回放。未传此参数时，回放仍要求进程内解码。运行上述命令会在当前 PowerShell 会话取消进程内解码限制。

[WebM / MKV 验证记录](embedded-ebml-test.txt)区分原版浏览器直接打开 WebM 和原版浏览器读取 MKV 对应的 API 节点表。MKV 的容器读取由 Rust 与 FFprobe 直接核对。完整画布比较使用相同显示名，避免文件名影响标题栏及字形图集。执行图验证始终使用真实视频路径。

### 视频探测和首帧显存

窗口开始绘制时，读取容器信息的 FFprobe 和提取首帧的 FFmpeg 通常已经退出。现在[启动采样](../src/media/decode/startup.rs)在创建这两个短进程前分别打开计量句柄，使用与普通预览相同的命令和字节校验。FFprobe 的结构化输出最多 4 MiB。首帧按缩放后宽 × 高 × 3 读取，最长边 640 像素。超过限制立即关闭管道并回收进程。前端、探测、首帧和播放分别验收，任何阶段没有有效样本、活跃期缺测或读到非零显存都会失败。普通发行版不采样。

| 合成短片 | 前端启动采样 | FFprobe 采样 | 首帧 FFmpeg 采样 | 前端窗口采样 | 播放 FFmpeg 采样 |
| --- | ---: | ---: | ---: | ---: | ---: |
| VP9 WebM，含画布 | 67 | 10 | 11 | 7,885 | 4,951 |
| H.264 MKV，仅执行图 | 76 | 12 | 19 | 6,955 | 3,307 |

[本轮原始读数](embedded-startup-test.txt)中，所有有效样本的本地和非本地峰值均为 0 字节。两次回放均从查看器打开了工作流，导出一致，未提交任务。短片没有音轨。启动期间驱动尚未返回数据的查询和已确认退出的查询分别列为 `starting_unavailable` 和 `terminating_skipped`。前端启动采样仅覆盖两个工具执行前后及运行中，不含从启动程序到打开媒体之前的全部时间。进程间隙、采样间隙、桌面合成器和模型显存不在结论内。

生成上节的两段视频后，可用以下命令逐像素核对普通预览与诊断首帧，并检查临时文件在释放后消失。命令还会验证暂停只解码一帧、恢复播放能重新建立连续流。

```powershell
foreach ($clip in @('target/ebmlqa-both.webm', 'target/ebmlqa-api.mkv')) {
    $env:BETTER_CUI_TEST_VP9 = (Resolve-Path -LiteralPath $clip).Path
    cargo test --release --locked --features metrics -- --ignored --nocapture --test-threads=1 external_poster_matches_and_releases_files external_pause_stops_after_one_frame
    if ($LASTEXITCODE) { throw "视频验收失败" }
}
Remove-Item Env:\BETTER_CUI_TEST_VP9
```

## 结果

[原版导入对照](../scripts/compat/embedded.py)覆盖 PNG、WebP、MP4 与 WebM 四种格式各两种情况。合成视频需要 FFmpeg。仅含执行图时还原出六个渐变节点，同时含画布时优先加载四节点子图执行图。Rust 与原版导出字段一致，源文件保持不变。

[窗口输入测试](../src/app/original_tests.rs)覆盖拖放、原图、打开工作流、另存、纯图片和损坏画布。实际后端历史恢复后重新执行，393,216 个 RGB 像素一致。[历史测试](../src/jobs.rs)还覆盖子图节点编号碰撞和未知输出。

[隐藏窗口回放](../src/app/embedded_probe.rs)读取上述两张样例，按实际按钮位置移动指针、按下和释放。在 2160 × 1350 窗口先显示原图，再平移缩放恢复的画布。每次 12 秒。切换帧单独计入总样本。两次均有 2 个标签、6 个节点、5 条连线，重新导出与图片中的 API 节点表一致，未提交任务。

| 来源 | 查看器帧 | 画布帧 | 帧间隔 P95 | 显存采样 | 本地及非本地显存峰值 |
| --- | ---: | ---: | ---: | ---: | ---: |
| PNG | 6,602 | 3,449 | 2.96 ms | 10,052 | 0 B |
| WebP | 3,590 | 3,600 | 2.77 ms | 7,191 | 0 B |

对同一段合成视频也做了测试。首次两轮回放合计 20,491 次显存采样。修复旧版上传按钮和图库开关后的复测与发布编译重叠，另有 14,617 次采样。四轮均切换成功，本地与非本地峰值均为 0 字节。详见[视频验证记录](embedded-video-test.txt)。

只读检查 150 个本机 MP4。136 个包含完整画布，2 个只有执行图，均通过 CPU 绘制。12 个没有工作流。与 FFprobe 提取的字段比较，完整 JSON 和纯视频分类均一致。一份只有执行图的文件含缺失的 RIFE Video Stream，保留为占位节点。未运行这些视频中的任务。

这些数值仅覆盖该窗口和采样时段，不能排除采样间隙的瞬时分配。系统桌面合成、后端和浏览器进程不在前端统计内。独立 CUDA 阳性对照用于确认计量能读到显存分配。详见[本轮测试记录](embedded-test.txt)。
