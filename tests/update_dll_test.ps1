$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
. (Join-Path $root 'scripts\release-info.ps1')
$release = Get-ImeRelease
$fixture = Join-Path $root 'work\update-fixture'
New-Item -ItemType Directory -Force -Path (Join-Path $fixture 'outputs'), (Join-Path $fixture 'scripts') | Out-Null
foreach ($name in @('oxide_ime_stage99.dll', 'oxide_ime_stage99_x86.dll')) {
    $path = Join-Path $fixture "outputs\$name"
    if (Test-Path -LiteralPath $path) { Microsoft.PowerShell.Management\Remove-Item -LiteralPath $path -Force }
}
Set-Content -LiteralPath (Join-Path $fixture 'outputs\rust_ime_current.dll') -Value 'test' -Encoding utf8
foreach ($stage in 2..$release.Stage) {
    $version = Get-ImeRelease "stage$stage"
    Set-Content -LiteralPath (Join-Path $fixture "outputs\$([IO.Path]::GetFileName($version.Dll))") -Value 'test' -Encoding utf8
    if ($stage -ge 14) {
        Set-Content -LiteralPath (Join-Path $fixture "outputs\$([IO.Path]::GetFileName($version.DllX86))") -Value 'test' -Encoding utf8
    }
}
$global:fakeOld = Join-Path $fixture 'outputs\rust_ime_stage2.dll'
$global:fakeNew = Join-Path $fixture "outputs\$([IO.Path]::GetFileName($release.Dll))"
$global:fakeNewX86 = Join-Path $fixture "outputs\$([IO.Path]::GetFileName($release.DllX86))"
$global:fakeSandbox = $null
$global:failSandbox = $false
$global:fakeX86 = $null
$global:x86FailuresRemaining = 0
$global:fakeStage7 = Join-Path $fixture 'outputs\rust_ime_stage7.dll'
$global:fakePrevious = Join-Path $fixture 'outputs\rust_ime_stage6.dll'
$global:fakeServer = $global:fakeOld
$global:fakeIcon = $global:fakeOld
$global:fakeDescription = (Get-ImeRelease stage41).Name
$global:failIconOnce = $false
$global:failTrayOnce = $false
$global:failUiOnce = $false
$global:failImmersiveOnce = $false
$global:failDisplayOnce = $false
$global:fakeTrayExists = $false
$global:fakeUiExists = $false
$global:fakeImmersiveExists = $false
$global:fakeDisplayExists = $false
$global:fakeUserExists = $true
$global:fakeUserDll = $global:fakeOld
$global:trayChanges = 0
$global:rejectLegacyHelpers = $false

