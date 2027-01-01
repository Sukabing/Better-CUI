# 跨工作流复制和粘贴

在 Windows 上，Better-CUI 可以与支持节点剪贴板元数据的 ComfyUI 浏览器前端交换选区。应用之间的交换使用 HTML 中的结构化节点数据。程序只读取其中的 JSON，不加载 HTML 内容或访问其中的网址。

## 试用

![原版浏览器选区粘贴后在 Rust 中重新打开](clipboard.png)

1. 打开[带分线点的子图](../examples/routed-subgraph.json)。单击画布空白，按 Ctrl+A、Ctrl+C。
2. 按 Ctrl+N 新建标签，指针移到画布，按 Ctrl+V。按 F 可查看全部节点。
3. 双击粘贴后的子图实例，修改内部节点，返回原标签检查。原图的子图定义不会被修改。
4. 切回新标签，按 Ctrl+Z 撤销编辑，再按一次撤销整个粘贴。按 Ctrl+Y 重做。

也可在原版画布复制，回到 Better-CUI 粘贴，或反向操作。请让焦点停在画布上。文本输入框仍使用普通文本复制粘贴。Ctrl+D 在当前画布向右下方偏移 32 个单位复制，无需改动系统剪贴板。

## 删除中间节点并接回上下游

打开[渐变图](../examples/gradient.json)，选中「羽化 · Feather Mask」节点，按 Delete 或 Backspace。创建遮罩的输出会直接接到合成节点的遮罩输入。按 Ctrl+Z 一次即可恢复原节点和原连线。右键删除选中节点也使用这套规则。

- 先按相同端口序号和兼容类型重接。还有未接通的下游时，每个已接线的输入可再尝试第一个兼容输出。例如只有第二个图像输入有线时，仍能接回第一个图像输出。节点明确设置 `flags.keepAllLinksOnBypass=false` 时只做第一轮。
- 一路输出的多个下游会分别尝试重接。新连线沿用输入边上的分线点，原输出边专有的点随旧边移除。新连线会重新编号，不继承旧边的名称和隐藏状态。其他连线的名称和隐藏状态保持不变。真实两端类型不合、形成自身连接或涉及虚拟子图边界时不重接。
- 如需避免自动接通，可先断开对应的输入线。Better-CUI 还保留 **Ctrl+X** 剪切功能，移除所选节点时不重接上下游。原版 1.58.5 的离线画布收到剪切事件时，测试图中的节点与连线均保持不变。

[离线对照脚本](../scripts/compat/delete_nodes.py)使用 Edge 和原版 LiteGraph，拦截所有请求，不启动后端。两种删除按键分别测试[11 种接线](../scripts/compat/delete_nodes.json)，包括一对多、连续删两节点、反序多选、跨序号类型匹配和禁用第二轮。Rust 键盘测试复用同一份端点数据，分别核对 0.4 和 1.0 格式、撤销和重做。

```powershell
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/delete_nodes.py
cargo test --locked --release app::delete_nodes::
```

## 单独复制分组框

单击分组标题，看到边框高亮后，按 **Ctrl+C** 复制或 **Ctrl+X** 剪切。将指针移到目标位置按 **Ctrl+V**，或按 **Ctrl+D** 在当前画布偏移复制。新框保持选中，按 Delete 或 Backspace 可解散选中的框。每次粘贴、剪切或解散都能用 Ctrl+Z 撤销。

- 框里的节点、嵌套框、连线和分线点留在原图。复制框时保留标题、颜色、固定状态及工作流中的其他框属性。Ctrl+Shift+V 与普通粘贴效果相同。
- 原版一次复制的多个独立框可一起粘贴，落点按全部框的左上角计算。固定框留在原坐标，副本可能与原框重叠。只有框的画布可以用 Ctrl+A 全选，再整批复制或解散。
- 多框粘贴后可整批复制、剪切和删除。要追加其他框或节点，可用下面的混合选择操作。

[浏览器对照脚本](../scripts/compat/group_clipboard.py)通过合成画布检查内外框、空框、固定框及多框的双向粘贴、选中与删除。可选的 `BETTER_CUI_TEXT_WORKFLOWS` 模式只将本地工作流的分组几何与固定状态用在合成画布上，标题替换为编号。详见[测试记录](group-clipboard-test.txt)。

## 同时选择节点和分组

打开[状态示例](../examples/states.json)，先单击一个分组的标题，按住 **Ctrl 或 Shift** 单击另一个框的标题或一个节点。再次按住修饰键单击同一项即可取消选中。分组和节点可以不相邻。

