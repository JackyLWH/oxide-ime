#requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'x86-registry.ps1')
$server = 'HKLM:\SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32'
if (-not (Test-Path -LiteralPath $server)) { throw '找不到 Oxide IME 的 COM 註冊。' }
$dll = (Get-Item -LiteralPath $server).GetValue('')
$outputs = [IO.Path]::GetFullPath((Join-Path (Split-Path $PSScriptRoot -Parent) 'outputs')) + [IO.Path]::DirectorySeparatorChar
if (-not $dll -or -not [IO.Path]::GetFullPath($dll).StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase)) {
    throw '已註冊的 DLL 不在此專案的 outputs 目錄，停止解除註冊。'
}
if (-not (Test-Path -LiteralPath $dll -PathType Leaf)) {
    throw "找不到註冊時使用的 DLL：$dll。"
}
$x86Class = 'SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry32)
try {
    $dllX86 = Get-ImeX86Server $base $x86Class
    if ($dllX86 -and -not [IO.Path]::GetFullPath($dllX86).StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase)) {
        throw '已註冊的 32 位元 DLL 不在此專案的 outputs 目錄，停止解除註冊。'
    }
    if ($dllX86) { Set-ImeX86Server $base $x86Class $null }
    try {
        $process = Start-Process -FilePath "$env:WINDIR\System32\regsvr32.exe" -ArgumentList @('/s', '/u', ('"{0}"' -f $dll)) -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "解除註冊失敗；regsvr32 結束碼：$($process.ExitCode)。" }
    } catch {
        if ($dllX86) { Set-ImeX86Server $base $x86Class $dllX86 }
        throw
    }
} finally {
    $base.Dispose()
}
$userClass = 'HKCU:\Software\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$userServer = Join-Path $userClass 'InprocServer32'
if (Test-Path -LiteralPath $userServer) {
    $userDll = (Get-Item -LiteralPath $userServer).GetValue('')
    $projectRelease = Join-Path $outputs 'rust_ime_current.dll'
    if ($userDll -eq $dll -or $userDll -eq $projectRelease) {
        Remove-Item -LiteralPath $userClass -Recurse -Force
    } else {
        Write-Warning '使用者層級另有不同的 COM 設定，未自動移除。'
    }
}
try { & (Join-Path $PSScriptRoot 'sandbox-broker.ps1') -Action Disable }
catch { throw "輸入法已解除註冊，但沙盒服務未能停用：$($_.Exception.Message)" }
$updateScript = Join-Path $PSScriptRoot 'public-updates.ps1'
$root = Split-Path $PSScriptRoot -Parent
if ((Test-Path -LiteralPath $updateScript -PathType Leaf) -and
    -not (Test-Path -LiteralPath (Join-Path $root 'data\update-policy.txt') -PathType Leaf)) {
    . (Join-Path $PSScriptRoot 'release-info.ps1')
    . $updateScript
    Remove-ImeUpdateTask (Get-ImeUpdateConfig $root $false)
}
Write-Host '解除註冊成功；關閉使用過輸入法的應用程式後，Windows 才會釋放 DLL。'
