#requires -Version 5.1
[CmdletBinding()]
param(
    [ValidateRange(5, 120)][int]$Seconds = 45,
    [string]$OutputDirectory = $PSScriptRoot,
    [switch]$NoPrompt
)

$ErrorActionPreference = 'Stop'

function Convert-OxideEvent($Event) {
    if ($Event.Id -notin 1, 2, 3, 4 -or $Event.Properties.Count -ne 5 -or
        $Event.Properties[1].Value -ne 'notepad++.exe') { return }

    $release = [string]$Event.Properties[0].Value
    $component = [string]$Event.Properties[2].Value
    $operation = [string]$Event.Properties[3].Value
    $keyFields = @('probe', 'eaten', 'decision', 'ctrl', 'ascii_before', 'ascii_after',
        'composing_before', 'composing_after', 'message_ms')
    $editFields = @('edit_id', 'request_hr', 'session_hr', 'callback_ran', 'async', 'anchor', 'elapsed_ms')
    $names = switch ("$component/$operation") {
        'tsf/activate' { @('hresult', 'flags', 'ascii_mode') }
        'tsf/deactivate' { @('hresult') }
        'tsf/focus' { @('foreground') }
        'tsf/document_focus' { @('has_document', 'had_composition', 'same_composition_context') }
        { $_ -in 'tsf/push_context', 'tsf/pop_context' } { @('had_composition') }
        { $_ -in 'tsf/initial_modes', 'tsf/mode_change' } { @('ascii_mode', 'input_mode') }
        { $_ -in 'tsf/npp_test_key_down', 'tsf/npp_key_down' } { $keyFields }
        { $_ -in 'edit/preedit', 'edit/commit', 'edit/insert', 'edit/cancel', 'edit/cancel_external' } { $editFields }
        { $_ -in 'edit/edit_retry_discarded', 'edit/edit_retry_complete' } { @('edit_id', 'hresult') }
        { $_ -in 'edit/end_composition', 'edit/host_terminated_cancelled_composition' } { @('hresult') }
        { $_ -in 'tsf/composition_terminated', 'tsf/composition_click_cancel', 'edit/input_queue_full' } { @('') }
        default { return }
    }

    $values = [ordered]@{}
    $raw = [string]$Event.Properties[4].Value
    if ($raw.Length -le 2048) {
        try {
            $details = ConvertFrom-Json -InputObject $raw -ErrorAction Stop
            foreach ($name in $names) {
                if (!$name -or $details -isnot [pscustomobject]) { continue }
                $value = $details.PSObject.Properties[$name].Value
                if ($value -is [int] -or $value -is [long]) { $values[$name] = $value }
            }
        } catch {
            # 保留時間與已知事件名稱，省略無法解析的欄位。
        }
    }
    [ordered]@{
        utc = $Event.TimeCreated.ToUniversalTime().ToString('o'); kind = 'oxide'
        pid = $Event.ProcessId; tid = $Event.ThreadId
        release = $(if ($release -match '^\d{1,4}\.\d{1,4}(?:\.\d{1,4})?$') { $release })
        component = $component; operation = $operation; values = $values
    }
}

function Read-FocusedOxideEvents($Windows, $Rows) {
    $status = [ordered]@{}
    foreach ($channel in 'OxideIme/Operational', 'OxideIme/Diagnostic') {
        if (!$Windows.Count) {
            $status[$channel] = 'no_focused_editor'
            continue
        }
        try {
            if (!(Get-WinEvent -ListLog $channel -ErrorAction Stop).IsEnabled) {
                $status[$channel] = 'disabled'
                continue
            }
        } catch {
            $status[$channel] = 'read_error'
            continue
        }
        $status[$channel] = 'ok'
        $remaining = 1000
        foreach ($window in $Windows) {
            $start = $window.Start.ToString('o')
            $stop = $window.End.ToString('o')
            $xpath = "*[System[Provider[@Guid='{9D7644E6-4F13-49A1-91CF-2F64C80C24B7}'] and Execution[@ProcessID=$($window.Pid) and @ThreadID=$($window.Tid)] and TimeCreated[@SystemTime >= '$start' and @SystemTime <= '$stop']]]"
            try {
                Get-WinEvent -LogName $channel -FilterXPath $xpath -MaxEvents ($remaining + 1) -ErrorAction Stop | ForEach-Object {
                    $record = $_
                    try {
                        if ($remaining -gt 0) {
                            $row = Convert-OxideEvent $record
                            if ($row) { $Rows.Add($row) }
                        }
                        $remaining--
                    } finally {
                        $record.Dispose()
                    }
                }
            } catch {
                if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound,*') {
                    $status[$channel] = 'read_error'
                    break
                }
            }
            if ($remaining -le 0) {
                $status[$channel] = 'event_limit'
                break
            }
        }
    }
    $status
}

