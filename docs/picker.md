# 拖线搜索与自动接线

![从渐变示例的 IMAGE 输出寻找下游输入](picker.png)

## 使用

需要连续添加多个独立节点时，按 **N** 打开[节点库](node-library.md)。从已有端口拖出连线可直接进入以下搜索和接线流程。

1. 打开渐变示例，连接后端。从左上方「背景色」的 IMAGE 圆点拖到画布空白处。
2. 搜索 `ImageInvert` 或「反转图像」。列表中每行对应一个可用的目标端口。同一节点有多个同类型输入时，可加空格再输入端口名。
3. 点击结果或用 ↑ ↓ 选择后按 Enter。新节点的所选端口对齐放手位置。按 Ctrl+Z 一次撤销新建和接线。
4. 从新节点的输出拖到「预览图像」的输入。按 Ctrl+Enter 运行，预览应显示背景色反相后的浅黄色。

从空输入往回拖可以搜索上游输出。从已接线的输入拖到空白处会移动线头并搜索新下游，启用[反向接线扩展](viewport.md#反向接线扩展)后，可按 Ctrl+Alt+Shift 拖动来更换上游。Shift 拖动已连接输出可[整批改线](relink.md)。Shift 从曲线或分线点拖到空白处会保留已有的路径前缀。子图内的输入和输出边界也可以拖线。拖线途中按 Esc 会取消当前连线并保留选区。在子图里松开 Esc 再按一次才会返回父图。

按下时的 Shift 决定拖动哪一端，松手时的 Shift 决定是否弹出菜单。若只想搜索，开始拖动后先松开 Shift，再松开鼠标。默认的 Shift 松线菜单可按分类添加兼容节点，或点「搜索」挑选具体的端口。直接从菜单添加时，节点左上角落在松手点，选区不变。「添加分线点」留下可继续拖动的线头，建议中的 Reroute 则创建旧版分线节点。

**移动已有输入时注意取消方式。** 松线后关闭搜索或直接点菜单外都会断开原线，可用 Ctrl+Z 恢复。要保留旧线，在拖动中按 Esc，或打开上下文菜单后先按 Esc 再点击外部。详见[松线操作](viewport.md#松线操作)。

默认检索类名、当前显示名和别名。勾选「扩展检索」可额外查找后端英文标题、插件来源和分类。连线搜索始终包含这些字段以及端口名与类型。类名、标题的完整匹配优先，其次是前缀、单词和片段。相同层级会参考原版给出的常用度，通配端口在同等条件下靠后。可用方向键循环到列表末尾。双击空白可添加普通节点、本地便签和[旧版分线节点](routes.md#旧版分线节点的类型联动)。后两者离线可用。分线节点也支持从端口拖线搜索。

## 分类、类型筛选与节点预览

![按分类和图像类型查找节点，右侧显示默认控件、端口及别名](picker-filters.png)

- 在画布空白处双击，点左侧的「图像」可浏览它和下级目录。再点具体子类就能缩小范围。点父级或「全部分类」返回。分类右侧的数字是目录里的候选总数，搜索框下方显示当前筛选后的数量。拖线搜索时一行对应一个目标端口。
- 「全部输入」「全部输出」「全部来源」可以组合使用。展开菜单后可输入关键词缩小选项范围。点「清除筛选」保留搜索框中的文字，清空分类、类型和来源条件。写在搜索框中的 `i:` 等条件需要在搜索框中删除。窗口较窄时点「分类」切换目录与结果。后端重连时会重新计算索引。旧筛选在新目录中不存在时可手动清除。
- 鼠标悬停或按 ↑ ↓ 浏览。宽窗口右侧使用与画布相同的 CPU 绘制代码展示节点默认外观，附上端口类型、别名和说明。预览不使用当前工作流的图片，不执行节点，也不进入撤销历史。按 Enter 添加高亮的节点，单击结果可直接添加。Esc 先取消弹出的菜单，再取消搜索。
- 可以同时使用多个以空格分隔的检索词。输入 `reverse colors` 可以找到带此别名的 ImageInvert，`txt2img` 可找到 KSampler。别名来自已连接服务的 `search_aliases` 字段。弹窗关闭后释放其索引、筛选和预览。当前连接的常用度表仅保留在内存中，切换后端或离线目录时丢弃。

| 输入示例 | 选择范围 |
| --- | --- |
| `i:IMAGE o:MASK` | 可接收图像且能返回遮罩的节点 |
| `c:image/color` | 原始目录路径 image/color 及其子类 |
| `s:core o:LATENT` | 来源名称含 Core 且能输出 LATENT 的节点 |
| `i:IMAGE o:IMAGE resize` | 图像输入与输出，同时名称、别名等包含 resize |

搜索时会检查动态选项的所有分支、可重复输入模板和 MatchType 允许的类型。通配类型排在明确匹配的类型后面。上传、音频及 3D 预览控件参与类型检索，实际拖线仍需节点的可用端口。搜索不会自动改变动态选项。

## 搜错字、按名称查找和显示旧节点

![输入 ksamplr 查找 KSampler，右侧显示默认参数](picker-typo.png)

双击空白后输入 `ksamplr`，确认高亮的是「K采样器」，再按 Enter。打字时允许少量漏字、多字或替换。单个词的长度在 4 到 48 个字符时，按编辑次数占词长的比例加上匹配起点的偏移评分，阈值为 0.3。短词和超长词使用包含查找。类型和端口兼容性始终独立检查。

| 搜索框 | 用法 |
| --- | --- |
| `=KSampler` | 只匹配完整的类名、显示名或别名 |
| `^image` 或 `image$` | 名称或别名以 image 开头或结尾 |
| `'scale` | 按连续片段查找，不纠正拼写 |
| `"load image"` | 将带空格的短语作为一个搜索词 |
| `^clip !vision` | 同一检索字段以 clip 开头且不包含 vision |
| `=KSampler \| =ImageInvert` | 两组条件中满足任一组即可 |
| `i:IMAGE,MASK` | 输入可接受 IMAGE 或 MASK，也会列出通配端口 |
| `i:MODEL ksamp` | 按类型筛选，再搜索名称 |

默认隐藏后端标为弃用或开发专用的节点。要添加旧节点，勾选「显示弃用和开发节点」。隐藏只影响新建面板，已有节点可照常查看。中文名与画布、查找器和导出执行图的默认标题共用一份表。节点上的自定义标题优先。

连接并取得节点目录后，程序在后台向同一服务读取 `/assets/sorted-custom-node-map.json`。只读取公开的节点权重，不发送搜索内容。该资源缺失、超过 2 MiB、超时或处于离线模式时，使用本地匹配和目录顺序。表在弹窗打开后才到达时，等输入或筛选发生变化再采用新排序，避免按 Enter 时候选突然移动。

## 与原版的差异

- 本机原版从已连接的输入端开始拖动会先拔线。Better-CUI 保留旧线，确认选择后才替换。直接单击已连接的输入仍可断线。
- 原版将新节点放在鼠标附近。这里选择把目标端口对准放手位置。面板样式、节点尺寸、结果次序和端口选择方式尚未完全一致。Rust 版使用有长度限制的编辑距离评分，扩展检索和端口检索的额外命中排在后面。长词、标点、引号、部分组合搜索和同分次序可能有差异。分类名已按本机原版简体中文界面对照，未收录的插件分类保留原名。另见[子工作流蓝图](blueprints.md)和[节点收藏](node-library.md#节点收藏)。浏览器自定义脚本和隐藏节点设置不在本次搜索对照范围内。
- 列表按当前节点目录和新建节点的默认状态构造。依赖浏览器脚本或切换动态参数才能出现的端口，需要先创建节点并配置。尚未确定下一个节点时可选择[保留线头](floating.md)。

## 复核

本次使用[隔离服务](compatibility.md)。实际执行只用内置合成图，未提交用户工作流。[测试记录](picker-test.txt)保留分项输出。

| 项目 | 结果 |
| --- | --- |
| Rust 输入事件 | 7 项通过，覆盖正反向、子图、分支、重做保护、目录刷新、末行选择、中文组词及模态框快捷键 |
| 原版浏览器 | 真实拖放和键盘确认后，正向 6 条连线、反向 5 条连线的两端节点、端口和类型全部相同，原版重开后仍一致 |
| 执行图 | 对照原版正向拖放、Rust 正向拖放及改接预览后的 3 份图。每份 7 个节点，原版重存前后均与 Rust 编译结果一致。反向样例缺上游，只检查拓扑 |
| 后端预览 | 768×512，共 393,216 个像素。与预期反相色逐通道比较，最大误差 1 个量化级 |
| 窗口 | 2160×1350 下开着弹窗滚动 436 个匹配端口，同时平移缩放画布 12 秒。1,968 次提交，平均 164.0 fps，帧间隔 P95 为 10.25 ms。本次同期运行回归测试 |
| 前端显存 | Windows DXGI 对前端进程采样 1,968 次，本地和非本地峰值均为 0 B。结果限于本机、已采样时点与适配器节点 0，未计入桌面合成、浏览器和后端 |

## 复测命令

先启动隔离服务。第一条测试会生成浏览器对照文件并提交合成图。浏览器使用测试环境的 Playwright 和无头 Edge。最后一组命令读取本地节点目录快照进行窗口测量，快照可能包含文件名，放在项目忽略的 target 下。

```powershell
$env:BETTER_CUI_TEST_SERVER = 'http://127.0.0.1:18189'
cargo test --release --locked picker_ -- --include-ignored --nocapture --test-threads=1
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -X utf8 scripts/compat/picker.py
$info = 'target\picker-info.json'
if (!(Test-Path $info)) {
    Invoke-WebRequest -Uri "$env:BETTER_CUI_TEST_SERVER/object_info" -OutFile $info
}
cargo run --release --locked --features metrics -- --picker-probe $info
cargo build --release --locked
```

## 搜索筛选复测

本次用 `scripts/serve-compat.ps1 -ShotDetect -MMAudio` 启动隔离服务。可用以下命令复测。浏览器对照只读取隔离节点目录。测量窗口仅使用本地快照。节点定义来自特定版本的后端与配套前端，插件更新可能改变别名、来源和可用类型。详见[筛选基线](picker-filters-test.txt)和[搜索与中文标题复测](picker-search-test.txt)。

```powershell
$env:BETTER_CUI_TEST_SERVER='http://127.0.0.1:18189'
# 设置 BETTER_CUI_TEXT_WORKFLOWS 可选做本地 JSON 的只读类名对照
cargo test --release --locked --features metrics picker_ -- --include-ignored --nocapture --test-threads=1
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/picker_filters.py
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/picker.py --typo
Invoke-WebRequest "$env:BETTER_CUI_TEST_SERVER/object_info" -OutFile target/nodebox-info.json
cargo run --release --locked --features metrics -- --picker-probe target/nodebox-info.json --hidden
cargo run --release --locked --features metrics -- --picker-probe target/nodebox-info.json --image-filter --hidden
cargo build --release --locked
```

### 维护内置节点中文名

[中文表](../src/graph/titles.zh-CN.json)记录本机 ComfyUI 0.45.0 与前端包 1.58.5 在简体中文界面下的内置节点短标题。只保留与原始名称不同的标题。该表编译进程序，无需浏览器。名称来自隔离目录的节点元数据。自定义插件、模型选项、字段说明与用户工作流不参与生成。

复核时先运行上方 Rust 测试，再运行 `scripts/compat/picker_filters.py --titles`。该选项将新表写入 `target/searchqa-titles.json`，不会覆盖源码。先检查差异，再更新内置表并重新编译。标题变化可能影响执行图的 `_meta.title`，原有工作流中的显式标题和节点类型保持不变。
