# 公用資料更新的預設值、排程及設定檔，由安裝與維護共用。
$ImeUpdateGroups = [ordered]@{
    opencc = 'OpenCC 繁轉簡字詞表'
    jyutping = 'Rime Cantonese 粵拼及 CanCLID 讀音'
    ranking = '香港常用字及字頻'
    cangjie = 'Cangjie3-Plus 公用倉頡字庫'
}
$ImeUpdateIntervals = [ordered]@{
    '7' = '每週（星期日 04:00）'
    '1' = '每天（04:00）'
    '14' = '每 14 天（04:00）'
    '30' = '每 30 天（04:00）'
    '0' = '只手動檢查'
}

function Get-ImeUpdateConfig([string]$Root, [bool]$Installed) {
    $root = [IO.Path]::GetFullPath($Root).TrimEnd('\')
    $settings = $root
    $data = Join-Path $root 'data'
    $task = 'RustImePublicData'
    if (-not $Installed) {
        $settings = Join-Path $root 'work'
        $data = Join-Path $settings 'public-updates'
        $task += '-' + (Get-ImeProjectSuffix $root)
    }
    [pscustomobject]@{
        Installed = $Installed
        Settings = $settings
        Data = $data
        Task = $task
        Outputs = (Join-Path $root 'outputs') + '\'
        Policy = Join-Path $settings 'update-policy.txt'
        Interval = Join-Path $settings 'update-interval.txt'
    }
}

function Get-ImeSelectedUpdates($Config) {
    if (Test-Path -LiteralPath $Config.Policy -PathType Leaf) {
        [IO.File]::ReadAllText($Config.Policy).Split([char]10) |
            ForEach-Object { $_.Trim() } | Where-Object { $_ }
    } elseif (-not $Config.Installed) {
        'opencc', 'jyutping', 'ranking'
    }
}

function Get-ImeUpdateInterval($Config) {
    if (Test-Path -LiteralPath $Config.Interval -PathType Leaf) {
        $stored = [IO.File]::ReadAllText($Config.Interval).Trim()
        if ($ImeUpdateIntervals.Contains($stored)) { return [int]$stored }
    }
    return 7
}

function Get-ImeUpdateTask($Config) {
    $task = Get-ScheduledTask -TaskName $Config.Task -TaskPath '\' -ErrorAction SilentlyContinue
    if ($task) {
        $actions = @($task.Actions)
        if ($actions.Count -ne 1 -or -not $actions[0].Execute -or
            [IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($actions[0].Execute)) -ine $Config.Outputs.TrimEnd('\') -or
            [IO.Path]::GetFileName($actions[0].Execute) -notmatch '^(rust|oxide)_ime_broker_stage[1-9][0-9]{0,2}\.exe$' -or
            $actions[0].Arguments -ne '--update-public') {
            throw '同名公用資料排程不屬於此安裝。'
        }
    }
    $task
}

function Remove-ImeUpdateTask($Config) {
    $task = Get-ImeUpdateTask $Config
    if ($task) {
        if ($task.State -eq 'Running') { Stop-ScheduledTask -InputObject $task }
        Unregister-ScheduledTask -InputObject $task -Confirm:$false
    }
}

function Set-ImePublicUpdates($Config, [string]$Broker, [string[]]$Updates, [int]$Days, [scriptblock]$After) {
    if (-not $ImeUpdateIntervals.Contains([string]$Days) -or
        ($Updates | Where-Object { $_ -cnotin $ImeUpdateGroups.Keys })) {
        throw '公用資料更新選項無效。'
    }
    $oldTask = Get-ImeUpdateTask $Config
    $oldXml = if ($oldTask) { Export-ScheduledTask -TaskName $Config.Task -TaskPath '\' }
    $previous = @{}
    foreach ($file in @($Config.Policy, $Config.Interval)) {
        if (Test-Path -LiteralPath $file -PathType Leaf) { $previous[$file] = [IO.File]::ReadAllText($file) }
    }
    try {
        if ($oldTask) { Remove-ImeUpdateTask $Config }
        [void][IO.Directory]::CreateDirectory($Config.Settings)
        [IO.File]::WriteAllText($Config.Policy, ($Updates -join [char]10), [Text.Encoding]::ASCII)
        [IO.File]::WriteAllText($Config.Interval, [string]$Days, [Text.Encoding]::ASCII)
        if ($Config.Installed -and $Updates.Count) {
            [void][IO.Directory]::CreateDirectory($Config.Data)
            $acl = Get-Acl -LiteralPath $Config.Data
            # LocalService 可建立暫存及替換公用檔案。安裝目錄和排程設定不在此 ACL 範圍。
            $service = [Security.Principal.SecurityIdentifier]::new('S-1-5-19')
            $acl.SetAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
                $service, 'ReadAndExecute, CreateFiles', 'None', 'None', 'Allow'))
            $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
                $service, 'Modify', 'ObjectInherit', 'InheritOnly, NoPropagateInherit', 'Allow'))
            foreach ($sid in @('S-1-15-2-1', 'S-1-15-2-2')) {
                $rule = [Security.AccessControl.FileSystemAccessRule]::new(
                    [Security.Principal.SecurityIdentifier]::new($sid), 'ReadAndExecute',
                    'ContainerInherit, ObjectInherit', 'None', 'Allow')
                $acl.SetAccessRule($rule)
            }
            Set-Acl -LiteralPath $Config.Data -AclObject $acl
        }
        if ($Updates.Count -and $Days) {
            $action = New-ScheduledTaskAction -Execute $Broker -Argument '--update-public'
            $time = [datetime]::Today.AddHours(4)
            $trigger = if ($Days -eq 7) {
                New-ScheduledTaskTrigger -Weekly -DaysOfWeek Sunday -At $time
            } else {
                New-ScheduledTaskTrigger -Daily -DaysInterval $Days -At $time
            }
            $principal = if ($Config.Installed) {
                New-ScheduledTaskPrincipal -UserId 'S-1-5-19' -LogonType ServiceAccount
            } else {
                $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
                New-ScheduledTaskPrincipal -UserId $sid -LogonType Interactive -RunLevel Limited
            }
            $taskSettings = @{
                MultipleInstances = 'IgnoreNew'; StartWhenAvailable = $true
                AllowStartIfOnBatteries = $true; DontStopIfGoingOnBatteries = $true
                ExecutionTimeLimit = (New-TimeSpan -Minutes 15)
            }
            $settings = New-ScheduledTaskSettingsSet @taskSettings
            $task = @{
                TaskName = $Config.Task; TaskPath = '\'; Action = $action
                Trigger = $trigger; Principal = $principal; Settings = $settings
                Description = '定期檢查 Oxide IME 的公用資料'; Force = $true
            }
            Register-ScheduledTask @task | Out-Null
        }
        if ($After) { & $After }
    } catch {
        $failure = $_
        try {
            Remove-ImeUpdateTask $Config
            foreach ($file in @($Config.Policy, $Config.Interval)) {
                if ($previous.ContainsKey($file)) {
                    [IO.File]::WriteAllText($file, $previous[$file], [Text.Encoding]::ASCII)
                } elseif (Test-Path -LiteralPath $file -PathType Leaf) {
                    Remove-Item -LiteralPath $file
                }
            }
            if ($oldXml) {
                Register-ScheduledTask -TaskName $Config.Task -TaskPath '\' -Xml $oldXml -Force | Out-Null
            }
        } catch { throw "無法套用設定。$($failure.Exception.Message)；還原排程失敗。$($_.Exception.Message)" }
        throw $failure
    }
}