if (-not ('OxideImeNppCopyMonitor' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class OxideImeNppCopyMonitor {
    [StructLayout(LayoutKind.Sequential)]
    struct GuiThreadInfo {
        public uint Size, Flags;
        public IntPtr Active, Focus, Capture, MenuOwner, MoveSize, Caret;
        public int Left, Top, Right, Bottom;
    }

    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref GuiThreadInfo info);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr window, uint flags);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder name, int capacity);
    [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);

    public sealed class FocusWindow {
        public DateTime Start, End;
        public uint Pid, Tid;
    }

    public sealed class Marker {
        public DateTime Utc;
        public uint Pid, Tid, ObservedMs;
        public int Trial, Probe;
        public bool CtrlDown;
    }

    public sealed class CaptureResult {
        public DateTime Start, End;
        public readonly List<FocusWindow> Windows = new List<FocusWindow>();
        public readonly List<Marker> Markers = new List<Marker>();
        public bool CapacityReached;
    }

    static readonly int GuiThreadInfoSize = Marshal.SizeOf(typeof(GuiThreadInfo));

    static IntPtr CurrentEditor(IntPtr main, uint thread) {
        GuiThreadInfo info = new GuiThreadInfo { Size = (uint)GuiThreadInfoSize };
        // 選單與拖曳期間，編輯區可能保持焦點控制項，但鍵盤不再交給它。
        if (!GetGUIThreadInfo(thread, ref info) || (info.Flags & 0x1e) != 0 ||
            info.Focus == IntPtr.Zero || GetAncestor(info.Focus, 2) != main) return IntPtr.Zero;
        return info.Focus;
    }

    static bool HasClass(IntPtr window, string expected, StringBuilder name) {
        return GetClassName(window, name, name.Capacity) == expected.Length && name.ToString() == expected;
    }

    public static CaptureResult Capture(int seconds, Dictionary<uint, EventWaitHandle> gates) {
        CaptureResult result = new CaptureResult { Start = DateTime.UtcNow };
        Stopwatch timer = Stopwatch.StartNew();
        StringBuilder name = new StringBuilder(32);
        FocusWindow window = null;
        IntPtr activeEditor = IntPtr.Zero;
        bool cWasDown = false, fWasDown = false;
        int trial = 0, probe = 0;
        long probeDeadline = -1;
        try {
            while (timer.ElapsedMilliseconds < seconds * 1000L) {
                DateTime now = DateTime.UtcNow;
                IntPtr main = GetForegroundWindow();
                uint pid = 0, tid = 0;
                IntPtr editor = IntPtr.Zero;
                if (main != IntPtr.Zero) {
                    tid = GetWindowThreadProcessId(main, out pid);
                    if (tid != 0 && gates.ContainsKey(pid)) {
                        editor = CurrentEditor(main, tid);
                        if (editor != IntPtr.Zero && (window == null || window.Pid != pid ||
                            window.Tid != tid || activeEditor != editor)) {
                            uint editorPid;
                            if (GetWindowThreadProcessId(editor, out editorPid) != tid || editorPid != pid ||
                                !HasClass(main, "Notepad++", name) || !HasClass(editor, "Scintilla", name)) {
                                editor = IntPtr.Zero;
                            }
                        }
                    }
                }

                if (window != null && (editor != activeEditor || pid != window.Pid || tid != window.Tid)) {
                    window.End = now;
                    gates[window.Pid].Reset();
                    window = null;
                    probeDeadline = -1;
                }
                if (editor != IntPtr.Zero) {
                    // 只取約定的 Ctrl+C 及測試鍵狀態，報告使用操作標記。
                    uint observedMs = unchecked((uint)Environment.TickCount);
                    bool ctrl = GetAsyncKeyState(0x11) < 0;
                    bool cDown = GetAsyncKeyState(0x43) < 0;
                    bool fDown = GetAsyncKeyState(0x46) < 0;
                    if (GetForegroundWindow() == main && CurrentEditor(main, tid) == editor) {
                        if (window == null) {
                            if (result.Windows.Count == 24) { result.CapacityReached = true; break; }
                            window = new FocusWindow { Start = now, Pid = pid, Tid = tid };
                            result.Windows.Add(window);
                            activeEditor = editor;
                            gates[pid].Set();
                        } else if (ctrl && cDown && !cWasDown) {
                            if (result.Markers.Count >= 48) { result.CapacityReached = true; break; }
                            probe = 0;
                            trial++;
                            probeDeadline = timer.ElapsedMilliseconds + 5000;
                            result.Markers.Add(new Marker { Utc = now, Pid = pid, Tid = tid, ObservedMs = observedMs,
                                Trial = trial, Probe = 0, CtrlDown = true });
                        } else if (fDown && !fWasDown && probe < 2 && timer.ElapsedMilliseconds <= probeDeadline) {
                            if (result.Markers.Count >= 48) { result.CapacityReached = true; break; }
                            result.Markers.Add(new Marker { Utc = now, Pid = pid, Tid = tid, ObservedMs = observedMs,
                                Trial = trial, Probe = ++probe, CtrlDown = ctrl });
                        }
                        cWasDown = cDown;
                        fWasDown = fDown;
                    }
                }
                Thread.Sleep(5);
            }
        } finally {
            result.End = DateTime.UtcNow;
            if (window != null) {
                window.End = result.End;
                gates[window.Pid].Reset();
            }
        }
        return result;
    }
}
'@
}

