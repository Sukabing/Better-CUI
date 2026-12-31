# 在回环地址验证 HTTPS 和 WSS。证书仅在测试进程内信任，不导入系统证书库。
#Requires -Version 7.0
using namespace System.Security.Cryptography
using namespace System.Security.Cryptography.X509Certificates
$ErrorActionPreference = 'Stop'
$previous = $env:BETTER_CUI_TEST_TLS
$stage = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("better-cui-tls-" + [guid]::NewGuid()))
$rootKey = [RSA]::Create(2048)
$leafKey = [RSA]::Create(2048)
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $start = [DateTimeOffset]::UtcNow.AddMinutes(-5)
    $hash = [HashAlgorithmName]::SHA256
    $padding = [RSASignaturePadding]::Pkcs1
    $ca = [CertificateRequest]::new('CN=Better-CUI temporary test CA', $rootKey, $hash, $padding)
    $ca.CertificateExtensions.Add([X509BasicConstraintsExtension]::new($true, $false, 0, $true))
    $ca.CertificateExtensions.Add([X509KeyUsageExtension]::new([X509KeyUsageFlags]::KeyCertSign, $true))
    $root = $ca.CreateSelfSigned($start, $start.AddHours(2))
    $request = [CertificateRequest]::new('CN=localhost', $leafKey, $hash, $padding)
    $san = [SubjectAlternativeNameBuilder]::new()
    $san.AddIpAddress([Net.IPAddress]::Loopback)
    $request.CertificateExtensions.Add($san.Build())
    $request.CertificateExtensions.Add([X509BasicConstraintsExtension]::new($false, $false, 0, $true))
    $leaf = $request.Create($root, $start, $start.AddHours(1), [byte[]]@(1, 2, 3))
    $server = [RSACertificateExtensions]::CopyWithPrivateKey($leaf, $leafKey)
    [IO.File]::WriteAllBytes((Join-Path $stage.FullName 'server.pfx'), $server.Export([X509ContentType]::Pfx, 'test'))
    [IO.File]::WriteAllBytes((Join-Path $stage.FullName 'root.der'), $root.RawData)
    $env:BETTER_CUI_TEST_TLS = $stage.FullName
    cargo test --locked backend::transport::tests::loopback_tls -- --ignored --exact
    if ($LASTEXITCODE) { throw 'HTTPS/WSS test failed' }
} finally {
    Pop-Location
    $env:BETTER_CUI_TEST_TLS = $previous
    foreach ($item in @($server, $leaf, $root, $leafKey, $rootKey)) {
        if ($item) { $item.Dispose() }
    }
    foreach ($name in 'server.pfx', 'root.der') {
        $file = Join-Path $stage.FullName $name
        if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file }
    }
    [IO.Directory]::Delete($stage.FullName, $false)
}
