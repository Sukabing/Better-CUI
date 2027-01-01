# VHS 批次管理器

VideoHelperSuite 的 `VHS_BatchManager` 在节点菜单中显示为 Meta Batch Manager。把它的 `meta_batch` 输出接到视频载入和合成节点，在属性面板设置 `frames_per_batch`。这个值控制每批读取的帧数，也可以由上游整数节点提供。

## 保存和恢复

- 画布只显示每批帧数。隐藏的 `count` 跟随执行图和工作流保存，新节点从 0 开始。打开工作流、导出 API 或提交被拒绝时，计数保持不变。
- 后端确认入队后，客户端在本次提交的快照中将计数加一。只运行所选分支时，未参与的节点不会推进。等待确认期间如果编辑过工作流，保留当前编辑。
- 历史任务有时还包含 `requeue`。这是插件内部续批的编号。导入后保留在画布中，下一次独立提交不会沿用它。其他工作流私有字段也不会进入执行图。
- 支持按名称保存的对象和早期客户端的帧数数组。未知的 API 属性、无效的隐藏计数、相互冲突的计数副本会报告错误。本适配只在识别出标准节点声明时应用，后端自行声明的 `count` 不参与自动推进。

## 核对方法

[上游示例](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/tests/batch4x4.json)中，节点 #18 的每批帧数为 4，计数为 2。运行 `cargo test --offline --locked vhs_batch_` 可用合成数据检查这个节点的 API 往返、连线、编辑撤销和入队回执。测试不提交任务，不读取视频。

字段语义依据上游的[隐藏控件与回执](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/web/js/VHS.core.js#L2027-L2032)、[后端节点](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/videohelpersuite/nodes.py#L1017-L1048)、[续批处理](https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite/blob/079c7abc852394afeec2f516696b13372e23fb35/videohelpersuite/utils.py#L168-L187)及 [ComfyUI 的控件序列化](https://github.com/Comfy-Org/ComfyUI_frontend/blob/240c5977f348f71e8276e5ec36c2b8b21cdcbffe/src/utils/executionUtil.ts#L130-L152)。
