#requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
$dll = Join-Path (Split-Path $PSScriptRoot -Parent) 'outputs\rust_ime.dll'
if (-not (Test-Path -LiteralPath $dll -PathType Leaf)) {
    throw "找不到 $dll；請先依 README 建置並複製 DLL。"
}
& "$env:WINDIR\System32\regsvr32.exe" $dll
if ($LASTEXITCODE -ne 0) { throw "註冊失敗；regsvr32 結束碼：$LASTEXITCODE。" }
Write-Host '註冊成功。請依 README 在 Windows 新增並選用輸入法。'
