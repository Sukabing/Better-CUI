# 分线点与旧版 Reroute

从项目根目录运行下列命令即可加载[混合示例](../examples/reroutes.json)，无需连接后端。

```powershell
.\target\release\Better-CUI.exe examples/reroutes.json
```

![CPU 绘制的分线点、连线和旧版分线节点](routes.png)

- Alt 单击曲线插入一个点。也可以按住 Alt 直接拖出一个点或使用右键菜单。单独拖动圆点修改线路，按 Delete 只移除几何点。
- 按住 Shift 从圆点拉线到另一个输入端口，分支会复用到该点为止的路径。从曲线拉线只复用此前的点。输入已有线时会替换旧线。Ctrl+Z 撤销。
- Ctrl+D 复制两个相连节点时，内部的点跟随副本偏移，独立分配编号。复制选区不会指向外部节点。
- 较早的工作流还会包含胶囊形的 Reroute 节点。在右键菜单切换输出类型文字。这类节点有自己的输入、输出，删除节点会断开连线。

## 旧版分线节点的类型联动

打开[双路示例](../examples/legacy-route.json)。中间串联两枚 IMAGE 节点，下方还有一枚 MASK 节点。它们只在前端转接，运行时 ComfyUI 收到的是六个普通节点。

![蓝色图像分支与绿色遮罩分支](legacy-route.png)

- 从「前景色」的输出拖到空白处，输入 `Reroute` 或「分线节点」，按 Enter 添加。也能从空闲输入反向拖入，或双击空白直接添加。右键点击胶囊可切换输出类型文字。
- 试着把「创建遮罩」的绿色输出拖到第一个 IMAGE 节点的左端。两枚节点都会跟着变为 MASK，接入合成节点的图像支路会断开。按 Ctrl+Z，一次恢复两个节点的类型、宽度和原来的接线。
- 按住 Ctrl+Alt+Shift 从有线的输入端开始拖动可以重选来源。只断开分线节点的上游时，输出恢复为通配。下游仍连着时，文字和线色可继续提示下游需要的类型。先连下游再选上游时，新接入的互斥类型会替换旧的支路。
- 绘制时按当前链条类型着色。旧文件的连线有时保留第一次建立时的类型，画布显示不会改写该值。切换来源时只处理关联的链，遇到同类节点互相成环则拒绝新接线。不会因只读打开工作流而清除不兼容支路。

[本轮验收记录](legacy-route-test.txt)包含原版直接操作与重存对照、实际样本内存编辑、CPU 绘制和显存指标。10 个实际节点中有 2 个位于同一份带有无关输出引用问题的文档。程序在临时副本上检查索引，不会自动把修复写回文件。

```powershell
# 先启动 scripts/serve-compat.ps1 -ShotDetect，另一个窗口在项目根目录运行
cargo build --release --locked
$env:BETTER_CUI_LEGACY_EXPORT = '1'
cargo test --release --locked legacy_route_ -- --test-threads=1 --nocapture
Remove-Item Env:BETTER_CUI_LEGACY_EXPORT
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/legacy_reroute.py --execute-gradient
cargo run --release --locked --features metrics -- --legacy-route-probe-hidden
cargo build --release --locked
```

省略 `--execute-gradient` 可只比较数据，不在隔离服务排队。实际文件复测需要将 `BETTER_CUI_TEXT_WORKFLOWS` 设为工作流目录。浏览器脚本只使用仓库中的合成图和 Rust 单测导出的合成编辑快照。

## 实现与限制

[路径处理](../src/routes.rs)把 v0.4 的 extra.linkExtensions 和 v1 的对象连线统一为有序路径。新建和粘贴时扫描主图和所有子图，使用整份工作流中未占用的编号。在同一上游端口共享线路的情况下，删除一条分支仍保留其他分支使用的点。子图端口删除会分别清理父图和内部的引用。拖动时只更新点的世界坐标，整次操作进入一次撤销历史。[画布几何](../src/route_view.rs)缓存各段切向量，绘制和点击检测共用控制点。

无法解析的路径按普通连线显示。最新的[跨子图转换](route-transfer.md)支持多选、框选与分线点迁移。[悬空连线](floating.md)已覆盖两种方向。[旧节点联动](../src/graph/legacy.rs)覆盖标准单输入、单输出的 Reroute。尚未复现原版跨会话的默认标签偏好和第三方控件配置合并，也不会在手动换源时自动拆除共享子图边界。曲线控制柄采用近似算法，原版重存对照检查的是数据，画布的逐像素一致性仍需另测。

## 复现

按[兼容测试说明](compatibility.md)启动独立服务。在仓库根目录执行下列命令。第一条会上传合成样例并提交测试，第二条只在本机对照原版页面。

```powershell
.\scripts\verify.ps1 -TestServer http://127.0.0.1:18189 -Compat
.\target\test-venv\Scripts\python.exe -X utf8 scripts/compat/compare.py --edits
try {
    cargo run --release --locked --features metrics -- examples/reroutes.json --probe
} finally {
    cargo build --release --locked
}
```

## 首轮本机结果

[原始测试摘要](routes-test.txt)仅保留合成案例、汇总计数和进程采样。72 项测试通过，其中包含模拟按键、鼠标拖动、选区复制、共享点插入与清理、异常环拒绝和跨版本删除接口后撤销。新旧混合与父子图两组实际输出各有 393,216 个 RGB 像素，与原始渐变图逐一相同。

原版前端独立创建的父图、子图分线点编号依次为 1、2，与 Rust 相同。原版重开混合示例、编辑后文件、共享分支文件和含子图文件，点编号、位置、父链、反向引用、旧节点类型文字都能保留。旧版根图可能没有 UUID，原版首次保存会补充，比较时仅忽略根图 UUID。共 20 份完整工作流的执行图与原版一致，另有一份缺少必填输入的样例在提交前按预期被拒绝。

Windows 原生窗口在 2160×1350 分辨率持续平移缩放 12.01 秒，1,245 帧，平均 103.7 fps，帧间隔 P50 / P95 / P99 为 9.30 / 12.21 / 15.51 毫秒。每帧采样前端进程的 DXGI 本地和非本地显存，观测峰值均为 0 B。该样例只加载画布，计量不含模型推理、桌面合成、帧间临时分配等。其他画布、预览和解码的范围见[阶段验收](validation.md)。
