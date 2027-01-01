# 节点内的批量预览

同一输出节点返回多张图片后，画布会显示整个批次。运行[四图示例](../examples/batch.json)可以试用，不需要模型。下图是独立回放入口生成的 12 张渐变，用于检查超过九张时的布局。

![节点内显示十二张渐变缩略图](batch-grid.png)

## 操作

- 在工具栏点击缩放百分比，勾选或取消「在预览下方显示图片尺寸」。原版 Canvas 和 Rust 默认都开启。这个开关在同一窗口的标签间共享，随[画面设置](viewport.md#画面设置)保存在本地，不改后端账号。
- 单图和批次中展开的图片按原件比例居中。小图最多放到每个像素占一个画布单位，放大画布可以继续看细节。尺寸来自原件或当前收到的采样帧。音视频封面继续显示时长。

- 单击网格中任意一格，在节点内展开这一张。右下角显示当前序号和总数，点击可以循环到下一张。选中该节点后也可按 **←** 或 **→** 前后翻页。
- 点右上角 **×** 或按 **Esc** 回到网格。在子图里第一次 Esc 返回网格，再按一次才返回父图。输入框、弹窗和正在进行的拖动优先处理按键。
- 再次点击展开的图片进入大图查看器，可缩放、平移、保存原件。单张输出仍可直接点开。查看器关闭后，节点内仍保留原先展开的那一张。
- [子图外露的预览](exposed.md)按实例和来源分别显示。多个来源都已展开时，用各自的按钮切换。此时左右键不同时控制多组图片。
- 切换图片不写入工作流或撤销历史。替换批次或清空预览缓存后回到网格。仅执行其他分支时保留当前批次。

[单图预览截图](preview-dimensions.png)使用示例中的 256 × 128 透明 PNG。在 58% 画布下预览小于节点宽度，尺寸标注仍取原件像素数。可在项目目录离线复测。

```powershell
.\target\release\Better-CUI.exe examples/batch.json --preview examples/alpha-check.png --preview-at 6 --render single.png
```

## 排版和兼容范围

网格按原件宽高比计算，画布复用已经解码的缩略图。相同比例时选择可用面积最大的行列数，图片按顺序从左向右排列，整组水平居中。混合比例时每张图放入方格，点留白也能选中。图片很小时会缩小边距，保证图像仍有正的宽高。

对照范围为本机原版 1.58.5 的 Canvas 预览控件。打开尺寸显示时底部预留 15 个画布单位，网格也使用剩下的空间。高度不足时保留可点击的图片。画布缩放低于 35% 时省略文字，图片位置保持不变。浏览器脚本分别开关尺寸显示，采集原版 imageRects、drawImage 目标矩形和 fillText 标注基线，Rust 额外检查缩放和偏移。未对照原版 Vue 节点外框、控件区高度和颜色。悬停反馈保留蓝色描边。狭小预览中的按钮会缩小，多位数页码会向左扩展。批量输出非常多时请放大画布，或用工具栏「查看预览」打开图库。

## 复测

使用[隔离测试环境](compatibility.md)。脚本仅在临时目录启动 127.0.0.1:18199 的 CPU 服务，禁用自定义节点，浏览器访问限于该服务。Rust 将仓库自带的四图示例和它的 12 张变体发给该临时服务。验证图片的接收、节点与查看器选图、原件保存及内嵌工作流。关闭临时服务后移除测试目录。

```powershell
cargo test --offline --release --locked --features metrics -- batch_grid exposed_two_instances --nocapture --test-threads=1
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/batch_grid.py
cargo run --release --locked -- --batch-grid-probe --render preview-demo.png
cargo run --release --locked --features metrics -- --batch-grid-probe
cargo build --release --locked
```

[实测记录](batch-grid-test.txt) · [浏览器对照](../scripts/compat/batch_grid.py)
