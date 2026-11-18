param(
    [Parameter(Mandatory)]
    [ValidateSet('OpenData', 'CheckUpdates', 'UpdateSettings', 'ExportLogs', 'Diagnostics',
        'About', 'Restart', 'SelectData', 'InitializeData', 'ApplyUpdates')]
    [string]$Action,
    [ValidatePattern('^stage[1-9][0-9]{0,2}$')][string]$LoadedRelease,
    [ValidateSet('x64', 'x86')][string]$Architecture,
    [ValidatePattern('^(-|[a-z]+(,[a-z]+)*)$')][string]$Updates = '-',
    [int]$Days = 7
)
$ErrorActionPreference = 'Stop'
$env:PSModulePath = Join-Path $PSHOME 'Modules'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
. (Join-Path $PSScriptRoot 'release-info.ps1')
. (Join-Path $PSScriptRoot 'public-updates.ps1')
$release = Get-ImeMaintenanceRelease
$root = $release.Project
$installed = Test-Path -LiteralPath (Join-Path $root 'data\update-policy.txt') -PathType Leaf
$config = Get-ImeUpdateConfig $root $installed
$dataKey = 'HKCU:\Software\RustIme'
$logScript = Join-Path $PSScriptRoot 'diagnostics.ps1'
$admin = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
$elevated = $admin.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

function Show-Result([string]$Message, [switch]$ErrorIcon) {
    $icon = if ($ErrorIcon) { 'Error' } else { 'Information' }
    [void][Windows.Forms.MessageBox]::Show($Message, 'Oxide IME', 'OK', $icon)
}

function Invoke-Elevated([string]$Operation, [string[]]$Options = @()) {
    $programs = [Environment]::GetFolderPath('ProgramFiles')
    if ($root -inotin @((Join-Path $programs 'Oxide IME'), (Join-Path $programs 'Rust IME'))) {
        throw '安裝版選項需要位於 Program Files 的維護工具。'
    }
    $ps = Join-Path $PSHOME 'powershell.exe'
    $argv = @('-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass',
        '-File', ('"{0}"' -f $PSCommandPath), '-Action', $Operation) + $Options
    $start = @{ FilePath = $ps; ArgumentList = $argv; Verb = 'RunAs'; WindowStyle = 'Hidden' }
    Start-Process @start
}

function Get-ConfiguredDataDirectory {
    $setting = Get-ItemProperty -LiteralPath $dataKey -Name DataDirectory -ErrorAction SilentlyContinue
    if ($setting -and $setting.DataDirectory -match '^(?:[a-zA-Z]:[\\/]|\\\\)') {
        return $setting.DataDirectory
    }
}

function Get-DefaultDataDirectories {
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    [pscustomobject]@{
        Current = Join-Path $local 'OxideIme\data'
        Legacy = Join-Path $local 'RustIme\data'
    }
}

function Get-DataDirectory {
    if (-not $installed) { return (Join-Path $root 'data') }
    $configured = Get-ConfiguredDataDirectory
    if ($configured) { return $configured }
    $paths = Get-DefaultDataDirectories
    if (-not [IO.Directory]::Exists($paths.Current) -and [IO.Directory]::Exists($paths.Legacy)) {
        return $paths.Legacy
    }
    $paths.Current
}

function Copy-UserDataFiles([string]$Source, [string]$Target) {
    foreach ($file in 'cangjie3.dict.yaml', 'cangjie3_custom.dict.yaml', 'homophone.fuzzy.yaml',
        'clipboard_s2t\custom.txt', 'clipboard_s2t\standard.txt') {
        $from = Join-Path $Source $file
        $to = Join-Path $Target $file
        if ([IO.File]::Exists($from) -and -not [IO.File]::Exists($to)) {
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($to))
            [IO.File]::Copy($from, $to, $false)
        }
    }
}

