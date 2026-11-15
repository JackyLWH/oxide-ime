#requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
$server = 'HKLM:\SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32'
if (-not (Test-Path -LiteralPath $server)) { throw '找不到 rust-ime 的 COM 註冊。' }
$dll = (Get-Item -LiteralPath $server).GetValue('')
$outputs = [IO.Path]::GetFullPath((Join-Path (Split-Path $PSScriptRoot -Parent) 'outputs')) + [IO.Path]::DirectorySeparatorChar
if (-not $dll -or -not [IO.Path]::GetFullPath($dll).StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase)) {
    throw '已註冊的 DLL 不在此專案的 outputs 目錄，停止解除註冊。'
}
if (-not (Test-Path -LiteralPath $dll -PathType Leaf)) {
    throw "找不到註冊時使用的 DLL：$dll。"
}
$process = Start-Process -FilePath "$env:WINDIR\System32\regsvr32.exe" -ArgumentList @('/u', ('"{0}"' -f $dll)) -Wait -PassThru
if ($process.ExitCode -ne 0) { throw "解除註冊失敗；regsvr32 結束碼：$($process.ExitCode)。" }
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
Write-Host '解除註冊成功；關閉使用過輸入法的應用程式後，Windows 才會釋放 DLL。'
