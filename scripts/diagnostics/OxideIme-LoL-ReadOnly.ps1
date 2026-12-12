#requires -Version 5.1
[CmdletBinding()]
param(
    [ValidateRange(5,900)][int]$Seconds = 360,
    [string]$OutputDirectory,
    [ValidateRange(1,2147483647)][int[]]$ControlProcessId = @(),
    [switch]$CompareNative
)

function Get-ImageLeaf([string]$Value) {
    ($Value.Trim().Trim('"') -split '[\\/]')[-1]
}

function Get-IdNumber([string]$Value) {
    $number = [uint64]0
    if ($Value -match '^0x([a-f0-9]+)$') {
        if ([uint64]::TryParse($Matches[1], [Globalization.NumberStyles]::HexNumber, $null, [ref]$number)) { return $number }
    } elseif ([uint64]::TryParse($Value, [ref]$number)) { return $number }
    return $null
}

function Get-ImeKind([string]$Image, $Registered) {
    if ($Image -match '^oxide_ime(?:_v[1-9]\d*\.\d+(?:\.\d+)?(?:_x86)?)?\.dll$') { return 'oxide' }
    if ($Image -match '^weasel(?:x64|x86|arm64x?|t(?:x64|x86)?)?\.(?:dll|ime)$') { return 'rime' }
    foreach ($entry in $Registered) {
        if ($entry.ime -eq 'microsoft_cht' -and $entry.image -eq $Image -and $Image) { return $entry.ime }
    }
}

function Get-EventFields([xml]$Xml) {
    $result = @{}
    foreach ($node in $Xml.SelectNodes("/*[local-name()='Event']/*[local-name()='EventData' or local-name()='UserData']//*[not(*)]")) {
        $key = $node.GetAttribute('Name')
        if (-not $key -and $node.LocalName -ne 'Data') { $key = $node.LocalName }
        if ($key) { $result[$key] = $node.InnerText }
    }
    $result
}

function Get-EventDetails($Fields, [string[]]$Names) {
    $result = [ordered]@{}
    foreach ($name in $Names) {
        $value = [string]$Fields[$name]
        if ($value -match '^(?:-?\d{1,20}|0x[0-9a-f]{1,16}|[0-9a-f]{8})$') { $result[$name] = $value }
    }
    $result
}

function Format-TraceUtc([datetime]$Value) {
    $Value.ToUniversalTime().ToString('o', [Globalization.CultureInfo]::InvariantCulture)
}

function Get-TracePhaseKeys([bool]$Compare) {
    if ($Compare) {
        return @{ D1 = 'native_first'; D2 = 'oxide'; D3 = 'native_return'; Y = 'input_ok'; N = 'input_failed' }
    }
    @{ D0 = 'desktop'; D1 = 'first_match'; D2 = 'after_restart'; D3 = 'after_switch'; Y = 'input_ok'; N = 'input_failed' }
}

function Get-ImeForGuid([string]$Value, $Guids) {
    foreach ($kind in $Guids.Keys) {
        if ($Value.Trim('{}') -eq $Guids[$kind]) { return $kind }
    }
    return $null
}

function Resolve-TsfIdentity([int]$Id, [string]$Guid, $Classes, $Profiles) {
    if ($Id -eq 75) {
        $ime = Get-ImeForGuid $Guid $Profiles
        if ($ime) { return @{ ime = $ime; identity = 'profile' } }
    }
    $ime = Get-ImeForGuid $Guid $Classes
    if ($ime) { return @{ ime = $ime; identity = 'class' } }
    return $null
}

function Resolve-WindowsComServer([string]$Command, [string]$WindowsDirectory) {
    $expanded = [Environment]::ExpandEnvironmentVariables($Command).Trim()
    if ($expanded -notmatch '^(?:"([^"]+\.(?:exe|dll))"|([^"]+?\.(?:exe|dll)))(?:\s|$)') { return $null }
    $path = $Matches[1] + $Matches[2]
    if ($path -notmatch '^[a-z]:[\\/]') { return $null }
    $full = [IO.Path]::GetFullPath($path)
    if ($full.StartsWith($WindowsDirectory.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) { return $full }
    return $null
}

function Read-PeIdentity([string]$Path) {
    $file = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete)
    $reader = [IO.BinaryReader]::new($file)
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d -or $file.Length -lt 64) { throw 'Invalid DOS header' }
        $file.Position = 60
        $offset = [long]$reader.ReadUInt32()
        if ($offset -gt ($file.Length - 84)) { throw 'Invalid PE offset' }
        $file.Position = $offset
        if ($reader.ReadUInt32() -ne 0x4550) { throw 'Invalid PE header' }
        $machine = $reader.ReadUInt16()
        $null = $reader.ReadUInt16()
        $stamp = $reader.ReadUInt32()
        $file.Position = $offset + 20
        if ($reader.ReadUInt16() -lt 60) { throw 'Invalid optional header' }
        $file.Position = $offset + 24
        if ($reader.ReadUInt16() -notin 0x10b,0x20b) { throw 'Invalid PE type' }
        $file.Position = $offset + 40
        $entry = $reader.ReadUInt32()
        $file.Position = $offset + 80
        $size = $reader.ReadUInt32()
        if ($size -eq 0 -or $entry -ge $size) { throw 'Invalid image size or entry point' }
        [ordered]@{ machine = $machine; timestamp = $stamp; entry_rva = $entry; image_size = $size }
    } finally { $reader.Dispose() }
}

