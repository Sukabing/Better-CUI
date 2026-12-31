# 构建 Windows x64 视频版。仅在本次子进程中设置 PATH，不写注册表或用户配置。
# 显式传入 -FetchNasm 时临时下载并校验固定版本，其余情况使用已安装的 NASM。
[CmdletBinding()]
param([switch]$Metrics, [switch]$FetchNasm)
$ErrorActionPreference = 'Stop'
$oldPath = $env:PATH
$stage = $null
Push-Location (Join-Path $PSScriptRoot '..')
try {
    if ($env:OS -ne 'Windows_NT' -or [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
        throw 'This helper targets Windows x64.'
    }
    if (Test-Path Env:OPENH264_NO_ASM) { throw 'Remove OPENH264_NO_ASM before using this helper.' }
    if ($FetchNasm) {
        # 临时目录使用随机名称。下载摘要见 Scoop 主仓库 nasm 3.02 的 64 位清单。
        $stage = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("Better-CUI-nasm-" + [guid]::NewGuid()))
        $archive = Join-Path $stage.FullName 'tool.zip'
        $exe = Join-Path $stage.FullName 'nasm.exe'
        Invoke-WebRequest -Uri 'https://www.nasm.us/pub/nasm/releasebuilds/3.02/win64/nasm-3.02-win64.zip' -OutFile $archive -TimeoutSec 90
        if ((Get-FileHash -LiteralPath $archive).Hash -ne '161D0BFAFF53C2F9E9F3E69FD0672323EBABAFD1268976A5CEC11BE92A19AEE7') {
            throw 'Unexpected NASM archive.'
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        try {
            [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry('nasm-3.02/nasm.exe'), $exe)
        } finally { $zip.Dispose() }
        $env:PATH = $stage.FullName + ';' + $oldPath
    }
    $nasm = Get-Command nasm.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1
    & $nasm.Source -v
    if ($LASTEXITCODE) { throw 'NASM failed.' }

    # openh264-sys2 的构建脚本在找不到汇编器时会继续生成无汇编版本。
    # 先从 Cargo 的实际输出确定依赖目录。旧缓存缺少汇编对象时只刷新该依赖。
    $flags = @('build','--release','--locked','--message-format=json-render-diagnostics')
    if ($Metrics) { $flags += @('--features','metrics') }
    foreach ($attempt in 1,2) {
        $out = $null
        & cargo @flags | ForEach-Object {
            $message = $_ | ConvertFrom-Json
            if ($message.reason -eq 'build-script-executed' -and $message.package_id -match 'openh264-sys2[@# ]') {
                $out = $message.out_dir
            }
        }
        if ($LASTEXITCODE -or !$out) { throw 'Could not identify the OpenH264 build.' }
        # 旧版 Cargo 使用 build/<包名>-<哈希>/output，新布局使用
        # build/<包名>/<哈希>/run/stdout。找不到日志时不能假定汇编已启用。
        $package = Split-Path -Parent ([IO.Path]::GetFullPath($out))
        $log = Join-Path $package 'run\stdout'
        if (!(Test-Path -LiteralPath $log -PathType Leaf)) { $log = Join-Path $package 'output' }
        if (!(Test-Path -LiteralPath $log -PathType Leaf)) {
            throw 'Could not verify the OpenH264 build log. No files removed.'
        }
        if ((Test-Path -LiteralPath (Join-Path $out 'dct.o')) -and
            (Test-Path -LiteralPath (Join-Path $out 'intra_pred.o')) -and
            !(Select-String -LiteralPath $log -Quiet -Pattern 'not using any assembly|NASM compilation disabled')) {
            Write-Output 'OpenH264 CPU assembly enabled.'
            break
        }
        if ($attempt -eq 2) { throw 'OpenH264 fell back to scalar decoding.' }
        # Cargo 允许把依赖和中间文件放在单独的 build-dir。先确认两个
        # 输出根目录来自当前工作区，再核对实际的 OpenH264 构建脚本目录。
        $metadata = & cargo metadata --format-version 1 --locked --offline --no-deps | ConvertFrom-Json
        if ($LASTEXITCODE -or !$metadata.build_directory -or !$metadata.target_directory -or
            [IO.Path]::GetFullPath($metadata.workspace_root) -ne $PWD.Path) {
            throw 'Could not verify Cargo workspace. No files removed.'
        }
        $buildRoot = [IO.Path]::GetFullPath($metadata.build_directory)
        $targetRoot = [IO.Path]::GetFullPath($metadata.target_directory)
        $dependencies = Join-Path $buildRoot 'release\build'
        $parent = Split-Path -Parent $package
        $leaf = Split-Path -Leaf $package
        $oldLayout = $parent -eq $dependencies -and $leaf -match '^openh264-sys2-[a-f0-9]+$'
        $newLayout = $parent -eq (Join-Path $dependencies 'openh264-sys2') -and $leaf -match '^[a-f0-9]+$'
        if (!($oldLayout -or $newLayout) -or (Split-Path -Leaf $out) -ne 'out') {
            throw 'Unrecognized build cache. No files removed.'
        }
        foreach ($root in @($buildRoot, $targetRoot) | Select-Object -Unique) {
            $release = Join-Path $root 'release'
            if ($root -eq [IO.Path]::GetPathRoot($root) -or
                (Get-Item -LiteralPath $root,$release | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint }) -or
                (Get-ChildItem -LiteralPath $release -Force -Recurse -Attributes ReparsePoint)) {
                throw 'Unexpected cache location. No files removed.'
            }
        }
        & cargo clean -p openh264-sys2 --release --locked
        if ($LASTEXITCODE) { throw 'Could not refresh the local OpenH264 cache.' }
    }
} finally {
    $env:PATH = $oldPath
    Pop-Location
    # 只清除本轮创建的两个文件，不递归删除用户目录。
    if ($stage) {
        foreach ($name in 'nasm.exe','tool.zip') {
            $item = Join-Path $stage.FullName $name
            if (Test-Path -LiteralPath $item -PathType Leaf) { Remove-Item -LiteralPath $item }
        }
        [IO.Directory]::Delete($stage.FullName, $false)
    }
}
