param(
    [ValidatePattern('^stage[1-9][0-9]{0,2}$')]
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
}

foreach ($file in $artifacts.Values) {
    if (Test-Path -LiteralPath $file) {
        throw "此版本已有產物：$file。請用新版本名稱建置，避免覆寫可能載入中的 DLL。"
    }
}
$cargoArgs = @('build', '--release', '--locked', '--target-dir', $target)
if ($Offline) { $cargoArgs += '--offline' }
$previousRelease = $env:RUST_IME_RELEASE
$env:RUST_IME_RELEASE = $release.Version
Push-Location -LiteralPath $release.Project
try {
    & cargo @cargoArgs --target x86_64-pc-windows-msvc --lib --bin oxide-ime-broker
    if ($LASTEXITCODE -ne 0) { throw 'x64 版本建置失敗。' }
    & cargo @cargoArgs --target i686-pc-windows-msvc --lib
    if ($LASTEXITCODE -ne 0) { throw 'x86 版本建置失敗。' }
} finally {
    Pop-Location
    $env:RUST_IME_RELEASE = $previousRelease
}

New-Item -ItemType Directory -Path $release.Outputs -Force | Out-Null
$copied = [Collections.Generic.List[string]]::new()
try {
    foreach ($source in $artifacts.Keys) {
        $destination = $artifacts[$source]
        [IO.File]::Copy((Join-Path $target $source), $destination, $false)
        $copied.Add($destination)
    }
} catch {
    foreach ($file in $copied) { Remove-Item -LiteralPath $file -Force }
    throw
}
$artifacts.Values