function Get-ImeRegistrations($Classes) {
    foreach ($view in 'Registry64','Registry32') {
        $root = [Microsoft.Win32.RegistryKey]::OpenBaseKey('ClassesRoot', $view)
        try {
            foreach ($kind in $Classes.Keys) {
                $data = [ordered]@{ ime = $kind; view = $view; status = 'not_registered' }
                try {
                    $baseKey = 'CLSID\{{{0}}}' -f $Classes[$kind]
                    $key = $root.OpenSubKey("$baseKey\InprocServer32")
                    $server = 'InprocServer32'
                    if ($null -eq $key -and $kind -eq 'microsoft_cht') {
                        $server = 'LocalServer32'
                        $key = $root.OpenSubKey("$baseKey\$server")
                    }
                    if ($null -ne $key) {
                        try { $command = [string]$key.GetValue('') }
                        finally { $key.Dispose() }
                        $data.server = $server
                        $path = if ($kind -eq 'microsoft_cht') {
                            Resolve-WindowsComServer $command $env:WINDIR
                        } else { [Environment]::ExpandEnvironmentVariables($command).Trim('"') }
                        $image = Get-ImageLeaf $path
                        if (($kind -eq 'microsoft_cht' -and $path) -or (Get-ImeKind $image) -eq $kind) {
                            $data.image = $image
                            (Read-PeIdentity $path).GetEnumerator() | ForEach-Object { $data[$_.Key] = $_.Value }
                            $data.status = 'ok'
                        } else { $data.status = 'unexpected_registered_name' }
                    }
                } catch { $data.status = 'cannot_read_image' }
                $data
            }
        } finally { $root.Dispose() }
    }
}

function Update-ImageMap($Rows, $Active, $Registered, [datetime]$Utc, [int]$Id, $Fields, $Tid) {
    $image = Get-ImageLeaf $Fields.ImageName
    $ime = Get-ImeKind $image $Registered
    if (-not $ime) { return }
    $target = Get-IdNumber $Fields.ProcessID
    $base = Get-IdNumber $Fields.ImageBase
    if (-not $target -or -not $base) { return }
    $key = '{0}:{1}' -f $target,$base
    if ($Id -eq 6) {
        $open = $Active[$key]
        if ($null -eq $open -or $open.image -ne $image) { return }
        $open.until = $Utc
        $Rows.Add([ordered]@{ utc = $Utc; kind = 'image_unload'; pid = $target; tid = $Tid; ime = $ime; image = $image; attempt = $open.attempt })
        $Active.Remove($key)
        return
    }
    $stamp = Get-IdNumber $Fields.TimeDateStamp
    $size = Get-IdNumber $Fields.ImageSize
    $entry = @($Registered | Where-Object {
        $_.image -eq $image -and $null -ne $stamp -and $_.timestamp -eq $stamp -and $_.image_size -eq $size
    } | ForEach-Object { $_.entry_rva } | Select-Object -Unique)
    if ($Active.ContainsKey($key)) { $Active[$key].until = $Utc }
    $row = [ordered]@{
        utc = $Utc; kind = 'image_map'; pid = $target; tid = $Tid; ime = $ime; image = $image
        attempt = 1 + $Rows.Count; entry_known = $entry.Count -eq 1 -and $entry[0] -gt 0
        base = $base; size = $size; until = $null; entry_rva = $null
    }
    if ($row.entry_known) { $row.entry_rva = $entry[0] }
    $Rows.Add($row)
    $Active[$key] = $row
}

function Get-AccessViolation($Fields, [string]$Payload) {
    $address = Get-IdNumber $Fields.VirtualAddress
    $instruction = Get-IdNumber $Fields.ProgramCounter
    if ($null -ne $instruction -and $null -ne $address) { return @($address,$instruction) }
    if ($Payload -notmatch '^(?:[0-9a-f]{16}|[0-9a-f]{32})$') { return }
    $bytes = [byte[]]@(for ($offset = 0; $offset -lt $Payload.Length; $offset += 2) {
        [Convert]::ToByte($Payload.Substring($offset, 2), 16)
    })
    if ($bytes.Length -eq 16) { return @([BitConverter]::ToUInt64($bytes, 0), [BitConverter]::ToUInt64($bytes, 8)) }
    @([BitConverter]::ToUInt32($bytes, 0), [BitConverter]::ToUInt32($bytes, 4))
}

