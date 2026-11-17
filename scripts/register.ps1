#requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'x86-registry.ps1')
$outputs = Join-Path (Split-Path $PSScriptRoot -Parent) 'outputs'
$dll = Join-Path $outputs 'rust_ime_stage20.dll'
$dllX86 = Join-Path $outputs 'rust_ime_stage20_x86.dll'
foreach ($file in @($dll, $dllX86)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
        throw "找不到 $file；請先依 README 建置並複製兩個 DLL。"
    }
}
$dllX86 = (Resolve-Path -LiteralPath $dllX86).Path
$classPath = 'SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry32)
try {
    if (Get-ImeX86Server $base $classPath) { throw '已有 32 位元 COM 登錄；請先解除註冊或使用更新腳本。' }
    & (Join-Path $PSScriptRoot 'sandbox-broker.ps1') -Action Enable -Version stage20
    try {
        $process = Start-Process -FilePath "$env:WINDIR\System32\regsvr32.exe" -ArgumentList @('/s', ('"{0}"' -f $dll)) -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "註冊失敗；regsvr32 結束碼：$($process.ExitCode)。" }
        try {
            Set-ImeX86Server $base $classPath $dllX86
        } catch {
            $failure = $_
            $cleanupError = $null
            try { Set-ImeX86Server $base $classPath $null } catch { $cleanupError = $_.Exception.Message }
            $rollback = Start-Process -FilePath "$env:WINDIR\System32\regsvr32.exe" -ArgumentList @('/s', '/u', ('"{0}"' -f $dll)) -Wait -PassThru
            if ($rollback.ExitCode -ne 0 -or $cleanupError) {
                throw "32 位元註冊失敗：$($failure.Exception.Message)；回復狀態：64 位元結束碼 $($rollback.ExitCode)，32 位元 $cleanupError。"
            }
            throw $failure
        }
    } catch {
        $failure = $_
        try { & (Join-Path $PSScriptRoot 'sandbox-broker.ps1') -Action Disable }
        catch {
            throw "註冊失敗：$($failure.Exception.Message)；停用沙盒服務失敗：$($_.Exception.Message)"
        }
        throw $failure
    }
} finally {
    $base.Dispose()
}
Write-Host '註冊成功。請依 README 在 Windows 新增並選用輸入法。'