- **Ctrl 拖出选框**时，节点与选框相交即选中，分组要完全落在选框里才选中。框内有这些对象时，曲线不会变成独立的连线选区。分线点按圆心判断。
- **Ctrl+A** 同时选中当前画布的节点、分组和分线点。逐个点选全部节点时，未点选的框不会跟着复制或删除。在只有一个节点的图中也遵守这条规则。
- **Ctrl+C、Ctrl+X、Ctrl+D** 只带入显式选中的框与节点。粘贴后，副本保持选中。Delete 和 Backspace 同时删除选中的节点和框。只选框时保留其内部节点。撤销和重做各执行一次即可回退或恢复整批编辑。
- 拖动任一已选框标题或已选节点时，未固定的选中项和组内成员一起移动。组内节点已被单独选中时只移动一次。按 **P** 只切换选中框和选中节点自身的固定状态。按 **Ctrl+M** 禁用时，也计入组内节点。按英文句号适应选区时，会包含所有选中框。
- 复制分线点仍依赖关联节点。单独选中框和分线点而没有节点时，不执行剪切，避免只能粘回框。

[原版鼠标与键盘回放](../scripts/compat/mixed_selection.py)和 [Rust 回归](../src/app/mixed_selection_tests.rs)使用同一份[期望数据](../scripts/compat/mixed_selection.json)。[测量记录](mixed-selection-test.txt)包含本机工作流副本、隐藏窗口及显存结果。

## 追加选区与拖动缩放

- 选中几个节点后，按住 **Shift** 拖动另一节点或分组的标题。新对象会加入选区，原选区一起移动。拖动已选对象不会取消选择。若组内节点也在选区中，每个节点只移动一次。
- **按下鼠标时**的 Shift 决定是否追加，**松开鼠标时**的 Shift 控制网格吸附。按住 Shift 起拖，途中松开 Shift 即可整组自由移动。先拖动未选节点，随后按住 Shift 松开鼠标，则只移动这个节点并执行吸附。
- 按住 **Shift** 拖动空白处会平移画布，**Ctrl** 拖动空白处才会框选。按住任意一个键单击空白处保留选区，普通单击清空选区。
- 同时按住 **Ctrl+Shift**，按下左键并上下拖动。向上移动 100 个逻辑像素，倍率增加 1.0。例如从 100% 放大到 200%，向下移动 50 个逻辑像素则从 100% 缩到 50%。缩放围绕按下位置，横向移动不改变倍率。在选择工具和手形工具中都可以这样操作。

[原版浏览器回放](../scripts/compat/modifier_drag.py)使用 Windows Edge 159.0.4402.78、ComfyUI 0.45.0 CPU 后端和前端 1.58.5 的 LiteGraph 画布。22 组操作记录了 47 个状态，包含显式选择、复制范围、位置、工具、相机偏移和倍率。只用合成图，不提交任务。原版连续两次实测结果一致。Rust 端通过 egui 输入事件复现，47 个状态与[原版结果](../scripts/compat/modifier_drag.json)匹配，移动只生成一次撤销，导航不生成撤销。测试使用左键和 1 倍起始缩放，未对照其他鼠标键、自定义控件和逐像素画面。

复测需要已安装 Edge，在 target/comfy-test 准备好 ComfyUI，并向 target/test-venv 安装对应依赖与 Python Playwright。脚本使用回环端口 18226 和临时用户目录，关闭自定义节点。仅在本机 WMI 会阻塞时加下方的 --no-wmi 参数。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/modifier_drag.py --no-wmi
cargo test --release --locked --features metrics modifier_drag_original_gestures -- --nocapture --test-threads=1
~~~

## 按住 Alt 复制节点

在[渐变示例](../examples/gradient.json)按住 Alt，用左键拖动第一个节点的标题，再松开。原节点和它的连线留在原位。只按 Alt 单击时，副本会向右、向下各偏移 5 个画布单位。按下鼠标后可以提前松开 Alt。

