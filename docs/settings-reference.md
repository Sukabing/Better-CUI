# 原版画布设置与松线行为对照

Better-CUI 的「画面」页共 25 项本地偏好，包含下表 15 项、[画布导航](#画布导航预设) 3 项、[松线](#松线动作与节点建议) 3 项、[节点搜索](#节点搜索) 2 项和 [Better-CUI 扩展](#接线扩展) 2 项。基础设置与导航回放在浏览器里拦截请求。松线对照另外启动隔离服务，读取实际节点目录。

[回放脚本](../scripts/compat/settings_reference.py)使用本机 ComfyUI 前端包 1.58.5、Edge 159.0.4402.78 和 1400×940 的中文界面。它加载[合成节点声明](../scripts/compat/delete_nodes.json)，拦截浏览器网络请求，关闭 WebSocket。测试不需要运行后端，也不读写实际用户设置。安装原版前端包和 Playwright 后，从项目根目录执行以下命令。

~~~powershell
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/settings_reference.py
~~~

## 查找设置

按 **Ctrl+,** 后默认显示 Comfy 常规设置。从左侧进入「画面」，可找到画布、连线、组与节点控件。也可以直接在「搜索设置...」输入「连线」或完整 ID `Comfy.LinkRenderMode`。输入「网格」后显示网格大小和始终吸附，连线样式消失。切至「快捷键」可以看到[命令表](keybindings-reference.md)，切回「画面」时搜索词和网格筛选结果仍在。按 Esc 可关闭对话框。

## 修改与重开

原版每次修改向 `/api/settings/<ID>` 单独提交新值，修改后的画布字段在关闭设置前已生效。下表为本次样本的初始值及按顺序设置的值。键名区分大小写。

| 位置及项目 | 设置 ID | 初始值 | 回放值 |
| --- | --- | --- | --- |
| 画面 › 连线渲染样式 | `Comfy.LinkRenderMode` | 2 曲线 | 0 直角线 → 1 直线 → 2 曲线 → -1 隐藏 |
| 画布 › 启用快速缩放快捷键 | `Comfy.Graph.CtrlShiftZoom` | 开 | 关 |
| 画布 › 始终吸附到网格 | `pysssss.SnapToGrid` | 关 | 开 |
| 节点组件 › 在图像预览下方显示宽度×高度 | `Comfy.Node.AllowImageSizeDraw` | 开 | 关 |
| 画布 › 自动平移速度 | `Comfy.Graph.AutoPanSpeed` | 15 | 0 |
| 画布 › 画布缩放速度 | `Comfy.Graph.ZoomSpeed` | 1.1 | 1.35 |
| 画布 › 吸附网格大小 | `Comfy.SnapToGrid.GridSize` | 10 | 27 |
| 组 › 选定节点的组内边距 | `Comfy.GroupSelectedNodes.Padding` | 10 | 19 |
| 节点控件 › 中键点击端口添加转接节点 | `Comfy.Node.MiddleClickRerouteNode` | 开 | 关 → 重开后切为开 |
| 小地图 › 节点颜色 | `Comfy.Minimap.NodeColors` | 关 | 开 |
| 小地图 › 显示连接 | `Comfy.Minimap.ShowLinks` | 开 | 关 |
| 小地图 › 显示框架/分组 | `Comfy.Minimap.ShowGroups` | 开 | 关 |
| 小地图 › 渲染绕过状态 | `Comfy.Minimap.RenderBypassState` | 开 | 关 |
| 小地图 › 渲染错误状态 | `Comfy.Minimap.RenderErrorState` | 开 | 关 |
| Alt+Shift+M | `Comfy.Minimap.Visible` | 开 | 关 → 重开后切为开 |

缩放速度、网格大小、组内边距的滑块范围分别为 1.01 到 2.5、1 到 500、0 到 100。在数值框输入后按 Enter，回放检查滑块读数、设置值和写入内容。小地图默认是否可见还与窗口宽度有关，表中初始值只针对本次窗口。

回放核对 `app.canvas` 的 `links_render_mode`、`zoom_speed`、`dragZoomEnabled`、`auto_pan_speed` 和 `LiteGraph` 的 `CANVAS_GRID_SIZE`、`alwaysSnapToGrid`。从缩放 1 开始，鼠标滚轮向上一步，默认得到 1.1，改后得到 1.35，向下一步均回到 1。未测触摸板、实体设备驱动或每种连线的像素形状。

## 拖动至边缘

自动平移速度的滑块范围为 0 到 30。回放创建一个合成节点，缩放设为 1，按住标题拖到距画布右边缘 50 个 CSS 像素的位置，停留后移到距右边缘 10 个 CSS 像素处，再松手。每处等待一次绘制后，读取连续四个浏览器动画帧的视口偏移与节点坐标。

- 速度为 15 时，距边缘 50 像素没有平移，距边缘 10 像素时视口横向偏移每帧减 12，节点横坐标同时加 12。指针停止移动时节点仍留在指针下方。松手后两者停止变化。
- 速度改为 0 后，同样拖动能移动节点，停在边缘时不触发平移。新浏览器上下文载入设置后再次验证禁用状态。

## 持久化范围

关闭整个浏览器上下文后，新上下文只通过内存中的 `GET /api/settings` 响应恢复 15 个设置项。核对中键开关和 LiteGraph 的运行时字段同步。重新验证滚轮缩放、设置页和小地图画布的隐藏状态，再切回小地图检查五个选项。全程共核对 20 次指定设置项的写入，未提交推理任务。该对照针对原版前端，未验证服务端落盘或多设备同步。

## 画布导航预设

[导航对照脚本](../scripts/compat/navigation_reference.py)沿用离线浏览器环境，单独核对下表三项设置及鼠标行为。执行 `python scripts/compat/navigation_reference.py`，使用与上文相同的 Python 环境。普通滚轮输入按竖直、横向、Shift、Ctrl、组合修饰键及两倍画布倍率核对。

| 设置 ID | 选项 | 默认 |
| --- | --- | --- |
| `Comfy.Canvas.NavigationMode` | legacy / standard / custom | legacy |
| `Comfy.Canvas.LeftMouseClickBehavior` | panning / select | panning |
| `Comfy.Canvas.MouseWheelScroll` | zoom / panning | zoom |

未指定版本或仅保存安装版本 1.24.0 时均使用默认组合。旧存档仅有 standard 时恢复为 select 和 panning。旧存档仅有 custom 时恢复为 panning 和 zoom。若已保存的动作和预设冲突，保留指定动作并显示 custom。Rust 修改导航选项后同时保存三个字段，以便从旧文件继承的动作在切换到自定义后仍然有效。参见[操作对照](viewport.md#画布导航)。

原版对照共四组配置，每组 8 项拖动和 8 项滚轮。对照另外核实 9 次设置切换、9 次独立启动。Ctrl 从输出拉到相容输入时，左键动作为平移会框选，动作为选择则正常建线。滚轮设为平移时，只有不带 Shift 和 Alt 的 Ctrl 组合会缩放。以普通鼠标在原版分发的 120 个逻辑点为例，纵向上滚使画面向下移动 120.99996 个逻辑点，两倍倍率时屏幕位移不变。

## 节点搜索

| 设置 ID | 默认 | 作用 |
| --- | --- | --- |
| `Comfy.NodeSearchBoxImpl.FollowCursor` | 开 | 搜索添加后跟随光标，左键放置。关闭时直接落在搜索起点 |
| `Comfy.NodeSearchBoxImpl.NodePreview` | 开 | 宽窗口中显示搜索节点预览，关闭后隐藏右侧预览 |

按 **Ctrl+,** 搜索「搜索」可分别修改。两项偏好保存在本机。移动已有连线后取消放置会断线，详见[搜索与撤销](picker.md#使用)。

## 松线动作与节点建议

在 Better-CUI 中按 **Ctrl+,** 搜索「松线」或下表的设置 ID。两种松线动作独立生效，操作示例和断线规则见[松线操作](viewport.md#松线操作)。

| 项目 | 设置 ID | 默认 | 可选值 |
| --- | --- | --- | --- |
| 释放连线时的操作 | `Comfy.LinkRelease.Action` | 搜索框 | `search box`、`context menu`、`no action` |
| 释放连线时的操作（Shift） | `Comfy.LinkRelease.ActionShift` | 上下文菜单 | 同上 |
| 节点建议数量 | `Comfy.NodeSuggestions.number` | 5 | 1 到 100 的整数，含首项 `Reroute` |

原版 1.58.5 按首次安装版本选择缺省动作。1.24.1 起新安装默认普通松线搜索、Shift 松线打开菜单，更早安装的默认组合相反。Better-CUI 在本地设置缺项时采用新安装的默认值，不读取原版账号或安装历史。习惯旧组合的用户可手动对调两个选项。修改只保存到当前[本地设置文件](viewport.md#画面设置)，未改动的另一项不会被强制写入。无效枚举或越界数量会阻止载入整份设置，原文件保留。

原版的建议数量设置归在节点搜索框下，Rust 将三项集中在「松线」分组。快捷建议按节点目录注册顺序截取，具体列表会随目录变化。原版自定义前端扩展若在运行时额外注册菜单项，仅用后端目录无法完整复现。

- [松线回放](../scripts/compat/release_reference.py)使用隔离 CPU 服务端口 18227，检查 14 组默认行为及 4 组设置覆盖。传入 `--test-exe` 后，还会在原版重开 Rust 输出的工作流，核对连线、悬空点和节点位置。
- [建议列表对照](../scripts/compat/slot_defaults_reference.py)使用端口 18228，分别设置 5、1、100，按方向和类型读取原版建议列表。传入 `--test-exe` 可与 Rust 对照。两份脚本均使用临时目录，不提交推理任务。

## 接线扩展

以下两个开关位于「画面」页的「Better-CUI 扩展」分组。原版 1.58.5 没有对应的设置 ID。要沿用 Better-CUI 早期版本的快捷操作，可分别搜索「反向接线」或「保留线头」并勾选。

| 选项 | 设置 ID | 默认 | 启用后 |
| --- | --- | --- | --- |
| [启用反向接线（Ctrl+Alt+Shift）](viewport.md#反向接线扩展) | `BetterCUI.ReverseLink` | 关闭 | 按住三键拖动已连接输入，保留输入并另选上游 |
| [按住 Ctrl 松线时保留线头](viewport.md#保留线头扩展) | `BetterCUI.ParkOnCtrl` | 关闭 | 从输出或空输入拉线，再按住 Ctrl 在空白处松手，直接留下线头。关闭时遵循普通松线设置 |

两个字段保存在本地 `settings.json`，值为布尔型。旧文件缺项时按 `false` 处理，首次修改对应项时才会写入。开关相互独立，也不改写三项原版松线设置。两项均不写入工作流，不发送给后端。
