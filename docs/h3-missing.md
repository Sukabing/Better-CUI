# 01 的四项旁路节点声明

[核对脚本](../scripts/compat/h3_missing.py)读取固定版本的公开 Python 源码或 Registry 发行包，校验 SHA-256 后静态解析节点定义和注册入口。不导入第三方插件、不启动后端、不加载模型。这里的「匹配」只涉及声明，不能据此确认实际安装、运行结果或显存占用。

## 版本与差异

| 保存的类名 | 核对来源 | 结果 |
| --- | --- | --- |
| `DenoMiniMaxH3AccLoader` | [Registry 的 deno-custom-nodes 0.7.106](https://api.comfy.org/nodes/deno-custom-nodes/versions/0.7.106) · [发行包](https://cdn.comfy.org/deno2026/deno-custom-nodes/0.7.106/node.zip) | 包内 `deno_minimax_h3_acc_loader.py` 第 274 行起声明 `model`、`acc_lora` 两项必填输入和一个名为 `model` 的 MODEL 输出。文件列表在运行时从 LoRA 目录及 `minimax_h3_acc_loras` 读取。 |
| `MiniMaxH3LoRACompatibilityLoaderT8Advanced` | [T8mars 的固定提交](https://github.com/T8mars/comfyui-minimax-h3-audio-T8/blob/b8574103574b7dbaa09f5e6350ff7d290bbd425c/h3_t8/nodes_h3_lora_compat_advanced.py#L17) · [注册入口](https://github.com/T8mars/comfyui-minimax-h3-audio-T8/blob/b8574103574b7dbaa09f5e6350ff7d290bbd425c/h3_t8/nodes.py#L720) | 两个实例。输入依次为 `model`、`lora_name` 和 `strength_model`。强度默认 1，范围 −10 到 10、步长 0.01。输出为 MODEL 和 STRING 报告。 |
| `PathchSageAttentionKJ` | [KJNodes 的固定提交](https://github.com/kijai/ComfyUI-KJNodes/blob/57105374f47d0fbb49c9c3926fb981702e0a4b5c/nodes/model_optimization_nodes.py#L105) | 上游类名确为 `Pathch`。必填 MODEL 和八选一 `sage_attention`，可选布尔 `allow_compile`。上游枚举的默认值为布尔 false，静态声明按源码保留。 |
| `MiniMaxH3MemoryEfficientSageAttentionPatch` | [KJNodes 原类](https://github.com/kijai/ComfyUI-KJNodes/blob/57105374f47d0fbb49c9c3926fb981702e0a4b5c/nodes/ltxv_nodes.py#L2162) · [AMD 注册表](https://github.com/Newaiguy/ComfyUI-h3_sage_amd/blob/d2679d5c134457600531c75fd17721d95d7e1fc6/nodes.py#L193) | 来源冲突。保存的 `cnr_id` 指向 KJNodes，`aux_id` 和 `ver` 指向 AMD 插件。后者将同一个键映射到另一类 `MiniMaxH3SageAttentionPatchAMD`。 |

第四项的输入和输出各为一个 MODEL。保存的输出名 `model` 与 KJNodes 的 V3 声明一致，AMD 的旧式声明未给出 `RETURN_NAMES`。端口无法证明当时执行的是哪一套代码。脚本使用同图另一处明确记录的 KJNodes 提交作对照，标记 `better_cui_source_conflict`，不导出 AMD 别名。KJNodes 的[注册入口](https://github.com/kijai/ComfyUI-KJNodes/blob/57105374f47d0fbb49c9c3926fb981702e0a4b5c/__init__.py#L345)还依赖可选模块成功导入。执行前须以实际后端加载的插件和实时目录为准。

## 复测

从项目根目录运行。只有指定 `--fetch` 才会下载缺失文件，URL 全部固定。已有缓存摘要不符会停止。先准备公开源码，随后可完全离线核对本机图。

~~~powershell
$python = ".\target\test-venv\Scripts\python.exe"
$sources = ".\target\parity-0101\sources"
& $python -B -s -X utf8 scripts/compat/h3_missing.py --sources $sources --fetch
& $python -B -s -X utf8 scripts/compat/h3_missing.py --sources $sources --workflow $workflow --catalog "$sources\h3-extra.json"
~~~

将 `$workflow` 设为本机 01 工作流路径。省略 `--workflow` 时不读取任何工作流。省略 `--catalog` 时只核对。输出文件必须尚不存在，内容只有四个带 `better_cui_static_only` 的目录条目。离线合并时只填补缺项，保留真实服务已有声明。动态模型控件仅保留 COMBO 类型，不读本机文件列表，也不把保存值或上游占位名列为可选模型。

本机 01 原件及兼容副本均有五个实例，全部旁路。四类节点输入输出的名称、顺序、类型和控件键均与对照相符，一处来源冲突。副本在内存中分别篡改版本、输入端口和控件键后均被拒绝，修改预期摘要也被拒绝。未提交图，也未验证模型文件、SageAttention 内核或解除旁路后的行为。

~~~text
h3_declarations classes=4 sage_modes=8 model_lists=unavailable amd_alias=excluded inference=false
h3_workflow instances=5 bypass=5 ports=match widget_keys=match source_conflicts=1
~~~
