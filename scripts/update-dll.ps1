#requires -RunAsAdministrator
param(
    [ValidatePattern('^(current|stage[1-9][0-9]{0,2})$')]
    [string]$Version
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'x86-registry.ps1')
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease $Version
$Version = $release.Version
$stage = $release.Stage
$outputs = [IO.Path]::GetFullPath($release.Outputs) + [IO.Path]::DirectorySeparatorChar
function Resolve-Release([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "找不到版本檔案：$Path；請先建置或提供該版本。"
    }
    (Resolve-Path -LiteralPath $Path).Path
}
$newDll = Resolve-Release $release.Dll
$newX86 = if ($stage -ge 14) { Resolve-Release $release.DllX86 } else { $null }
$x86Class = 'SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
function Get-X86Path {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry32)
    try { Get-ImeX86Server $base $x86Class } finally { $base.Dispose() }
}
function Set-X86Path([string]$Dll) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry32)
    try { Set-ImeX86Server $base $x86Class $Dll } finally { $base.Dispose() }
}
$oldX86 = Get-X86Path
if ($oldX86 -and -not [IO.Path]::GetFullPath($oldX86).StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase)) {
    throw '目前 32 位元 DLL 不在此專案的 outputs 目錄，停止更新。'
}
$server = 'HKLM:\SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32'
$profile = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\LanguageProfile\0x00000404\{21A75529-20A1-4CF2-B7D8-1BB94267E1C9}'
$trayCategory = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\Category\Category\{25504FB4-7BAB-4BC1-9C69-CF81890F0EF5}\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$uiCategory = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\Category\Category\{49D2F9CF-1F5E-11D7-A6D3-00065B84435C}\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$immersiveCategory = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\Category\Category\{13A016DF-560B-46CD-947A-4C3AF1E0E35D}\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$displayCategory = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\Category\Category\{046B8C80-1647-40F7-9B21-B93B81AABC1B}\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
if (-not (Test-Path -LiteralPath $server) -or -not (Test-Path -LiteralPath $profile)) {
    throw '找不到 Oxide IME 原本的 COM 或 TSF 註冊。'
}
$oldDll = (Get-Item -LiteralPath $server).GetValue('')
if (-not $oldDll -or -not [IO.Path]::GetFullPath($oldDll).StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase)) {
    throw '目前註冊的 DLL 不在此專案的 outputs 目錄，停止更新。'
}
$oldProfile = Get-ItemProperty -LiteralPath $profile -Name IconFile, Description
$oldIcon = $oldProfile.IconFile
$oldDescription = $oldProfile.Description
$oldTray = Test-Path -LiteralPath $trayCategory
$newTray = $stage -ge 3
$oldUi = Test-Path -LiteralPath $uiCategory
$newUi = $stage -ge 5
$oldImmersive = Test-Path -LiteralPath $immersiveCategory
$newImmersive = $stage -ge 7
$oldDisplay = Test-Path -LiteralPath $displayCategory
$newDisplay = $stage -ge 18
# 目前版本支援全部類別，更新或回退時不必依賴其他歷史 DLL。
$capabilityDll = if ($oldTray -ne $newTray -or $oldUi -ne $newUi -or $oldImmersive -ne $newImmersive -or $oldDisplay -ne $newDisplay) {
    Resolve-Release (Get-ImeRelease).Dll
} else { $null }
$oldVersion = if ([IO.Path]::GetFileName($oldDll) -match '^(?:rust|oxide)_ime_(stage[1-9][0-9]{0,2})\.dll$') { $Matches[1] } else { $null }
$oldStage = if ($oldVersion) { [int]$oldVersion.Substring(5) } else { 0 }
$sandboxHelper = Join-Path $PSScriptRoot 'sandbox-broker.ps1'
$sandboxChanged = $false
$trayChanged = $false
$uiChanged = $false
$immersiveChanged = $false
$displayChanged = $false
$x86Changed = $false
$descriptionChanged = $false
function Set-Capability([bool]$Enabled, [string]$Name, [string]$Dll) {
    $argsList = @('/s', '/n')
    if (-not $Enabled) { $argsList += '/u' }
    $argsList += "/i:$Name"
    $argsList += ('"{0}"' -f $Dll)
    $process = Start-Process -FilePath "$env:WINDIR\System32\regsvr32.exe" -ArgumentList $argsList -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "更新 $Name 類別失敗；regsvr32 結束碼：$($process.ExitCode)。" }
}
try {
    if ($stage -ge 20) {
        & $sandboxHelper -Action Enable -Version $Version
        $sandboxChanged = $true
    } elseif ($oldStage -ge 20) {
        & $sandboxHelper -Action Disable
        $sandboxChanged = $true
    }
    if ($oldTray -ne $newTray) {
        Set-Capability $newTray 'tray' $capabilityDll
        $trayChanged = $true
    }
    if ($oldUi -ne $newUi) {
        Set-Capability $newUi 'uielement' $capabilityDll
        $uiChanged = $true
    }
    if ($oldImmersive -ne $newImmersive) {
        Set-Capability $newImmersive 'immersive' $capabilityDll
        $immersiveChanged = $true
    }
    if ($oldDisplay -ne $newDisplay) {
        Set-Capability $newDisplay 'displayattribute' $capabilityDll
        $displayChanged = $true
    }
    Set-Item -LiteralPath $server -Value $newDll
    Set-ItemProperty -LiteralPath $profile -Name IconFile -Value $newDll
    if ($oldDescription -cne $release.Name) {
        Set-ItemProperty -LiteralPath $profile -Name Description -Value $release.Name
        $descriptionChanged = $true
    }
    if ($oldX86 -ne $newX86) {
        # 寫入失敗時亦須回復可能已部分更新的 32 位元登錄。
        $x86Changed = $true
        Set-X86Path $newX86
    }
} catch {
    $failure = $_
    $rollbackErrors = [Collections.Generic.List[string]]::new()
    if ($x86Changed) {
        try { Set-X86Path $oldX86 } catch { $rollbackErrors.Add("32 位元：$($_.Exception.Message)") }
    }
    try { Set-Item -LiteralPath $server -Value $oldDll } catch { $rollbackErrors.Add("64 位元：$($_.Exception.Message)") }
    try { Set-ItemProperty -LiteralPath $profile -Name IconFile -Value $oldIcon } catch { $rollbackErrors.Add("圖標：$($_.Exception.Message)") }
    if ($descriptionChanged) {
        try { Set-ItemProperty -LiteralPath $profile -Name Description -Value $oldDescription } catch { $rollbackErrors.Add("名稱：$($_.Exception.Message)") }
    }
    if ($displayChanged) {
        try { Set-Capability $oldDisplay 'displayattribute' $capabilityDll } catch { $rollbackErrors.Add("組字底線：$($_.Exception.Message)") }
    }
    if ($immersiveChanged) {
        try { Set-Capability $oldImmersive 'immersive' $capabilityDll } catch { $rollbackErrors.Add("沉浸式：$($_.Exception.Message)") }
    }
    if ($uiChanged) {
        try { Set-Capability $oldUi 'uielement' $capabilityDll } catch { $rollbackErrors.Add("候選介面：$($_.Exception.Message)") }
    }
    if ($trayChanged) {
        try { Set-Capability $oldTray 'tray' $capabilityDll } catch { $rollbackErrors.Add("系統匣：$($_.Exception.Message)") }
    }
    if ($sandboxChanged) {
        try {
            if ($oldStage -ge 20) { & $sandboxHelper -Action Enable -Version $oldVersion }
            else { & $sandboxHelper -Action Disable }
        } catch { $rollbackErrors.Add("沙盒字庫服務：$($_.Exception.Message)") }
    }
    if ($rollbackErrors.Count) {
        throw "更新失敗：$($failure.Exception.Message)；部分設定未能回復：$($rollbackErrors -join '；')"
    }
    throw $failure
}
$userClass = 'HKCU:\Software\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$userServer = Join-Path $userClass 'InprocServer32'
if (Test-Path -LiteralPath $userServer) {
    $userDll = (Get-Item -LiteralPath $userServer).GetValue('')
    if ($userDll -eq $newDll -or $userDll -eq $oldDll) {
        Remove-Item -LiteralPath $userClass -Recurse -Force
        Write-Host '已移除指向舊版或新版的使用者層級覆寫。'
    } else {
        Write-Warning '使用者層級另有不同的 COM 設定，未自動移除。'
    }
}
Write-Host "已更新 $($release.Name) DLL：$newDll"
if ($newX86) { Write-Host "已更新 32 位元 DLL：$newX86" }
$logScript = Join-Path $PSScriptRoot 'diagnostics.ps1'
if ($stage -ge 36 -and (Test-Path -LiteralPath $logScript -PathType Leaf)) {
    try { & $logScript -Action Register -Dll $newDll }
    catch { Write-Warning "輸入法已更新，但事件通道未能註冊。$($_.Exception.Message)" }
}
Write-Host '請重新開啟要測試的程式；已開啟的程式可能仍載入舊版。'
