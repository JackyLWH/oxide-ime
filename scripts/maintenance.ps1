param(
    [Parameter(Mandatory)]
    [ValidateSet('OpenData', 'CheckUpdates', 'UpdateSettings', 'ExportLogs', 'Diagnostics',
        'About', 'Restart', 'SelectData', 'InitializeData', 'ApplyUpdates', 'ClearLogs', 'ApplyClearLogs',
        'WatchLoL', 'RestartForLoL')]
    [string]$Action,
    [ValidatePattern('^stage[1-9][0-9]{0,2}$')][string]$LoadedRelease,
    [ValidateSet('x64', 'x86')][string]$Architecture,
    [ValidatePattern('^(-|[a-z]+(,[a-z]+)*)$')][string]$Updates = '-',
    [int]$Days = 7,
    [ValidateRange(1, 2147483647)][int]$GameProcessId
)
$ErrorActionPreference = 'Stop'
$env:PSModulePath = Join-Path $PSHOME 'Modules'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
. (Join-Path $PSScriptRoot 'release-info.ps1')
. (Join-Path $PSScriptRoot 'public-updates.ps1')
$release = Get-ImeMaintenanceRelease
$root = $release.Project
$installed = Test-ImeInstalled $root
$config = Get-ImeUpdateConfig $root $installed
$dataKey = 'HKCU:\Software\RustIme'
$logScript = Join-Path $PSScriptRoot 'diagnostics.ps1'
$admin = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
$elevated = $admin.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

function New-DialogOwner {
    $owner = [Windows.Forms.Form]::new()
    $owner.TopMost = $true
    $owner.ShowInTaskbar = $false
    $owner.FormBorderStyle = 'None'
    $owner.Opacity = 0
    $owner.StartPosition = 'Manual'
    $screen = [Windows.Forms.Screen]::FromPoint([Windows.Forms.Cursor]::Position).WorkingArea
    $owner.SetBounds($screen.Left + [int]($screen.Width / 2), $screen.Top + [int]($screen.Height / 2), 1, 1)
    $owner.Show()
    $owner.Activate()
    $owner
}

function Show-Result([string]$Message, [switch]$ErrorIcon, [switch]$Confirm) {
    $owner = New-DialogOwner
    try {
        $icon = if ($Confirm) { 'Warning' } elseif ($ErrorIcon) { 'Error' } else { 'Information' }
        if ($Confirm) {
            return [Windows.Forms.MessageBox]::Show($owner, $Message, 'Oxide IME', 'YesNo', $icon,
                'Button2') -eq 'Yes'
        }
        [void][Windows.Forms.MessageBox]::Show($owner, $Message, 'Oxide IME', 'OK', $icon)
    } finally { $owner.Dispose() }
}

function Invoke-Elevated([string]$Operation, [string[]]$Options = @()) {
    $programs = [Environment]::GetFolderPath('ProgramFiles')
    if ($root -ine (Join-Path $programs 'OxideIME')) {
        throw '安裝版選項需要位於 Program Files 的維護工具。'
    }
    $ps = Join-Path $PSHOME 'powershell.exe'
    $argv = @('-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass',
        '-File', ('"{0}"' -f $PSCommandPath), '-Action', $Operation) + $Options
    $start = @{ FilePath = $ps; ArgumentList = $argv; Verb = 'RunAs'; WindowStyle = 'Hidden' }
    Start-Process @start
}

