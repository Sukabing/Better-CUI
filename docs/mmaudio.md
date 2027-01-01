# MMAudio 节点与音频提示词

在项目目录打开[离线示例](../examples/mmaudio.json)。示例的模型名为占位符，模型推理由安装了匹配插件和权重的 ComfyUI 后端执行。

```powershell
.\target\release\Better-CUI.exe examples/mmaudio.json
.\target\release\Better-CUI.exe examples/mmaudio.json --inspect 5
```

![MMAudio 六节点示例](mmaudio.png)

## 画布和属性

- `MMAudioModelLoader` 可以离线切换 fp16、fp32 和 bf16。`MMAudioVoCoderLoader` 保存声码器模型选择。
- `MMAudioFeatureUtilsLoader` 的可选声码器输入位于三个文件选择框之前。可在画布上切换 16k、44k 和精度，撤销不会移动端口。
- `MMAudioSampler` 的图像输入在时长控件上方。音频提示词和负面提示词各有一个多行编辑区。已连线的提示词使用上游值，断开后恢复本地文字。生成策略只在前端生效。`force_offload` 是传给后端的参数，前端不会因此卸载模型。
- 离线时沿用工作流中保存的模型名。连接后端后使用它实际提供的选项和接口。空模型目录的新节点把空选择保存成 `null`。节点声明只供离线编辑，不能代替缺失的后端。

## 对照范围

本机工作流中的版本标记分别对应 [841b307 的节点源码](https://github.com/kijai/ComfyUI-MMAudio/blob/841b307095f3cdc448d940a5787bc36706e49f1d/nodes.py)和 [8eaeb72 的节点源码](https://github.com/kijai/ComfyUI-MMAudio/blob/8eaeb72edc3aaf2059b57f2d96a1f6f689f19ae2/nodes.py)。这两份上游文件的四个注册节点和控件顺序相同。它们均未注册 `MMAudioTimelineSampler` 和 `MMAudioMuxToSource`。仅凭工作流的版本标记，无法确认本机扩展的实现。

[旧版时间线恢复](timeline-recovery.md)和[保存字段编辑](saved-controls.md)仍独立处理这两个定制类型。原图保持不变。可在时段编辑器中主动[创建标准节点试听副本](audio-standard.md)，按段落取帧、采样和拼接，单独预览音频。安装[可选兼容节点](mmaudio-mux.md)后也能让时间线直接调用标准采样器，输出独立音轨或混流成片。真实小模型的[隔离复测方法](mmaudio-real.md)与下方的原版界面对照相互独立。

[界面对照](mmaudio-test.txt)覆盖原版新建控件、源文档和浏览器重存执行图、Rust 指针操作与隐藏窗口。这套测试只加载声明，不执行模型推理。只在受控的合成样例中对比提示词和文件名。本机工作流仅在内存里核对字段、绘制和检查结构。

## 复测

使用已准备的[隔离环境](compatibility.md)。在项目根目录运行准备脚本。脚本核验两份源码的 SHA-256，通过语法树读取声明，不导入下载的 Python 模块。模型列表固定为空，测试节点会拒绝推理。

```powershell
python -B -X utf8 scripts/compat/stage_mmaudio.py
.\scripts\serve-compat.ps1 -MMAudio
```

另开终端。Rust 测试会把四份合成对照数据写入 `target`。原版浏览器脚本读取这些文件，在隔离页面调用 `graphToPrompt`，不入队。

```powershell
$env:BETTER_CUI_TEST_SERVER='http://127.0.0.1:18189'
cargo test --release --locked mmaudio_ -- --include-ignored --test-threads=1 --nocapture
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/mmaudio.py
```

完整回归时，在 `scripts/serve-compat.ps1` 和 `scripts/verify.ps1` 两边都加 `-MMAudio`。前端版本和后端节点包可分别升级，升级后需重新检查默认值、控件位置和连线。

