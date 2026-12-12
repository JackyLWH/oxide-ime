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
$work = Join-Path $release.Project "work\build\installers\$setupName"
$licenses = Join-Path $release.Project 'licenses'
$assets = Join-Path $release.Project 'assets'
$templates = Join-Path $assets 'templates'
$expected = Get-Content -Raw -LiteralPath (Join-Path $assets 'dictionary-build\manifest.json') | ConvertFrom-Json -AsHashtable
if (Test-Path (Join-Path $release.Project '.git')) {
    git -C $release.Project diff --quiet HEAD -- assets/templates assets/dictionary-build/manifest.json
    if ($LASTEXITCODE -ne 0) { throw '字庫成品或清單未與打包修訂同步。' }
}
$dictionary = Join-Path $templates 'cangjie3.dict.yaml'
$header = Get-Content -LiteralPath $dictionary -TotalCount 1
if ($header -cnotmatch '^# Cangjie3-Plus，來源修訂 [0-9a-f]{40}$' -or
    -not ([IO.File]::ReadAllText((Join-Path $licenses 'Cangjie3-Plus-MIT.txt')).StartsWith('MIT License'))) {
    throw '公用倉頡範本及授權必須取自 Cangjie3-Plus。'
}
$commands = @(
    '---', '...',
    "__oxide_clipboard_raw__`tzv", "__oxide_clipboard_s2t__`tzv",
    "__oxide_time__`tztime", "__oxide_date__`tzdate"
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
        $digest = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
        if ($name.StartsWith('build/') -or $expected[$name] -ne $digest) {
            throw "打包成品未通過清單核對 $name"
        }
        $inventory.Add($name, $digest)
    }
    if ($inventory.Count -ne $expected.Count) { throw '字庫成品清單不完整。' }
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
