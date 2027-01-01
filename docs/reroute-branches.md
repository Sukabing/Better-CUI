# 从分线点新增支路或更换上游

打开[双分支示例](../examples/reroute-branches.json)。图中的背景色通向三处。两条线经过同一个大圆点，另一条绕过圆点直达右上角的独立预览。下面是 Rust 在 CPU 上绘制的实际画面，指针停在公共圆点左侧的小手柄上。

![更换上游前的小圆点、两条支路和独立预览](reroute-branches.png)

1. 从公共圆点的左手柄拖到「前景色」的蓝色输出。遮罩合成与分支预览一起改用前景色，独立预览仍显示背景色。
2. 从合成节点左侧第二个圆点的右手柄拖到「独立预览」的输入。新的分支替换原输入。运行示例后，三个预览都显示前景色。
3. 按一次 Ctrl+Z 恢复独立预览，再按一次撤销整组换源。拖大圆点只改变走线，不改变数据来源。

## 从节点拖到分线点

也可以从节点端口出发，松手时对准大圆点。

- 从「前景色」的输出拖到公共圆点，可以一次更换两条支路的来源。落到某个支路上的圆点时，只会更换该支路。将原来的输出接回第一个圆点不会消耗撤销记录。
- 从空闲的预览输入拖到任意已接通的分线点，会从该点接出支路。输入已有连线时，先启用[反向接线扩展](viewport.md#反向接线扩展)，再按住 Ctrl+Alt+Shift 从输入拖动可重新选择来源。直接拖动已有连线的输入仍用于移动该连线的终点。
- 圆心附近显示端口名和颜色提示。输出端换源要求该点下游的每个输入都能接入。如果遇到类型不兼容或自连，原图保持不变，不打开空白处的搜索菜单。
- 两根悬空线相向时，若两个手柄都在指针响应范围内，只高亮按下后会拖动的那一枚。若指针已经进入另一根线的大圆点，拖动会移动圆点。两根线头的接合仍使用各自的路径。

## 连接与命中

更换上游时，只处理经过该点的连接。原有前缀若仍被别的分支使用，就留在原处。最后一条支路离开后，独占的前缀变成可续接的悬空线。后段共用的悬空输出也跟随新来源。根点接回原输出不产生历史记录。中途接回原输出仍会切掉前缀。

[换源逻辑](../src/routes/upstream.rs)在文档副本上操作，按点内的引用顺序分配新边号，迁移 v0.4 的附加字段和 v1 的连线对象属性。遇到自连、类型不匹配或无法保留的子图边界悬空线时取消整次操作。子图边界目前不能作为悬空线的固定端。

圆点完全重合时，拖圆心先命中文档里靠前的点。手柄优先命中下游连接数少的点，数量相同时按首次绘制顺序选择。两根悬空线的末点重合时，交换浮线顺序会改变手柄命中，交换点表顺序会改变圆心命中。节点遮挡见[悬空线手柄](occlusion.md)。

## 三条悬空线与已接通的点重叠

打开[重叠分线示例](../examples/stacked-reroutes.json)。合成节点左侧有一个圆点，三条较暗的悬空线与已接通的亮线在那里交会。每次试完按 Ctrl+Z 回到起点，再试下一种拖法。

![中央交点同时有已接通的背景支路、两个悬空输出和一个悬空输入](stacked-reroutes.png)

| 操作 | 结果 |
| --- | --- |
| 把交点左边的小手柄拖到「前景色」输出 | 接通右下角的「悬空输入」 |
| 把右边的小手柄拖到「独立预览」 | 接通背景色的悬空输出 |
| 从「前景色」输出拖到交点圆心 | 改变合成节点的背景来源，三个悬空端保留 |
| 从「独立预览」输入拖到交点圆心 | 从已接通的线分出新支路，三个悬空端保留 |
| 直接拖动圆心 | 移开已接通的分线点，露出下面的线头 |

同一位置的几个圆心按文档中分线点的顺序选择。第一枚圆心不兼容时，松手不会越过它修改下面的线。小手柄按可见连线的顺序选取，先检查悬空线，再检查已接通的分支，同时区分左右方向。手柄覆盖圆心时优先操作圆心。

[原版对照记录](stacked-reroutes-test.txt)覆盖五种排列、三种缩放和五种拖法。75 组的松手结果和原版重开结果都与 Rust 一致。原版中 30 组从端口拖回的悬停目标与松手结果不同。Rust 使用同一次判断来提示落点和提交连线。对照限于隔离环境的默认鼠标配置。

## 触摸重叠线头

在[重叠分线示例](../examples/stacked-reroutes.json)中，单指直接拖圆心会移动文档中排在最前的点。从节点端口拖到圆心可接线。若最前面的点与端口不兼容，松手会保留原有连线。

- 手指直接从圆心旁边尚未显示的小圆环位置起拖，画布会平移。先轻点、抬手再拖也一样。只有触摸屏时，可以从端口反向拖到圆心。需要操作下层线头时，先移开上层圆点。
- 在带鼠标的触摸设备上，可以先用鼠标点亮小圆环，再用手指从这个小圆环拖出连线。左、右方向分别判断。仅点亮另一侧时，直接拖动仍会平移画布。
- 接线期间收到触摸取消或双指接管，未完成的连线会放弃。鼠标快速起拖仍然使用按下坐标，允许在同一帧移入和按下。

[原版对照脚本](../scripts/compat/touch_reroutes.py)向隔离 Edge 发送触摸事件，Rust 回放经原生 CPU 光栅化和 egui-winit 首指模拟事件。两端分别以自己画布中的端口为起点或终点。按分线点 ID、坐标、路径、悬空端及普通连线比较序列化结果，视口平移另行比较。对照覆盖 55%、100%、150% 缩放及五种重叠顺序。浏览器模拟和 Rust 事件回放未覆盖实体触摸屏、触控笔驱动及手指接触面积。

两轮独立回放的原版结果逐字节一致。75 组触摸操作中，30 组平移、15 组移动圆心，另有 30 组反向接线，其中 6 组因方向不兼容而保留原图。全部连线结构与 Rust 一致。早期以各自端口为目标的测试中，平移量在单轴上最多相差约 3 个逻辑像素。[更新端口布局](port-layout.md)后，直接从两端各自的端口计算拖动距离，30 组平移量的单轴最大差值为 0.000031 个逻辑像素。鼠标另测 75 组并在原版重开，连线结构均一致。

启动本机 18189 的[隔离服务](compatibility.md)后，在项目目录运行。仅使用合成图，不提交任务。测试记录见[触摸和鼠标对照](touch-reroutes-test.txt)。

```powershell
$qa = 'G:\Cache\Better-CUI\touch-route-qa'
New-Item -ItemType Directory -Force -Path $qa | Out-Null
$env:BETTER_CUI_TOUCH_ROUTES = "$qa\rust.json"
cargo test --release --offline --locked --features metrics touch_stacked -- --nocapture --test-threads=1
Remove-Item Env:BETTER_CUI_TOUCH_ROUTES
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts\compat\touch_reroutes.py "$qa\edge.json"
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts\compat\touch_reroutes.py "$qa\edge.json" --check "$qa\rust.json"
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts\compat\touch_reroutes.py "$qa\motion.json" --same-motion "$qa\rust.json"
```

## 反向拖动与重叠手柄复测

[本轮验证记录](reroute-drop-test.txt)包括从端口拖到圆心的 27 组操作，缩放为 55%、100% 和 150%。逐个核对原版悬停目标、松手结果、Rust 保存后在原版重开时的拓扑和执行图。此记录使用当时的 Alt 反向接线手势，现已迁至可选的 Ctrl+Alt+Shift。浏览器对照中的输入端使用空闲预览。

另有 42 组[相向线头手势](../scripts/compat/opposing_tips.py)，改变两根线的距离、按下位置和悬空边顺序。原版和 Rust 都有 12 次移动圆点、30 次接线。Rust 另取两枚手柄中心的像素，确认只有命中的手柄显示高亮。原版可能同时显示两枚手柄的悬停色，Rust 按最终拖动目标突出其中一个。

## 先前的手柄复测

[事件测试](../src/ui_tests/reroute.rs)和[原版浏览器脚本](../scripts/compat/reroute_branches.py)分别计算起点与落点。早期 37 组手势覆盖两种缩放、共享与独占前缀、同源重接和重叠选择。原版直接拖动、Rust 保存和原版重开后的拓扑一致，执行图一致。原版对照使用 v0.4 合成图。v1 另由 Rust 单测检查对象属性迁移。跨显示器 DPI 切换、触控笔和第三方自绘手柄仍待覆盖。

隔离服务先执行公共换源后的工作流，再执行接出新支路后的工作流。两轮共 6 张 768×512 预览，逐一检查 2,359,296 个像素。四张直接预览与目标 RGB 完全相同，合成节点受浮点混合和量化影响，每通道最大差值为 1。CPU 局部重绘和全帧绘制的 68 帧逐像素一致。

Windows 2160×1350 隐藏窗口中，12 秒完成 306 轮改线与撤销，左右手柄各 153 轮，帧间隔 P95 为 2.45 毫秒。59 节点、58 条连线、8 个分组的真实主图巡检 7 秒，帧间隔 P95 为 2.15 毫秒。两组共 14,082 次采样，前端进程的本地和非本地显存峰值都是 0 字节。独立 CUDA 进程的阳性对照检测到非零值。采样不含系统桌面合成、浏览器或后端推理，也无法排除两个采样时刻之间的瞬时分配。详见[测试记录](reroute-branches-test.txt)。

下面的浏览器与出图测试需要[隔离服务](../scripts/serve-compat.ps1)监听本机 18189 端口。只执行内置的纯色合成图。普通启动不注入鼠标事件。导出开关只在测试构建中生效。

## 复测命令

```powershell
cargo build --release --locked
$env:BETTER_CUI_FORK_EXPORT = '1'
$env:BETTER_CUI_TEST_SERVER = 'http://127.0.0.1:18189'
cargo test --release --locked --features metrics -- reroute_ --include-ignored --test-threads=1 --nocapture
Remove-Item Env:BETTER_CUI_FORK_EXPORT
Remove-Item Env:BETTER_CUI_TEST_SERVER
.\target\test-venv\Scripts\python.exe -X utf8 scripts/compat/reroute_branches.py
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/opposing_tips.py
cargo run --release --locked --features metrics -- --reroute-probe --hidden
cargo build --release --locked
```

