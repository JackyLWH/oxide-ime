#requires -RunAsAdministrator
param(
    [Parameter(Mandatory)]
    [ValidateSet('Install', 'Uninstall')]
    [string]$Action,
    [ValidatePattern('^stage[1-9][0-9]{0,2}$')]
    [string]$Version,
    [string]$Updates = '-'
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
if (-not [Environment]::Is64BitProcess) { throw '輸入法安裝工具需要原生 x64 PowerShell。' }
# 避免安裝程式由 PowerShell 7 啟動時，載入其模組或使用者同名模組。
$env:PSModulePath = Join-Path $PSHOME 'Modules'
Import-Module (Join-Path $PSHOME 'Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1')
Import-Module (Join-Path $PSHOME 'Modules\ScheduledTasks\ScheduledTasks.psd1')
$root = Split-Path -Parent $PSScriptRoot
$programFiles = [Environment]::GetFolderPath('ProgramFiles')
if ($root -ine (Join-Path $programFiles 'OxideIME')) {
    throw '找不到有效的 Oxide IME 安裝目錄。'
}
$scripts = Join-Path $root 'scripts'
. (Join-Path $scripts 'release-info.ps1')
. (Join-Path $scripts 'public-updates.ps1')
$release = Get-ImeRelease $Version
$outputs = $release.Outputs + '\'
$config = Get-ImeUpdateConfig $root $true
$serverKey = 'HKLM:\SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32'
$currentDll = if (Test-Path -LiteralPath $serverKey) { (Get-Item -LiteralPath $serverKey).GetValue('') }
if ($currentDll -and -not $currentDll.StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase)) {
    throw '現有輸入法登錄指向其他目錄。'
}
function Stop-ImeProcesses([switch]$AllSessions) {
    $session = (Get-Process -Id $PID).SessionId
    foreach ($proc in Get-Process -Name 'rust_ime_broker_stage*', 'oxide_ime_broker_stage*', 'OxideIme-LoL-Recovery-stage*' -ErrorAction SilentlyContinue) {
        if (($AllSessions -or $proc.SessionId -eq $session) -and $proc.Path -and
            $proc.Path.StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase) -and -not $proc.HasExited) {
            try {
                $proc.Kill()
                [void]$proc.WaitForExit(2000)
            } catch { if (-not $proc.HasExited) { Write-Warning $_ } }
        }
    }
}

if ($Action -eq 'Uninstall') {
    if ($currentDll) { & (Join-Path $scripts 'unregister.ps1') }
    else { & (Join-Path $scripts 'sandbox-broker.ps1') -Action Disable }
    Remove-ImeUpdateTask $config
    Stop-ImeProcesses -AllSessions
    $logScript = Join-Path $scripts 'diagnostics.ps1'
    if (Test-Path -LiteralPath $logScript -PathType Leaf) {
        try { & $logScript -Action Unregister }
        catch { Write-Warning "無法移除 Oxide IME 事件通道。$($_.Exception.Message)" }
    }
    return
}

$enabled = @($Updates.Split(',') | Where-Object { $_ -ne '-' })
$days = Get-ImeUpdateInterval $config
Set-ImePublicUpdates $config $release.Broker $enabled $days {
    if ($currentDll) { & (Join-Path $scripts 'update-dll.ps1') -Version $Version }
    else { & (Join-Path $scripts 'register.ps1') -Version $Version }
}
Stop-ImeProcesses
