$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$global:fakeOld = Join-Path $root 'outputs\rust_ime_current.dll'
$global:fakeNew = Join-Path $root 'outputs\rust_ime_stage2.dll'
$global:fakeServer = $global:fakeOld
$global:fakeIcon = $global:fakeOld
$global:failIconOnce = $false
$global:fakeUserExists = $true
$global:fakeUserDll = $global:fakeOld

function Test-Path {
    param($LiteralPath, $PathType)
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
function Get-ItemProperty {
    param($LiteralPath, $Name)
    [pscustomobject]@{ IconFile = $global:fakeIcon }
}
function Set-Item {
    param($LiteralPath, $Value)
    $global:fakeServer = $Value
}
function Set-ItemProperty {
    param($LiteralPath, $Name, $Value)
    if ($global:failIconOnce) { $global:failIconOnce = $false; throw 'simulated write failure' }
    $global:fakeIcon = $Value
}
function Remove-Item {
    param($LiteralPath, [switch]$Recurse, [switch]$Force)
    if ($LiteralPath -ne 'HKCU:\Software\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}' -or -not $Recurse) {
        throw '測試中拒絕移除非預期的項目。'
    }
    $global:fakeUserExists = $false
}

$script = Get-Content -Raw -LiteralPath (Join-Path $root 'scripts\update-dll.ps1')
$script = $script -replace '(?m)^#requires.*\r?\n', ''
$copy = Join-Path (Join-Path $root 'work') 'test-update-dll.ps1'
Set-Content -LiteralPath $copy -Value $script -Encoding utf8
& $copy
if ($global:fakeServer -ne $global:fakeNew -or $global:fakeIcon -ne $global:fakeNew) {
    throw '成功路徑未更新兩個指向。'
}
if ($global:fakeUserExists) { throw '成功路徑未清理舊版使用者覆寫。' }
& $copy -Version current
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld) {
    throw '回退選項未還原兩個指向。'
}
$global:fakeServer = $global:fakeOld
$global:fakeIcon = $global:fakeOld
$global:failIconOnce = $true
try { & $copy; throw '模擬寫入失敗未被回報。' }
catch { if ($_.Exception.Message -ne 'simulated write failure') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld) {
    throw '寫入失敗後未還原原有指向。'
}
$global:fakeServer = 'C:\Windows\unrelated.dll'
$global:fakeIcon = $global:fakeOld
try { & $copy; throw '不屬於專案的舊 DLL 未被拒絕。' }
catch { if ($_.Exception.Message -notmatch '不在此專案') { throw } }
if ($global:fakeServer -ne 'C:\Windows\unrelated.dll' -or $global:fakeIcon -ne $global:fakeOld) {
    throw '拒絕外部路徑時不應寫入設定。'
}
'DLL update success and rollback: OK'
