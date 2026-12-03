param(
    [string]$Version,
    [switch]$Offline,
    [switch]$PrivateDiscord
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease $Version -PrivateDiscord:$PrivateDiscord
$compiler = (Get-Command ISCC.exe -ErrorAction Stop).Source
$setupName = [IO.Path]::GetFileNameWithoutExtension($release.Setup)
$work = Join-Path $release.Project "work\installer-$setupName"
$licenses = Join-Path $release.Project 'licenses'
$assets = Join-Path $release.Project 'assets'
$emojiFont = Join-Path $assets 'fonts\NotoColorEmoji_WindowsCompatible.ttf'
if ((Get-FileHash -LiteralPath $emojiFont -Algorithm SHA256).Hash -cne
    '2C7EDE2F5438F9C1DA098778BD681535933A345334008BB03FC51119F6B1CD72') {
    throw 'Noto Color Emoji 檔案與上游發行的雜湊不符。'
}
$templates = Join-Path $assets 'templates'
$dictionary = Join-Path $templates 'cangjie3.dict.yaml'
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
$custom = [IO.File]::ReadAllLines((Join-Path $templates 'custom.dict.yaml'))
if (($custom -join "`n") -cne ($commands -join "`n")) {
    throw '公開自訂詞庫範本必須只含四個指令標記。'
}
foreach ($asset in @(
    'oxide-ime.png', 'help\通用操作.png', 'help\倉頡／速成操作.png',
    'help\筆劃操作.png', 'help\粵拼操作.png'
)) {
    if (-not (Test-Path -LiteralPath (Join-Path $assets $asset) -PathType Leaf)) {
        throw "缺少安裝所需的圖像 $asset。"
    }
}
& (Join-Path $PSScriptRoot 'build-release.ps1') -Version $release.Version -Offline:$Offline -PrivateDiscord:$PrivateDiscord
# 編譯器核對雜湊及讀取成員時，必須使用同一次完成的發佈。
$lock = [IO.File]::Open((Join-Path $release.Target '.oxide-release.lock'), 'Open', 'Read', 'None')
try {
    if (Test-Path -LiteralPath (Join-Path $release.Binaries '.oxide-release\release.json')) {
        throw '程式發佈曾中斷，請重新執行安裝包建置以復原。'
    }
    New-Item -Path $work -ItemType Directory -Force | Out-Null
    $inventory = [ordered]@{}
    foreach ($file in (Get-ChildItem -LiteralPath $templates -File -Recurse | Sort-Object FullName)) {
        $name = $file.FullName.Substring($templates.Length + 1).Replace('\', '/')
        $inventory.Add($name, (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash)
    }
    $manifest = Join-Path $work 'template-manifest.json'
    [IO.File]::WriteAllText($manifest, (ConvertTo-Json -InputObject $inventory -Compress))
    $compilerArgs = @(
        "/DRelease=$($release.Version)", "/DAppNumber=$($release.Number)",
        "/DBinaries=$($release.Binaries)", "/DLicenses=$licenses", "/DAssets=$assets", "/DTemplateManifest=$manifest",
        "/DOutputFolder=$work", "/DSetupFileName=$setupName",
        (Join-Path $PSScriptRoot 'setup.iss')
    )
    & $compiler @compilerArgs
    if ($LASTEXITCODE -ne 0) { throw '安裝程式編譯失敗。' }
    New-Item -ItemType Directory -Path (Split-Path -Parent $release.Setup) -Force | Out-Null
    Move-Item -LiteralPath (Join-Path $work (Split-Path -Leaf $release.Setup)) -Destination $release.Setup -Force
} finally {
    $lock.Dispose()
}
$release.Setup
