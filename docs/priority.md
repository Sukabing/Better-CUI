# 任务优先级、历史筛选和预览

Ctrl+Enter 提交到队尾。按住 Shift 单击「运行」，或按 Ctrl+Shift+Enter，当前批次会插到等待队列最前面。正在运行的任务继续执行。原版的逐项置顶意味着多项同时等待时，后提交的优先项排在先提交的前面。种子仍在每次成功排队时推进。若希望种子严格按提交顺序执行，请使用普通提交。

![真实隔离队列中的一个运行项、两个优先项和一个普通等待项](priority.png)

安装可选的[本机调序扩展](queue-move.md)后，也能对已经在等待的任务指定新位置。

## 查看与中断

打开「任务」后可以切换五种视图。关闭面板会停止轮询列表，已提交任务的进度与结果仍会传回窗口。

- 「执行队列」把正在运行的任务排在前面，再按优先级和 ID 排列等待项。数字代表包含运行项在内的位置。队列随其他客户端提交和任务完成而变化。
- 「全部任务」「已完成」「失败」「已取消」支持按创建时间、执行耗时分别升降序。排序由服务端在分页前完成，未结束的任务按该版服务的耗时 0 参与排序。排队后直接删除的任务可能不会写入历史。
- Ctrl+Alt+Enter 只请求中断本窗口在当前后端运行的唯一任务。若没有匹配项或匹配多项，快捷键不发取消请求。也可点每条任务右侧的「取消」。服务器不支持按 ID 取消时会报错，不调用全局中断。按住组合键不应连续中断。
- 「停止追加」只取消尚未发出的批次请求。切换历史排序不修改后端队列。当前没有任意拖动已排队任务、重发其他窗口任务或删除历史记录的操作。

## 批量取消

在「任务 → 执行队列」中勾选本窗口的任务。可以只选一个，也可点「全选本页」或「只选等待」。下方按钮显示本次选择数量。点「取消所选」后，核对总数和运行项数，再点「确认取消」。点「返回选择」可以调整勾选。

![两个独立窗口同时排队，确认取消本窗口的一个运行项和两个等待项](queue-cancel.png)

- 只处理当前页、本窗口仍在跟踪、已经获得后端编号的任务。来自其他窗口的任务没有选择框。已结束或已离开本页的任务会移出选择。关闭面板、翻页或切换筛选会清除尚未确认的选择。
- 选择绑定任务编号。刷新改变位置时仍选中同一项。进入确认后，如果刷新发现所选任务开始执行、结束或不再受当前窗口跟踪，需要重新核对。服务端按收到请求时的状态处理，所以最后一次刷新后开始的等待项仍可能被中断。
- 本次操作不停止后续追加。要结束整批，请先点「停止追加」，再核对已经进入队列的任务。已开始提交但还未拿到回执的请求要等编号出现后另选。
- [选择和确认](../src/jobs/cancellation.rs)只向 [ComfyUI 批量取消接口](../src/backend.rs)发一次 `POST /api/jobs/cancel`。后端只表示是否派发了至少一个取消请求，任务是否已经结束以刷新后的状态为准。服务器不支持时保留单项操作，不会自动清空队列或调用全局中断。旧版兼容视图不显示批量控件。
- [验证记录](queue-cancel-test.txt)包括原版浏览器拦截请求、模拟 HTTP 服务以及两个独立 Rust 客户端共用实际隔离后端的测试。仅在项目隔离服务上、队列空闲且已启用测试用等待节点时运行双窗口测试。

```powershell
$env:BETTER_CUI_TEST_SERVER = 'http://127.0.0.1:18189'
cargo test --release --locked --features metrics batch_cancel -- --include-ignored --test-threads=1 --nocapture
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/priority.py
```

## 实现与边界

[请求层](../src/backend.rs)为优先批次的每次 POST 添加 `front: true`，普通提交省略该字段。每个任务沿用独立的客户端 ID 和 WebSocket。[窗口事件处理](../src/app.rs)读取后端执行开始时间，优先任务先执行完后，后启动的普通任务仍能更新画布。较早启动的迟到预览不会覆盖新任务。切换文档另有本地提交编号下限，防止旧文档的任务污染新图。WebSocket 缺少开始消息时会尝试从历史恢复时间。时间戳缺失或同毫秒启动时，采用本窗口提交顺序。

[任务面板](../src/jobs.rs)只保存摘要，现代接口每页 20 项。执行队列只取运行中和等待中的摘要，先按后端堆使用的顺序排序，再分页。切换筛选时丢弃旧请求的接收端并重置到第一页。旧接口回退读取队列和最近 20 条历史，保留状态筛选，不提供全库耗时排序。兼容模式由本机 HTTP 测试覆盖，尚未跑旧版完整服务。

## 复测

按[控件测试](controls.md)准备隔离后端。启动前再复制短等待节点，增加一项白名单。该节点不读取权重或外部素材，最长等待 8 秒，支持按 ID 中断。

```powershell
$fixture = 'target/comfy-test/custom_nodes/better_queue_fixture'
New-Item -ItemType Directory -Force -Path $fixture | Out-Null
Copy-Item -LiteralPath scripts/compat/queue_fixture.py -Destination "$fixture/__init__.py"
.\target\test-venv\Scripts\python.exe -s target/comfy-test/main.py --cpu --listen 127.0.0.1 --port 18189 --disable-all-custom-nodes --whitelist-custom-nodes better_cui_fixture ComfyUI-VideoHelperSuite better_kj_fixture better_seed_fixture better_rtx_schema better_queue_fixture --disable-auto-launch
```

在另一窗口中运行。使用没有其他任务的隔离服务，避免其他提交影响顺序断言。

```powershell
.\scripts\verify.ps1 -TestServer http://127.0.0.1:18189 -Priority -Controls -Compat -Kj -Vhs -PaintBrowser
.\target\test-venv\Scripts\python.exe -X utf8 scripts/compat/priority.py
cargo run --release --locked --features metrics -- --queue-probe --server http://127.0.0.1:18189
cargo build --release --locked
```

[原版前端对照](../scripts/compat/priority.py)只加载内置渐变图，浏览器内拦截本机测试服务的提交并返回合成确认。检查普通提交、优先批次、快捷键和批量取消的字段。Rust 集成测试另向隔离服务实际提交四个任务，核对排序、定向取消、四种历史排序和最终预览。[测试记录](priority-test.txt)另列原生窗口的三批四图提交和显存采样。

## 本轮结果

- 首项执行时又提交一个普通任务和两个优先任务，面板与后端执行顺序均为 1、4、3、2。尝试用不包含运行任务的 ID 列表中断时请求被拒绝。随后通过快捷键中断第 1 项，余下三项正常执行，第 2 项的结果留在画布中。
- 27 项模拟队列验证了先排序再分页，切换筛选后旧响应不会写入新页面。普通回归共 169 项通过，另有独立 CUDA 回归 1 项通过。
- 2160×1350 队列窗口持续 12.01 秒，共 1,312 帧，帧间隔 P95 为 15.40 毫秒。显示了最后四张结果和五个历史缩略图。另测 CUDA 合成权重的 8 步采样，2,998 帧中显示了 8 张实时预览和最终结果。两次测量的前端进程本地、非本地显存采样峰值均为 0 B。该指标不包含帧间瞬态、桌面合成与后端显存。
