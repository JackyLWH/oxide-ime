param(
    [ValidateSet('Read', 'Enable', 'Disable', 'Clear')]
    [string]$Action = 'Read',
    [ValidateRange(1, 720)][int]$Hours = 24,
    [ValidateRange(1, 10000)][int]$Limit = 250
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease
$tool = $release.Maintenance
if (-not (Test-Path -LiteralPath $tool -PathType Leaf)) {
    $tool = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) "OxideIME\bin\oxide_ime_maintenance_$($release.Version).exe"
}
if (-not (Test-Path -LiteralPath $tool -PathType Leaf)) {
    throw '找不到此版本的維護程式。請先建置或安裝。'
}
$arguments = @('--events', $Action.ToLowerInvariant())
if ($Action -eq 'Read') { $arguments += @("$Hours", "$Limit") }
$previous = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    # 以管道等待 GUI 子程序完成，並接收 UTF-8 JSONL。
    & $tool @arguments | ForEach-Object { $_ }
    if ($LASTEXITCODE -ne 0) { throw "日誌操作未完成（結束碼 $LASTEXITCODE）。" }
} finally {
    [Console]::OutputEncoding = $previous
}
