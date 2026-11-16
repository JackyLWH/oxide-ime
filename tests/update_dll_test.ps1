$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$fixture = Join-Path $root 'work\update-fixture'
New-Item -ItemType Directory -Force -Path (Join-Path $fixture 'outputs'), (Join-Path $fixture 'scripts') | Out-Null
foreach ($name in @('rust_ime_current.dll', 'rust_ime_stage2.dll', 'rust_ime_stage3.dll', 'rust_ime_stage4.dll')) {
    Set-Content -LiteralPath (Join-Path $fixture "outputs\$name") -Value 'test' -Encoding utf8
}
$global:fakeOld = Join-Path $fixture 'outputs\rust_ime_stage2.dll'
$global:fakeNew = Join-Path $fixture 'outputs\rust_ime_stage4.dll'
$global:fakePrevious = Join-Path $fixture 'outputs\rust_ime_stage3.dll'
$global:fakeServer = $global:fakeOld
$global:fakeIcon = $global:fakeOld
$global:failIconOnce = $false
$global:failTrayOnce = $false
$global:fakeTrayExists = $false
$global:fakeUserExists = $true
$global:fakeUserDll = $global:fakeOld
$global:trayChanges = 0

function Test-Path {
    param($LiteralPath, $PathType)
    if ($LiteralPath -like 'HKLM:*' -and $LiteralPath -like '*25504FB4-7BAB-4BC1-9C69-CF81890F0EF5*') { return $global:fakeTrayExists }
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
function Start-Process {
    param($FilePath, $ArgumentList, [switch]$Wait, [switch]$PassThru)
    if ($global:failTrayOnce) { $global:failTrayOnce = $false; return [pscustomobject]@{ ExitCode = 1 } }
    $global:trayChanges++
    $global:fakeTrayExists = $ArgumentList -notcontains '/u'
    [pscustomobject]@{ ExitCode = 0 }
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
$copy = Join-Path (Join-Path $fixture 'scripts') 'test-update-dll.ps1'
Set-Content -LiteralPath $copy -Value $script -Encoding utf8
& $copy
if ($global:fakeServer -ne $global:fakeNew -or $global:fakeIcon -ne $global:fakeNew) {
    throw '成功路徑未更新兩個指向。'
}
if ($global:fakeUserExists) { throw '成功路徑未清理舊版使用者覆寫。' }
if (-not $global:fakeTrayExists) { throw '更新後未啟用輸入指示器類別。' }
& $copy -Version stage3
if ($global:fakeServer -ne $global:fakePrevious -or $global:fakeIcon -ne $global:fakePrevious) {
    throw '回退到前一版時未還原兩個指向。'
}
if (-not $global:fakeTrayExists -or $global:trayChanges -ne 1) {
    throw '兩個支援輸入指示器的版本切換時不應更動類別。'
}
& $copy
if ($global:fakeServer -ne $global:fakeNew -or -not $global:fakeTrayExists -or $global:trayChanges -ne 1) {
    throw '從前一版更新時應保留輸入指示器類別。'
}
& $copy -Version stage2
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld) {
    throw '回退選項未還原兩個指向。'
}
if ($global:fakeTrayExists) { throw '回退後未移除新版輸入指示器類別。' }
$global:fakeServer = $global:fakeOld
$global:fakeIcon = $global:fakeOld
$global:failIconOnce = $true
try { & $copy; throw '模擬寫入失敗未被回報。' }
catch { if ($_.Exception.Message -ne 'simulated write failure') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld) {
    throw '寫入失敗後未還原原有指向。'
}
if ($global:fakeTrayExists) { throw '寫入失敗後未還原原有類別。' }
$global:failTrayOnce = $true
try { & $copy; throw '模擬類別更新失敗未被回報。' }
catch { if ($_.Exception.Message -notmatch '輸入指示器類別失敗') { throw } }
if ($global:fakeServer -ne $global:fakeOld -or $global:fakeIcon -ne $global:fakeOld -or $global:fakeTrayExists) {
    throw '類別更新失敗時不應改變原有設定。'
}
$global:fakeServer = 'C:\Windows\unrelated.dll'
$global:fakeIcon = $global:fakeOld
try { & $copy; throw '不屬於專案的舊 DLL 未被拒絕。' }
catch { if ($_.Exception.Message -notmatch '不在此專案') { throw } }
if ($global:fakeServer -ne 'C:\Windows\unrelated.dll' -or $global:fakeIcon -ne $global:fakeOld) {
    throw '拒絕外部路徑時不應寫入設定。'
}
'DLL update success and rollback: OK'
