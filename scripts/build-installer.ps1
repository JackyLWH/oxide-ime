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
$licenses = Join-Path $release.Project 'licenses'
$bin = Join-Path $payload 'bin'
$target = Join-Path $release.Project 'work\target'
New-Item -Path $bin -ItemType Directory -Force | Out-Null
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
if ((Get-FileHash -LiteralPath $license).Hash -ne
    (Get-FileHash -LiteralPath (Join-Path $licenses 'Cangjie3-Plus-MIT.txt')).Hash) {
    throw '上游倉頡授權有變，請核對並更新 licenses\Cangjie3-Plus-MIT.txt。'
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
} finally {
    Pop-Location
    $env:RUST_IME_RELEASE = $activeVersion
    $env:OXIDE_IME_PUBLIC_CANGJIE = $activePublic
}
Copy-Item -LiteralPath (Join-Path $target 'x86_64-pc-windows-msvc\release\oxide-ime-maintenance.exe') -Destination (
    Join-Path $bin ([IO.Path]::GetFileName($release.Maintenance))) -Force
$compilerArgs = @(
    "/DRelease=$($release.Version)", "/DAppNumber=$($release.Number)",
    "/DPayload=$payload", "/DLicenses=$licenses", "/DOutputFolder=$work",
    (Join-Path $PSScriptRoot 'setup.iss')
)
& $compiler @compilerArgs
if ($LASTEXITCODE -ne 0) { throw '安裝程式編譯失敗。' }
Copy-Item -LiteralPath (Join-Path $work 'OxideIme-Setup.exe') -Destination $release.Setup -Force
$release.Setup
