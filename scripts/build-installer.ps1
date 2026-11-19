param(
    [string]$Version,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease $Version
$compiler = (Get-Command ISCC.exe -ErrorAction Stop).Source
$work = Join-Path $release.Project "work\installer-$($release.Version)"
$payload = Join-Path $work 'payload'
$licenses = Join-Path $release.Project 'licenses'
$bin = Join-Path $payload 'bin'
$dictionary = Join-Path $release.Project 'assets\templates\cangjie3.dict.yaml'
$header = Get-Content -LiteralPath $dictionary -TotalCount 1
if ($header -cnotmatch '^# Cangjie3-Plus，來源修訂 [0-9a-f]{40}$' -or
    -not ([IO.File]::ReadAllText((Join-Path $licenses 'Cangjie3-Plus-MIT.txt')).StartsWith('MIT License'))) {
    throw '公用倉頡範本及授權必須取自 Cangjie3-Plus。'
}
$commands = @(
    '---', '...',
    "__rime_clipboard_raw__`tzv", "__rime_clipboard_s2t__`tzv",
    "__rime_time__`tztime", "__rime_date__`tzdate"
)
$custom = [IO.File]::ReadAllLines((Join-Path $release.Project 'assets\templates\cangjie3_custom.dict.yaml'))
if (($custom -join "`n") -cne ($commands -join "`n")) {
    throw '公開倉頡附加詞庫的範本必須只含四個指令標記。'
}
& (Join-Path $PSScriptRoot 'build-release.ps1') -Version $release.Version -Offline:$Offline
New-Item -Path $bin -ItemType Directory -Force | Out-Null
foreach ($file in $release.Dll,$release.DllX86,$release.Broker,$release.Maintenance) {
    Copy-Item -LiteralPath $file -Destination $bin -Force
}
$compilerArgs = @(
    "/DRelease=$($release.Version)", "/DAppNumber=$($release.Number)",
    "/DPayload=$payload", "/DLicenses=$licenses", "/DOutputFolder=$work",
    (Join-Path $PSScriptRoot 'setup.iss')
)
& $compiler @compilerArgs
if ($LASTEXITCODE -ne 0) { throw '安裝程式編譯失敗。' }
Copy-Item -LiteralPath (Join-Path $work 'OxideIme-Setup.exe') -Destination $release.Setup -Force
$release.Setup
