# 隐藏窗口使用真实软件绘制和提交路径。只有带 metrics 的本地程序支持此探针。
# 比较两版时轮换先后顺序，减少温度或后台负载随时间变化造成的偏差。
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Video,
    [string]$Executable = (Join-Path $PSScriptRoot '..\target\release\Better-CUI.exe'),
    [string]$Reference,
    # 用同一程序比较持续重绘和按请求时刻唤醒，避免把不同构建的开销算进对照。
    [switch]$ComparePacing,
    [switch]$Full,
    [ValidateRange(1, 30)][int]$Runs = 3
)
$ErrorActionPreference = 'Stop'
$clip = (Get-Item -LiteralPath $Video).FullName
$apps = @{ current = (Get-Item -LiteralPath $Executable).FullName }
if ($Reference) { $apps.reference = (Get-Item -LiteralPath $Reference).FullName }
if ($ComparePacing -and $Reference) { throw 'ComparePacing uses the same executable for both runs' }
if ($ComparePacing) { $apps.reference = $apps.current }
$priorPaced = $env:BETTER_CUI_VIDEO_PACED
$prior = $env:BETTER_CUI_INTERNAL_ONLY
try {
    $env:BETTER_CUI_INTERNAL_ONLY = '1'
    foreach ($i in 1..$Runs) {
        $order = if ($i % 2) { 'reference', 'current' } else { 'current', 'reference' }
        foreach ($key in $order) {
            if (!$apps.ContainsKey($key)) { continue }
            $program = $apps[$key]
            $variant = $key
            if ($ComparePacing) {
                $env:BETTER_CUI_VIDEO_PACED = if ($key -eq 'current') { '1' } else { '0' }
                $variant = if ($key -eq 'current') { 'paced' } else { 'continuous' }
            }
            $parameters = @('--video-probe-hidden', $clip)
            if ($Full) { $parameters += '--full' }
            $lines = & $program @parameters
            if ($LASTEXITCODE -ne 0) { throw "Probe failed ($key, $i)" }
            # 只保存统计行。缺少 DXGI 样本或解码器走了其他路径时应拒绝比较。
            if ($lines -notcontains 'video_hidden=true' -or
                !($lines -match '^decoder=in_process_(openh264|mf_cpu)$') -or
                !($lines -match '^samples=[1-9][0-9]* peak_local_bytes=\d+ peak_nonlocal_bytes=\d+$') -or
                !($lines -match '^media_frames=[1-9][0-9]* ') -or
                !($lines -match '^video_first_ms=.* max_loop_gap_ms=') -or
                !($lines -match '^video_buffering_ms=')) {
                throw "Missing playback metrics ($key, $i)"
            }
            if ($ComparePacing -and (($lines -contains 'video_paced=true') -ne ($key -eq 'current'))) {
                throw "Unexpected repaint mode ($variant, $i)"
            }
            # 全片要确认到达片尾并报告跳帧数。保留非零读数以便在高负载时诊断。
            if ($Full -and !($lines -match '^video_complete=true .* tail=match skipped=\d+$')) {
                throw "Missing tail comparison ($variant, $i)"
            }
            "run=$i variant=$variant"
            $lines | Where-Object { $_ -match '^(decoder=|video_|indexed_frames=|media_frames=|probe:|samples=)' }
        }
    }
} finally {
    $env:BETTER_CUI_INTERNAL_ONLY = $prior
    $env:BETTER_CUI_VIDEO_PACED = $priorPaced
}
