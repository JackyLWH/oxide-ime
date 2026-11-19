param(
    [string]$Version,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease $Version
$target = Join-Path $release.Project 'work\target'
$artifacts = [ordered]@{
    'x86_64-pc-windows-msvc\release\oxide_ime.dll' = $release.Dll
    'i686-pc-windows-msvc\release\oxide_ime.dll' = $release.DllX86
    'x86_64-pc-windows-msvc\release\oxide-ime-broker.exe' = $release.Broker
    'x86_64-pc-windows-msvc\release\oxide-ime-maintenance.exe' = $release.Maintenance
}
$cargoArgs = @('build', '--release', '--locked', '--target-dir', $target)
if ($Offline) { $cargoArgs += '--offline' }
$activeVersion = $env:RUST_IME_RELEASE
$public = $env:OXIDE_IME_PUBLIC_CANGJIE
$env:RUST_IME_RELEASE = $release.Version
$env:OXIDE_IME_PUBLIC_CANGJIE = $null
Push-Location -LiteralPath $release.Project
try {
    & cargo @cargoArgs --target x86_64-pc-windows-msvc --lib --bins
    if ($LASTEXITCODE -ne 0) { throw 'x64 版本建置失敗。' }
    & cargo @cargoArgs --target i686-pc-windows-msvc --lib
    if ($LASTEXITCODE -ne 0) { throw 'x86 版本建置失敗。' }
} finally {
    Pop-Location
    $env:RUST_IME_RELEASE = $activeVersion
    $env:OXIDE_IME_PUBLIC_CANGJIE = $public
}
New-Item -ItemType Directory -Path $release.Outputs -Force | Out-Null
foreach ($source in $artifacts.Keys) {
    Copy-Item -LiteralPath (Join-Path $target $source) -Destination $artifacts[$source] -Force
}
$artifacts.Values
