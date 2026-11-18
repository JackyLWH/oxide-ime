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
    }
}

function Get-ImeProjectSuffix([string]$Project) {
    $path = [IO.Path]::GetFullPath($Project).TrimEnd('\').ToLowerInvariant()
    $hasher = [Security.Cryptography.SHA256]::Create()
    try { $hash = $hasher.ComputeHash([Text.Encoding]::UTF8.GetBytes($path)) }
    finally { $hasher.Dispose() }
    [BitConverter]::ToString($hash, 0, 8).Replace('-', '')
}