$session = (Get-Process -Id $PID).SessionId
$targets = @(Get-Process -Name 'notepad++' -ErrorAction SilentlyContinue | Where-Object SessionId -eq $session)
if (!$targets.Count) { throw '請先開啟 Notepad++ 並準備一個暫存分頁，再執行採證腳本。' }

$outputPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
[void][IO.Directory]::CreateDirectory($outputPath)
$gates = [Collections.Generic.Dictionary[uint32, Threading.EventWaitHandle]]::new()
try {
    foreach ($target in $targets) {
        $created = $false
        $gate = [Threading.EventWaitHandle]::new($false, [Threading.EventResetMode]::ManualReset,
            "Local\OxideIme.NppCopyTrace.$($target.Id)", [ref]$created)
        if (!$created) {
            $gate.Dispose()
            throw '已經有 Notepad++ 採證正在執行。請等該次結束後再試。'
        }
        $gates.Add([uint32]$target.Id, $gate)
    }
    Write-Host "採證開始，共 $Seconds 秒。切回 Notepad++ 的測試分頁，保持 Oxide 倉頡中文模式。"
    Write-Host '對已選取的測試文字按 Ctrl+C，照平常速度按一次 f，觀察後再按一次 f。'
    $capture = [OxideImeNppCopyMonitor]::Capture($Seconds, $gates)
} finally {
    foreach ($gate in $gates.Values) { $gate.Dispose() }
}

$rows = [Collections.Generic.List[object]]::new()
foreach ($window in $capture.Windows) {
    $rows.Add([ordered]@{ utc = $window.Start.ToString('o'); kind = 'editor_focus'; pid = $window.Pid; tid = $window.Tid })
    $rows.Add([ordered]@{ utc = $window.End.ToString('o'); kind = 'editor_end'; pid = $window.Pid; tid = $window.Tid })
}
foreach ($marker in $capture.Markers) {
    $kind = @('copy_shortcut', 'first_probe', 'second_probe')[$marker.Probe]
    $rows.Add([ordered]@{
        utc = $marker.Utc.ToString('o'); kind = $kind; pid = $marker.Pid; tid = $marker.Tid
        trial = $marker.Trial; ctrl_down = $marker.CtrlDown; observed_ms = $marker.ObservedMs
    })
}
Start-Sleep -Milliseconds 350
$channels = Read-FocusedOxideEvents $capture.Windows $rows
$keyEvents = @($rows | Where-Object operation -in 'npp_test_key_down', 'npp_key_down').Count
$keyStatus = if ($keyEvents) { 'observed' }
elseif (!$capture.Windows.Count) { 'no_focused_editor' }
elseif ($channels['OxideIme/Diagnostic'] -ne 'ok') { 'diagnostic_log_incomplete' }
else { 'absent_or_unsupported' }
$outcome = 'unreported'
if (!$NoPrompt -and ![Console]::IsInputRedirected) {
    Write-Host '採證已結束，請回到 PowerShell。輸入 1＝第一鍵出現英文字母、第二鍵恢復組字，2＝兩鍵都正常組字，3＝其他結果或未完成。'
    $outcome = switch (Read-Host '測試結果，直接按 Enter 可略過') {
        '1' { 'first_literal_second_composed' }
        '2' { 'both_composed' }
        '3' { 'other_or_incomplete' }
        default { 'unreported' }
    }
}
$summary = [ordered]@{
    utc = $capture.Start.ToString('o'); kind = 'summary'; schema = 1
    end_utc = $capture.End.ToString('o'); seconds = $Seconds; editor_windows = $capture.Windows.Count
    sampled_markers = $capture.Markers.Count; sample_limit_reached = $capture.CapacityReached
    channels = $channels; oxide_key_events = $keyEvents
    key_event_status = $keyStatus
    outcome = $outcome
}
$lines = @($summary | ConvertTo-Json -Compress -Depth 5) + @($rows | Sort-Object -Property { $_.utc } |
    ForEach-Object { $_ | ConvertTo-Json -Compress -Depth 5 })
$report = Join-Path $outputPath ('OxideIme-Npp-CopyTrace-{0:yyyyMMdd-HHmmssfff}.jsonl' -f $capture.Start.ToLocalTime())
[IO.File]::WriteAllLines($report, [string[]]$lines, [Text.UTF8Encoding]::new($false))
if (!$capture.Windows.Count) { Write-Warning '這次沒有偵測到 Notepad++ 編輯區在前景。請用暫存分頁再試一次。' }
elseif (!$capture.Markers.Count) { Write-Warning '沒有取樣到 Ctrl+C。請在編輯區有焦點時再試一次。' }
Write-Host "請交回此檔案 $report"