function Initialize-DataDirectory {
    # 以登入者的權限處理私人資料。
    if (-not $installed -or $elevated -or (Get-ConfiguredDataDirectory)) { return }
    $paths = Get-DefaultDataDirectories
    if ([IO.Directory]::Exists($paths.Current)) { return }
    if (-not [IO.Directory]::Exists($paths.Legacy)) {
        [void][IO.Directory]::CreateDirectory($paths.Current)
        return
    }

    # 確認完整複製後才切換到新版預設路徑。失敗時繼續讀取舊目錄。
    $staged = Join-Path (Split-Path -Parent $paths.Current) ('migrate-' + [guid]::NewGuid())
    [void][IO.Directory]::CreateDirectory($staged)
    try {
        Copy-UserDataFiles $paths.Legacy $staged
        try { [IO.Directory]::Move($staged, $paths.Current) }
        catch [IO.IOException] {
            if (-not [IO.Directory]::Exists($paths.Current)) { throw }
        }
    } finally {
        if ([IO.Directory]::Exists($staged)) { [IO.Directory]::Delete($staged, $true) }
    }
}

function Select-DataDirectory {
    $previous = Get-DataDirectory
    $picker = [Windows.Forms.FolderBrowserDialog]::new()
    try {
        $picker.Description = '選擇 Oxide IME 使用者資料目錄'
        $picker.SelectedPath = $previous
        if ($picker.ShowDialog() -ne 'OK') { return }
        $target = [IO.Path]::GetFullPath($picker.SelectedPath)
    } finally { $picker.Dispose() }
    if ($target -ieq $previous) { return }
    [void][IO.Directory]::CreateDirectory($target)
    # 新位置已經有檔案時直接沿用該份。複製舊檔時保留原本的副本。
    Copy-UserDataFiles $previous $target
    if (-not (Test-Path -LiteralPath $dataKey)) { New-Item -Path $dataKey | Out-Null }
    New-ItemProperty -LiteralPath $dataKey -Name DataDirectory -Value $target -PropertyType String -Force | Out-Null
}

function Show-UpdateSettings {
    $form = [Windows.Forms.Form]::new()
    try {
        $form.Text = 'Oxide IME 定期更新設定'
        $form.StartPosition = 'CenterScreen'
        $form.FormBorderStyle = 'FixedDialog'
        $form.MaximizeBox = $false
        $form.MinimizeBox = $false
        $form.Font = [Drawing.Font]::new('Microsoft JhengHei UI', 10)
        $form.ClientSize = [Drawing.Size]::new(396, 216)
        $form.AutoScaleMode = 'Dpi'
        $selected = @(Get-ImeSelectedUpdates $config)
        $groups = [Windows.Forms.CheckedListBox]::new()
        $groups.CheckOnClick = $true
        $groups.SetBounds(16, 16, 364, 112)
        foreach ($key in $ImeUpdateGroups.Keys) {
            [void]$groups.Items.Add($ImeUpdateGroups[$key], $key -cin $selected)
        }
        $period = [Windows.Forms.ComboBox]::new()
        $period.DropDownStyle = 'DropDownList'
        $period.SetBounds(16, 137, 364, 28)
        $intervals = @($ImeUpdateIntervals.Keys)
        $period.Items.AddRange(@($ImeUpdateIntervals.Values))
        $period.SelectedIndex = [array]::IndexOf($intervals, [string](Get-ImeUpdateInterval $config))
        $save = [Windows.Forms.Button]::new()
        $save.Text = '儲存'
        $save.SetBounds(210, 178, 80, 27)
        $save.DialogResult = 'OK'
        $cancel = [Windows.Forms.Button]::new()
        $cancel.Text = '取消'
        $cancel.SetBounds(300, 178, 80, 27)
        $cancel.DialogResult = 'Cancel'
        $form.Controls.AddRange(@($groups, $period, $save, $cancel))
        $form.AcceptButton = $save
        $form.CancelButton = $cancel
        if ($form.ShowDialog() -ne 'OK') { return }
        $keys = @($ImeUpdateGroups.Keys)
        $items = @($groups.CheckedIndices | ForEach-Object { $keys[$_] })
        $days = [int]$intervals[$period.SelectedIndex]
        if ($installed -and -not $elevated) {
            $joined = if ($items.Count) { $items -join ',' } else { '-' }
            Invoke-Elevated 'ApplyUpdates' @('-Updates', $joined, '-Days', $days)
        } else {
            Set-ImePublicUpdates $config $release.Broker $items $days
            Show-Result '已儲存更新設定。'
        }
    } finally { $form.Dispose() }
}

