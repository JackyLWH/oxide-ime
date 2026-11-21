param(
    [string]$Version,
    [switch]$Offline,
    [switch]$PrivateDiscord
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease $Version -PrivateDiscord:$PrivateDiscord
$target = Join-Path $release.Project $(if ($PrivateDiscord) { 'work\target-private-discord' } else { 'work\target-release' })
$artifacts = [ordered]@{
    'x86_64-pc-windows-msvc\release\oxide_ime.dll' = $release.Dll
    'i686-pc-windows-msvc\release\oxide_ime.dll' = $release.DllX86
    'x86_64-pc-windows-msvc\release\oxide-ime-broker.exe' = $release.Broker
    'x86_64-pc-windows-msvc\release\oxide-ime-maintenance.exe' = $release.Maintenance
}

function Publish-Release {
    New-Item -ItemType Directory -Path $release.Binaries -Force | Out-Null
    $stage = Join-Path $release.Binaries ('.oxide-release-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage | Out-Null
    $files = foreach ($source in $artifacts.Keys) {
        $destination = $artifacts[$source]
        $pending = Join-Path $stage ([IO.Path]::GetFileName($destination))
        [pscustomobject]@{
            Source = Join-Path $target $source
            Pending = $pending
            Destination = $destination
            Previous = "$pending.previous"
            InstalledNew = $false
        }
    }
    $retainStage = $false
    try {
        foreach ($file in $files) {
            Copy-Item -LiteralPath $file.Source -Destination $file.Pending
            if ((Get-Item -LiteralPath $file.Pending).Length -eq 0) {
                throw "建置產物為空：$($file.Source)"
            }
        }
        foreach ($file in $files) {
            if ([IO.File]::Exists($file.Destination)) {
                [IO.File]::Replace($file.Pending, $file.Destination, $file.Previous)
            } else {
                [IO.File]::Move($file.Pending, $file.Destination)
                $file.InstalledNew = $true
            }
        }
    } catch {
        $failure = $_
        $recoveryErrors = [Collections.Generic.List[string]]::new()
        for ($i = $files.Count - 1; $i -ge 0; $i--) {
            $file = $files[$i]
            try {
                if ([IO.File]::Exists($file.Previous)) {
                    [IO.File]::Move($file.Previous, $file.Destination, $true)
                } elseif ($file.InstalledNew) {
                    [IO.File]::Delete($file.Destination)
                }
            } catch {
                $recoveryErrors.Add($_.Exception.Message)
            }
        }
        if ($recoveryErrors.Count) {
            $retainStage = $true
            throw "發佈失敗：$($failure.Exception.Message)。原有檔案備份保留於 $stage。還原錯誤：$($recoveryErrors -join '；')"
        }
        throw $failure
    } finally {
        if (-not $retainStage) {
            foreach ($file in $files) {
                [IO.File]::Delete($file.Pending)
                [IO.File]::Delete($file.Previous)
            }
            [IO.Directory]::Delete($stage)
        }
    }
}

$cargoArgs = @('build', '--release', '--locked', '--no-default-features', '--target-dir', $target)
if ($PrivateDiscord) { $cargoArgs += @('--features', 'private-discord') }
if ($Offline) { $cargoArgs += '--offline' }
# 成品的 Rust panic 路徑使用固定前綴。單獨指定編譯旗標時仍保留靜態 CRT。
$rustFlags = @('-C', 'target-feature=+crt-static')
$profileDirectory = [Environment]::GetFolderPath('UserProfile')
$prefixes = @(@($profileDirectory, '/build-user'), @($release.Project, '/oxide-ime'))
foreach ($mapping in $prefixes) {
    $original, $replacement = $mapping
    foreach ($prefix in @($original, $original.Replace('\','/'), "\\?\$original") | Select-Object -Unique) {
        $rustFlags += '--remap-path-prefix', "$prefix=$replacement"
    }
}
$activeVersion = $env:RUST_IME_RELEASE
$activeFlags = $env:CARGO_ENCODED_RUSTFLAGS
New-Item -ItemType Directory -Path $target -Force | Out-Null
$lock = [IO.File]::Open((Join-Path $target '.oxide-release.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
try {
    $env:RUST_IME_RELEASE = $release.Version
    $env:CARGO_ENCODED_RUSTFLAGS = $rustFlags -join [char]31
    Push-Location -LiteralPath $release.Project
    try {
        & cargo @cargoArgs --target x86_64-pc-windows-msvc --lib --bins
        if ($LASTEXITCODE -ne 0) { throw 'x64 版本建置失敗。' }
        & cargo @cargoArgs --target i686-pc-windows-msvc --lib
        if ($LASTEXITCODE -ne 0) { throw 'x86 版本建置失敗。' }
    } finally {
        Pop-Location
        $env:RUST_IME_RELEASE = $activeVersion
        $env:CARGO_ENCODED_RUSTFLAGS = $activeFlags
    }
    Publish-Release
} finally {
    $lock.Dispose()
}
$artifacts.Values
