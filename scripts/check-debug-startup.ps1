# Exercise the application entry point that the Rust test harness skips.
param(
    [string]$Executable,
    [string]$Catalog = (Join-Path $PSScriptRoot 'compat\branch-catalog.json')
)
$ErrorActionPreference = 'Stop'
if (!$Executable) {
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot '..\target' }
    $Executable = Join-Path $target 'debug\Better-CUI.exe'
}
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$Catalog = (Resolve-Path -LiteralPath $Catalog).Path

function Invoke-StartupProbe {
    $lines = & $Executable @args
    if ($LASTEXITCODE -ne 0) { throw "Better-CUI $args exited with $LASTEXITCODE" }
    $lines -join [Environment]::NewLine
}

if ((Invoke-StartupProbe --help) -notmatch 'Better-CUI') { throw 'Missing command help.' }
$check = Invoke-StartupProbe --catalog $Catalog --check
if ($check -notmatch 'required_missing=0\b' -or $check -notmatch 'compiled=6\b.*no submission') {
    throw "Unexpected gradient workflow check. $check"
}

# Use the embedded workflow and an explicit offline catalog.
$png = Join-Path ([IO.Path]::GetTempPath()) ("better-cui-" + [guid]::NewGuid() + ".png")
try {
    $null = Invoke-StartupProbe --catalog $Catalog --render $png
    $data = [IO.File]::ReadAllBytes($png)
    if ($data.Length -lt 24 -or [BitConverter]::ToString($data, 0, 8) -ne '89-50-4E-47-0D-0A-1A-0A') {
        throw 'Invalid PNG snapshot.'
    }
    $width = [Net.IPAddress]::NetworkToHostOrder([BitConverter]::ToInt32($data, 16))
    $height = [Net.IPAddress]::NetworkToHostOrder([BitConverter]::ToInt32($data, 20))
    if ($width -le 0 -or $height -le 0) { throw 'Empty snapshot.' }
    "debug_startup help=ok compiled=6 render=${width}x${height} submitted=0"
} finally {
    if (Test-Path -LiteralPath $png -PathType Leaf) { Remove-Item -LiteralPath $png }
}
