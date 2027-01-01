# 图库工作流的 Anima 预览复测

[脚本](../scripts/compat/board_real.py)默认处理[冻结历史文字的兼容副本](compat-copies.md)中唯一的 PreviewImage 分支。副本必须只选一条纯文字记录，LoRA 全部关闭。需要工作流 JSON、创建副本时的本机节点快照和 Better-CUI 程序。请将环境变量 BOARD_WORKFLOW 与 BOARD_CATALOG 指向这两个 JSON。若使用空候选的原始随机图库，见下文的配对模式。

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

## 配对模式下保留图库到正向编码器和 ShowText 的连线

`--paired` 接受一份原始工作流或只含一份图库工作流的目录。将 `BOARD_ORIGINAL` 指向原件或目录，将 `BOARD_CATALOG` 指向已经包含其余依赖的本机目录快照。先用[配对测试](../scripts/compat/gallery_paired_live.py)验证隔离服务，再将实测的图库声明合入一个新的本地目录文件。该文件可能含本机模型名，避免公开分享。

```powershell
$py = ".\target\test-venv\Scripts\python.exe"
$exe = ".\target\release\Better-CUI.exe"
$pairedInfo = ".\target\gallery-paired-info.json"
& $py -B -s -X utf8 scripts/compat/gallery_paired_live.py --exe $exe --catalog "$env:BOARD_CATALOG" --dest $pairedInfo --no-wmi
$paired = @("--paired", "--workflow", $env:BOARD_ORIGINAL, "--catalog", $pairedInfo, "--exe", $exe)
& $py -B -s -X utf8 scripts/compat/board_real.py @paired --check-only
& $py -B -s -X utf8 scripts/compat/board_real.py @paired --models "$env:COMFY_MODELS" --no-wmi
```

第一条脚本命令使用本机 18231 端口，需要测试环境中的 `better_board_fixture` 与 `better_cui_fixture`。模型测试使用 18226 端口，沿用上文三份本地模型和 CUDA 依赖。两个脚本都只安装本轮的临时节点，退出时移除。仅运行 `--check-only` 时只需现成的配对目录和程序，无需模型或服务。

Rust 从原件联合导出 PreviewImage 和 ShowText 两个输出的 13 个节点。脚本核对空候选、空查询、全部分级、四类标签、每次一项，以及两条提示词连线。去掉关闭的 LoRA 后，用固定编号、种子 42 和合成条件重建 12 个节点。负提示词清空，原始文字、标题、模型路径和历史显示内容不进入执行图。实际提交前再用服务返回的目录完成一次 Rust 导入、导出和逐项比较。

配对节点只从本地合成路由读取三页标签。只有选中指定的合成帖子才会产出与固定副本相同的风景提示词。脚本检查历史里的 ShowText 输出、完整执行图、原图与缩略图请求次数和 PNG 像素。此项覆盖配对实现到模型的输入路径。原站数据和私有插件采样分布没有可用的逐项对照，不据此认定随机结果与原插件一致。

2027 年 1 月 1 日在 RTX 5060 Laptop GPU 上完成两次独立回放，均使用本机 Anima、beta57、CPU 文本编码器和 CPU VAE。每次只排队一项，ShowText 回读和历史执行图均匹配，原图与缩略图读取次数均为零。两次 256×256 预览解码后的 RGB SHA-256 都是 `7df6bb3370316bd6c9b6f95c518b2f602f08a6f424f81de12dda47cb60c03184`。其他设备或依赖版本可能产生不同像素。

第二次使用安装后的普通版执行完整脚本。它将下载的历史 PNG 挂载到脱敏画布的 10 号预览节点，对比挂载前后两张 1440×900 的 Rust CPU 渲染截图，观察到 111,964 个像素发生变化。这项比较检查预览是否显示。前端进程显存占用需单独采样。

## 使用实际窗口提交并检查过程帧

在 Windows 上用 `cargo build --release --locked --features metrics` 构建，将 `$metrics` 设为该程序。沿用上面的配对输入。

~~~powershell
& $py -B -s -X utf8 scripts/compat/board_real.py --paired --window --workflow $env:BOARD_ORIGINAL --catalog $pairedInfo --exe $metrics --models "$env:COMFY_MODELS" --no-wmi
~~~

脚本启用本机服务的 latent2rgb。Rust 隐藏窗口仅接受编译时内置的[合成执行图](../scripts/compat/paired_anima.json)，与 Python 的白名单独立比较。图库和 ShowText 必须都来自本次临时安装。窗口使用正式队列提交，脚本要求从空历史到唯一一条任务，回读后忽略展示标题，逐个核对输入与连线。脚本自身不会重复提交。

自动布局把成图放在右上角。为避免模型加载时间改变取景，整个推理期间保持全图可见。收到图片时保留参考像素，窗口提交前用独立串行渲染器核对可见区域的 RGB，成功提交且取得显存读数后才计入。至少两张采样预览和一张成图必须可见。另用 28 幅工作流画布测平移和缩放。

2027 年 1 月 1 日三轮均收到 3 条带任务标识的采样预览和 3 条进度，显示 3 张 512×512 预览和一张 256×256 成图。窗口实际核对预览 59,643 像素、成图 14,161 像素，全部一致。成图 RGB 摘要与上文相同。前两轮前端进程分别采样 30,479 次和 22,653 次，最终 metrics 版本采样 30,910 次，本地和非本地峰值均为 0 B。服务报告 CUDA 设备，模型后端、桌面合成和采样间隙不在统计内。放大和保存另见[完整输出检查](board-finish.md)。

## 在缺少 beta57 的后端保留原有调度配置

已装有同名调度器时请沿用原有版本。若 KSampler 的列表缺少 `beta57`，可以把独立目录 [better_cui_beta57](../integrations/better_cui_beta57/) 放到 ComfyUI 的 `custom_nodes` 下，重启后端并在 Better-CUI 按 R 刷新。它与四项节点兼容包分开安装，移除后重启即可恢复。无需改写工作流或将调度器改成 `beta`。

依据 [RES4LYF 对 beta57 的说明](https://github.com/ClownsharkBatwing/RES4LYF/wiki/Model-Nodes/c431413a2a4ae548a28d6b524e6b3ee3af3f1d4b)，本包调用 ComfyUI 自带的 `beta_scheduler`，指定 alpha 为 0.5、beta 为 0.7。若已有插件只注册了菜单或处理器，后端会输出一条警告并保留现状。此时请同时检查下拉框和实际采样，菜单中有名称无法保证后端能执行。注册只在后端发现该包时发生，会给同一服务中的所有用户增加这个选项。已存在的同名条目、默认顺序和处理器原样保留。测试使用 ComfyUI 0.45.0 的调度器接口，其他版本若缺少该接口会明确报错。

```powershell
& $py -B -s -X utf8 scripts/compat/beta57_test.py --no-wmi
```

本次用长短两份噪声表和七种步数验证，14 组都与核心函数按上述参数计算的序列逐值一致，9 组与默认 beta 不同。两次真实 Anima 采样分别使用 beta 和 beta57，均通过历史 PNG 检查。详见[实测记录](seek-device-test.txt)。这项检查只覆盖调度器和预览分支，未比对原插件整包。
