# 按输出运行与快速预览

打开[反相与镜像示例](../examples/branches.json)并连接 ComfyUI。两路共用同一个渐变图。先运行 6 号预览，再运行 9 号预览，画布会保留两张结果。

![同一份渐变图的反相预览和镜像预览](branches.png)

## 先检查哪些输出能运行

在「分支」或「文件」菜单点「检查输出分支…」。也可以从「节点错误」菜单进入。初始没有选中任何输出。列表包含当前画布及其下层实例中已启用的输出，后端需已声明这些节点为输出。缺失类型提示覆盖整份文档。点「查找缺失节点」可按类型查找插件依赖。

![双路预览，一路可以编译，另一路缺少镜像插件](branch-check.png)

[示例](../examples/branch-check.json)刻意把镜像节点换成未安装的类型。以下命令使用[六个核心节点的离线目录](../scripts/compat/branch-catalog.json)，无需启动后端。6 号反相预览通过，9 号镜像预览缺少上游。离线时可以检查和定位，运行按钮禁用。

```powershell
.\target\release\Better-CUI.exe examples/branch-check.json --catalog scripts/compat/branch-catalog.json --check-branches
```

连接后端后，逐项勾选或点「全选可编译项」，确认列表与次数，再按「运行」。这会将勾选的输出放在同一张执行图里，共用上游。每次提交前都会校验组合，首轮会重新读取后端目录。需要查看中间结果时，选「接入预览…」可打开端口选择器。默认的整图运行行为不变。

编译只检查执行图能否构建。后端仍可能报告找不到模型、输入文件或插件执行失败。部分输出可编译也不能证明缺少的处理步骤已经完成。例如缺少合并清单节点时，即使能分别保存图片和合成视频，也不能视作完成最终合并。[验证记录](branch-check-test.txt)

检查窗口打开时的绘制、帧间隔和显存复测见[分支检查窗口的 CPU 绘制](panel-cpu.md)。