function Add-ImageFault($Maps, $Faults, [datetime]$Utc, $Target, $Tid, $Instruction, $Address) {
    foreach ($map in $Maps) {
        if ($map.kind -ne 'image_map' -or $map.pid -ne $Target -or $Utc -lt $map.utc -or
            ($map.until -and $Utc -ge $map.until) -or -not $map.size) { continue }
        $inInstruction = $Instruction -ge $map.base -and $Instruction -lt ($map.base + $map.size)
        $inAddress = $Address -ge $map.base -and $Address -lt ($map.base + $map.size)
        if (-not ($inInstruction -or $inAddress)) { continue }
        $isEntry = $map.entry_known -and $Instruction -eq ($map.base + $map.entry_rva)
        $atEntry = $map.entry_known -and $Address -eq ($map.base + $map.entry_rva)
        $Faults.Add([ordered]@{
            utc = $Utc; kind = 'access_violation'; pid = $Target; tid = $Tid; ime = $map.ime; image = $map.image
            attempt = $map.attempt; entry_known = $map.entry_known
            instruction_in_image = $inInstruction; address_in_image = $inAddress
            entry_instruction = $isEntry; entry_address = $atEntry
        })
    }
}

if ($MyInvocation.InvocationName -eq '.') { return }
$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitProcess) { throw '請使用 64 位元 PowerShell。' }
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw '啟動 Windows ETW 需要管理員 PowerShell。'
}

$classes = @{ oxide = '4BD0700E-5DD1-4310-A9D2-F3D579D54730'; rime = 'A3F4CDED-B1E9-41EE-9CA6-7B4D0DE6CB0A' }
$profiles = @{ oxide = '21A75529-20A1-4CF2-B7D8-1BB94267E1C9'; rime = '3D02CAB6-2B8E-4781-BA20-1C9267529467' }
if ($CompareNative) {
    # Microsoft [MS-RDPERP] 2.2.2.11.6.2. GUID_CHTIME 亦供速成使用。
    $classes.microsoft_cht = '531FDEBF-9B4C-4A43-A2AA-960E8FCDC732'
    $profiles.microsoft_cangjie = '4BDF9F03-C7D3-11D4-B2AB-0080C882687E'
}
$registered = @(Get-ImeRegistrations $classes)
$hostPattern = '^(?:League of Legends|notepad|notepad\+\+)\.exe$'
$contextImages = @()
if ($CompareNative) {
    $contextImages = @('ctfmon.exe','TextInputHost.exe') + @($registered | Where-Object {
        $_.ime -eq 'microsoft_cht' -and $_.server -eq 'LocalServer32' -and $_.image -match '^[a-z0-9_.-]+\.exe$'
    } | ForEach-Object image | Select-Object -Unique)
}
$providers = [ordered]@{
    kernel = [guid]'22FB2CD6-0E7B-422B-A0C7-2FAD1FD0E716'
    loader = [guid]'B059B83F-D946-4B13-87CA-4292839DC2F2'
    com_class = [guid]'D4263C98-310C-4D97-BA39-B55354F08584'
    com_perf = [guid]'B8D6861B-D20F-4EEC-BBAE-87E0DD80602B'
    tsf = [guid]'4FBA1227-F606-4E5F-B9E8-FAB9AB5740F3'
    oxide = [guid]'9D7644E6-4F13-49A1-91CF-2F64C80C24B7'
}
$faultProvider = [guid]'3d6fa8d3-fe05-11d0-9dda-00c04fd7ba7c'
# TSF Perf + OOPIME contain TIP start/stop events and profile activation, without Editing.
$keywords = @{ kernel = 0x50; loader = 0; com_class = 16; com_perf = 0; tsf = 0x02020000; oxide = 0 }
$tsfIds = @(1,2,5,7,8,9,19,20,21,22,75)
if ($CompareNative) {
    $keywords.tsf = $keywords.tsf -bor 0x00100000 # Focus
    $tsfIds += @(31,32,33,34)
}

function Get-EventErrorCode($Failure) {
    if ($Failure.Exception.InnerException -is [ComponentModel.Win32Exception]) {
        return $Failure.Exception.InnerException.NativeErrorCode
    }
    ($Failure.FullyQualifiedErrorId -split ',', 2)[0]
}

function New-TraceQuery($Path, $Guids, $Predicate) {
    $filter = ($Guids | ForEach-Object { "Provider[@Guid='$_']" }) -join ' or '
    if ($Predicate) { $filter = "($filter) and ($Predicate)" }
    @{ Path = $Path; Oldest = $true; FilterXPath = "*[System[$filter]]"; ErrorAction = 'Stop' }
}

