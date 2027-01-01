# MossJSONPage 分镜兼容节点

当 ComfyUI 缺少 `MossJSONPage`，又希望保留八个输出端口及其连线时，可使用 [Better-CUI 兼容包](../integrations/better_cui_compat/)。它按 [Rust 分镜副本](../src/app/story/portable.rs) 的顺序生成单页文字提示词，逐格写入场景、构图、出场名单和台词。它不生成分格坐标，也不重现原插件的报告或版式算法。样本中三个输入和八个输出的名称、顺序、类型与兼容声明一致。工作流没有记录原插件包名与版本，尚未对照原版画面效果。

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
| 0 | PROMPT · STRING | 英文标签，保留原文及对白顺序 |
| 1、2 | WIDTH、HEIGHT · INT | 以像素计，每项 1 到 16384，仍须满足下游约束 |
| 3 | SEED · INT | `-1` 表示读取 `layout.seed`，其他覆盖值直接生效，包括 0。最终种子范围为 0 到 2⁵³−1 |
| 4、5 | STEPS · INT、CFG · FLOAT | 采样步数 1 到 10000，CFG 为 0 到 100 的有限数 |
| 6 | REPORT · STRING | 带 Better-CUI 标记的格数、宽高、种子、步数、CFG、版式和尺寸来源 |
| 7 | NEGATIVE · STRING | 从 `layout.negative` 原样读取。执行图有此接线时要求非空白，未接线且省略时为空串 |

非空的 `layout_override` 优先于 `layout.layout_id`。仅接受 `auto:N` 或 `page_N`，N 必须等于分镜格数。未知版式、重名 JSON 字段和未支持的结构字段会报错。顶层 `extra` 仅作附带数据，模板忽略其内容。

角色 1 至 128 个，名称非空且唯一。分镜 1 至 256 格，每格出场名单和对白各至多 128 项，`lines` 可省略。出场名单和发言人按文字保留，不要求全部列入角色表。正文和生成的提示词各限 256 KiB，按 UTF-8 字节计算。

## 为什么建议显式填写尺寸

`layout.width` 和 `layout.height` 必须同时填写或同时省略。明确给出两项时，报告显示 `size_source=layout`，适合仅发送 API 执行图的客户端。

两项都省略时，需要随请求提供 `extra_data.extra_pnginfo.workflow`。模板核对当前执行图和顶层画布的连线，分别从直连的同名 INT 输入读取 `widgets_values_named.width` 和 `widgets_values_named.height`，报告显示 `size_source=workflow`。同一尺寸的多个备用值必须一致。若缺少其中一条直连、画布没有具名备用值、连线不一致或备用值冲突，请直接填写两项。模板不会从版式名、历史报告或无字段名的控件数组猜测宽高。

仅选择 REPORT 分支时，执行图会裁掉接收宽高的节点。此时模板只核对原画布的直连和具名备用值，报告显示 `size_source=report_workflow`。该操作不会恢复或执行生成分支。使用其他端口时仍要求执行图中的尺寸连线或正文里的明确宽高。

**每次执行都会重新检查本节点。** 画布元数据可能改变而 API 参数完全相同，沿用缓存会返回旧尺寸，或漏掉新增的负面提示词连线。因此下游节点也可能重复计算，运行大型模型前应确认这一成本。

## 验证

在仓库根目录执行 [测试脚本](../scripts/compat/story_page_test.py)。默认只需 Python 标准库，覆盖模板顺序、参数覆盖、负面接线、拒绝含糊输入、两种画布连线格式和尺寸冲突。

~~~powershell
python -B -s -X utf8 scripts/compat/story_page_test.py
~~~

可选的 Windows CPU 集成测试需要已准备的 `target/test-venv`、`target/comfy-test` 和 `target/release/Better-CUI.exe`，以及空闲的回环端口 18221。临时目录沿用当前环境。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/story_page_test.py --cpu
~~~

本轮通过 6 项单元测试。在 ComfyUI 0.45.0 CPU 环境中，独立加载 [story.py](../integrations/better_cui_compat/story.py)，用实时目录编译[合成分镜](../examples/storyboard-copy.json)的 8 个节点。连续两次提交同一份 API 图，仅改变画布备用宽度，逐次核对 5 个文本预览和 PNG 文件头，得到 128×64 与 160×64。图片来自 `EmptyImage`，仅验证宽高和缓存行为。第三次只导出并运行两节点的报告分支，确认尺寸为 160×64，未运行图片分支。过程未加载模型，未执行私人工作流。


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
