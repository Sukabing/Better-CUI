# 原版画布设置的离线对照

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
