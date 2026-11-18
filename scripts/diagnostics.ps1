param(
    [ValidateSet('Read', 'Enable', 'Disable', 'Register', 'Unregister')]
    [string]$Action = 'Read',
    [string]$Dll,
    [ValidateRange(1, 720)]
    [int]$Hours = 24,
    [ValidateRange(1, 10000)]
    [int]$Limit = 250
)
$ErrorActionPreference = 'Stop'
$wevtutil = Join-Path $env:WINDIR 'System32\wevtutil.exe'
$manifest = Join-Path (Split-Path -Parent $PSScriptRoot) 'assets\oxide-ime-events.man'
$operational = 'OxideIme/Operational'
$diagnostic = 'OxideIme/Diagnostic'

function Invoke-EventUtility([string[]]$Arguments) {
    & $wevtutil @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Windows 事件記錄設定失敗，wevtutil 結束碼 $LASTEXITCODE。"
    }
}

switch ($Action) {
    Register {
        if (-not $Dll) {
            . (Join-Path $PSScriptRoot 'release-info.ps1')
            $Dll = (Get-ImeRelease).Dll
        }
        $resource = (Resolve-Path -LiteralPath $Dll).Path
        # 開發版本位於個人目錄，事件記錄服務只需讀取這一個訊息資源檔。
        $service = [Security.Principal.NTAccount]::new('NT SERVICE', 'EventLog')
        $sid = $service.Translate([Security.Principal.SecurityIdentifier]).Value
        & (Join-Path $env:WINDIR 'System32\icacls.exe') $resource /grant "*${sid}:(RX)" | Out-Null
        if ($LASTEXITCODE -ne 0) { throw '無法授予 Windows 事件記錄服務讀取 DLL 資源的權限。' }
        Invoke-EventUtility @('im', $manifest, "/rf:$resource", "/mf:$resource")
        return
    }
    Unregister {
        if (Get-WinEvent -ListProvider 'OxideIme' -ErrorAction SilentlyContinue) {
            Invoke-EventUtility @('um', $manifest)
        }
        return
    }
    Enable {
        Invoke-EventUtility @('sl', $diagnostic, '/e:true')
        return
    }
    Disable {
        Invoke-EventUtility @('sl', $diagnostic, '/e:false')
        return
    }
}

if (-not (Get-WinEvent -ListLog $operational -ErrorAction SilentlyContinue)) {
    throw 'Oxide IME 事件通道尚未註冊。請安裝支援日誌的版本，或以系統管理員執行本腳本的 Register 動作。'
}

$filter = @{ LogName = @($operational, $diagnostic); StartTime = (Get-Date).AddHours(-$Hours) }
try {
    $events = Get-WinEvent -FilterHashtable $filter -MaxEvents $Limit
} catch {
    if ($_.FullyQualifiedErrorId -like 'NoMatchingEventsFound,*') { return }
    throw
}
foreach ($record in $events) {
    $xml = [xml]$record.ToXml()
    $payload = @{}
    foreach ($field in $xml.Event.EventData.Data) {
        $payload[$field.Name] = $field.'#text'
    }
    [ordered]@{
        time_utc = $record.TimeCreated.ToUniversalTime().ToString('o')
        channel = $record.LogName
        id = $record.Id
        record = $record.RecordId
        pid = $record.ProcessId
        tid = $record.ThreadId
        release = $payload.Release
        host = $payload.Host
        component = $payload.Component
        operation = $payload.Operation
        details = $payload.Details | ConvertFrom-Json
    } | ConvertTo-Json -Depth 4 -Compress
}
