# 建置、註冊與測試共用發行版本及檔名。
function Get-ImeRelease([string]$Version) {
    $project = Split-Path -Parent $PSScriptRoot
    $outputs = Join-Path $project 'outputs'
    if (-not $Version) {
        $Version = (Get-Content -Raw -LiteralPath (Join-Path $project 'release-version.txt')).Trim()
        if ($Version -cnotmatch '^stage[1-9][0-9]{0,2}$') {
            throw "release-version.txt 的發行版本無效：$Version"
        }
    } elseif ($Version -cnotmatch '^(current|stage[1-9][0-9]{0,2})$') {
        throw "無效的發行版本：$Version"
    }
    $stage = if ($Version -eq 'current') { 0 } else { [int]$Version.Substring(5) }
    $prefix = if ($stage -ge 42) { 'oxide_ime' } else { 'rust_ime' }
    [pscustomobject]@{
        Version = $Version
        Stage = $stage
        Prefix = $prefix
        Name = if ($stage -ge 42) { 'Oxide IME' } else { 'Rust IME（測試版）' }
        Project = $project
        Outputs = $outputs
        Dll = Join-Path $outputs "${prefix}_$Version.dll"
        DllX86 = Join-Path $outputs "${prefix}_${Version}_x86.dll"
        Broker = Join-Path $outputs "${prefix}_broker_$Version.exe"
        LolRecovery = Join-Path $outputs "OxideIme-LoL-Recovery-$Version.exe"
    }
}

function Test-ImeInstalled([string]$Root) {
    Test-Path -LiteralPath (Join-Path $Root 'update-policy.txt') -PathType Leaf
}

function Get-ImeProjectSuffix([string]$Project) {
    $path = [IO.Path]::GetFullPath($Project).TrimEnd('\').ToLowerInvariant()
    $hasher = [Security.Cryptography.SHA256]::Create()
    try { $hash = $hasher.ComputeHash([Text.Encoding]::UTF8.GetBytes($path)) }
    finally { $hasher.Dispose() }
    [BitConverter]::ToString($hash, 0, 8).Replace('-', '')
}

# 開發目錄可能已建置下一版。維護操作應使用 Windows 此刻登記的版本。
function Get-ImeMaintenanceRelease {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', 'Registry64')
    try {
        $key = $base.OpenSubKey('SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32')
        if ($key) {
            try { $registered = $key.GetValue('') } finally { $key.Dispose() }
            if ($registered -and [IO.Path]::GetFileName($registered) -match '^oxide_ime_(stage[1-9][0-9]{0,2})\.dll$') {
                $active = Get-ImeRelease $Matches[1]
                if ($active.Dll -ieq $registered) { return $active }
            }
        }
    } finally { $base.Dispose() }
    Get-ImeRelease
}