- 当前多选时，只复制指针下的节点。复制子图会分离它引用的定义，修改副本不影响原实例。副本没有外部连线，原有分线点、悬空线和分组留在原图。
- 固定节点的副本仍然固定，只保留 5 个单位的偏移。选中后按 P 解锁再拖动。从节点端口按住 Alt 起拖同样复制节点。要从已有连接的输入[反向改线](port-drag.md)，请先启用[反向接线扩展](viewport.md#反向接线扩展)，再按住 Ctrl+Alt+Shift 起拖。曲线处 Alt 拖动仍会添加分线点。
- 复制不读写系统剪贴板。Ctrl+Z 一次撤销副本和整个拖动，Ctrl+Y 重做。原版测试会话中一次撤销退回到拖动中途，Better-CUI 将整个手势合并为一次撤销。
- 复制后暂时没有接线的普通节点或子图仍保存在工作流及 API 中。只要它们没有被任何启用输出依赖，就可保留未接线的必填端口。副本自身包含启用输出时也需要接齐输入。详见[导出规则](api-draft.md)。

[复制对照记录](alt-clone-test.txt)包含指针事件、原版回读、双图输出对比和显存采样。

## 粘贴并保留上游连接

打开[渐变示例](../examples/gradient.json)，只选右侧的 PreviewImage，按 Ctrl+C。将指针移到空白处。

- 按 **Ctrl+V** 得到一个空输入的预览节点。按 **Ctrl+Z** 撤销。
- 按 **Ctrl+Shift+V** 得到一个接到原有 ImageCompositeMasked 输出的预览节点。两个预览共用同一个上游。按一次 Ctrl+Z 就能撤销节点和连线。
- 同时复制合成节点和预览节点时，新的预览连接新的合成节点。选区外的图像与遮罩输入仍可接回原来的来源。子图中的虚拟入口也可在该子图内重连。

跨标签使用时，程序按**目标画布**中的节点编号和输出槽查找来源。同号且类型兼容的节点可能代表不同内容，跨工作流时请核对连接。来源不存在或类型不兼容时，相应输入留空，状态栏显示跳过数。粘贴只连接到副本的输入，不替换原节点的输入。

原上游还在使用的分线点可以继续共用。随下游一同选中的连续末段会分配新编号并跟随指针移动。若公共路径已失效，就从可用上游直接连接。原工作流中已有的输出索引问题只在临时副本里校验，粘贴不会自动修复文件。

## 复制范围

- 选区内部的连接、分线点、标签和隐藏状态随节点移动。普通粘贴和 Ctrl+D 只保留选区内部连线。若原版只提供部分分线点，将恢复可用的连续路径。
- 子图定义随选中的实例递归带入，未引用的定义不复制。每次粘贴产生独立的定义，同一次粘贴的多份实例仍可共享它。节点、边、分组和几何分线点需要重新分配编号。提升的控件、代理控件和预览入口随之更新。
- 用 Ctrl+A 全选画布时，分组也会一同复制。与本机原版前端一致，固定分组会留在原坐标，组内节点按指针位置偏移。局部选区不推断分组范围。
- Windows 同时写入 HTML 和 Better-CUI 文本片段。原版的选区格式没有独立的悬空连线表，跨浏览器粘贴时不能保证保留这些线头。Better-CUI 之间优先使用内含悬空线的文本副本。其他平台使用文本片段。
- 剪贴板内容可能包含选中节点的参数、提示词、关联子图和上游端点编号。仅因接线而引用的外部节点不包含参数。片段上限为 16 MiB。粘贴不自动排队，不自动保存。完整工作流请用 Ctrl+O 打开。
- 暂不支持单独复制孤立分线点或使用浏览器扩展自行定义的复制格式。插件仍需在相应环境中安装。

## 可复核测试

[保留上游的对照脚本](../scripts/compat/paste_inputs.py)用原版的选区序列化和粘贴函数检查六组选区。分别比较本地文本、原版片段导入 Rust 和 Rust HTML 交给原版的结果。检查节点位置、连线端点及分线点路径。[保留上游的测试记录](paste-inputs-test.txt)另含本地工作流和窗口回放数据。

[测试记录](clipboard-test.txt)包含模拟剪贴板事件、源文件只读检查、窗口回放以及显存测量。浏览器测试使用真实的前端复制与粘贴事件处理器，通过内存中的 DataTransfer 传递 HTML。它不读取或覆盖用户的系统剪贴板。Windows 的实际剪贴板持锁、剪贴板管理器和远程桌面格式转换仍需在日常环境中验证。

[原版往返脚本](../scripts/compat/clipboard_roundtrip.py)只对项目隔离服务 18189 和仓库示例操作。需要本地测试环境、Edge 与 Playwright。运行前请先构建当前版本。

```powershell
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/clipboard_roundtrip.py
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/clipboard_roundtrip.py --mixed
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/group_clipboard.py
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/mixed_selection.py
cargo test --release --locked --features metrics mixed_selection -- --nocapture --test-threads=1
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/paste_inputs.py
cargo test --release --locked clipboard_ -- --nocapture
cargo test --release --locked --features metrics alt_clone_ -- --nocapture
cargo test --release --locked --features metrics alt_clone_cpu_frames -- --ignored --nocapture
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/clone.py
cargo run --release --locked --features metrics -- --clipboard-probe --hidden
cargo build --release --locked
```

指定 `BETTER_CUI_TEXT_WORKFLOWS` 为本地工作流目录后，`clipboard_local_documents` 还会在内存中检查该目录里的 JSON 文件。`clipboard_connected_local` 会从每份存在连线的根图中选取输入最多的一个节点，逐条对照粘贴后的上游和目标槽位。另有 `alt_clone_local_workflows` 在每张非空画布上复制节点并撤销。这三项检查都不会把用户数据写入剪贴板或送往浏览器。窗口回放只使用仓库里的固定示例。

