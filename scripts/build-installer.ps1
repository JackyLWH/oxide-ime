param(
    [string]$Version,
    [switch]$Offline,
    [string]$PublicSnapshot
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease $Version
$compiler = (Get-Command ISCC.exe -ErrorAction Stop).Source
$work = Join-Path $release.Project "work\installer-$($release.Version)"
$payload = Join-Path $work 'payload'
$licenses = Join-Path $payload 'licenses'
$bin = Join-Path $payload 'bin'
$target = Join-Path $release.Project 'work\target'
New-Item -Path $bin,$licenses -ItemType Directory -Force | Out-Null
foreach ($file in $release.Dll,$release.DllX86,$release.Broker) {
    Copy-Item -LiteralPath $file -Destination $bin -Force
}
if ($PublicSnapshot) {
    $public = (Resolve-Path -LiteralPath $PublicSnapshot).Path
} else {
    $public = Join-Path $work 'cangjie-plus'
    $settings = @{
        FilePath = $release.Maintenance
        ArgumentList = @('--stage-cangjie', ('"{0}"' -f $public))
        WindowStyle = 'Hidden'; Wait = $true; PassThru = $true
        RedirectStandardError = (Join-Path $work 'upstream.log')
    }
    if ((Start-Process @settings).ExitCode -ne 0) {
        throw "無法取得有效的 Cangjie3-Plus 公用字庫。見 $work\upstream.log"
    }
}
$dictionary = Join-Path $public 'cangjie3.dict.yaml'
$license = Join-Path $public 'LICENSE.txt'
$header = @(Get-Content -LiteralPath $dictionary -TotalCount 1)
if ($header -cnotmatch '^# Cangjie3-Plus，來源修訂 [0-9a-f]{40}$' -or
    -not ([IO.File]::ReadAllText($license).StartsWith('MIT License'))) {
    throw '公用倉頡來源必須由 --stage-cangjie 產生。'
}
if ((Get-FileHash -LiteralPath $dictionary).Hash -eq
    (Get-FileHash -LiteralPath (Join-Path $release.Project 'data\cangjie3.dict.yaml')).Hash) {
    throw '安裝包必須使用上游快照。'
}
Copy-Item -LiteralPath $license -Destination (Join-Path $licenses 'Cangjie3-Plus-MIT.txt') -Force

$licenseFiles = [ordered]@{
    'data/opencc/LICENSE.txt' = 'OpenCC-Apache-2.0.txt'
    'data/homophone/README.md' = '粵拼資料來源.md'
    'third_party/librime/LICENSE' = 'librime-BSD.txt'
    'third_party/rime-data/pronunciation/README.md' = 'CanCLID-README.md'
    'third_party/rime-data/common-ranking/Cifu-LICENSE' = 'Cifu-GPL-3.0.txt'
    'third_party/rime-data/common-ranking/Cifu-README.md' = 'Cifu-README.md'
    'third_party/rime-data/common-ranking/manifest.json' = 'common-ranking-manifest.json'
    'third_party/rime-data/common-ranking/suppchara-license.md' = '香港外字表授權.md'
    'licenses/公用資料及字型授權.md' = '公用資料及字型授權.md'
}
foreach ($relative in $licenseFiles.Keys) {
    Copy-Item -LiteralPath (Join-Path $release.Project $relative) -Destination (Join-Path $licenses $licenseFiles[$relative]) -Force
}

$activeVersion = $env:RUST_IME_RELEASE
$activePublic = $env:OXIDE_IME_PUBLIC_CANGJIE
$env:RUST_IME_RELEASE = $release.Version
$env:OXIDE_IME_PUBLIC_CANGJIE = $dictionary
Push-Location -LiteralPath $release.Project
try {
    $cargoArgs = @('build','--release','--locked','--target-dir',$target)
    if ($Offline) { $cargoArgs += '--offline' }
    & cargo @cargoArgs --target x86_64-pc-windows-msvc --bin oxide-ime-maintenance
    if ($LASTEXITCODE -ne 0) { throw '安裝版維護程式建置失敗。' }
    $metadata = & cargo metadata --format-version 1 --locked --offline | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw '取得 Cargo 相依套件資料失敗。' }
    foreach ($crate in $metadata.packages | Where-Object source) {
        $files = @(Get-ChildItem -LiteralPath ([IO.Path]::GetDirectoryName($crate.manifest_path)) -File |
            Where-Object Name -Match '^(LICENSE|LICENCE|COPYING|NOTICE)([.-]|$)|-LICENSE(\.txt)?$')
        if ($crate.license_file -and $crate.license_file -notin $files.Name) {
            $files += Get-Item -LiteralPath (Join-Path ([IO.Path]::GetDirectoryName($crate.manifest_path)) $crate.license_file)
        }
        if (-not $files.Count) { throw "找不到 $($crate.name) 的授權檔案。" }
        $destination = Join-Path $licenses "Rust\$($crate.name)-$($crate.version)"
        New-Item -Path $destination -ItemType Directory -Force | Out-Null
        $files | Copy-Item -Destination $destination -Force
    }
} finally {
    Pop-Location
    $env:RUST_IME_RELEASE = $activeVersion
    $env:OXIDE_IME_PUBLIC_CANGJIE = $activePublic
}
Copy-Item -LiteralPath (Join-Path $target 'x86_64-pc-windows-msvc\release\oxide-ime-maintenance.exe') -Destination (
    Join-Path $bin ([IO.Path]::GetFileName($release.Maintenance))) -Force
$compilerArgs = @(
    "/DRelease=$($release.Version)", "/DAppNumber=$($release.Number)",
    "/DPayload=$payload", "/DOutputFolder=$work", (Join-Path $release.Project 'installer/setup.iss')
)
& $compiler @compilerArgs
if ($LASTEXITCODE -ne 0) { throw '安裝程式編譯失敗。' }
Copy-Item -LiteralPath (Join-Path $work 'OxideIme-Setup.exe') -Destination $release.Setup -Force
$release.Setup
