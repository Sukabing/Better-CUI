# 图库副本的 Anima 预览复测

[脚本](../scripts/compat/board_real.py)只处理[冻结历史文字的兼容副本](compat-copies.md)中唯一的 PreviewImage 分支。原图必须只选一条纯文字记录，LoRA 全部关闭。需要工作流 JSON、创建副本时的本机节点快照和 Better-CUI 程序。请将环境变量 BOARD_WORKFLOW 与 BOARD_CATALOG 指向这两个 JSON。

## 离线检查

在仓库根目录执行。此模式不启动服务，不读取模型。

```powershell
$py = ".\target\test-venv\Scripts\python.exe"
$check = @("--workflow", $env:BOARD_WORKFLOW, "--catalog", $env:BOARD_CATALOG, "--exe", ".\target\release\Better-CUI.exe")
& $py -B -s -X utf8 scripts/compat/board_real.py @check --check-only
```

脚本用 Rust 导出 12 个节点并核对每条预期连线。导出文件可能带有私人参数，读取后立即删除。只用核对过的模型与采样配置重建十个原生节点。正提示词固定为蓝天、白云和草地，负提示词为空，跳过关闭的 LoRA。节点编号、种子、标题和个人文字均不沿用。程序再把新图导入 Rust 画布并导出，逐项核对参数和连接。离线检查沿用副本的调度器，返回 `submitted=0`。

## 一张小图的真实推理

使用[隔离 ComfyUI](compatibility.md)与[CUDA 依赖层](inference.md)。另需 Pillow。将 COMFY_MODELS 指向可信本地权重根目录，只允许以下三个文件。

```text
diffusion_models/anima_baseV10.safetensors
text_encoders/qwen_3_06b_base.safetensors
vae/Qwen/qwen_image_vae.safetensors
```

```powershell
& $py -B -s -X utf8 scripts/compat/board_real.py @check --models "$env:COMFY_MODELS" --no-wmi
```

- 测试服务仅监听本机 18226 端口，仅允许按需加载本仓库的可选调度器，设置低显存模式、CPU VAE 和 1 GB 预留。可省略 `--no-wmi`，该选项仅用于绕开部分 Windows 机器的 Python 设备信息查询阻塞。
- 通过 `--extra-model-paths-config` 注册上述权重所在目录，VAE 直接映射到 Qwen 子目录。服务会枚举目录里的文件名。脚本不复制权重，不下载文件，不加载其他模型，不访问图库或原图素材。
- 仅运行一次 256×256、3 步、CFG 5、种子 42 的 er_sde 采样。默认严格沿用原调度器。若要做对照，显式添加 `--baseline-beta` 才会使用核心 beta。用实时节点目录再次完成 Rust 导入导出，严格核对后只提交这十个节点。
- 从本次历史读取一张临时 PNG，验证尺寸和非纯色，记录 RGB 摘要。结束后停服并删除临时目录。此项覆盖模型加载、文字编码、采样、VAE 和预览。未验证原图库抽样、原提示词效果、RTX 放大或后续保存与通知。小图结果不能用于评价原图画质。

## 在缺少 beta57 的后端保留原有调度配置

已装有同名调度器时请沿用原有版本。若 KSampler 的列表缺少 `beta57`，可以把独立目录 [better_cui_beta57](../integrations/better_cui_beta57/) 放到 ComfyUI 的 `custom_nodes` 下，重启后端并在 Better-CUI 按 R 刷新。它与四项节点兼容包分开安装，移除后重启即可恢复。无需改写工作流或将调度器改成 `beta`。

依据 [RES4LYF 对 beta57 的说明](https://github.com/ClownsharkBatwing/RES4LYF/wiki/Model-Nodes/c431413a2a4ae548a28d6b524e6b3ee3af3f1d4b)，本包调用 ComfyUI 自带的 `beta_scheduler`，指定 alpha 为 0.5、beta 为 0.7。若已有插件只注册了菜单或处理器，后端会输出一条警告并保留现状。此时请同时检查下拉框和实际采样，菜单中有名称无法保证后端能执行。注册只在后端发现该包时发生，会给同一服务中的所有用户增加这个选项。已存在的同名条目、默认顺序和处理器原样保留。测试使用 ComfyUI 0.45.0 的调度器接口，其他版本若缺少该接口会明确报错。

```powershell
& $py -B -s -X utf8 scripts/compat/beta57_test.py --no-wmi
```

本次用长短两份噪声表和七种步数验证，14 组都与核心函数按上述参数计算的序列逐值一致，9 组与默认 beta 不同。两次真实 Anima 采样分别使用 beta 和 beta57，均通过历史 PNG 检查。详见[实测记录](seek-device-test.txt)。这项检查只覆盖调度器和预览分支，未比对原插件整包。
