#requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
$dll = Join-Path (Split-Path $PSScriptRoot -Parent) 'outputs\rust_ime.dll'
if (-not (Test-Path -LiteralPath $dll -PathType Leaf)) {
    throw "找不到註冊時使用的 DLL：$dll。"
}
& "$env:WINDIR\System32\regsvr32.exe" /u $dll
if ($LASTEXITCODE -ne 0) { throw "解除註冊失敗；regsvr32 結束碼：$LASTEXITCODE。" }
Write-Host '解除註冊成功；關閉使用過輸入法的應用程式後，Windows 才會釋放 DLL。'
