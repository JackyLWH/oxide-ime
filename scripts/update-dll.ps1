#requires -RunAsAdministrator
param(
    [ValidateSet('stage8', 'stage7', 'stage6', 'stage5', 'stage4', 'stage3', 'stage2', 'current')]
    [string]$Version = 'stage8'
)
$ErrorActionPreference = 'Stop'
$project = Split-Path $PSScriptRoot -Parent
$outputs = [IO.Path]::GetFullPath((Join-Path $project 'outputs')) + [IO.Path]::DirectorySeparatorChar
$filename = switch ($Version) {
    'current' { 'rust_ime_current.dll' }
    'stage2' { 'rust_ime_stage2.dll' }
    'stage3' { 'rust_ime_stage3.dll' }
    'stage4' { 'rust_ime_stage4.dll' }
    'stage5' { 'rust_ime_stage5.dll' }
    'stage6' { 'rust_ime_stage6.dll' }
    'stage7' { 'rust_ime_stage7.dll' }
    'stage8' { 'rust_ime_stage8.dll' }
}
$newDll = (Resolve-Path -LiteralPath (Join-Path $outputs $filename)).Path
$server = 'HKLM:\SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32'
$profile = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\LanguageProfile\0x00000404\{21A75529-20A1-4CF2-B7D8-1BB94267E1C9}'
$trayCategory = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\Category\Category\{25504FB4-7BAB-4BC1-9C69-CF81890F0EF5}\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$uiCategory = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\Category\Category\{49D2F9CF-1F5E-11D7-A6D3-00065B84435C}\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$immersiveCategory = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\Category\Category\{13A016DF-560B-46CD-947A-4C3AF1E0E35D}\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
if (-not (Test-Path -LiteralPath $server) -or -not (Test-Path -LiteralPath $profile)) {
    throw '找不到 rust-ime 原本的 COM 或 TSF 註冊。'
}
$oldDll = (Get-Item -LiteralPath $server).GetValue('')
if (-not $oldDll -or -not [IO.Path]::GetFullPath($oldDll).StartsWith($outputs, [StringComparison]::OrdinalIgnoreCase)) {
    throw '目前註冊的 DLL 不在此專案的 outputs 目錄，停止更新。'
}
$oldIcon = (Get-ItemProperty -LiteralPath $profile -Name IconFile).IconFile
$oldTray = Test-Path -LiteralPath $trayCategory
$newTray = $Version -in @('stage3', 'stage4', 'stage5', 'stage6', 'stage7', 'stage8')
$oldUi = Test-Path -LiteralPath $uiCategory
$newUi = $Version -in @('stage5', 'stage6', 'stage7', 'stage8')
$oldImmersive = Test-Path -LiteralPath $immersiveCategory
$newImmersive = $Version -in @('stage7', 'stage8')
$trayDll = if ($newTray) { $newDll } else { $oldDll }
$uiDll = if ($oldUi -ne $newUi) { (Resolve-Path -LiteralPath (Join-Path $outputs 'rust_ime_stage6.dll')).Path } else { $null }
$immersiveDll = if ($oldImmersive -ne $newImmersive) { (Resolve-Path -LiteralPath (Join-Path $outputs 'rust_ime_stage7.dll')).Path } else { $null }
$trayChanged = $false
$uiChanged = $false
$immersiveChanged = $false
function Set-Capability([bool]$Enabled, [string]$Name, [string]$Dll) {
    $argsList = @('/s', '/n')
    if (-not $Enabled) { $argsList += '/u' }
    $argsList += "/i:$Name"
    $argsList += ('"{0}"' -f $Dll)
    $process = Start-Process -FilePath "$env:WINDIR\System32\regsvr32.exe" -ArgumentList $argsList -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "更新 $Name 類別失敗；regsvr32 結束碼：$($process.ExitCode)。" }
}
try {
    if ($oldTray -ne $newTray) {
        Set-Capability $newTray 'tray' $trayDll
        $trayChanged = $true
    }
    if ($oldUi -ne $newUi) {
        Set-Capability $newUi 'uielement' $uiDll
        $uiChanged = $true
    }
    if ($oldImmersive -ne $newImmersive) {
        Set-Capability $newImmersive 'immersive' $immersiveDll
        $immersiveChanged = $true
    }
    Set-Item -LiteralPath $server -Value $newDll
    Set-ItemProperty -LiteralPath $profile -Name IconFile -Value $newDll
} catch {
    Set-Item -LiteralPath $server -Value $oldDll
    Set-ItemProperty -LiteralPath $profile -Name IconFile -Value $oldIcon
    if ($immersiveChanged) { Set-Capability $oldImmersive 'immersive' $immersiveDll }
    if ($uiChanged) { Set-Capability $oldUi 'uielement' $uiDll }
    if ($trayChanged) { Set-Capability $oldTray 'tray' $trayDll }
    throw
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
Write-Host "已更新 rust-ime DLL：$newDll"
Write-Host '請重新開啟要測試的程式；已開啟的程式可能仍載入舊版。'
