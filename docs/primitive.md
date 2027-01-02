# 共用参数 Primitive

![一个整数参数同时连接三个宽度，独立浮点数调节遮罩](primitive.png)

打开[共用宽度示例](../examples/primitive.json)。左上角的整数同时驱动两张底图和一张遮罩。修改宽度再按 Ctrl+Enter，可在连接的 ComfyUI 上运行，无需模型。左下角的浮点数改变遮罩强度。示例中保存的是原版前端可识别的 PrimitiveNode，提交时六个后端节点直接接收数值。

## 添加与编辑

1. 双击普通控件左侧的空输入圆点。新节点放在目标左侧，继承当前值。也可以在添加节点时搜索「共用参数」或 PrimitiveNode，从空控件反向拖到空白处搜索同样适用。
2. 拖动输出连接更多相同类型的输入。直接连接和经旧版 Reroute 转接的控件共用数值范围和下拉选项的交集。编辑后，下游控件会保留最新值，断线后可以继续使用。独立节点的最后一条输出线断开时，节点恢复通配类型，下次连接继承新控件的值。
3. 点击箭头步进，点中间输入数值、打开选项或编辑文本。布尔值可直接切换。按一次 Ctrl+Z 即可撤销这次编辑和所有下游控件的同步修改。修改前请检查所有目标的用途。
4. 典型数值和下拉参数的第二行为排队后的操作。fixed 保持当前值，increment 和 decrement 分别向后和向前移动，到边界停止。randomize 在有效范围内重新抽取。已载入选项的下拉参数也支持 increment-wrap 循环，第三行可按子串过滤，不区分大小写。在后端确认排队后才推进参数。仅提交分支时，同一参数由多个已选消费者共用也只推进一次。

## 用旧版 Reroute 分线

在[共用宽度示例](../examples/primitive.json)里，从整数参数 #7 的输出拖到空白处，搜索 `Reroute` 添加[旧版分线节点](routes.md#旧版分线节点的类型联动)。把它的输出接到 #2 的宽度输入，替换原来的直连。将 #7 改为 640，#1、#2 和 #3 的宽度都会变为 640。按一次 Ctrl+Z，三个宽度一起恢复到 768。

同一张图中可以串接多枚分线节点，也可以从中间节点接出多个分支。先连接空参数或先连接目标控件都可以。一个空参数接入已有的多路分线时，若目标的初始值不同，请先只连接一个控件，确定要共用的值后再接其他分支。

排队成功后，只有实际参与执行的控件会触发推进，多路共用仍只推进一次。若分线被禁用、存在循环、连线引用缺失或冲突，或控件类型和范围无法兼容，本次修改会被拒绝，该参数也不会自动推进。

## 范围

- 支持已保存为普通输入控件的 INT、FLOAT、BOOLEAN、STRING 和 COMBO。离线模式只使用已有字段和内置数值规则，插件声明和选项请连接后端读取。文件里缺少输入槽的控件无法直接双击提取。
- 双击已有连线的端口可能触发原来的单击断线动作。需要提取时先确认目标没有连线。旁路节点通过同类型输入转发数据，双击提取前需要解除旁路。
- 分线仅支持当前图内标准单输入、单输出的 Reroute。经其他插件或子图边界跨层同步、动态分支、变量替换和正则筛选没有完整支持。[旧式子图代理](proxy-widgets.md)已支持固定参数的直接连接。斜线包围的筛选不会触发列表自动推进。随机操作没有跨进程相同随机序列的保证。

## 复测

运行 `cargo test --offline --locked primitive_reroute_` 可离线检查多层分线同步、撤销、接线、分支入队推进和损坏连线的处理。

在[隔离环境](compatibility.md)启动测试服务，只需本机端口 18189。原版浏览器比较使用合成案例，执行比较只提交六节点渐变图。隐藏窗口回放和普通画布截图不依赖后端。

~~~powershell
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/primitive.py
cargo test --release --locked --features metrics primitive_ -- --test-threads=1 --nocapture
cargo run --release --locked --features metrics -- --primitive-probe-hidden
cargo build --release --locked
.\target\release\Better-CUI.exe examples/primitive.json
~~~

只读复测本地工作流时，在执行测试前设置 BETTER_CUI_TEXT_WORKFLOWS 为工作流目录、BETTER_CUI_TEST_SERVER 为 http://127.0.0.1:18189。测试仅下载目录，在内存中逐个提取并编译，不提交原图。[测试记录](primitive-test.txt) · [控件实现](../src/primitive.rs) · [原版对照](../scripts/compat/primitive.py)
