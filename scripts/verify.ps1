# 从任意目录复现离线测试。仅显式指定 TestServer 才向隔离后端上传合成图片与音视频和提交示例。
[CmdletBinding()]
param(
    [string]$WorkflowDir,
    [string]$TestServer,
    [switch]$Compat,
    [switch]$Vhs,
    [switch]$Kj,
    [switch]$Controls,
    [switch]$Priority,
    [switch]$Moss,
    [switch]$SaveNodes,
    [switch]$Assist,
    [switch]$Board,
    [switch]$BatchIO,
    [switch]$RgSeed,
    [switch]$LoopVideo,
    [switch]$H3,
    [switch]$MMAudio,
    [switch]$Impact,
    [switch]$VideoSR,
    [switch]$PaintBrowser,
    [switch]$Measure,
    [switch]$Stress
)
$ErrorActionPreference = 'Stop'
$oldServer = $env:BETTER_CUI_TEST_SERVER
$oldPaintBrowser = $env:BETTER_CUI_PAINT_BROWSER
$oldCompat = $env:BETTER_CUI_COMPAT_SERVER
if ($PaintBrowser -and $TestServer -ne 'http://127.0.0.1:18189') {
    throw 'PaintBrowser requires the dedicated test fixture on 127.0.0.1:18189.'
}
if ($RgSeed -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'RgSeed requires stage_rg.py on 18189.'}
if ($MMAudio -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'MMAudio requires stage_mmaudio.py on the isolated test server.'}
if ($H3 -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'H3 requires stage_h3.py on the isolated test server.'}
if ($LoopVideo -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'LoopVideo requires stage_loop.py and RIFE on 18189.'}
if ($Impact -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'Impact requires stage_impact.py on the isolated test server.'}
if ($VideoSR -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'VideoSR requires stage_video_sr.py on the isolated test server.'}
if ($BatchIO -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'BatchIO requires stage_batch.py on the isolated test server.'}
if ($Board -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'Board requires stage_board.py on the isolated test server.'}
if ($Assist -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'Assist requires stage_assist.py on the isolated test server.'}
if ($SaveNodes -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'SaveNodes requires stage_save.py on the isolated test server.'}
if ($Moss -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'Moss requires stage_moss.py on the isolated test server.'}
if ($Priority -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'Priority requires the dedicated queue fixture on 127.0.0.1:18189.'}
if ($Controls -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'Controls requires stage_controls.py on 127.0.0.1:18189.'}
if ($Kj -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'Kj requires the dedicated KJNodes fixture on 127.0.0.1:18189.'}
if ($Vhs -and $TestServer -ne 'http://127.0.0.1:18189') {throw 'Vhs requires the dedicated VHS fixture on 127.0.0.1:18189.'}
if ($Compat -and !$TestServer) {throw "Compat requires TestServer."}
$oldTrace = $env:BETTER_CUI_WORKFLOW_TRACE
$oldDecoder = $env:BETTER_CUI_INTERNAL_ONLY
$serverArgs = @()
$smokeArgs = @()
if ($WorkflowDir) { $WorkflowDir = (Resolve-Path -LiteralPath $WorkflowDir).Path }
if ($TestServer) {
    if ($TestServer -notmatch '^http://127\.0\.0\.1:\d+$') {
        throw 'TestServer must be a dedicated loopback HTTP endpoint.'
    }
    $serverArgs = @('--server', $TestServer)
    $smokeArgs = @('--smoke', '--server', $TestServer)
}
function Invoke-CheckedCargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo failed ($LASTEXITCODE)" }
}
Push-Location (Join-Path $PSScriptRoot '..')
try {
    # 整个测试过程限定为进程内解码，避免外部工具掩盖回归或漏计显存。
    $env:BETTER_CUI_INTERNAL_ONLY = '1'
    $env:BETTER_CUI_PAINT_BROWSER = if ($PaintBrowser) { '1' } else { '0' }
    Invoke-CheckedCargo fmt --check
    Invoke-CheckedCargo clippy --release --locked --all-features --all-targets '--' -D warnings
    if ($TestServer) {
        $env:BETTER_CUI_TEST_SERVER = $TestServer
        # 共用一个后端队列，顺序执行以隔离历史、定向取消和批次的等待时间。
        # 临时 TLS 证书只由 test-https.ps1 提供，不能复用 TestServer 的证书。
        $extraTests = @('--skip', 'compat_upstream_fixture', '--skip', 'backend::transport::tests::loopback_tls')
        if ($Compat) {
            $env:BETTER_CUI_COMPAT_SERVER = $TestServer
            $extraTests = @('--nocapture')
        }
        if ($TestServer -ne 'http://127.0.0.1:18189') { $extraTests += @('--skip', 'tabs_queued_roundtrip', '--skip', 'box_layout_queue', '--skip', 'box_source_queue', '--skip', 'video_edit_queue', '--skip', 'video_edit_reference_queue', '--skip', 'dynamic_prompt_queue', '--skip', 'partial_real_queue', '--skip', 'partial_checked_queue', '--skip', 'partial_check_cross_instance_queue', '--skip', 'instance_branch_queue', '--skip', 'loop_ports_native_history_and_partial', '--skip', 'partial_local_audit', '--skip', 'reroute_branch_previews') }
        # 真实文本和折叠宽度对照使用本地目录快照。设置了测试服务器并不代表
        # 本机有用户图或原版字体，避免 --include-ignored 在缺少材料时误报。
        if (!$env:BETTER_CUI_PORT_CATALOG) {
            $extraTests += @('--skip', 'port_layout_catalog')
        }
        if (!$env:BETTER_CUI_PORT_CATALOG -or !$env:BETTER_CUI_TEXT_WORKFLOWS) {
            $extraTests += @('--skip', 'port_layout_local_text', '--skip', 'fold_layout_local')
        } elseif (!$env:BETTER_CUI_FOLD_PYTHON) {
            $extraTests += @('--skip', 'fold_layout_local')
        }
        # 18190 的推理测试有独立服务和 GPU 依赖，单独运行。
        $extraTests += @('--skip','tiny_live_inference_roundtrip')
        if (!$Board) {
            # --include-ignored 也会启用排队测试。未指定 -Board 时不向其他后端发送图库请求。
            $extraTests += @('--skip','gallery_run_temporary_batch','--skip','gallery_run_multiple_cancel_and_incomplete',
                '--skip','gallery_query_to_batch','--skip','board_draw_batch','--skip','board_draw_picker','--skip','gallery_hint_pointer_and_keyboard')
            $extraTests += @('--skip','gallery_search_clicks_and_execution','--skip','gallery_fixture_append','--skip','gallery_gelbooru','--skip','boardfix_gallery_execution','--skip','boardfix_local_compile')
        }
        if (!$RgSeed) { $extraTests += @('--skip','rgseed_upstream') }
        if (!$MMAudio) { $extraTests += @('--skip','mmaudio_upstream') }
        if (!$H3) { $extraTests += @('--skip','h3_upstream') }
        if ($TestServer -ne 'http://127.0.0.1:18189') { $extraTests += @('--skip','failure_validation_upstream','--skip','failure_local_workflows') }
        if (!$LoopVideo) { $extraTests += @('--skip','loop_video_upstream') }
        if (!$Impact) { $extraTests += @('--skip','impact_upstream') }
        if (!$VideoSR) { $extraTests += @('--skip','video_sr_upstream') }
        if (!$BatchIO) { $extraTests += @('--skip','batch_io_upstream') }
        if (!$Assist) { $extraTests += @('--skip','assist_upstream') }
        if (!$SaveNodes) { $extraTests += @('--skip','save_upstream') }
        if (!$Moss) { $extraTests += @('--skip','moss_upstream') }
        if (!$Priority) { $extraTests += @('--skip','save_upstream_queue_notifications') }
        if (!$Priority) { $extraTests += @('--skip','priority_upstream') }
        if (!$Controls) { $extraTests += @('--skip','controls_upstream') }
        if (!$Kj) { $extraTests += @('--skip','kj_upstream') }
        if (!$Vhs) { $extraTests += @('--skip','vhs_upstream') }
        Invoke-CheckedCargo test --release --locked '--' --include-ignored --test-threads=1 @extraTests
        Invoke-CheckedCargo run --release --locked '--' --check @serverArgs
        if ($Board) {
            # 临时文件名不能复用，渲染器拒绝覆盖已有图片。
            $snapshot = Join-Path 'target' ('board-' + [guid]::NewGuid() + '.png')
            Invoke-CheckedCargo run --release --locked '--' --board-smoke --render $snapshot @serverArgs
            Remove-Item -LiteralPath $snapshot
        }
    } else {
        Invoke-CheckedCargo test --release --locked
    }
    if ($WorkflowDir) {
        $auditArgs = @('--audit', $WorkflowDir)
        if ($TestServer) { $auditArgs += '--check' }
        Invoke-CheckedCargo run --release --locked '--' @auditArgs @serverArgs
    }
    if ($Measure -or $Stress) {
        if ($env:OS -ne 'Windows_NT') { throw 'DXGI measurement needs Windows.' }
        if ($Measure) {
            # 没有显式目录时只使用合成图。此项逐像素比较在内存中进行，不启动工作流窗口。
            $env:BETTER_CUI_WORKFLOW_TRACE = if ($WorkflowDir) { $WorkflowDir } else { $null }
            # 单线程顺序运行，预览显存采样只覆盖对应测试的两套 CPU 窗口缓冲。
            $oldPreviewMeter = $env:BETTER_CUI_METER_LIVE_PREVIEW
            try {
                $env:BETTER_CUI_METER_LIVE_PREVIEW = '1'
                Invoke-CheckedCargo test --release --locked --features metrics native::checks '--' --test-threads=1 --nocapture
            } finally {
                $env:BETTER_CUI_METER_LIVE_PREVIEW = $oldPreviewMeter
            }
            # 固定指针轨迹覆盖悬停和节点吸附，额外检查真实窗口提交后的显存与重绘行数。
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/boxes.json --inspect 1 --boxes --probe --hidden
            if ($TestServer -eq 'http://127.0.0.1:18189') {
                Invoke-CheckedCargo run --release --locked --features metrics '--' --box-source-probe --hidden
                Invoke-CheckedCargo run --release --locked --features metrics '--' --video-trim-probe --hidden
                Invoke-CheckedCargo run --release --locked --features metrics '--' --video-crop-probe --hidden
            }
            # 用可见客户区核对 GDI 实际提交的 RGB。窗口不主动激活，最小化或提前关闭会使本轮失败。
            Invoke-CheckedCargo run --release --locked --features metrics '--' --preview-probe-visible
            # 只用内置渐变图回放手形、相机、Ctrl 框选与切回选择工具。
            Invoke-CheckedCargo run --release --locked --features metrics '--' --hand-probe-hidden
            Invoke-CheckedCargo run --release --locked --features metrics '--' --primitive-probe-hidden
            Invoke-CheckedCargo run --release --locked --features metrics '--' --badge-probe-hidden
            Invoke-CheckedCargo run --release --locked --features metrics '--' --layout-probe-hidden
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/gradient.json --tab examples/batch.json --tab examples/h3-controls.json --probe
            if ($TestServer -eq 'http://127.0.0.1:18189') {
                Invoke-CheckedCargo run --release --locked --features metrics '--' --branch-probe
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/dynamic-prompts.json --prompt-preview --probe --hidden @serverArgs
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/preview-ports.json --preview-ports --probe @serverArgs
            }
            # 固定轨迹逐像素对照独立于窗口刷新率。只计合成，排除图片解码、事件循环和提交。
            Invoke-CheckedCargo test --release --locked --features metrics blit:: '--' --test-threads=1 --nocapture
            Invoke-CheckedCargo run --release --locked --features metrics '--' --probe @smokeArgs
            Invoke-CheckedCargo run --release --locked --features metrics '--' --mask-demo --probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' --preview examples/alpha-check.png --viewer --probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' --preview docs/paint.png --viewer --probe
            # 无需后端和声卡。按 B 帧的显示时刻播放并监控 CPU 路径显存。
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/video.json --preview examples/timing.mp4 --viewer --probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/subgraph.json --subgraph 0 --probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/subgraph.json --subgraph 0 --ports --probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/reroutes.json --probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/model-paths.json --catalog scripts/compat/model-paths-catalog.json --check-models --probe --hidden
            Invoke-CheckedCargo run --release --locked --features metrics '--' --failure-probe-hidden
            Invoke-CheckedCargo run --release --locked --features metrics '--' --lora-list-probe-hidden
            Invoke-CheckedCargo run --release --locked --features metrics '--' --trigger-probe-hidden
            Invoke-CheckedCargo run --release --locked --features metrics '--' --relink-probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' --floating-probe
            # 在原生窗口实际触发展开、撤销、重做。仅使用内置合成图。
            Invoke-CheckedCargo run --release --locked --features metrics '--' --unpack-probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' --clipboard-probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' --fanout-probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/moss.json --probe
            # JSON 正文与八个输出口共用一张画布。仅绘制，不依赖同名后端插件。
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/json-page.json --probe
            if ($TestServer) {
                Invoke-CheckedCargo run --release --locked --features metrics '--' --compare-smoke --probe @serverArgs
                # state_controls_pixels 在本轮生成的合成原图。窗口复测不再次排队。
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/states.json --preview target/state-result.png --probe
                # 与上面的状态测试相同，只读取本轮创建的单色色样。
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/notes.json --preview target/notes-result.png --probe
            }
            Invoke-CheckedCargo run --release --locked --features metrics '--' examples/routed-subgraph.json --subgraph 0 --probe
            if ($Board) {
                # 固定测试插件返回两张内存 PNG，探针核对两张纹理同时可见。
                Invoke-CheckedCargo run --release --locked --features metrics '--' --board-search-probe
                Invoke-CheckedCargo run --release --locked --features metrics '--' --board-conversion-probe
                # 显示首轮抽样标记，窗口探针不会确认排队。
                Invoke-CheckedCargo run --release --locked --features metrics '--' --board-run-probe
            }
            if ($H3) {
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/h3-controls.json --inspect 4 --probe
            }
            if ($LoopVideo) {
                Invoke-CheckedCargo run --release --locked --features metrics '--' --loop-smoke --probe @serverArgs
            }
            if ($Impact) {
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/impact.json --probe
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/weilin.json --probe
            }
            if ($VideoSR) {
                Invoke-CheckedCargo run --release --locked --features metrics '--' --rife-smoke --probe @serverArgs
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/recavsr.json --probe
            }
            if ($Controls) {
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/controls.json --probe
            }
            if ($Kj) {
                # 仅读合成节点及本地图片，不向用户模型队列发任务。
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/multi.json --preview examples/alpha-check.png --probe
            }
            if ($Compat) {
                # 缩略图通过隔离服务异步读取，仅打开模型库，不执行工作流。
                Invoke-CheckedCargo run --release --locked --features metrics '--' scripts/compat/adapters.json --models --probe @serverArgs
                # 只测渲染，图内测试节点不会被提交。
                Invoke-CheckedCargo run --release --locked --features metrics '--' examples/prompts.json --probe
            Invoke-CheckedCargo run --release --locked --features metrics '--' --text-probe
                Invoke-CheckedCargo run --release --locked --features metrics '--' scripts/compat/adapters.json --probe
            }
            if ($TestServer) {
                # 只读节点目录，诊断样本包含刻意未注册的类型，不能提交。
                Invoke-CheckedCargo run --release --locked --features metrics '--' scripts/compat/missing.json --missing --probe @serverArgs
                Invoke-CheckedCargo run --release --locked --features metrics '--' --batch-smoke --viewer --probe @serverArgs
                Invoke-CheckedCargo run --release --locked --features metrics '--' --video-smoke --probe @serverArgs
                Invoke-CheckedCargo run --release --locked --features metrics '--' --video-smoke --viewer --probe @serverArgs
                Invoke-CheckedCargo run --release --locked --features metrics '--' --queue-probe @serverArgs
            }
        }
        if ($Stress) {
            foreach ($size in 100, 500, 1000, 5000) {
                Invoke-CheckedCargo run --release --locked --features metrics '--' --stress $size
            }
            Invoke-CheckedCargo run --release --locked --features metrics '--' --stress 1000 --crossings
        }
    }
    # 诊断构建与普通构建共享输出路径，最后恢复普通发行版。
    Invoke-CheckedCargo build --release --locked
} finally {
    $env:BETTER_CUI_TEST_SERVER = $oldServer
    $env:BETTER_CUI_COMPAT_SERVER = $oldCompat
    $env:BETTER_CUI_PAINT_BROWSER = $oldPaintBrowser
    $env:BETTER_CUI_WORKFLOW_TRACE = $oldTrace
    $env:BETTER_CUI_INTERNAL_ONLY = $oldDecoder
    Pop-Location
}

