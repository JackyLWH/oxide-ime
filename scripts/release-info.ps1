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
    [pscustomobject]@{
        Version = $Version
        Stage = if ($Version -eq 'current') { 0 } else { [int]$Version.Substring(5) }
        Project = $project
        Outputs = $outputs
        Dll = Join-Path $outputs "rust_ime_$Version.dll"
        DllX86 = Join-Path $outputs "rust_ime_$($Version)_x86.dll"
        Broker = Join-Path $outputs "rust_ime_broker_$Version.exe"
    }
}
