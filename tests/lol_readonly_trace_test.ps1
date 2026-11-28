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
Write-Output 'PASS LoL read-only correlation, access violation decoding and event privacy'
