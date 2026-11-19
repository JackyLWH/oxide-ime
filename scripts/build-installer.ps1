param(
    [ValidatePattern('^stage[1-9][0-9]{0,2}$')]
    [string]$Version
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease $Version
$compiler = (Get-Command ISCC.exe -ErrorAction Stop).Source
$setup = Join-Path $release.Outputs "OxideIme-Setup-$($release.Version).exe"
if (Test-Path -LiteralPath $setup) { throw "此版本已有安裝程式：$setup" }
$work = Join-Path $release.Project "work\installer-$($release.Version)"
$payload = Join-Path $work 'payload'
$public = Join-Path $work 'cangjie-plus'
foreach ($path in @('outputs', 'assets', 'data', 'licenses', 'scripts', 'installer/defaults/clipboard_s2t')) {
    New-Item -Path (Join-Path $payload $path) -ItemType Directory -Force | Out-Null
}
foreach ($file in @($release.Dll, $release.DllX86, $release.Broker, $release.LolRecovery)) {
    Copy-Item -LiteralPath $file -Destination (Join-Path $payload 'outputs')
}
$sourceArgs = @{
    FilePath = $release.Broker; ArgumentList = @('--stage-cangjie', ('"{0}"' -f $public))
    WindowStyle = 'Hidden'; Wait = $true; PassThru = $true
    RedirectStandardError = (Join-Path $work 'upstream.log')
}
$stage = Start-Process @sourceArgs
if ($stage.ExitCode -ne 0) {
    throw "無法取得有效的 Cangjie3-Plus 公用字庫。見 $work\upstream.log"
}
Copy-Item -LiteralPath (Join-Path $public 'cangjie3.dict.yaml') -Destination (Join-Path $payload 'data')
Copy-Item -LiteralPath (Join-Path $public 'LICENSE.txt') -Destination (Join-Path $payload 'licenses\Cangjie3-Plus-MIT.txt')
foreach ($file in 'homophone.fuzzy.yaml','clipboard_s2t\custom.txt','clipboard_s2t\standard.txt') {
    Copy-Item -LiteralPath (Join-Path $release.Project "data/$file") -Destination (Join-Path $payload "installer/defaults/$file")
}
Copy-Item -LiteralPath (Join-Path $release.Project 'installer/defaults/cangjie3_custom.dict.yaml') -Destination (Join-Path $payload 'installer/defaults')

# 只複製指定的公用資料和安裝檔案。
$licenses = [ordered]@{
    'data/opencc/LICENSE.txt' = 'OpenCC-Apache-2.0.txt'
    'data/homophone/README.md' = '粵拼資料來源.md'
    'tools/rime/librime-LICENSE' = 'librime-BSD.txt'
    'tools/rime/sources/pronunciation/README.md' = 'CanCLID-README.md'
    'tools/rime/sources/common-ranking/Cifu-LICENSE' = 'Cifu-GPL-3.0.txt'
    'tools/rime/sources/common-ranking/Cifu-README.md' = 'Cifu-README.md'
    'tools/rime/sources/common-ranking/manifest.json' = 'common-ranking-manifest.json'
    'tools/rime/sources/common-ranking/suppchara-license.md' = '香港外字表授權.md'
    'installer/data-licenses.md' = '公用資料及字型授權.md'
}
foreach ($relative in $licenses.Keys) {
    Copy-Item -LiteralPath (Join-Path $release.Project $relative) -Destination (Join-Path $payload "licenses/$($licenses[$relative])")
}
$scriptFiles = @(
    'scripts/register.ps1', 'scripts/update-dll.ps1', 'scripts/unregister.ps1',
    'scripts/sandbox-broker.ps1', 'scripts/x86-registry.ps1', 'scripts/release-info.ps1',
    'scripts/diagnostics.ps1', 'scripts/maintenance.ps1', 'scripts/public-updates.ps1',
    'installer/manage.ps1'
)
foreach ($relative in $scriptFiles) {
    # Windows 隨附 PowerShell 5 需要 BOM 才能可靠地辨認 UTF-8 原始碼。
    $source = [IO.File]::ReadAllText((Join-Path $release.Project $relative))
    [IO.File]::WriteAllText((Join-Path $payload $relative), $source, [Text.UTF8Encoding]::new($true))
}
Copy-Item -LiteralPath (Join-Path $release.Project 'assets/oxide-ime-events.man') -Destination (Join-Path $payload 'assets')
[IO.File]::WriteAllText((Join-Path $payload 'release-version.txt'), $release.Version, [Text.Encoding]::ASCII)
Copy-Item -LiteralPath (Join-Path $release.Project 'docs/installation.md') -Destination (Join-Path $payload '安裝及使用.md')
$compilerArgs = @(
    "/DRelease=$($release.Version)", "/DStage=$($release.Stage)", "/DPayload=$payload",
    "/DArtifactPrefix=$($release.Prefix)",
    "/DOutputFolder=$($release.Outputs)", (Join-Path $release.Project 'installer/setup.iss')
)
& $compiler @compilerArgs
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $setup -PathType Leaf)) {
    throw '安裝程式編譯失敗。'
}
$setup