function Restart-DictionaryBroker {
    if (-not $installed) {
        $taskName = 'RustIME-' + (Get-ImeProjectSuffix $root)
        $task = Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
        if ($task) {
            $actions = @($task.Actions)
            if ($actions.Count -ne 1 -or $actions[0].Execute -ine $release.Broker -or $actions[0].Arguments) {
                throw '現有字庫服務排程指向其他版本。'
            }
            if ($task.State -eq 'Running') {
                $old = @(Get-CurrentBroker)
                Stop-ScheduledTask -InputObject $task
                foreach ($process in $old) {
                    if (-not $process.WaitForExit(4000)) { throw '舊字庫服務未能停止。' }
                }
                $deadline = [datetime]::UtcNow.AddSeconds(5)
                while ((Get-ScheduledTask -TaskName $taskName).State -eq 'Running') {
                    if ([datetime]::UtcNow -gt $deadline) { throw '舊字庫服務未能停止。' }
                    Start-Sleep -Milliseconds 120
                }
            }
            Start-ScheduledTask -InputObject $task
            return
        }
    }
    $session = (Get-Process -Id $PID).SessionId
    $user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    # 只停止此安裝、目前登入工作階段且沒有更新或檢查參數的字庫服務。
    $rootPath = $config.Outputs
    foreach ($process in Get-CimInstance Win32_Process -Filter "SessionId=$session") {
        $path = $process.ExecutablePath
        if ($path -and $path.StartsWith($rootPath, [StringComparison]::OrdinalIgnoreCase) -and
            $process.Name -match '^(rust|oxide)_ime_broker_stage[1-9][0-9]{0,2}\.exe$' -and
            $process.CommandLine -and $process.CommandLine.Trim().Trim('"') -ieq $path) {
            if ((Invoke-CimMethod -InputObject $process -MethodName GetOwnerSid).Sid -ne $user) { continue }
            $broker = Get-Process -Id $process.ProcessId -ErrorAction SilentlyContinue
            if ($broker -and $broker.Path -ieq $path) {
                $broker.Kill()
                if (-not $broker.WaitForExit(4000)) { throw '舊字庫服務未能停止。' }
            }
        }
    }
    Start-Process -FilePath $release.Broker -WindowStyle Hidden
}

function Get-CurrentBroker {
    $name = [IO.Path]::GetFileNameWithoutExtension($release.Broker)
    $session = (Get-Process -Id $PID).SessionId
    Get-Process -Name $name -ErrorAction SilentlyContinue |
        Where-Object { $_.SessionId -eq $session -and $_.Path -ieq $release.Broker -and -not $_.HasExited }
}

function Restart-Ime {
    $released = Start-Process -FilePath $release.Broker -ArgumentList '--release-profile' -WindowStyle Hidden -Wait -PassThru
    try {
        Restart-DictionaryBroker
        $ready = $false
        for ($attempt = 0; $attempt -lt 20; $attempt++) {
            $running = @(Get-CurrentBroker)
            if ($running.Count) {
                $ping = Start-Process -FilePath $release.Broker -ArgumentList '--check' -WindowStyle Hidden -Wait -PassThru
                if ($ping.ExitCode -eq 0 -and ($running | Where-Object { -not $_.HasExited })) {
                    $ready = $true
                    break
                }
            }
            Start-Sleep -Milliseconds 150
        }
        if (-not $ready) { throw '字庫服務未能重新啟動。' }
    } finally {
        $activated = Start-Process -FilePath $release.Broker -ArgumentList '--activate-profile' -WindowStyle Hidden -Wait -PassThru
    }
    if ($activated.ExitCode -ne 0) { throw 'Windows 未能重新啟用 Oxide IME。可從 Win+Space 重新選取。' }
    if ($released.ExitCode -ne 0) { throw 'Oxide IME 已啟用，Windows 未能釋放先前的輸入服務。' }
}

