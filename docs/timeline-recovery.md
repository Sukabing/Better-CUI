# 恢复音频时间线的两份稿件

某些旧版 `MMAudioTimelineSampler` 工作流把另一份正文写进了备用帧率栏，还将小数保存为种子生成策略。Rust 前端在打开文件时保留这些值。当插件未注册时，也可以离线比较和修复稿件。

### 先核对帧率接线

使用[已验证的兼容时间线节点](timeline-wired.md)时，主图中保留两份稿件的旧节点也可以按原接线运行。选中节点，属性面板会标明用现稿还是上游时间线。点击 **查看帧率来源** 可定位到供给帧率的节点，不更改稿件、参数或撤销历史。当前时段编辑器只编辑现稿，时间线已接线时请到上游编辑。

- 备用栏原文不进入采样参数，仍会随工作流元数据传给后端。保留的数字策略不会推进种子。
- 如果准备断开帧率连线，请先核对两稿并修复备用帧率。重复接线、类型不符或副本冲突时不会猜测帧率。
- 这里确认的是节点输入来源。模型、原片、音轨长度以及其余执行分支仍需通过运行检查。

![合成样例的音频时间线，右侧对比现稿和旧稿](timeline-recovery.png)

在项目根目录打开[合成样例](../examples/timeline-recovery.json)。

```powershell
.\target\release\Better-CUI.exe examples/timeline-recovery.json --inspect 1
```

## 编辑音频时段

如果只有标准 MMAudio 插件，可在时段编辑器里[创建独立试听副本](audio-standard.md)。原图和备用稿件会留在原标签。

选中节点，在「属性」中按「编辑音频时段…」。也可直接打开[多行合成样例](../examples/audio-blocks.json)。样例不需要后端，展示五段有重叠和空隙的环境声提示词。

~~~powershell
.\target\release\Better-CUI.exe examples/audio-blocks.json --inspect 1 --audio-timing
~~~

![雨中车站的五个时段与下方的多行提示词编辑框](audio-blocks.png)

- 点击色条选中一行，拖中部平移，拖两端调起止位置。用「上一段」「下一段」选择过短的色条。鼠标位移按 0.01 秒取整，输入框可填写更细的秒数。开始时间不能为负，结束时间必须更晚。
- 下方编辑框显示当前段首行的提示词和紧跟着的续行。按回车可添加续行。色条只显示单行摘要，悬停可看时间范围和最多 200 个字符。
- 点「新增时段」在当前段结束处插入两秒空白段。还没有时段时从 0 秒开始，已有文字保留。点「复制到段尾」从本段的结束时间开始复制相同时长与全部提示词。后面的时间不移动，允许重叠。
- 点「从中点拆分」把当前段等分为两段，两段初始正文相同。可拖动两段各自的端点。点「删除时段…」先核对起始行和续文行数，再确认删除。点「保留本段」取消删除。
- 编辑器把以数字范围和冒号开头的行识别为时段，例如「0-2.5: 车站钟声」。遇到下一时段、空白行，或去掉行首空格后以 `#`、`;`、`//` 开头的行时，续文结束。此规则只用于 Rust 编辑器。紧邻正文的普通备注可能被视为续行，复制或删除前请核对。编辑分隔行、独立备注或其他语法请使用属性中的 timeline 原文框。
- 只改时间时保留原文标点、缩进和换行。点「应用时段」一次写入现稿和已有具名表，Ctrl+Z 撤销整次操作。点「取消」可放弃草稿。工作流仍需另行保存。超过 256 KiB、256 个时段或 1 亿秒时请使用文本方式。上游接管时间线或两份现稿冲突时，禁止时段写回。
- 原帧率栏中的旧稿与生成策略不会随时段编辑更改。若要编辑旧稿，请先按下节恢复。插件缺失时可离线编辑，生成和混流仍需要对应后端。

[多行编辑与显存测试](audio-blocks-test.txt)和[早期时间拖动测试](audio-timing-test.txt)覆盖合成样例和本地工作流。Windows 计量版在上述命令后加「--probe --hidden」可重复窗口测量。

### 重跑多行样例

先按[隔离环境说明](compatibility.md)启动本地测试服务。导出仅用于受控样例，测试会拒绝覆盖已有的 target/cueqa-blocks.json。普通单测不需要导出。

