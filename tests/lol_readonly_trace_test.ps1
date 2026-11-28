$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/../scripts/diagnostics/OxideIme-LoL-ReadOnly.ps1"

function Assert-True($Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

$t = ([DateTimeOffset]'2026-11-28T10:00:00Z').UtcDateTime
$events = [Collections.Generic.List[object]]::new()
$active = @{}
$registered = @(
    @{ image = 'oxide_ime_v1.0.dll'; timestamp = 123; image_size = 4096; entry_rva = 16 }
    @{ image = 'weaselx64.dll'; timestamp = 456; image_size = 4096; entry_rva = 32 }
)
$first = @{ ProcessID = '121'; ImageName = 'C:\Oxide\oxide_ime_v1.0.dll'; ImageBase = '0x10000'; ImageSize = '0x1000'; TimeDateStamp = '123' }
$second = @{ ProcessID = '121'; ImageName = 'C:\Rime\weaselx64.dll'; ImageBase = '0x10000'; ImageSize = '0x1000'; TimeDateStamp = '456' }
Update-ImageMap $events $active $registered $t 5 $first 77
Update-ImageMap $events $active $registered ($t.AddSeconds(1)) 6 $first 77
Update-ImageMap $events $active $registered ($t.AddSeconds(2)) 5 $second 88
Assert-True ($events.Count -eq 3) '應保留兩次映射和一次卸載。'
Assert-True ($events[1].attempt -eq $events[0].attempt -and $events[2].attempt -ne $events[0].attempt) '重用基址的兩次映射必須獨立。'

$faults = [Collections.Generic.List[object]]::new()
Add-ImageFault $events $faults ($t.AddMilliseconds(950)) 121 77 0x10010 0x10010
Add-ImageFault $events $faults ($t.AddMilliseconds(1500)) 121 77 0x10010 0x10010
Add-ImageFault $events $faults ($t.AddMilliseconds(2100)) 121 88 0x10020 0x10000
Add-ImageFault $events $faults ($t.AddMilliseconds(2900)) 121 88 0x10020 0x10000
Assert-True ($faults.Count -eq 3) '應排除未映射期間的違規，並保留同一映射在不同時點的重複違規。'
$matched = @($faults | Where-Object entry_instruction)
Assert-True ($matched.Count -eq 3) '每次指令位置均應正確對照各自的 PE 入口。'
Assert-True (@($matched | Where-Object entry_address).Count -eq 1) '須分開表示指令和存取位址是否為入口。'
Assert-True ((Get-AccessViolation @{ VirtualAddress = '65552'; ProgramCounter = '0x10010' } '')[0] -eq 65552) '須支援具名的十進位和十六進位指標。'
$decoded = Get-AccessViolation @{} '10000100000000001000010000000000'
Assert-True ($decoded[0] -eq 65552 -and $decoded[1] -eq 65552) '須從缺少 manifest 的 x64 事件解碼指標。'
$decoded32 = Get-AccessViolation @{} '1000010010000100'
Assert-True ($decoded32[0] -eq 65552 -and $decoded32[1] -eq 65552) '須從 x86 的記錄解碼指標。'
Assert-True ((Format-TraceUtc ($t.AddTicks(3))) -eq '2026-11-28T10:00:00.0000003Z') 'Windows PowerShell 的 JSONL 也必須保有 UTC 及次毫秒精度。'

$private = Get-EventDetails @{ HResult = '0x80070005'; ExceptionCode = 'c0000005'; Details = 'PRIVATE'; Unrelated = 1 } @('HResult','ExceptionCode')
Assert-True ($private.Count -eq 2 -and -not $private.Contains('Details')) '只應匯出明確允許的數值欄位。'

$class = '531FDEBF-9B4C-4A43-A2AA-960E8FCDC732'
$profile = '4BDF9F03-C7D3-11D4-B2AB-0080C882687E'
$classes = @{ microsoft_cht = $class }
$profiles = @{ microsoft_cangjie = $profile }
$keys = Get-TracePhaseKeys $true
Assert-True ($keys.D1 -eq 'native_first' -and $keys.D2 -eq 'oxide' -and $keys.D3 -eq 'native_return') '同場對照的三段須獨立標記。'
Assert-True ((Get-TracePhaseKeys $false).D2 -eq 'after_restart') '保留原有追蹤模式。'
$classEvent = Resolve-TsfIdentity 19 ('{' + $class.ToLowerInvariant() + '}') $classes $profiles
$profileEvent = Resolve-TsfIdentity 75 ('{' + $profile + '}') $classes $profiles
Assert-True ($classEvent.ime -eq 'microsoft_cht' -and $classEvent.identity -eq 'class') '共用繁中服務的 CLSID 不等於倉頡設定檔。'
Assert-True ($profileEvent.ime -eq 'microsoft_cangjie' -and $profileEvent.identity -eq 'profile') '僅以倉頡設定檔 GUID 確認倉頡。'
Assert-True ($null -eq (Resolve-TsfIdentity 75 '{6024B45F-5C54-11D4-B921-0080C882687E}' $classes $profiles)) '不得把微軟速成歸類為微軟倉頡。'
$serverPath = Resolve-WindowsComServer '"C:\Windows Test\System32\InputMethod\CHT\ChtIME.exe" -Embedding' 'C:\Windows Test'
Assert-True ($serverPath -eq 'C:\Windows Test\System32\InputMethod\CHT\ChtIME.exe') '須讀取帶引號及參數的 COM 本機伺服器。'
Assert-True ($null -eq (Resolve-WindowsComServer 'C:\Windows Test\..\Other\ChtIME.exe' 'C:\Windows Test')) '只接受 Windows 目錄內的內置伺服器。'
Assert-True ((Get-ImeKind 'ChtIME.exe' @(@{ime='microsoft_cht'; image='ChtIME.exe'})) -eq 'microsoft_cht') '已登錄的內置元件須正確標示。'
Assert-True ($null -eq (Get-ImeKind 'ChtIME.exe' @())) '沒有已知登錄時不可猜測內置元件。'
Write-Output 'PASS LoL read-only correlation, access violation decoding and event privacy'
