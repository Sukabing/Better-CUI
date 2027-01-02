# rgthree 分线节点

打开含 `Reroute (rgthree)` 的工作流，即可在同一条线上混用它与内置 Reroute。分线节点在原工作流中保留。若后端没有注册同名类，生成执行图时会跟随分线追溯真实来源，保留来源的输出序号。所有下游分支都接到该来源。后端有同名实体时仍按普通节点处理。

## 操作范围

- 展开状态使用无标题的紧凑外观。端口根据 `properties.connections_layout` 布置在左、右、上或下侧。文件指定端口位置时优先使用显式坐标。
- 调整大小时同步更新节点尺寸和 `properties.size`，以便原版重新读取。未编辑时保留原文件的扩展属性和节点类型。
- 仅支持标准的一入一出格式。连线错指、重复输入、错误输出序号和转接环会阻止相关输出编译。断开或禁用后按未连接输入处理。
- 不执行第三方 JavaScript。可复制已有分线节点，尚未实现该扩展的旋转快捷键、独立方向菜单和对曲线切线方向的定制。

## 复测

参考 rgthree 的[虚拟节点定义](https://github.com/rgthree/rgthree-comfy/blob/27b4f4cdcf3b127c29d5d8135ac1536ecbd4c383/src_web/comfyui/reroute.ts)与[端口布局](https://github.com/rgthree/rgthree-comfy/blob/27b4f4cdcf3b127c29d5d8135ac1536ecbd4c383/src_web/comfyui/utils.ts)。运行 `cargo test --locked rg_route` 对照分支、子图、列表和对象两种边表、目录同名实体、方向与尺寸。

在[渐变示例](../examples/gradient.json)的背景和前景线上各插入一枚分线节点。原客户端报告缺失类。修复后在不提供该后端类的目录中导出六节点执行图，使用隔离的 ComfyUI v0.45.0 CPU 服务执行，返回 768 × 512 图像，393,216 个像素与预期相符。PNG 中保留完整八节点工作流。