function Get-VanguardFiles([datetime]$Since) {
    $root = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Riot Vanguard'
    $data = [ordered]@{ kind = 'vanguard'; services = [ordered]@{}; log_status = 'unknown'; files = @() }
    foreach ($name in 'vgc','vgk') {
        $service = Get-Service -Name $name -ErrorAction SilentlyContinue
        $binary = Join-Path $root $(if ($name -eq 'vgc') { 'vgc.exe' } else { 'vgk.sys' })
        $version = $null
        if (Test-Path -LiteralPath $binary -PathType Leaf) {
            try { $version = [Diagnostics.FileVersionInfo]::GetVersionInfo($binary).FileVersion } catch {}
        }
        $data.services[$name] = @{ state = $(if ($service) { $service.Status.ToString() } else { 'not_visible' }); file_version = $version }
    }
    try {
        $data.files = @(Get-ChildItem -LiteralPath (Join-Path $root 'Logs') -File -ErrorAction Stop |
            Where-Object { $_.Name -match '^vg[ck][a-z0-9_.-]*\.log$' -and $_.LastWriteTimeUtc -ge $Since } |
            Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 16 | ForEach-Object {
                @{ name = $_.Name; created_utc = Format-TraceUtc $_.CreationTimeUtc; modified_utc = Format-TraceUtc $_.LastWriteTimeUtc; bytes = $_.Length }
            })
        $data.log_status = 'metadata_only'
    } catch { $data.log_status = Get-EventErrorCode $_ }
    $data
}

function Read-EventChannels($CaptureStart, $CaptureEnd, $OutputRows) {
    $channels = [ordered]@{
        'Microsoft-Windows-CodeIntegrity/Operational' = @{ Id = @(3004,3033,3034,3076,3077,3089) }
        'Microsoft-Windows-Security-Mitigations/KernelMode' = @{ Id = 1..24 }
        'Microsoft-Windows-Security-Mitigations/UserMode' = @{ Id = 1..24 }
        'Microsoft-Windows-WER-Diag/Operational' = @{ Id = @(5) }
        'Microsoft-Windows-Sysmon/Operational' = @{ Id = @(7) }
        'Application' = @{ Id = @(33,59,1000,1001); ProviderName = @('Application Error','Windows Error Reporting','SideBySide') }
        'System' = @{ Id = @(7000,7001,7009,7011,7023,7024,7026,7031,7034,7036); ProviderName = 'Service Control Manager' }
    }
    foreach ($log in @(Get-WinEvent -ListLog '*Vanguard*','*Riot*' -ErrorAction SilentlyContinue)) {
        if ($log.LogName -match '^[a-z0-9 _/.-]{1,120}$') { $channels[$log.LogName] = @{} }
    }
    $status = [ordered]@{}
    foreach ($channel in $channels.Keys) {
        $health = [ordered]@{ enabled = $null; read = $false; matches = 0 }
        $status[$channel] = $health
        try {
            $health.enabled = (Get-WinEvent -ListLog $channel -ErrorAction Stop).IsEnabled
            $query = @{ LogName = $channel; StartTime = $CaptureStart; EndTime = $CaptureEnd }
            foreach ($key in $channels[$channel].Keys) { $query[$key] = $channels[$channel][$key] }
            $signatures = [Collections.Generic.List[object]]::new()
            $activities = [Collections.Generic.HashSet[guid]]::new()
            try {
                Get-WinEvent -FilterHashtable $query -ErrorAction Stop | ForEach-Object {
                    $event = $_
                    $utc = $event.TimeCreated.ToUniversalTime()
                    if ($utc -lt $CaptureStart -or $utc -gt $CaptureEnd) { return }
                    $xml = [xml]$event.ToXml()
                    $fields = Get-EventFields $xml
                    $names = @(foreach ($key in 'Image','ImageLoaded','FileNameBuffer','File Name','ImageName',
                        'TargetModName','CallReturnModName','ProcessNameBuffer','Process Name','ProcessPath','AppPath',
                        'AppName','ModuleName','ModulePath','FaultingModuleName','FaultingApplicationName','P1','P4') {
                        $leaf = Get-ImageLeaf $fields[$key]
                        if ((Get-ImeKind $leaf $registered) -or $leaf -match $hostPattern -or $leaf -match '^vg[ck]\.(?:exe|sys)$') { $leaf }
                    })
                    $vendor = ($channel -match 'Riot|Vanguard') -or ($channel -eq 'System' -and
                        $xml.Event.EventData.InnerText -match '(?i)(?:\bVanguard\b|\bvg[ck](?:\.(?:exe|sys))?\b)')
                    $signature = $channel -eq 'Microsoft-Windows-CodeIntegrity/Operational' -and $event.Id -eq 3089
                    if (-not ($names.Count -or $vendor -or $signature)) { return }
                    if ($channel -eq 'Microsoft-Windows-Sysmon/Operational' -and
                        (-not (Get-ImeKind (Get-ImageLeaf $fields.ImageLoaded) $registered) -or (Get-ImageLeaf $fields.Image) -notmatch $hostPattern)) { return }
                    $details = Get-EventDetails $fields @('Status','RequestedPolicy','ValidatedPolicy','Requested Signing Level',
                        'Validated Signing Level','RequiredSignatureLevel','SignatureLevel','TotalSignatureCount','VerificationError',
                        'ProcessId','TargetProcessId','FaultingProcessId','ExceptionCode','FaultingOffset','P7','P8')
                    $row = [ordered]@{ utc = $utc; kind = 'windows'; channel = $channel; id = $event.Id
                        record_id = $event.RecordId; activity_id = $event.ActivityId; images = @($names | Select-Object -Unique)
                        vanguard = $vendor; values = $details }
                    if ($signature -and -not $names.Count) { $signatures.Add($row); return }
                    if ($event.ActivityId -and $event.ActivityId -ne [guid]::Empty) { [void]$activities.Add($event.ActivityId) }
                    $OutputRows.Add($row)
                    $health.matches++
                }
            } catch {
                if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound,*') { throw }
            }
            foreach ($row in $signatures) {
                if ($row.activity_id -and $activities.Contains($row.activity_id)) { $OutputRows.Add($row); $health.matches++ }
            }
            $health.read = $true
        } catch { $health.error = Get-EventErrorCode $_ }
    }
    $status
}

