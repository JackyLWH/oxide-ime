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
if ($root -ine (Join-Path $programFiles 'Rust IME')) { throw '安裝目錄必須位於 Program Files。' }
$scripts = Join-Path $root 'scripts'
. (Join-Path $scripts 'release-info.ps1')
$release = Get-ImeRelease $Version
$outputs = $release.Outputs + '\'
$taskName = 'RustImePublicData'
$policyPath = Join-Path $root 'data\update-policy.txt'
$cache = Join-Path $root 'public-updates'
$serverKey = 'HKLM:\SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32'
$currentDll = if (Test-Path -LiteralPath $serverKey) { (Get-Item -LiteralPath $serverKey).GetValue('') }
if ($currentDll -and -not $currentDll.StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase)) {
    throw '現有 Rust IME 並非由此安裝程式安裝。'
}
$oldTask = Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
if ($oldTask -and (
        @($oldTask.Actions).Count -ne 1 -or
        -not $oldTask.Actions[0].Execute -or
        -not $oldTask.Actions[0].Execute.StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase) -or
        $oldTask.Actions[0].Arguments -ne '--update-public')) {
    throw '已存在其他同名排程。'
}
function Stop-ImeBroker([switch]$AllSessions) {
    $session = (Get-Process -Id $PID).SessionId
    foreach ($proc in Get-Process -Name 'rust_ime_broker_stage*' -ErrorAction SilentlyContinue) {
        if (($AllSessions -or $proc.SessionId -eq $session) -and $proc.Path -and
            $proc.Path.StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase) -and -not $proc.HasExited) {
            try {
                $proc.Kill()
                [void]$proc.WaitForExit(2000)
            } catch { if (-not $proc.HasExited) { Write-Warning $_ } }
        }
    }
}
function Set-CacheAcl {
    $acl = Get-Acl -LiteralPath $cache
    $inherit = [Security.AccessControl.InheritanceFlags]'ContainerInherit, ObjectInherit'
    foreach ($sid in @('S-1-5-19', 'S-1-15-2-1', 'S-1-15-2-2')) {
        $rights = if ($sid -eq 'S-1-5-19') { 'Modify' } else { 'ReadAndExecute' }
        $rule = [Security.AccessControl.FileSystemAccessRule]::new(
            [Security.Principal.SecurityIdentifier]::new($sid),
            [Security.AccessControl.FileSystemRights]$rights, $inherit,
            [Security.AccessControl.PropagationFlags]::None,
            [Security.AccessControl.AccessControlType]::Allow)
        $acl.SetAccessRule($rule)
    }
    Set-Acl -LiteralPath $cache -AclObject $acl
}
function Remove-UpdateTask {
    if (Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue) {
        Stop-ScheduledTask -TaskName $taskName -TaskPath '\'
        Unregister-ScheduledTask -TaskName $taskName -TaskPath '\' -Confirm:$false
    }
}

if ($Action -eq 'Uninstall') {
    if ($currentDll) { & (Join-Path $scripts 'unregister.ps1') }
    else { & (Join-Path $scripts 'sandbox-broker.ps1') -Action Disable }
    Remove-UpdateTask
    Stop-ImeBroker -AllSessions
    $logScript = Join-Path $scripts 'diagnostics.ps1'
    if (Test-Path -LiteralPath $logScript -PathType Leaf) {
        try { & $logScript -Action Unregister }
        catch { Write-Warning "無法移除 Rust IME 事件通道。$($_.Exception.Message)" }
    }
    return
}

$enabled = if ($Updates -ne '-') { $Updates.Split(',') }
if ($enabled | Where-Object { $_ -cnotin @('opencc', 'jyutping', 'ranking', 'cangjie') }) {
    throw '公用資料更新選項無效。'
}
$oldXml = if ($oldTask) { Export-ScheduledTask -TaskName $taskName -TaskPath '\' }
$oldPolicy = if (Test-Path -LiteralPath $policyPath -PathType Leaf) { [IO.File]::ReadAllText($policyPath) }
try {
    if ($oldTask) { Remove-UpdateTask }
    [IO.File]::WriteAllText($policyPath, ($enabled -join [char]10), [Text.Encoding]::ASCII)
    if ($enabled) {
        Set-CacheAcl
        $command = New-ScheduledTaskAction -Execute $release.Broker -Argument '--update-public'
        $trigger = New-ScheduledTaskTrigger -Weekly -DaysOfWeek Sunday -At ([datetime]::Today.AddHours(4))
        $principal = New-ScheduledTaskPrincipal -UserId 'S-1-5-19' -LogonType ServiceAccount
        $settingsArgs = @{
            MultipleInstances = 'IgnoreNew'
            StartWhenAvailable = $true
            AllowStartIfOnBatteries = $true
            DontStopIfGoingOnBatteries = $true
            ExecutionTimeLimit = (New-TimeSpan -Minutes 15)
        }
        $settings = New-ScheduledTaskSettingsSet @settingsArgs
        $taskArgs = @{
            TaskName = $taskName; TaskPath = '\'; Action = $command; Trigger = $trigger
            Principal = $principal; Settings = $settings; Description = '每週更新 Rust IME 的公用資料'
            Force = $true
        }
        Register-ScheduledTask @taskArgs | Out-Null
    }
    if ($currentDll) { & (Join-Path $scripts 'update-dll.ps1') -Version $Version }
    else { & (Join-Path $scripts 'register.ps1') }
} catch {
    $failure = $_
    Remove-UpdateTask
    if ($null -ne $oldPolicy) { [IO.File]::WriteAllText($policyPath, $oldPolicy, [Text.Encoding]::ASCII) }
    else { Remove-Item -LiteralPath $policyPath -ErrorAction SilentlyContinue }
    if ($oldXml) { Register-ScheduledTask -TaskName $taskName -TaskPath '\' -Xml $oldXml -Force | Out-Null }
    throw $failure
}
Stop-ImeBroker
