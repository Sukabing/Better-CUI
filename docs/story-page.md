# MossJSONPage 分镜兼容节点

当 ComfyUI 缺少 `MossJSONPage`，又希望保留八个输出端口及其连线时，可使用 [Better-CUI 兼容包](../integrations/better_cui_compat/)。默认文字模式按 [Rust 分镜副本](../src/app/story/portable.rs) 的顺序生成单页文字提示词，逐格写入场景、构图、出场名单和台词。默认模式不写分格坐标。另可[明确选择目录版式](#指定目录版式)来生成带坐标的 MOSS JSON。样本中三个输入和八个输出的名称、顺序、类型与兼容声明一致。工作流没有记录原插件包名与版本，尚未取得同名节点的实现，不能保证原版的自动排版、报告或画面效果。

需要让工作流脱离兼容包运行时，参见[在编辑器中制作通用副本](json-page.md)。

## 启用与核对

将整个 `integrations/better_cui_compat` 包作为一个目录放入测试后端的 `custom_nodes`，例如 `custom_nodes/zz_better_cui_compat/`，重启后端。该包还包含其他兼容节点，入口会跳过已经注册的同名类。实际加载顺序取决于后端。检查 `/object_info/MossJSONPage` 中的 `category`，仅 `Better-CUI/compat` 表示这里描述的模板。已安装原节点时建议继续使用原节点。

在 `json_text` 填入以下合成示例，保持 `layout_override` 为空、`seed_override` 为 `-1`。

~~~json
{
  "characters": [{"name": "A", "appearance": "blue coat"}],
  "panels": [{
    "scene_en": "A quiet station at sunrise",
    "composition": "wide shot",
    "actors": ["A"],
    "lines": [{"speaker": "A", "text": "早上好！"}]
  }],
  "layout": {
    "layout_id": "auto:1",
    "style": "ink",
    "width": 512,
    "height": 768,
    "seed": 42,
    "steps": 24,
    "cfg": 4.5,
    "negative": "blur"
  }
}
~~~

| 槽位 | 输出 | 取值 |
| --- | --- | --- |
| 0 | PROMPT · STRING | 默认生成英文标签的文字提示词。目录版式输出 MOSS JSON |
| 1、2 | WIDTH、HEIGHT · INT | 以像素计，每项 1 到 16384，仍须满足下游约束 |
| 3 | SEED · INT | `-1` 表示读取 `layout.seed`，其他覆盖值直接生效，包括 0。最终种子范围为 0 到 2⁵³−1 |
| 4、5 | STEPS · INT、CFG · FLOAT | 采样步数 1 到 10000，CFG 为 0 到 100 的有限数 |
| 6 | REPORT · STRING | 带 Better-CUI 标记的格数、宽高、种子、步数、CFG、版式和尺寸来源 |
| 7 | NEGATIVE · STRING | 从 `layout.negative` 原样读取。执行图有此接线时要求非空白，未接线且省略时为空串 |

非空的 `layout_override` 优先于 `layout.layout_id`。文字模式接受 `auto:N` 或 `page_N`，N 必须等于分镜格数。未知版式、重名 JSON 字段和未支持的结构字段会报错。顶层 `extra` 仅作附带数据，模板忽略其内容。

角色 1 至 128 个，名称非空且唯一。分镜 1 至 256 格，每格出场名单和对白各至多 128 项，`lines` 可省略。出场名单和发言人按文字保留，不要求全部列入角色表。正文和生成的提示词各限 256 KiB，按 UTF-8 字节计算。

## 从旧 PNG 恢复分镜

查看历史画布时，先核对 [ShowText 的两份文字](embedded.md#核对-showtext-的两份记录)。位置值和具名值不一致时，需自行确认哪份能代表当时的执行结果。分镜编辑器不会自动采用旧报告。

- 构图字段 `composition` 可以省略，效果与空字符串相同。`null`、布尔值和数组仍会报错。
- 精确小写 `"actors":"none"` 表示无人物格。要求该格没有对白、构图和人物框，角色表也不能含同名角色。编辑器保留字符串，点 **改为出场名单** 才将它转成空数组。
- 手工人物框 `boxes` 只用于目录版式。按 `actors` 顺序，每位已登记的角色对应一个 `[左, 上, 右, 下]` 矩形，最多三人。坐标相对于该格内容区域，范围 0 到 1，左边应小于右边，上边应小于下边。不能同时指定非空构图。文字模板无法传递坐标，请自行核对并选择版式。比如两个出场角色可以使用 `[[0.02,0.27,0.48,0.97],[0.57,0.26,0.94,0.90]]`。
- `page_no`、`page_summary`、`title` 和 `note` 可在编辑器的 **原稿附注（只读）** 中查看。兼容节点尚未确认它们如何参与提示词、版式或执行，遇到这些字段时会停止并说明原因。通用文字副本也会拦截人物框和附注。若已确认这些附注无需参与本轮生成，可从[预览附注副本](json-page.md#核对附注并创建执行副本)核对内容，再为固定版式单独建一个标签。

### 在编辑器核对两份历史报告

进入「整页版式」，展开「历史报告核对（打开时）」。只要 REPORT 唯一直连一项 ShowText 文字，且至少一份记录符合已核对的旧格式，就能查看摘要，无需安装版式目录。两处文字不同时，分别展示画布位置值与具名值。只保留打开编辑器时的核对结果，修改草稿后不会重新解释旧报告。

- 对照原稿的角色数、格数、画风、种子、步数、CFG、手工框格数、无人物格数，以及明确填写的宽高和负面词字数。负面词按 Unicode 码点计数，不计 UTF-8 字节。外接输入与覆盖参数可能改变实际执行值。
- 如果两份报告都能解析，还会对照它们的角色与格数、画风、版面名、画幅、采样参数行、逐格记录和正负提示词字数。缺失的负面词字数单列。即使分别与正文核对都通过，两份报告也可能保留不同的逐格记录。只列出差异类别，不保存逐格原文。
- 提示词栏只显示旧报告记录的字数。正文缺少负面词而旧报告记录了非零字数时，请检查采样器的负面条件接线。旧版报告没有这一项时会显示「字数未记录」。
- 字段一致仍可能有不同的对白、构图或提示词。出现冲突时请在 ShowText 核对原文后手动选择。打开核对栏不会选择记录、改写稿件、补填负面词或提交任务。

### 只读复测

在 24 张 PNG 的分镜子目录内，按文件身份去重后，23 张包含分镜记录。每张有一个分镜节点，共 74 格。归档根目录中的大小写不同路径会将这批记录计作 46 条。下表只统计独立文件。

| 检查 | 结果 |
| --- | --- |
| 画布、具名值与执行图的三个输入相同 | 23/23 |
| REPORT 直连的 ShowText 可直接使用 | 5/23，其余 18 份按画布文字在内存中模拟人工选择 |
| 核对后唯一匹配目录版面并能打开编辑器 | 23/23，共 3 种版式，原样应用未改动文档或撤销栈 |
| 两份报告文字不同的 18 份 | 13 份具名记录与正文有可见差异，5 份的可核对字段都相符。1 份具名报告缺少负面词字数 |
| 位置报告的提示词长度 | 2,462 至 9,076 字。19 份显式填写的负面词字数与记录相符，另 4 份没有填写却都记录了 273 字 |
| 采样器负面条件 | 23 份都使用独立 CLIPTextEncode 的文本常量，均与报告中的负面词长度不同。上述 4 份实际使用 1,452 字。没有一份连接分镜的 NEGATIVE 输出 |
| 历史格式 | 62 格省略构图，6 格标记无人物，26 格共有 52 个手工人物框 |
| 文字模板完成本机试算 | 9/23，其余 8 份需要坐标，6 份含未核实附注 |
| 明确按上次报告选择目录版式 | 17/23，成功项的宽、高、种子、步数和 CFG 均与旧报告相符 |
| 附注导致的拦截 | 6 份含页码和概述，格标题与备注各 18 项 |
| 核对原文并另建执行副本 | 6/6 可导出、撤销、重做，兼容输出与上游几何编译器逐字相同。原件直接试算仍拦截 |

[历史核对脚本](../scripts/compat/story_history.py)的 `--reports-only` 模式使用 Pillow，仅读取 PNG 元数据、核对执行接线和报告。不需要布局源码，不写出文件。表中的版式与试算检查需要另行使用 `--layout-source` 指向固定版本的本地布局源码。仅在内存中调用兼容节点，不会把私人数据发给后端，也不会写出提示词或执行图。它分别核对手工框与无人物标记数量。历史报告未提供完整的生成提示词和像素框，不能据此证明原插件的构图细节、自动选版算法或生成效果。

~~~powershell
python -B -s -X utf8 scripts/compat/story_history.py --history "$env:BETTER_CUI_PNG_HISTORY" --reports-only
python -B -s -X utf8 scripts/compat/story_history.py --history "$env:BETTER_CUI_PNG_HISTORY" --layout-source "$env:MOSS_PANEL_SOURCE"
cargo test --release --locked --offline --features metrics -- historical_story_pages --ignored --nocapture --test-threads=1
~~~

将 `BETTER_CUI_PNG_HISTORY` 设为分镜子目录，`BETTER_CUI_STORY_CATALOG` 设为包含目录版式的节点快照。Rust 复测会逐个打开编辑器、核对上次版面并原样应用到内存副本。保留含图库的全目录复测入口 `historical_show_text`。

## 文字模式为什么建议显式填写尺寸

`layout.width` 和 `layout.height` 必须同时填写或同时省略。明确给出两项时，报告显示 `size_source=layout`，适合仅发送 API 执行图的客户端。

两项都省略时，需要随请求提供 `extra_data.extra_pnginfo.workflow`。模板核对当前执行图和顶层画布的连线，分别从直连的同名 INT 输入读取 `widgets_values_named.width` 和 `widgets_values_named.height`，报告显示 `size_source=workflow`。同一尺寸的多个备用值必须一致。若缺少其中一条直连、画布没有具名备用值、连线不一致或备用值冲突，请直接填写两项。模板不会从版式名、历史报告或无字段名的控件数组猜测宽高。

仅选择 REPORT 分支时，执行图会裁掉接收宽高的节点。此时模板只核对原画布的直连和具名备用值，报告显示 `size_source=report_workflow`。该操作不会恢复或执行生成分支。使用其他端口时仍要求执行图中的尺寸连线或正文里的明确宽高。

**每次执行都会重新检查本节点。** 画布元数据可能改变而 API 参数完全相同，沿用缓存会返回旧尺寸，或漏掉新增的负面提示词连线。因此下游节点也可能重复计算，运行大型模型前应确认这一成本。

## 按历史接线验证 MOSS 采样和保存

[小模型脚本](../scripts/compat/story_moss_live.py)支持两部分独立检查。历史检查只读指定的本机分镜目录。只执行合成场景时可省略 `--history`。使用隔离 ComfyUI 0.45.0 的测试解释器、Pillow、已暂存的 `better_cui_fixture`、下文固定版布局源码和隔离环境原有的推理依赖。本机端口为 18228。无需下载模型权重。

~~~powershell
$py = ".\target\test-venv\Scripts\python.exe"
$check = @("-B", "-s", "-X", "utf8", "scripts/compat/story_moss_live.py")
& $py @check --history $env:BETTER_CUI_PNG_HISTORY --check-only
& $py @check --history $env:BETTER_CUI_PNG_HISTORY --check-only --probe-exe $metrics --catalog $env:BETTER_CUI_STORY_CATALOG
& $py @check --layout-source $env:MOSS_PANEL_SOURCE --exe $exe --no-wmi
~~~

将 `$metrics` 和 `$exe` 分别设为带 metrics 特性和普通版本的程序路径。仅当 Windows 上 Python 设备检测阻塞时才需要 `--no-wmi`。历史模式核对了 6 个不同文件，每个执行图有 25 个节点。全部都使用 MOSS 文本编码、正则替换和 Flux2 潜空间，采样器为 euler，调度器为 sgm_uniform。保存前缀由两路各三段文字组成，开关分别选中第一路 1 次、第二路 5 次。隐藏窗口可逐份打开分镜、测前端进程显存并确认原图字节不变。

采样测试独立构建 23 节点合成图。原图的加载器与两级 LoRA 改为内存中的[随机小网络](../scripts/compat/story_moss_fixture.py)和[小型 VAE](../scripts/compat/story_vae_fixture.py)，增加条件文字与设备计数两个输出。保留四层 Qwen3.5、一个 MOSS Image 主块、128 通道潜空间以及原生 CLIPTextEncode、KSampler、VAEDecode 和 SaveImage。主图按两条保存路径各运行一次。第三次以固定版目录编译器独立生成的手填条件、尺寸和采样参数为对照。三次均使用 CPU、1024×1536、种子 42 和 2 步，核对了前向张量、历史、保存文件与下载字节。两张分镜输出 PNG 均由 Rust 重开并导出同样的执行图。不同文件名不会改变像素。随机参数无法反映生产模型画质或原始附注语义。

## 指定目录版式

兼容包可以按需调用 [ComfyUI-MossPanelDataset 的固定版本](https://github.com/sepiablue-ai/ComfyUI-MossPanelDataset/tree/89f12fe8ea22604d2e587695d669060ec4d26d3b)。在一份本机工作流里，保存的报告包含具体版式名、尺寸和三个构图名。它们与这个目录中的一页和三个构图分别吻合。原来的版式字段只写了格数，无法据此还原其自动选版规则。安装目录后，`auto:N` 和 `page_N` 仍输出原文字模板。

在后端停止时，把 `$package` 设为已安装的兼容包目录，即含 `story.py` 的目录。下面的[安装脚本](../scripts/compat/stage_story_layout.py)在本机核对七个文件的 SHA-256，保留上游 MIT 许可和编译器，不安装图片、模型、Web 路由或额外节点。仅明确指定 `--fetch` 时联网。若已有该提交的源文件，可改为 `--source "$env:MOSS_PANEL_SOURCE"`，目录需要保留原始换行。已有 `_panel_dataset` 时脚本拒绝覆盖。

~~~powershell
$package = Join-Path $env:COMFY_ROOT "custom_nodes/zz_better_cui_compat"
python -B -s -X utf8 scripts/compat/stage_story_layout.py --package $package --fetch
~~~

重启后端并确认加载的是兼容节点。在线画布按 R 刷新节点目录后，分镜编辑器可据服务声明展示版式选择器。离线模式需要保存了版式声明的新节点快照。缩略图读取本次后端的 `input.required.layout_override[1].better_cui_layouts`，每个条目包含目录 ID、日文名、英文名、宽高和按阅读顺序排列的归一化多边形。它不包含角色、场景、台词或样例图片。缺少数据、目录不完整或解析失败时不公布选择器数据，文字模板仍可运行。安装或修复可选包后须重启后端再刷新。

在分镜编辑器打开 **整页版式**。横向滚动缩略图可查看同格数的所有版面，蓝色轮廓对应当前分镜，序号按目录的阅读顺序显示。悬停查看名称、ID 和尺寸。正文已有的宽高与目录冲突时，相应缩略图不可选。编辑器打开时固定目录，刷新后重新进入才会使用新目录。

- 点击缩略图只修改草稿的版式 ID。点击 **按格数生成文字** 恢复 `auto:N` 文字模板。
- 点击 **按种子选版** 写入 `seeded:N`。仅在兼容包声明 `better_cui_seeded_layout=true` 时显示。没有格数和画幅都匹配的版式时按钮禁用。
- 改动正文种子后，缩略图会标出当前选中的版式。外层种子不是 -1 时优先使用它。**定位当前** 可单独查看预览页。**固定预览版式** 将选中的目录 ID 写入草稿，此后改种子不会换版。检索条件不参与候选排序。种子接线、两份记录冲突、版式被外层覆盖或目录解析不完整时，不预测执行结果。
- **采用直格 01** 固定为历史样本中出现过的直格 ID。只在 2、3、5 格、目录含对应 ID、画幅匹配且没有外层覆盖时显示。参见[历史样本和限制](json-page.md)。选版后若目录刷新使所选版式失效，应用会提示重开核对。
- 使用 Better-CUI 兼容包时，增删分镜会同步原本格数正确的 `auto:N`、`page_N` 和已支持的 `seeded:N`。固定 ID、外层覆盖、格数本就不符和未知插件的值保持原样。
- 仅当本节点的 REPORT 唯一直连 ShowText，旧报告中的名称和宽高能唯一匹配，且格数及正文尺寸符合时，才显示 **采用上次报告版式**。旧报告可能对应更早的文档，点击前请核对缩略图和画幅。支持工作流中的单条字符串和历史 PNG 画布里的单元素列表。多条结果、空文本或文字副本冲突时不取用。可先[核对 ShowText 的两份记录](embedded.md#核对-showtext-的两份记录)再打开分镜编辑器。
- **应用到节点** 后可以一次撤销。返回并放弃草稿不会更改正文。以上操作都不会提交工作流。

也可在节点的 **layout_override** 中明确填写目录 ID，例如 `catalog_3_straight_01`，也可选择目录中的日文或英文完整名称。填写 `layout.layout_id` 效果相同，外层覆盖优先。版面名称、坐标和尺寸取自[版式目录](https://github.com/sepiablue-ai/ComfyUI-MossPanelDataset/blob/89f12fe8ea22604d2e587695d669060ec4d26d3b/data/layouts.json)。这一路径不需要下游备用值。正文如有宽高，须成对填写并与所选版式一致。先核对报告中的尺寸再运行采样分支。

下面的合成示例可以粘贴到 `json_text`。将外层覆盖设成上述 ID，得到 1024×1536 的三格页。清空外层覆盖后，会按 `auto:3` 返回普通文字。

~~~json
{
  "characters": [{"name": "A", "appearance": "blue"}, {"name": "B", "appearance": "red"}],
  "panels": [
    {"scene_en": "At the station", "composition": "solo_16", "actors": ["A"]},
    {"scene_en": "On the train", "composition": "solo_22", "actors": ["A"]},
    {"scene_en": "At the lake", "composition": "duo_30", "actors": ["A", "B"],
     "lines": [{"speaker": "A", "text": "早上好！"}]}
  ],
  "layout": {"layout_id": "auto:3", "style": "", "width": 1024, "height": 1536,
             "seed": 42, "steps": 25, "cfg": 3.5}
}
~~~

- 目录版式支持 2 到 6 格。每格 `composition` 可留空，或填[构图目录](https://github.com/sepiablue-ai/ComfyUI-MossPanelDataset/blob/89f12fe8ea22604d2e587695d669060ec4d26d3b/data/compositions.json)中的 ID 或完整名称。选择构图时，人物框按 `actors` 顺序分配，人数必须与该构图一致。未知构图会报错。
- 每格至多三位已登记角色、三句对白，发言人须在该格出场。上游[编译器](https://github.com/sepiablue-ai/ComfyUI-MossPanelDataset/blob/89f12fe8ea22604d2e587695d669060ec4d26d3b/dataset.py)计算人物、画框和气泡坐标，使用以页面中心为原点的 `yxyx` 像素顺序。兼容包保留这些数据。上游默认黑白漫画，非空 `style` 只附加到整页说明，未复刻未知的原插件风格转换或负面提示词生成。
- 在仓库根目录运行 `python -B -s -X utf8 scripts/compat/story_page_test.py --layout-source "$env:MOSS_PANEL_SOURCE"` 可以离线复测。196 份版式的画框与独立坐标换算一致，涵盖 120 种构图。选择器的 196 项元数据与上游多边形和阅读顺序逐一匹配。损坏的目录不会破坏文字模板。上述三格样本在 ID、日文全名和英文全名下均与上游直接编译的 JSON 完全一致，逐项核对了三格、四个人物框和一个对白框。对照只验证提示词和坐标，未加载 MOSS 生成模型。

### 按种子选版

这是 Better-CUI 提供的可复现选版方法。原插件如何自动选版仍未核实。已保存的 `auto:N`、`page_N`、固定 ID 和目录名称保持原来的含义。请先更新兼容包并安装上述固定版本目录，重启后端、刷新目录，重新打开分镜编辑器。

用上面的三格样例，将 `layout.layout_id` 或外层 `layout_override` 设为 `seeded:3`。外层非空值始终优先。后端收到任务后按格数筛选目录，正文有宽高时再筛选相同画幅。两项都省略时采用所选版式的尺寸。没有匹配项、格数与正文不符、目录缺失或只填一项尺寸时会报错。

候选按目录 ID 升序排列，从 0 开始计数。用最终种子除以候选数量的余数选择一项。固定版本的 2 至 6 格分别有 38、39、40、40、39 项，均为 1024×1536。三格样例的正文种子 42 选中第 4 项 `catalog_3_diagonal_05`。将 `seed_override` 设为 12 时选中第 13 项 `catalog_3_straight_01`，提示词与手选该版式完全一致。种子覆盖也会改变下游 SEED 输出。要固定版式并单独调整采样种子，请改填报告中的实际版式 ID。

报告首行保留具体名称和画幅，第二行列出实际 ID、构图和例如 `selection=seeded:3 candidate=13/39` 的选择结果。目录顺序改变不影响选版，增删匹配项则可能改变结果。离线测试按种子逐一选中 196 个版式，逐项与手选同一 ID 的完整提示词和宽高核对一致，并覆盖零种子、最大允许值和无匹配项。

## 验证

在仓库根目录执行 [测试脚本](../scripts/compat/story_page_test.py)。默认只需 Python 标准库，覆盖模板顺序、参数覆盖、负面接线、拒绝含糊输入、两种画布连线格式和尺寸冲突。

~~~powershell
python -B -s -X utf8 scripts/compat/story_page_test.py
~~~

可选的 Windows CPU 集成测试需要已准备的 `target/test-venv`、`target/comfy-test` 和 `target/release/Better-CUI.exe`，以及空闲的回环端口 18221。临时目录沿用当前环境。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/story_page_test.py --cpu
~~~

本轮通过 9 项单元测试。在 ComfyUI 0.45.0 CPU 环境中，独立加载 [story.py](../integrations/better_cui_compat/story.py)，用实时目录编译[合成分镜](../examples/storyboard-copy.json)的 8 个节点。连续两次提交同一份 API 图，仅改变画布备用宽度，逐次核对 5 个文本预览和 PNG 文件头，得到 128×64 与 160×64。图片来自 `EmptyImage`，仅验证宽高和缓存行为。第三次只导出并运行两节点的报告分支，确认尺寸为 160×64，未运行图片分支。第四次省略合成分镜的构图字段，验证文字、参数和报告与显式留空一致。过程未加载模型，未执行私人工作流。


### 核对目录版式的联机传递

在前面的 `--cpu` 命令后追加 `--layout-source "$env:MOSS_PANEL_SOURCE" --no-wmi`。脚本先把摘要符合要求的目录装入这次测试的临时插件。再从隔离后端取回 196 项声明，用 Rust 导出八节点合成图，向后端提交。除默认的四次检查外，额外核对八个坐标框所在的完整提示词、种子、步数、CFG、版式报告和通过 `/view` 读回的 1024×1536 PNG。另用 `seeded:3` 和外层种子 12 再导出一次，检查与手选版式相同的提示词、画幅和新报告。最后一组包含无人物格、两个手工人物框和第二位角色先发言的对白，输出提示词及坐标与独立调用固定版编译器的结果逐字一致。预览来自 EmptyImage，只验证画幅接线。未提交私人分镜或调用生产模型。

### 用分镜参数采样

在上述隔离环境中，运行 `scripts/compat/story_page_sampling.py`，需要空闲的本机端口 18228。脚本在临时目录中复制[分镜节点](../integrations/better_cui_compat/story.py)和[小型随机网络](../scripts/compat/gpu_fixture.py)。Rust 导出十节点执行图后，脚本先逐项校验节点和连线，再把宽度、高度、种子、步数和 CFG 接入潜空间与 KSampler，和独立手填参数的预览逐像素比较。换种子的对照必须改变图片。其余三个输出分别检查正面、负面文本与报告。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/story_page_sampling.py
~~~

默认运行保留固定条件张量，未加载 CLIP。两组预览的 15,872 个像素均与手填对照一致，两次换种子都改变了图片。详见[联机与模型记录](media-playback-test.txt)。

### 检查正负提示词是否影响采样

加上 `--clip` 会在上述六项任务后再运行六项 CPU 任务。`--no-wmi` 用于解决 Windows 上机器信息查询卡住的问题。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/story_page_sampling.py --clip --no-wmi
~~~

[文本编码夹具](../scripts/compat/story_clip_fixture.py)使用隔离 ComfyUI 自带的 SD1 分词器和单层 32 维随机 CLIP，权重在内存中生成。Rust 导出的 13 节点执行图把分镜的正面、负面文本各接入一个原生 `CLIPTextEncode`，再将两路输出接到 KSampler。每次采样检查两个编码器调用的实际输出、U-Net 和 VAE 都在 CPU 上。

2027 年 1 月 1 日复测时，三组 128×64 预览共 24,576 个像素，逐个与独立手填文本和参数的结果相同。固定种子及其余参数，仅将绿色山丘改为海浪与沙滩，24,576 个单通道值中有 5,483 个变化。恢复场景，仅将负面词从 `rain` 改为 `snow`，有 3,803 个变化。这说明两条文本路径都能影响采样。随机权重无法评估语义匹配、画质或原插件版式。
