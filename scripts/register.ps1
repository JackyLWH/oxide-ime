#requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
$dll = Join-Path (Split-Path $PSScriptRoot -Parent) 'outputs\rust_ime_stage11.dll'
if (-not (Test-Path -LiteralPath $dll -PathType Leaf)) {
    throw "找不到 $dll；請先依 README 建置並複製 DLL。"
}
$process = Start-Process -FilePath "$env:WINDIR\System32\regsvr32.exe" -ArgumentList ('"{0}"' -f $dll) -Wait -PassThru
if ($process.ExitCode -ne 0) { throw "註冊失敗；regsvr32 結束碼：$($process.ExitCode)。" }
Write-Host '註冊成功。請依 README 在 Windows 新增並選用輸入法。'