function Test-Path {
    param($LiteralPath, $PathType)
    if ($LiteralPath -like 'HKLM:*' -and $LiteralPath -like '*25504FB4-7BAB-4BC1-9C69-CF81890F0EF5*') { return $global:fakeTrayExists }
    if ($LiteralPath -like 'HKLM:*' -and $LiteralPath -like '*49D2F9CF-1F5E-11D7-A6D3-00065B84435C*') { return $global:fakeUiExists }
    if ($LiteralPath -like 'HKLM:*' -and $LiteralPath -like '*13A016DF-560B-46CD-947A-4C3AF1E0E35D*') { return $global:fakeImmersiveExists }
    if ($LiteralPath -like 'HKLM:*' -and $LiteralPath -like '*046B8C80-1647-40F7-9B21-B93B81AABC1B*') { return $global:fakeDisplayExists }
    if ($LiteralPath -like 'HKLM:*') { return $true }
    if ($LiteralPath -like 'HKCU:*') { return $global:fakeUserExists }
    Microsoft.PowerShell.Management\Test-Path -LiteralPath $LiteralPath
}
function Get-Item {
    param($LiteralPath)
    if ($LiteralPath -like 'HKLM:*' -or $LiteralPath -like 'HKCU:*') {
        $item = [pscustomobject]@{}
        $value = if ($LiteralPath -like 'HKCU:*') { { param($name) $global:fakeUserDll } } else { { param($name) $global:fakeServer } }
        $item | Add-Member -MemberType ScriptMethod -Name GetValue -Value $value
        return $item
    }
    Microsoft.PowerShell.Management\Get-Item -LiteralPath $LiteralPath
}
function Resolve-Path {
    param($LiteralPath)
    if ($global:rejectLegacyHelpers -and (Split-Path -Leaf $LiteralPath) -in @('rust_ime_stage6.dll', 'rust_ime_stage7.dll')) {
        throw '全新安裝不應依賴舊 DLL。'
    }
    Microsoft.PowerShell.Management\Resolve-Path -LiteralPath $LiteralPath
}
function Get-ItemProperty {
    param($LiteralPath, $Name)
    [pscustomobject]@{ IconFile = $global:fakeIcon; Description = $global:fakeDescription }
}
function Set-Item {
    param($LiteralPath, $Value)
    $global:fakeServer = $Value
}
function Set-ItemProperty {
    param($LiteralPath, $Name, $Value)
    if ($Name -eq 'Description') { $global:fakeDescription = $Value; return }
    if ($global:failIconOnce) { $global:failIconOnce = $false; throw 'simulated write failure' }
    $global:fakeIcon = $Value
}
function Start-Process {
    param($FilePath, $ArgumentList, [switch]$Wait, [switch]$PassThru)
    if ($ArgumentList[-1] -ne ('"{0}"' -f $global:fakeNew)) { throw '更新類別時未使用目前版本的 DLL。' }
    if ($ArgumentList -contains '/i:uielement') {
        if ($global:failUiOnce) { $global:failUiOnce = $false; return [pscustomobject]@{ ExitCode = 1 } }
        $global:fakeUiExists = $ArgumentList -notcontains '/u'
    } elseif ($ArgumentList -contains '/i:immersive') {
        if ($global:failImmersiveOnce) { $global:failImmersiveOnce = $false; return [pscustomobject]@{ ExitCode = 1 } }
        $global:fakeImmersiveExists = $ArgumentList -notcontains '/u'
    } elseif ($ArgumentList -contains '/i:displayattribute') {
        if ($global:failDisplayOnce) { $global:failDisplayOnce = $false; return [pscustomobject]@{ ExitCode = 1 } }
        $global:fakeDisplayExists = $ArgumentList -notcontains '/u'
    } else {
        if ($global:failTrayOnce) { $global:failTrayOnce = $false; return [pscustomobject]@{ ExitCode = 1 } }
        $global:trayChanges++
        $global:fakeTrayExists = $ArgumentList -notcontains '/u'
    }
    [pscustomobject]@{ ExitCode = 0 }
}
function Remove-Item {
    param($LiteralPath, [switch]$Recurse, [switch]$Force)
    if ($LiteralPath -ne 'HKCU:\Software\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}' -or -not $Recurse) {
        throw '測試中拒絕移除非預期的項目。'
    }
    $global:fakeUserExists = $false
}