~~~powershell
& {
    $old = $env:BETTER_CUI_BLOCK_EXPORT
    try {
        $env:BETTER_CUI_BLOCK_EXPORT = '1'
        cargo test --release --locked --features metrics -- app::timing:: timeline_recovery --nocapture --test-threads=1
        if ($LASTEXITCODE) { throw 'Timing tests failed' }
        .\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/timeline_recovery.py --blocks
    } finally {
        $env:BETTER_CUI_BLOCK_EXPORT = $old
    }
}
cargo run --release --locked --features metrics -- examples/audio-blocks.json --inspect 1 --audio-timing --probe --hidden
cargo build --release --locked
~~~

## 选择正文

1. 选中节点，打开「属性」。蓝条代表现稿，黄条代表原帧率栏中的旧稿。两行使用相同的秒数刻度。两份文字都能复制全文。预览最多展示前 120 个字符、五行和 256 个时段。超过 256 KiB 时跳过时段统计，仍可保留和复制全文。
2. 按「使用现稿，修复参数」或「使用旧稿，修复参数」。无效备用帧率变为 24，无效生成策略变为固定。已经接线的帧率仍由上游决定。正文接线时禁止用旧稿替换。种子、步数、CFG、其他节点和连线保留。
3. 程序把另一份非空文字写入同一画布的普通便签，状态栏显示便签编号。若两份文本完全相同或没有旧稿，只修复参数。一次 Ctrl+Z 可以同时撤销便签和参数修改。修复后不会自动提交或保存。
4. **便签会随工作流保存和分享。** 分享文件或带有工作流元数据的生成结果前，请检查其中是否有需要移除的内容。便签本身不作为 API 执行节点。使用不同文件名另存可保留原件。

识别范围限于[已确认的六项控件布局](../src/loop_video.rs)。以位置数组中的两份文本为准，修复时同步具名控件表。属性栏统计只解析行首的时间范围。编辑器的续行分组不会改写旧稿。定制插件的语法、音频推理和混流还需在对应后端验证。

## 检查与复测

- 连接服务后按 Ctrl+Shift+F 搜索「帧率」。插件缺失和参数异常可以同时显示。批量检查 `--audit` 单独列出 `timeline_audit`，统计各画布定义中的异常节点和有独立旧稿的节点，包含禁用节点。它不改变按文件统计的编译结果。
- [原生操作测试](../src/app/loop_video_tests.rs)通过实际按钮点击检查两种选择、保存重开、撤销和重做。另验证接线保护、共享子图编号、便签避让、重复稿件、超长文本和编号耗尽时回滚。对本机工作流只做内存操作。
- [原版重存测试](../scripts/compat/timeline_recovery.py)使用独立的本机 CPU 测试服务和无头 Edge。未注册自定义节点的原版前端两次重开两份合成结果，六项参数与便签内容均保留，便签没有进入执行图。没有提交用户工作流。
- [测量记录](timeline-recovery-test.txt)包含本机问题画布打开属性窗口后 7 秒隐藏巡检的统计。2160×1350 下 2,927 次前端采样的本地与非本地显存峰值均为 0 字节，帧间隔 P95 为 3.61 毫秒。覆盖软件绘制与提交，未测量可见窗口桌面合成、采样间隔内的瞬时分配或后端推理进程。

复测前按项目说明准备并启动隔离服务。导出仅用于两份合成结果，遇到同名文件会停止。普通单测无需导出或连接服务。

```powershell
& {
    $old = $env:BETTER_CUI_DRAFT_EXPORT
    try {
        $env:BETTER_CUI_DRAFT_EXPORT = '1'
        cargo test --release --locked --features metrics timeline_recovery -- --nocapture --test-threads=1
        if ($LASTEXITCODE) { throw 'Recovery tests failed' }
        .\target\test-venv\Scripts\python.exe -X utf8 scripts/compat/timeline_recovery.py
    } finally {
        $env:BETTER_CUI_DRAFT_EXPORT = $old
    }
}
```

Windows 计量版可用 `--probe-dir 目录 --hidden --scene 文件编号 root --inspect 节点ID` 复测单张画布。文件按路径排序，从 1 起算。子图可将 `root` 换为从 0 起算的定义编号。此模式不连接服务。