部分分支需要先[核对临时图库候选](board.md#只运行图库的部分输出)。这些输出会单独标出，可以手动勾选。全选只会包含可直接编译的输出，跳过待确认的分支。

## 组合不同实例的输出

打开[双实例示例](../examples/instances.json)。主画布的「渐变输入」和「纯色输入」共用一份子图定义，各自包含反相和镜像两个预览。打开「分支 → 检查输出分支…」，可以在一次提交中组合两个实例的结果。

![离线目录缺少镜像插件时，两个实例分别显示可用的反相分支和出错的镜像分支](branch-instances.png)

1. 连接带 ImageFlip 和 ImageInvert 的后端，勾选 **#10:6** 和 **#11:9**，点击「运行 2 项 × 1 次」。这两个编号分别对应渐变图的反相结果和纯色图的镜像结果。进入对应实例查看预览。历史中的工作流仍含四条分支。
2. 关闭「包含子图实例」会取消所有隐藏项的勾选。重新打开时请再选需要的输出。只查看某个实例及其下层时，先从底栏进入该实例再打开检查。未启用的父实例不会出现在上层列表里。
3. 「定位」跳到输出节点。「定位错误」跳到编译器明确标出的故障节点并展开属性。在上图的离线目录中点「定位错误 #11:8」，会进入纯色输入实例的镜像节点。按 Esc 逐层返回。没有可验证节点路径的错误只显示原因。

离线复现上图可使用以下命令。六节点目录刻意缺少 ImageFlip。检查过程中不会提交任务。重名 ID、重复定义或循环路径不能作为运行目标。实例路径的遍历预算为 1,024 次，深度上限为 24 层。列表不全时有黄色提示，可进入具体实例缩小范围。

```powershell
.\target\release\Better-CUI.exe examples/instances.json --catalog scripts/compat/branch-catalog.json --check-branches
```

[跨实例复测记录](branch-instances-test.txt)包含离线检查、隔离队列回执和原版浏览器对照。实际工作流只读复查，不提交到测试服务。

## 视频端口

从 VIDEO 端口添加预览时，支持 VideoTrim 的后端可以直接返回完整视频。在新增节点的「剪辑」行调整时间范围。需要取画面局部时可继续接入 VideoCrop。预览节点本身不要求写入正式输出目录，执行路径上已有的保存节点仍会运行。参见[视频编辑与实测](video-edit.md)。

## 分支只返回文字时

如果当前查看的图片属于这次重跑的分支，收到新结果时会关闭旧图。再次点击「查看预览」，优先显示剩余输出中最近更新的一批。若没有输出图片，则回到最近的输入文件。其他分支正在查看的图片会保留原来的缩放和平移。所有图片都被移除后，工具栏不显示「查看预览」。

大图尚在解码时切到小图、视频或采样帧，旧任务结束后会释放不再使用的结果。旧图不会盖住当前预览。点「文件」里的清理预览缓存命令可手动释放各标签的媒体，同时保留文字和已提交的种子。[回归与 CUDA 预览记录](viewer-recovery-test.txt)

## 没有可用输出时

点击「运行」或按 Ctrl+Enter，若编译器确认没有输出节点，会出现[多端口预览选择器](preview-ports.md)。它不自动提交，也不会启用原本禁用的保存节点。只需临时修改画布时可选「只接上预览」，一次撤销即可恢复。

## 选择输出

- 点顶部「分支」，单击列表里的「运行」条目会立即提交。列表显示当前画布中按后端目录识别的输出。窄窗口可以右键节点操作。
- 选中一个或多个输出节点，右键「只运行选中的输出」。选区里的每个节点都必须是可用的输出。普通处理节点请先接预览。没有选择、节点禁用、未连接必需输入或缺少依赖时会报错，不自动提交全图。
- 共享子图可从[底栏选择实例](instances.md)，也可在父图双击实例标题。「仅编辑定义」没有执行路径，无法确定同号节点属于哪个实例。
- 提交沿用工具栏的次数。整批确认前沿用原有目标和文档快照。未参与运行的分支保留上一次预览与文本，**这些结果可能对应旧参数**。Ctrl+Enter 或主运行按钮仍然执行全图。

## 还没有输出节点时

连接后端，右键单个节点，在「添加预览」中选择端口。程序会在右侧找空位、接好预览并定位到它。此时尚未执行。右键新预览，选择「只运行选中的输出」。Ctrl+Z 可一次撤销添加操作，包括遮罩所需的转换节点。保存时新增的节点与连线一同写入工作流。

| 来源端口 | 添加的核心节点 |
| --- | --- |
| IMAGE | PreviewImage |
| MASK | MaskToImage → PreviewImage |
| AUDIO | PreviewAudio |
| 文本、数值与其他类型 | PreviewAny，显示内容取决于服务端的文本表示 |

## 运行范围

Rust 沿实际接线追踪依赖，处理旁路、重定向、Set/Get 及子图边界，只编译选中输出与上游。后端同时收到 `partial_execution_targets`。底栏显示「分支」时，[进度](progress.md)只统计实际提交的执行节点。原版浏览器在局部运行时提交整图，即使预览完全相同，完成比例也可能不同。无关分支的缺失节点通常不会阻挡当前输出。全局状态开关和图结构本身仍须可解析。未测试的自定义循环、前端脚本和隐式依赖可能需要整图运行。

**只运行分支仍可能产生副作用。** 选中的保存节点会写文件，必要的上游插件也可能写文件或访问网络。提交时保留完整画布元数据，后端历史和输出文件可能包含其他分支的参数。请只连接可信服务。

## 只读检查

```powershell
.\target\release\Better-CUI.exe examples/branches.json --check --only-output 6
.\target\release\Better-CUI.exe examples/branches.json --export-api both.api.json --only-output 6 --only-output 9
```

以上命令只读取目录和编译，不入队。完整实例路径使用 `2:4` 这样的形式。缺失类型统计仍覆盖整图，`compiled` 指定分支生成的执行节点数。导出只写执行图，独立 API 客户端需要自行传入目标列表。

## 验证

[测试记录](branches-test.txt)涵盖提交历史、按分支推进种子、编辑撤销、端口改名、浏览器重存、分支像素和进程显存。原始本地工作流只在内存中读取与编译，未交给后端执行。

若只需要核对分支执行图和像素，准备好项目的 ComfyUI 源码、Python 环境、Playwright 和 Edge 后可直接运行下列命令。脚本使用独立的本机 CPU 后端，对照 6 种选择和 12 份执行历史，退出时清理。可用 --exe 指定待测的 Better-CUI 程序。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/branches.py --isolated --no-wmi
~~~

以下命令需要项目隔离测试服务 18189。只提交合成示例。浏览器对照将原版完整图加上目标列表执行，再与 Rust 裁剪后的同一目标执行结果逐像素比较。窗口测量会依次运行两路并验证最终图像。

```powershell
$env:BETTER_CUI_TEST_SERVER = 'http://127.0.0.1:18189'
cargo test --release --locked --features metrics -- partial_check partial_local_audit snapshot_server_roundtrip show_idle_preview_atlas show_font_tracks_physical_pixels show_zoom_reduces_atlas_updates --include-ignored --nocapture --test-threads=1
cargo test --release --locked partial_ -- --include-ignored --nocapture --test-threads=1
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/branches.py
.\target\release\Better-CUI.exe --branch-probe --render target/branch-example.png
cargo run --release --locked --features metrics -- --branch-probe
cargo build --release --locked
```

