# 其余工作流的七类离线节点声明

[核对脚本](../scripts/compat/extra_declarations.py)按固定地址读取 13 份公开文件，先验证 SHA-256，再解析 Python 语法树。没有导入插件、加载 DLL 或模型，也没有执行工作流。Registry 的 Essentials 1.1.0 下载名为 node.tar.gz，内容为 ZIP，只在内存中读取注册入口与 mask.py。

本机只读扫描 17 份工作流及其子图，5 份包含这七类节点，共 8 个实例。7 个处于旁路，1 个禁用。7 个实例能找到端口名称、类型、顺序及控件键全部匹配的声明，其中 3 个依赖历史版本。剩余 1 个混用不同版本的端口。所有导出的条目都标有 `better_cui_static_only`。这些数据只能帮助离线识别，不能证明安装状态或推理可用性。

## 无冲突的增量 nodes.json

| 类 | 公开来源与核对结果 |
| --- | --- |
| `DLSS5NeuralRender` | [storyAura 的节点定义](https://github.com/storyAura/DLSS5-Comfyui/blob/b00ccbbc0510abcbb8afc7d383dafa5c9b31f793/nodes.py#L56)里有旧式注册及 V3 入口。[ComfyUI 0.45.0 的加载顺序](https://github.com/Comfy-Org/ComfyUI/blob/v0.45.0/nodes.py)优先读取 NODE_CLASS_MAPPINGS。两个实例均匹配。枚举从 [dlss5_backend.py](https://github.com/storyAura/DLSS5-Comfyui/blob/b00ccbbc0510abcbb8afc7d383dafa5c9b31f793/dlss5_backend.py) 与 [vendor_dlls.py](https://github.com/storyAura/DLSS5-Comfyui/blob/b00ccbbc0510abcbb8afc7d383dafa5c9b31f793/vendor_dlls.py) 的字典键读取。 |
| `LayerUtility: ImageReel` | [LayerStyle 的 ImageReel](https://github.com/chflame163/ComfyUI_LayerStyle/blob/89014d833d2ad0998d724090eff1456692692a1d/py/image_reel.py#L13)声明一张必填图片、三张可选图片、六个控件和一个 Reel 输出。 |
| `LayerUtility: ImageReelComposit` | [ImageReelComposit](https://github.com/chflame163/ComfyUI_LayerStyle/blob/89014d833d2ad0998d724090eff1456692692a1d/py/image_reel.py#L92)使用 Reel 输入和 IMAGE 输出。保留静态主题，动态字体目录以空 COMBO 表示。 |

## 版本冲突的增量 legacy.json

以下三项都带有 `better_cui_source_conflict`。只有明确需要历史布局时才考虑单独加入离线目录。不能覆盖真实服务声明。

- `llama_cpp_model_loader` 和 `llama_cpp_parameters` 与上游[旧加载器](https://github.com/lihaoyun6/ComfyUI-llama-cpp_vlm/blob/3064ca917d834816c8b68acf98439074e30defac/nodes.py#L206)及[旧参数节点](https://github.com/lihaoyun6/ComfyUI-llama-cpp_vlm/blob/3064ca917d834816c8b68acf98439074e30defac/nodes.py#L432)匹配。保存的版本却指向[另一版声明](https://github.com/lihaoyun6/ComfyUI-llama-cpp_vlm/blob/c3a6314175e440b4bfc6526ba8ea1156bc0d9de3/nodes.py#L373)。两个图像令牌数控件从参数节点移到了加载器，模型端口名也已变化。脚本没有枚举模型，投影模型选择框只保留上游固定的 `None` 选项。
- `MaskPreview+` 的 [Essentials 1.1.0 发行包](https://api.comfy.org/nodes/comfyui_essentials/versions/1.1.0)继承核心 SaveImage。保存的节点没有输出槽，与 [ComfyUI 0.1.0](https://github.com/Comfy-Org/ComfyUI/blob/v0.1.0/nodes.py) 相符。[0.45.0](https://github.com/Comfy-Org/ComfyUI/blob/v0.45.0/nodes.py) 继承的声明会多出一个 IMAGE 输出。该节点仍属于输出节点，保存的实例已禁用。匹配旧版不能确定当时实际使用的核心版本。

## 仅供对照的 another.json

`llama_cpp_instruct_adv` 同时保存了旧的 `llamamodel` 和新的 `llama_model` 两个模型输入，只有后者接线。控件沿用[旧版](https://github.com/lihaoyun6/ComfyUI-llama-cpp_vlm/blob/3064ca917d834816c8b68acf98439074e30defac/nodes.py#L240)，三个输出与[标注版本](https://github.com/lihaoyun6/ComfyUI-llama-cpp_vlm/blob/c3a6314175e440b4bfc6526ba8ea1156bc0d9de3/nodes.py#L437)一致。文件仅保留标注版本的公开声明，标记冲突，不混入旧端口。请勿把这一项当作已经匹配的增量。

## 复测

在项目根目录以已配置的测试环境运行。首次获取仅访问固定的公开 URL，后续核对可完全离线。将 `$workflows` 指向本机原件目录。省略 `--workflows` 时只比对上游来源，不读取本机图。省略 `--output` 时不生成声明。输出文件已存在会拒绝写入。

~~~powershell
$python = ".\target\test-venv\Scripts\python.exe"
$sources = ".\target\parity-0101\extra"
& $python -B -s -X utf8 scripts/compat/extra_declarations.py --sources $sources --fetch
& $python -B -s -X utf8 scripts/compat/extra_declarations.py --sources $sources --workflows $workflows --output "$sources\review"
~~~

~~~text
extra_declarations direct=3 legacy=3 reference_only=1 inference=false
extra_workflows files=17 matched=5 instances=8 bypass=7 disabled=1 other_modes=0 ports_exact=7 reference_only=1
~~~

若准备合并离线目录，可用 [catalog_delta.py](../scripts/compat/catalog_delta.py) 比较加入声明前后的执行图和兼容副本。这里的结构核对与执行图等价检查是两项独立测试。