Copy-Item -LiteralPath (Join-Path $root 'scripts\release-info.ps1') -Destination (Join-Path $fixture 'scripts\release-info.ps1') -Force
Set-Content -LiteralPath (Join-Path $fixture 'release-version.txt') -Value $release.Version -Encoding utf8
$script = Get-Content -Raw -LiteralPath (Join-Path $root 'scripts\update-dll.ps1')
$script = $script -replace '(?m)^#requires.*\r?\n', ''
$fakeX86Module = @'
function Get-ImeX86Server($Root, $ClassPath) { return $global:fakeX86 }
function Set-ImeX86Server($Root, $ClassPath, $Dll) {
    $global:fakeX86 = if ($Dll) { $Dll } else { $null }
    if ($global:x86FailuresRemaining -gt 0) { $global:x86FailuresRemaining--; throw 'simulated x86 failure' }
}
'@
Set-Content -LiteralPath (Join-Path $fixture 'scripts\x86-registry.ps1') -Value $fakeX86Module -Encoding utf8
$fakeSandboxHelper = @'
param([string]$Action, [string]$Version)
if ($global:failSandbox) { throw 'simulated sandbox failure' }
$global:fakeSandbox = if ($Action -eq 'Enable') { $Version } else { $null }
'@
Set-Content -LiteralPath (Join-Path $fixture 'scripts\sandbox-broker.ps1') -Value $fakeSandboxHelper -Encoding utf8
$copy = Join-Path (Join-Path $fixture 'scripts') 'test-update-dll.ps1'
Set-Content -LiteralPath $copy -Value $script -Encoding utf8
& $copy
if ($global:fakeServer -ne $global:fakeNew -or $global:fakeIcon -ne $global:fakeNew) {
    throw '成功路徑未更新兩個指向。'
}
if ($global:fakeX86 -ne $global:fakeNewX86) { throw '成功路徑未更新 32 位元 COM 指向。' }
if ($global:fakeDescription -cne $release.Name) { throw '成功路徑未更新 Windows 輸入法名稱。' }
if ($global:fakeUserExists) { throw '成功路徑未清理舊版使用者覆寫。' }
if (-not $global:fakeTrayExists) { throw '更新後未啟用輸入指示器類別。' }
if (-not $global:fakeUiExists) { throw '更新後未啟用 UIElement 類別。' }
if (-not $global:fakeImmersiveExists) { throw '更新後未啟用沉浸式類別。' }
if (-not $global:fakeDisplayExists) { throw '更新後未啟用顯示屬性類別。' }
if ($global:fakeSandbox -ne $release.Version) { throw '更新後未啟用沙盒服務。' }
try { & $copy -Version stage99; throw '缺少版本檔案未被拒絕。' }
catch { if ($_.Exception.Message -notmatch '找不到版本檔案') { throw } }
if ($global:fakeServer -ne $global:fakeNew -or $global:fakeX86 -ne $global:fakeNewX86) {
    throw '缺少版本檔案時不應更改登錄。'
}
Set-Content -LiteralPath (Join-Path $fixture 'outputs\oxide_ime_stage99.dll') -Value 'test' -Encoding utf8
try { & $copy -Version stage99; throw '缺少 32 位元版本檔案未被拒絕。' }
catch { if ($_.Exception.Message -notmatch 'oxide_ime_stage99_x86.dll') { throw } }
if ($global:fakeServer -ne $global:fakeNew -or $global:fakeX86 -ne $global:fakeNewX86) {
    throw '缺少 32 位元版本檔案時不應更改登錄。'
}
Set-Content -LiteralPath (Join-Path $fixture 'outputs\oxide_ime_stage99_x86.dll') -Value 'test' -Encoding utf8
& $copy -Version stage99
if ($global:fakeX86 -ne (Join-Path $fixture 'outputs\oxide_ime_stage99_x86.dll') -or $global:fakeSandbox -ne 'stage99') {
    throw '提供新版本檔案後應支援切換 32 位元 DLL。'
}
& $copy
& $copy -Version stage18
if ($global:fakeDescription -cne (Get-ImeRelease stage18).Name) { throw '回退時未恢復舊名稱。' }
if (-not $global:fakeDisplayExists -or $global:fakeX86 -ne (Join-Path $fixture 'outputs\rust_ime_stage18_x86.dll') -or $global:fakeSandbox) { throw '回退 stage18 時應停用沙盒服務、保留顯示屬性並更新 32 位元 DLL。' }
& $copy
$global:failIconOnce = $true
try { & $copy -Version stage18; throw '模擬回退失敗未被回報。' }
catch { if ($_.Exception.Message -ne 'simulated write failure') { throw } }
if ($global:fakeServer -ne $global:fakeNew -or $global:fakeX86 -ne $global:fakeNewX86 -or $global:fakeSandbox -ne $release.Version) {
    throw '回退失敗時應還原新版登錄及沙盒服務。'
}
& $copy -Version stage17
if ($global:fakeDisplayExists -or $global:fakeX86 -ne (Join-Path $fixture 'outputs\rust_ime_stage17_x86.dll')) { throw '回退時應移除顯示屬性類別並更新 32 位元 DLL。' }
& $copy
if (-not $global:fakeDisplayExists) { throw '重新更新時應恢復顯示屬性類別。' }
& $copy -Version stage16
if ($global:fakeX86 -ne (Join-Path $fixture 'outputs\rust_ime_stage16_x86.dll')) { throw '回退時未同步更新 32 位元 DLL。' }
& $copy
& $copy -Version stage14
if ($global:fakeX86 -ne (Join-Path $fixture 'outputs\rust_ime_stage14_x86.dll')) { throw '回退時未同步更新 32 位元 DLL。' }
& $copy -Version stage13
if ($global:fakeX86) { throw '回退至沒有 32 位元 DLL 的版本時應移除 32 位元指向。' }
& $copy
if ($global:fakeX86 -ne $global:fakeNewX86) { throw '重新更新後未還原 32 位元指向。' }
& $copy -Version stage7
if ($global:fakeServer -ne $global:fakeStage7 -or $global:fakeIcon -ne $global:fakeStage7 -or
    -not $global:fakeTrayExists -or -not $global:fakeUiExists -or -not $global:fakeImmersiveExists) {
    throw '回退 stage7 時應保留輸入指示器、UIElement 及沉浸式類別。'
}
& $copy -Version stage6
if ($global:fakeServer -ne $global:fakePrevious -or $global:fakeIcon -ne $global:fakePrevious) {
    throw '回退到前一版時未還原兩個指向。'
}
if (-not $global:fakeTrayExists -or -not $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:trayChanges -ne 1) {
    throw '兩個支援輸入指示器的版本切換時不應更動類別。'
}
& $copy
if ($global:fakeServer -ne $global:fakeNew -or -not $global:fakeTrayExists -or -not $global:fakeUiExists -or -not $global:fakeImmersiveExists -or $global:trayChanges -ne 1) {
    throw '從前一版更新時應保留輸入指示器類別。'
}
& $copy -Version stage5
if (-not $global:fakeTrayExists -or -not $global:fakeUiExists -or $global:fakeImmersiveExists) {
    throw 'stage5 的輸入指示器及 UIElement 類別不正確。'
}
& $copy -Version stage4
if (-not $global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists) {
    throw 'stage4 的輸入指示器及 UIElement 類別不正確。'
}
& $copy -Version stage3
if (-not $global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists) {
    throw 'stage3 的輸入指示器及 UIElement 類別不正確。'
}
& $copy -Version stage2
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld) {
    throw '回退選項未還原兩個指向。'
}
if ($global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:fakeDisplayExists) { throw '回退後未移除新版類別。' }
$global:failSandbox = $true
try { & $copy; throw '沙盒服務啟動失敗時應停止更新。' }
catch { if ($_.Exception.Message -ne 'simulated sandbox failure') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeX86 -or $global:fakeSandbox) { throw '沙盒服務失敗時不應變更輸入法登錄。' }
$global:failSandbox = $false
$global:fakeServer = $global:fakeOld
$global:fakeIcon = $global:fakeOld
$global:failIconOnce = $true
try { & $copy; throw '模擬寫入失敗未被回報。' }
catch { if ($_.Exception.Message -ne 'simulated write failure') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld) {
    throw '寫入失敗後未還原原有指向。'
}
if ($global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:fakeDisplayExists -or $global:fakeSandbox) { throw '寫入失敗後未還原原有類別或沙盒服務。' }
$global:failDisplayOnce = $true
try { & $copy; throw '模擬顯示屬性更新失敗未被回報。' }
catch { if ($_.Exception.Message -notmatch 'displayattribute 類別失敗') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld -or $global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:fakeDisplayExists) {
    throw '顯示屬性更新失敗後未還原原有設定。'
}
$global:failUiOnce = $true
try { & $copy; throw '模擬 UIElement 更新失敗未被回報。' }
catch { if ($_.Exception.Message -notmatch 'uielement 類別失敗') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld -or $global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:fakeDisplayExists) {
    throw 'UIElement 更新失敗後未還原原有設定。'
}
$global:failImmersiveOnce = $true
try { & $copy; throw '模擬沉浸式類別更新失敗未被回報。' }
catch { if ($_.Exception.Message -notmatch 'immersive 類別失敗') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld -or $global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:fakeDisplayExists) {
    throw '沉浸式類別更新失敗後未還原原有設定。'
}
$global:failTrayOnce = $true
try { & $copy; throw '模擬類別更新失敗未被回報。' }
catch { if ($_.Exception.Message -notmatch 'tray 類別失敗') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld -or $global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:fakeDisplayExists) {
    throw '類別更新失敗時不應改變原有設定。'
}
$global:x86FailuresRemaining = 1
try { & $copy; throw '模擬 32 位元更新失敗未被回報。' }
catch { if ($_.Exception.Message -ne 'simulated x86 failure') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld -or $global:fakeX86 -or $global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:fakeDisplayExists) {
    throw '32 位元更新失敗後未還原兩個架構及原有類別。'
}
$global:x86FailuresRemaining = 2
try { & $copy; throw '模擬 32 位元回復失敗未被回報。' }
catch { if ($_.Exception.Message -notmatch '部分設定未能回復：32 位元') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld -or $global:fakeTrayExists -or $global:fakeUiExists -or $global:fakeImmersiveExists -or $global:fakeDisplayExists) {
    throw '32 位元回復失敗仍須嘗試還原 64 位元及原有類別。'
}
$global:rejectLegacyHelpers = $true
& $copy
if ($global:fakeServer -ne $global:fakeNew -or -not $global:fakeTrayExists -or -not $global:fakeUiExists -or -not $global:fakeImmersiveExists) {
    throw '缺少舊版 DLL 時應仍能更新至目前版本。'
}
$global:rejectLegacyHelpers = $false
$global:fakeServer = 'C:\Windows\unrelated.dll'
$global:fakeIcon = $global:fakeOld
try { & $copy; throw '不屬於專案的舊 DLL 未被拒絕。' }
catch { if ($_.Exception.Message -notmatch '不在此專案') { throw } }
if ($global:fakeServer -ne 'C:\Windows\unrelated.dll' -or $global:fakeIcon -ne $global:fakeOld) {
    throw '拒絕外部路徑時不應寫入設定。'
}
$global:fakeServer = $global:fakeOld
$global:fakeX86 = 'C:\Windows\unrelated.dll'
try { & $copy; throw '不屬於專案的 32 位元 DLL 未被拒絕。' }
catch { if ($_.Exception.Message -notmatch '32 位元 DLL 不在此專案') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeX86 -ne 'C:\Windows\unrelated.dll') {
    throw '拒絕外部 32 位元 DLL 時不應寫入設定。'
}
'DLL update success and rollback: OK'