try {
    switch ($Action) {
        OpenData {
            $directory = Get-DataDirectory
            [void][IO.Directory]::CreateDirectory($directory)
            Invoke-Item -LiteralPath $directory
        }
        SelectData { Select-DataDirectory }
        InitializeData { Initialize-DataDirectory }
        CheckUpdates {
            if (-not @(Get-ImeSelectedUpdates $config).Count) {
                Show-Result '請先在定期更新設定選擇要檢查的公用資料。'
            } elseif ($installed -and -not $elevated) {
                Invoke-Elevated 'CheckUpdates'
            } else {
                $report = Join-Path $config.Cache 'last-update.txt'
                $start = [datetime]::UtcNow
                $update = Start-Process -FilePath $release.Broker -ArgumentList '--update-public' -WindowStyle Hidden -Wait -PassThru
                if ([IO.File]::Exists($report) -and [IO.File]::GetLastWriteTimeUtc($report) -ge $start) {
                    $result = ([IO.File]::ReadAllLines($report) | Select-Object -Skip 1) -join [Environment]::NewLine
                    Show-Result $result -ErrorIcon:($update.ExitCode -ne 0)
                } else {
                    throw '未能完成檢查，可能已有更新正在執行。'
                }
            }
        }
        UpdateSettings { Show-UpdateSettings }
        ApplyUpdates {
            if ($installed -and -not $elevated) { throw '修改安裝版的排程需要管理員權限。' }
            $selected = @($Updates.Split(',') | Where-Object { $_ -ne '-' })
            Set-ImePublicUpdates $config $release.Broker $selected $Days
            Show-Result '已儲存更新設定。'
        }
        ExportLogs {
            $picker = [Windows.Forms.SaveFileDialog]::new()
            try {
                $picker.Title = '匯出 Oxide IME 日誌'
                $picker.Filter = 'JSON Lines 日誌 (*.jsonl)|*.jsonl'
                $picker.FileName = 'OxideIme-' + (Get-Date -Format yyyyMMdd-HHmmss) + '.jsonl'
                if ($picker.ShowDialog() -eq 'OK') {
                    $lines = @(& $logScript -Action Read -Hours 168 -Limit 10000)
                    [IO.File]::WriteAllLines($picker.FileName, [string[]]$lines, [Text.UTF8Encoding]::new($false))
                    Show-Result "已匯出 $($lines.Count) 筆事件。"
                }
            } finally { $picker.Dispose() }
        }
        Diagnostics {
            $channel = Get-WinEvent -ListLog 'RustIme/Diagnostic'
            if ($elevated) {
                if ($channel.IsEnabled) { & $logScript -Action Disable }
                else { & $logScript -Action Enable }
            } else {
                $utility = Join-Path $env:WINDIR 'System32\wevtutil.exe'
                $flag = if ($channel.IsEnabled) { '/e:false' } else { '/e:true' }
                $adminArgs = @{
                    FilePath = $utility; ArgumentList = @('sl', 'RustIme/Diagnostic', $flag)
                    Verb = 'RunAs'; WindowStyle = 'Hidden'; Wait = $true; PassThru = $true
                }
                $result = Start-Process @adminArgs
                if ($result.ExitCode -ne 0) { throw 'Windows 無法更新詳細日誌設定。' }
            }
            if ($channel.IsEnabled) { Show-Result '已關閉詳細日誌。' }
            else { Show-Result '已開啟詳細日誌。' }
        }
        About {
            $activeRelease = if ($LoadedRelease) { Get-ImeRelease $LoadedRelease } else { $release }
            $version = "0.1.$($activeRelease.Stage)（$($activeRelease.Version)）"
            $text = @("Oxide IME $version $Architecture".Trim(), 'Windows TSF 倉頡三代及粵拼輸入法',
                "資料目錄　$(Get-DataDirectory)") -join [Environment]::NewLine
            Show-Result $text
        }
        Restart { Restart-Ime }
    }
} catch {
    if ($Action -eq 'InitializeData') { [Console]::Error.WriteLine($_.Exception.Message) }
    else { Show-Result $_.Exception.Message -ErrorIcon }
    exit 1
}