if (-not ('OxideImeLocalTrace' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class OxideImeLocalTrace
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Header
    {
        public uint Size, Provider;
        public ulong Context;
        public long Timestamp;
        public Guid Guid;
        public uint Clock, Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Properties
    {
        public Header Header;
        public uint BufferSize, MinBuffers, MaxBuffers, MaximumFileSize, LogFileMode,
            FlushTimer, EnableFlags, AgeLimit, NumberOfBuffers, FreeBuffers, EventsLost,
            BuffersWritten, LogBuffersLost, RealTimeBuffersLost;
        public IntPtr LoggerThreadId;
        public uint LogFileNameOffset, LoggerNameOffset;
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern uint StartTraceW(out ulong session, string name, IntPtr properties);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern uint ControlTraceW(ulong session, string name, IntPtr properties, uint code);

    [DllImport("advapi32.dll")]
    private static extern uint EnableTraceEx2(ulong session, ref Guid provider, uint code,
        byte level, ulong anyKeyword, ulong allKeyword, uint timeout, IntPtr parameters);

    public static ulong Start(string name, string path, bool faults, uint maxFileMib)
    {
        Properties data = new Properties();
        data.Header.Guid = Guid.NewGuid();
        data.Header.Clock = 1; // QPC.
        data.Header.Flags = 0x00020000; // WNODE_FLAG_TRACED_GUID.
        data.BufferSize = 64;
        data.MinBuffers = 16;
        data.MaxBuffers = 96;
        data.MaximumFileSize = maxFileMib;
        data.LogFileMode = 1; // Sequential file.
        if (faults)
        {
            data.LogFileMode |= 0x02000000; // EVENT_TRACE_SYSTEM_LOGGER_MODE.
            data.EnableFlags = 0x10001000; // Memory page faults, no system inventory.
        }
        data.FlushTimer = 1;
        data.LoggerNameOffset = (uint)Marshal.SizeOf(typeof(Properties));
        data.LogFileNameOffset = data.LoggerNameOffset + (uint)(2 * (name.Length + 1));
        data.Header.Size = data.LogFileNameOffset + (uint)(2 * (path.Length + 1));
        IntPtr buffer = Marshal.AllocHGlobal((int)data.Header.Size);
        try
        {
            Marshal.StructureToPtr(data, buffer, false);
            Marshal.Copy((name + '\0').ToCharArray(), 0, IntPtr.Add(buffer, (int)data.LoggerNameOffset), name.Length + 1);
            Marshal.Copy((path + '\0').ToCharArray(), 0, IntPtr.Add(buffer, (int)data.LogFileNameOffset), path.Length + 1);
            ulong session;
            uint code = StartTraceW(out session, name, buffer);
            if (code != 0) throw new Win32Exception((int)code);
            return session;
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    public static uint Enable(ulong session, Guid provider, ulong keywords)
    {
        return EnableTraceEx2(session, ref provider, 1, 4, keywords, 0, 3000, IntPtr.Zero);
    }

    public static uint[] Stop(ulong session, string name)
    {
        Properties data = new Properties();
        data.Header.Flags = 0x00020000;
        data.LoggerNameOffset = (uint)Marshal.SizeOf(typeof(Properties));
        data.LogFileNameOffset = data.LoggerNameOffset + 2048;
        data.Header.Size = data.LogFileNameOffset + 2048;
        IntPtr buffer = Marshal.AllocHGlobal((int)data.Header.Size);
        try
        {
            Marshal.StructureToPtr(data, buffer, false);
            uint code = ControlTraceW(session, name, buffer, 1);
            data = (Properties)Marshal.PtrToStructure(buffer, typeof(Properties));
            return new uint[] { code, data.EventsLost, data.LogBuffersLost };
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }
}
'@
}

if (-not $OutputDirectory) {
    $project = Join-Path $PSScriptRoot '../..'
    $OutputDirectory = if (Test-Path -LiteralPath (Join-Path $project 'release-version.txt') -PathType Leaf) {
        Join-Path $project 'work/diagnostics/lol-vanguard'
    } else { $PSScriptRoot }
}
$out = [IO.Directory]::CreateDirectory($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)).FullName
$token = [guid]::NewGuid().ToString('N')
$reportMode = if ($CompareNative) { 'Compare' } else { 'ReadOnly' }
$destination = Join-Path $out ('OxideIme-LoL-{0}-{1:yyyyMMdd-HHmmss}-{2}.jsonl' -f $reportMode, (Get-Date), $token.Substring(0,8))
$scratch = [IO.Directory]::CreateDirectory((Join-Path $out "etw-$token")).FullName
$capturePaths = @{ events = Join-Path $scratch 'events.etl'; faults = Join-Path $scratch 'faults.etl' }
$traceNames = @{ events = "OxideIme-LoL-$token"; faults = "OxideIme-LoL-Faults-$token" }
$status = [ordered]@{ events = [ordered]@{}; faults = [ordered]@{}; providers = [ordered]@{} }
$handles = @{}
$limits = @{ events = $(if ($CompareNative) { 384 } else { 128 }); faults = 768 }
$stages = [Collections.Generic.List[object]]::new()
$targets = @{}
$contextTargets = @{}
$session = (Get-Process -Id $PID).SessionId
$processNames = @('League of Legends','notepad','notepad++') + @($contextImages | ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_) })
foreach ($process in @(Get-Process -Name $processNames -ErrorAction SilentlyContinue)) {
    $image = "$($process.ProcessName).exe"
    if ($image -in $contextImages) {
        if ($process.SessionId -eq $session) { $contextTargets[[uint64]$process.Id] = $image }
    }
    else { $targets[[uint64]$process.Id] = $image }
}
foreach ($id in $ControlProcessId) {
    if (-not $targets.ContainsKey([uint64]$id)) { $targets[[uint64]$id] = 'control' }
}
$alreadyRunning = @($targets.Keys | Where-Object { $targets[$_] -eq 'League of Legends.exe' })
if ($alreadyRunning.Count) {
    Write-Warning '對戰程序已開啟，本次可能錯過首次載入。'
}
$finished = $null
try {
    foreach ($key in 'events','faults') {
        try {
            $handles[$key] = [OxideImeLocalTrace]::Start($traceNames[$key], $capturePaths[$key], $key -eq 'faults', $limits[$key])
        } catch { $status[$key].start_error = Get-EventErrorCode $_ }
    }
    if (-not $handles.Count) { Write-Warning 'ETW 未能啟動，本次只會收集現有 Windows 事件及 Vanguard 日誌檔案資料。' }
    if ($handles.ContainsKey('events')) {
        foreach ($key in $providers.Keys) {
            $status.providers[$key] = [OxideImeLocalTrace]::Enable($handles.events, $providers[$key], $keywords[$key])
        }
    }
    $started = [DateTime]::UtcNow
    $stages.Add([ordered]@{ utc = $started; kind = 'marker'; phase = 'capture_ready' })
    $keys = Get-TracePhaseKeys $CompareNative
    if ($CompareNative) {
        Write-Host '追蹤已開始。此視窗內按 1 原生倉頡、2 Oxide、3 切回原生倉頡。每次試打後返嚟按 Y 成功或 N 失敗，按 Enter 結束。'
    } else {
        Write-Host '追蹤已開始。此視窗內按 0 桌面、1 首次入場、2 重啟前、3 切換前。返回此視窗後按 Y 成功、N 失敗，按 Enter 結束。'
    }
    Write-Host ('追蹤上限 {0} 秒。報告位置 {1}' -f $Seconds, $destination)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $phase = 'capture_ready'
    $canReadKeys = -not [Console]::IsInputRedirected
    while ($timer.Elapsed.TotalSeconds -lt $Seconds) {
        $pressed = $null
        if ($canReadKeys) {
            try { if ([Console]::KeyAvailable) { $pressed = [Console]::ReadKey($true).Key.ToString() } }
            catch { $canReadKeys = $false }
        }
        if ($pressed -eq 'Enter') { break }
        if ($pressed -and $keys.ContainsKey($pressed)) {
            $action = $keys[$pressed]
            if ($pressed -in 'Y','N') { $stages.Add([ordered]@{ utc = [DateTime]::UtcNow; kind = 'outcome'; phase = $phase; result = $action }) }
            else { $phase = $action; $stages.Add([ordered]@{ utc = [DateTime]::UtcNow; kind = 'marker'; phase = $phase }) }
            Write-Host "已記錄 $action"
        }
        Start-Sleep -Milliseconds 150
    }
} finally {
    $finished = [DateTime]::UtcNow
    foreach ($key in @($handles.Keys)) {
        try {
            $stats = [OxideImeLocalTrace]::Stop($handles[$key], $traceNames[$key])
            $status[$key].stop_error = $stats[0]
            $status[$key].events_lost = $stats[1]
            $status[$key].buffers_lost = $stats[2]
        } catch { $status[$key].stop_error = Get-EventErrorCode $_ }
    }
}

Write-Host '正在整理篩選後的事件，請等候報告。'
$rows = [Collections.Generic.List[object]]::new()
$maps = [Collections.Generic.List[object]]::new()
$active = @{}
$faults = [Collections.Generic.List[object]]::new()
$eventsPath = $capturePaths.events
if (Test-Path -LiteralPath $eventsPath -PathType Leaf) {
    try {
        $query = New-TraceQuery $eventsPath @($providers.kernel.ToString('B')) 'EventID=1 or EventID=2 or EventID=5 or EventID=6'
        Get-WinEvent @query | ForEach-Object {
            $event = $_
            $fields = Get-EventFields ([xml]$event.ToXml())
            $target = Get-IdNumber $fields.ProcessID
            $image = Get-ImageLeaf $fields.ImageName
            if ($event.Id -eq 1 -and $target -and $image -match $hostPattern) { $targets[$target] = $image }
            if ($event.Id -eq 1 -and $target -and $image -in $contextImages -and (Get-IdNumber $fields.SessionID) -eq $session) {
                $contextTargets[$target] = $image
            }
            if (-not $target -or (-not $targets.ContainsKey($target) -and -not $contextTargets.ContainsKey($target))) { return }
            $eventHost = if ($targets.ContainsKey($target)) { $targets[$target] } else { $contextTargets[$target] }
            $utc = $event.TimeCreated.ToUniversalTime()
            if ($event.Id -in 5,6) {
                Update-ImageMap $maps $active $registered $utc $event.Id $fields $event.ThreadId
            } else {
                if ($event.Id -eq 2) {
                    foreach ($identity in @($active.Keys | Where-Object { $active[$_].pid -eq $target })) {
                        $active[$identity].until = $utc
                        $active.Remove($identity)
                    }
                }
                $rows.Add([ordered]@{ utc = $utc; kind = $(if ($event.Id -eq 1) { 'process_start' } else { 'process_stop' })
                    pid = $target; tid = $event.ThreadId; host = $eventHost; exit_code = Get-IdNumber $fields.ExitCode })
            }
        }
    } catch {
        if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound,*') { $status.events.image_read_error = Get-EventErrorCode $_ }
    }

    $lifecycleGuids = @($providers.Keys | Where-Object { $_ -ne 'kernel' } | ForEach-Object { $providers[$_].ToString('B') })
    try {
        $query = New-TraceQuery $eventsPath $lifecycleGuids $null
        Get-WinEvent @query | ForEach-Object {
            $event = $_
            if ($null -eq $event.ProcessId) { return }
            $target = [uint64]$event.ProcessId
            $provider = $event.ProviderId
            $isTarget = $targets.ContainsKey($target)
            $isContext = $contextTargets.ContainsKey($target)
            if ($provider -ne $providers.oxide -and -not ($isTarget -or $isContext)) { return }
            if ($provider -eq $providers.com_perf -and $event.Id -notin 48,49) { return }
            if ($provider -eq $providers.tsf -and ($event.Id -notin $tsfIds -or
                ($isContext -and -not $isTarget -and $event.Id -notin 19,20,21,22,75))) { return }
            $fields = Get-EventFields ([xml]$event.ToXml())
            $kind = $null
            $ime = $null
            $identity = $null
            $details = $null
            if ($provider -eq $providers.oxide) {
                $name = "$($fields.Component)/$($fields.Operation)"
                if ($name -notmatch '^(?:tsf/(?:activate(?:_[a-z_]+)?|deactivate)|com/(?:create_factory|create_instance)|profile/restart_[a-z_]+|edit/(?:commit|readback))$') { return }
                if (-not $isTarget -and $name -notmatch '^profile/restart_') { return }
                $numeric = @{}
                try {
                    $raw = ConvertFrom-Json -InputObject $fields.Details -ErrorAction Stop
                    if ($raw) { foreach ($property in $raw.PSObject.Properties) { $numeric[$property.Name] = $property.Value } }
                } catch {}
                $details = Get-EventDetails $numeric @('hresult','pointer_bits','flags','sandboxed','ascii_mode')
                $kind = $name
                $ime = 'oxide'
            } elseif ($provider -eq $providers.tsf) {
                if ($event.Id -in 19,20,21,22,75) {
                    $identity = Resolve-TsfIdentity $event.Id $fields.guid $classes $profiles
                    if (-not $identity) { return }
                    $ime = $identity.ime
                }
                $kind = if ($event.Id -in 31,32,33,34) { 'windows_tsf_focus' } else { 'windows_tsf' }
                $details = Get-EventDetails $fields @('thread_flags','activation_flags','langid','event','flags','event_order')
            } elseif ($provider -eq $providers.com_perf) {
                $kind = 'com_apartment'
                $details = Get-EventDetails $fields @('AptKind')
            } elseif ($provider -eq $providers.com_class) {
                $ime = Get-ImeForGuid $fields.clsid $classes
                if (-not $ime -or $event.Id -ne 1) { return }
                $kind = 'com_class_not_registered'
            } elseif ($provider -eq $providers.loader) {
                foreach ($field in 'FileName','ImportDllName','DLLName','ExportModule','FoundDllPath') {
                    $ime = Get-ImeKind (Get-ImageLeaf $fields[$field]) $registered
                    if ($ime) { break }
                }
                if (-not $ime) { return }
                $kind = 'windows_loader'
                $details = Get-EventDetails $fields @('FailureReason','Status','ExceptionCode')
            }
            if ($kind) {
                $row = [ordered]@{ utc = $event.TimeCreated.ToUniversalTime(); kind = $kind; pid = $target
                    tid = $event.ThreadId; ime = $ime; id = $event.Id; values = $details }
                if ($CompareNative) {
                    $row.host = if ($isTarget) { $targets[$target] } elseif ($isContext) { $contextTargets[$target] } else { $null }
                    if ($identity) { $row.identity = $identity.identity }
                }
                $rows.Add($row)
            }
        }
    } catch {
        if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound,*') { $status.events.lifecycle_read_error = Get-EventErrorCode $_ }
    }
}

$faultPath = $capturePaths.faults
if (Test-Path -LiteralPath $faultPath -PathType Leaf) {
    $targetFaults = 0
    $undecoded = 0
    try {
        $sampleQuery = New-TraceQuery $faultPath @($faultProvider.ToString('B')) $null
        $sampleQuery.ErrorAction = 'SilentlyContinue'
        $sample = Get-WinEvent @sampleQuery -MaxEvents 1
        $status.faults.provider_observed = $null -ne $sample
        $query = New-TraceQuery $faultPath @($faultProvider.ToString('B')) 'Opcode=15'
        Get-WinEvent @query | ForEach-Object {
            $event = $_
            if (-not $event.ProcessId -or -not $targets.ContainsKey([uint64]$event.ProcessId)) { return }
            $targetFaults++
            $xml = [xml]$event.ToXml()
            $pointer = @(Get-AccessViolation (Get-EventFields $xml) ([string]$xml.Event.ProcessingErrorData.EventPayload))
            if ($pointer.Count -ne 2) { $undecoded++; return }
            Add-ImageFault $maps $faults ($event.TimeCreated.ToUniversalTime()) $event.ProcessId $event.ThreadId $pointer[1] $pointer[0]
        }
    } catch {
        if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound,*') { $status.faults.read_error = Get-EventErrorCode $_ }
    }
    $status.faults.target_fault_records = $targetFaults
    $status.faults.target_fault_records_undecoded = $undecoded
}

foreach ($key in $capturePaths.Keys) {
    if (Test-Path -LiteralPath $capturePaths[$key] -PathType Leaf) {
        $bytes = (Get-Item -LiteralPath $capturePaths[$key]).Length
        $status[$key].file_bytes = $bytes
        $status[$key].near_size_limit = $bytes -ge (($limits[$key] - 1) * 1MB)
    }
}

$windowsEnd = [DateTime]::UtcNow
if ($windowsEnd -gt $finished.AddSeconds(15)) { $windowsEnd = $finished.AddSeconds(15) }
$windowsLogs = Read-EventChannels $started $windowsEnd $rows
$vanguard = Get-VanguardFiles $started.AddMinutes(-20)
$windows = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$writer = [IO.StreamWriter]::new($destination, $false, [Text.UTF8Encoding]::new($false))
try {
    $header = [ordered]@{
        kind = 'trace'; format = 1; started_utc = Format-TraceUtc $started; finished_utc = Format-TraceUtc $finished
        windows_events_until_utc = Format-TraceUtc $windowsEnd
        windows_build = "$($windows.CurrentBuild).$($windows.UBR)"; registered = $registered
        targets = @($targets.GetEnumerator() | Sort-Object Key | ForEach-Object { @{ pid = $_.Key; image = $_.Value } })
        game_already_running = $alreadyRunning; etw = $status; channels = $windowsLogs
    }
    if ($CompareNative) {
        $header.mode = 'native_oxide_native'
        $header.ime_context_targets = @($contextTargets.GetEnumerator() | Sort-Object Key | ForEach-Object { @{ pid = $_.Key; image = $_.Value } })
    }
    $writer.WriteLine(($header | ConvertTo-Json -Compress -Depth 8))
    $writer.WriteLine(($vanguard | ConvertTo-Json -Compress -Depth 8))
    $all = @($stages.ToArray()) + @($maps.ToArray()) + @($faults.ToArray()) + @($rows.ToArray())
    foreach ($row in ($all | Sort-Object { $_.utc })) {
        if ($row.kind -eq 'image_map') {
            foreach ($name in 'base','size','until','entry_rva') { $row.Remove($name) }
        }
        $row.utc = Format-TraceUtc $row.utc
        $writer.WriteLine(($row | ConvertTo-Json -Compress -Depth 8))
    }
} finally { $writer.Dispose() }
foreach ($file in $capturePaths.Values) { [IO.File]::Delete($file) }
[IO.Directory]::Delete($scratch, $false)
Write-Host '完成。請交回下方的 JSONL 報告。'
Write-Output $destination