function Get-DataDirectory {
    if (-not $installed) { return (Join-Path $root 'data') }
    $setting = Get-ItemProperty -LiteralPath $dataKey -Name DataDirectory -ErrorAction SilentlyContinue
    if ($setting -and $setting.DataDirectory -match '^(?:[a-zA-Z]:[\\/]|\\\\)') {
        return $setting.DataDirectory
    }
    Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'OxideIme\data'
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

function Initialize-UserData([string]$Directory) {
    [void][IO.Directory]::CreateDirectory($Directory)
    $defaults = Join-Path $root 'installer\defaults'
    Copy-UserDataFiles $defaults $Directory
    $name = 'cangjie3_custom.dict.yaml'
    $utf8 = [Text.UTF8Encoding]::new($false, $true)
    $seed = [IO.File]::ReadAllLines((Join-Path $defaults $name), $utf8)
    $stream = [IO.File]::Open((Join-Path $Directory $name), 'Open', 'ReadWrite', 'Read')
    try {
        $reader = [IO.StreamReader]::new($stream, $utf8, $false, 4096, $true)
        try { $text = $reader.ReadToEnd() }
        finally { $reader.Dispose() }
        if ([string]::IsNullOrWhiteSpace($text.TrimStart([char]0xfeff))) {
            $lines = $seed
        } else {
            $header = [regex]::Match($text, '(?m)^\uFEFF?\.\.\.\r?$')
            if (-not $header.Success) { throw '私人字庫缺少表頭結尾，請檢查 cangjie3_custom.dict.yaml。' }
            $body = $text.Substring($header.Index + $header.Length)
            $lines = @(foreach ($line in ($seed | Select-Object -Skip 2)) {
                $marker = $line.Split([char]9)[0]
                if (-not [regex]::IsMatch($body, '(?m)^' + [regex]::Escape($marker) + '\t')) { $line }
            })
        }
        if (-not $lines.Count) { return }
        $newline = [Environment]::NewLine
        $separator = if ($stream.Length -and -not $text.EndsWith([string][char]10)) { $newline } else { '' }
        $append = $utf8.GetBytes($separator + ($lines -join $newline) + $newline)
        $length = $stream.Length
        $stream.Position = $length
        try {
            $stream.Write($append, 0, $append.Length)
            $stream.Flush($true)
        } catch {
            $stream.SetLength($length)
            throw
        }
    } finally { $stream.Dispose() }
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
    if ($installed -and ($target -ieq $root -or $target.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase))) {
        throw '請在程式安裝目錄以外選擇私人資料位置。'
    }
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
    if ($release.Stage -ge 53) {
        return (Start-Process -FilePath $release.Broker -ArgumentList '--restart-broker' -WindowStyle Hidden -PassThru)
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

function Test-LolRestart([int]$GameProcessId) {
    $guard = Start-Process -FilePath $release.LolRecovery -ArgumentList '--can-restart', $GameProcessId `
        -WindowStyle Hidden -Wait -PassThru
    $guard.ExitCode -eq 0
}

function Wait-ImeBroker($Replacement) {
    $arguments = @('--check')
    if ($Replacement) { $arguments += [string]$Replacement.Id }
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($Replacement -and $Replacement.HasExited) {
            throw "新字庫服務未能啟動（結束碼 $($Replacement.ExitCode)）。"
        }
        $running = if ($Replacement) { @($Replacement) } else { @(Get-CurrentBroker) }
        if ($running.Count) {
            $ping = Start-Process -FilePath $release.Broker -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
            if ($ping.ExitCode -eq 0 -and ($running | Where-Object { -not $_.HasExited })) {
                return
            }
        }
        Start-Sleep -Milliseconds 150
    } while ($timer.Elapsed.TotalSeconds -lt 10)
    throw '字庫服務未能重新啟動。'
}

function Restart-Ime([int]$GameProcessId = 0) {
    if ($GameProcessId -and -not (Test-LolRestart $GameProcessId)) { return }
    $user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $mutex = [Threading.Mutex]::new($false, ('Local\OxideIme-Restart-' + $user + '-' + (Get-ImeProjectSuffix $root)))
    $acquired = $false
    try {
        try { $acquired = $mutex.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $acquired = $true }
        if (-not $acquired) { return }
        $replacement = Restart-DictionaryBroker
        Wait-ImeBroker $replacement
        if ($GameProcessId -and -not (Test-LolRestart $GameProcessId)) { return }

        # 字庫服務就緒後才停用 TSF，隨即用獨立程序重新啟用，縮短 Windows 暫用其他輸入法的時間。
        try {
            $released = Start-Process -FilePath $release.Broker -ArgumentList '--release-profile' -WindowStyle Hidden -Wait -PassThru
        } finally {
            $activated = Start-Process -FilePath $release.Broker -ArgumentList '--activate-profile' -WindowStyle Hidden -Wait -PassThru
        }
        if ($activated.ExitCode -ne 0) { throw 'Windows 未能重新啟用 Oxide IME。可從 Win+Space 重新選取。' }
        if ($released.ExitCode -ne 0) { throw 'Oxide IME 已啟用，Windows 未能釋放先前的輸入服務。' }
    } finally {
        if ($acquired) { $mutex.ReleaseMutex() }
        $mutex.Dispose()
    }
}

function Switch-LolEntryRestart {
    $protectedRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'OxideIME'
    if (-not $installed -or $root -ine $protectedRoot -or $release.Stage -lt 54 -or
        -not [IO.File]::Exists($release.LolRecovery)) {
        throw '請先安裝支援 LoL 入場自動重啟的 Oxide IME 正式版。'
    }
    if ($elevated) { throw '請從一般權限的應用程式設定 LoL 入場自動重啟。' }
    $name = 'LolRestartOnEntry'
    $mutex = [Threading.Mutex]::new($false, 'Local\OxideIme-LoL-EntrySettings')
    $acquired = $false
    try {
        try { $acquired = $mutex.WaitOne(2000) }
        catch [Threading.AbandonedMutexException] { $acquired = $true }
        if (-not $acquired) { return }
        if (-not (Test-Path -LiteralPath $dataKey)) { New-Item -Path $dataKey | Out-Null }
        $enabled = 1 -eq (Get-ItemPropertyValue -LiteralPath $dataKey -Name $name -ErrorAction SilentlyContinue)
        $value = [int](-not $enabled)
        New-ItemProperty -LiteralPath $dataKey -Name $name -PropertyType DWord -Value $value -Force | Out-Null
        if ($value) {
            try {
                Start-Process -FilePath $release.LolRecovery -ArgumentList '--watch-entry' -WindowStyle Hidden
            } catch {
                Set-ItemProperty -LiteralPath $dataKey -Name $name -Value 0
                throw
            }
        }
    } finally {
        if ($acquired) { $mutex.ReleaseMutex() }
        $mutex.Dispose()
    }
}

try {
    switch ($Action) {
        OpenData {
            $directory = Get-DataDirectory
            [void][IO.Directory]::CreateDirectory($directory)
            Invoke-Item -LiteralPath $directory
        }
        SelectData { Select-DataDirectory }
        InitializeData {
            if ($installed -and -not $elevated) { Initialize-UserData (Get-DataDirectory) }
        }
        CheckUpdates {
            if (-not @(Get-ImeSelectedUpdates $config).Count) {
                Show-Result '請先在定期更新設定選擇要檢查的公用資料。'
            } elseif ($installed -and -not $elevated) {
                Invoke-Elevated 'CheckUpdates'
            } else {
                $report = Join-Path $config.Data 'last-update.txt'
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
                $owner = New-DialogOwner
                try { $confirmed = $picker.ShowDialog($owner) -eq 'OK' }
                finally { $owner.Dispose() }
                if (-not $confirmed) { return }
                $lines = @(& $logScript -Action Read -Hours 168 -Limit 10000)
                [IO.File]::WriteAllLines($picker.FileName, [string[]]$lines, [Text.UTF8Encoding]::new($false))
                Show-Result "已匯出 $($lines.Count) 筆事件。"
            } finally { $picker.Dispose() }
        }
        Diagnostics {
            $channel = Get-WinEvent -ListLog 'OxideIme/Diagnostic'
            $operation = if ($channel.IsEnabled) { 'Disable' } else { 'Enable' }
            & $logScript -Action $operation -Elevate:(-not $elevated)
            if ($channel.IsEnabled) { Show-Result '已關閉詳細日誌。' }
            else { Show-Result '已開啟詳細日誌。' }
        }
        ClearLogs {
            if (-not (Show-Result '確定清空 Oxide IME 的操作及詳細日誌？清空後無法復原。' -Confirm)) { return }
            if ($installed -and -not $elevated) {
                Invoke-Elevated 'ApplyClearLogs'
            } else {
                & $logScript -Action Clear -Elevate:(-not $elevated)
                Show-Result '已清空 Oxide IME 的操作及詳細日誌。'
            }
        }
        ApplyClearLogs {
            if (-not $elevated) { throw '清空日誌需要管理員權限。' }
            & $logScript -Action Clear
            Show-Result '已清空 Oxide IME 的操作及詳細日誌。'
        }
        About {
            $activeRelease = if ($LoadedRelease) { Get-ImeRelease $LoadedRelease } else { $release }
            $version = "0.1.$($activeRelease.Stage)（$($activeRelease.Version)）"
            $text = @("Oxide IME $version $Architecture".Trim(), 'Windows TSF 倉頡三代及粵拼輸入法',
                "資料目錄　$(Get-DataDirectory)") -join [Environment]::NewLine
            Show-Result $text
        }
        Restart { Restart-Ime }
        WatchLoL { Switch-LolEntryRestart }
        RestartForLoL {
            if ($GameProcessId -and $installed -and $release.Stage -ge 54 -and -not $elevated) {
                Restart-Ime $GameProcessId
            }
        }
    }
} catch {
    if ($Action -in 'InitializeData','RestartForLoL') { [Console]::Error.WriteLine($_.Exception.Message) }
    else { Show-Result $_.Exception.Message -ErrorIcon }
    exit 1
}
