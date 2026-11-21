param(
    [string]$Version,
    [switch]$Offline,
    [switch]$PrivateDiscord
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-info.ps1')
$release = Get-ImeRelease $Version -PrivateDiscord:$PrivateDiscord
$target = Join-Path $release.Project $(if ($PrivateDiscord) { 'work\target-private-discord' } else { 'work\target-release' })
$sources = [ordered]@{
    Dll = 'x86_64-pc-windows-msvc\release\oxide_ime.dll'
    DllX86 = 'i686-pc-windows-msvc\release\oxide_ime.dll'
    Broker = 'x86_64-pc-windows-msvc\release\oxide-ime-broker.exe'
    Maintenance = 'x86_64-pc-windows-msvc\release\oxide-ime-maintenance.exe'
}
$stage = Join-Path $release.Binaries '.oxide-release'
$journal = Join-Path $stage 'release.json'
$draft = "$journal.tmp"

function Get-ReleaseFiles($edition) {
    foreach ($kind in $sources.Keys) {
        $pending = Join-Path $stage $kind
        [pscustomobject]@{
            Kind = $kind
            Source = Join-Path $target $sources[$kind]
            Pending = $pending
            Destination = $edition.$kind
            Previous = "$pending.previous"
        }
    }
}
$files = @(Get-ReleaseFiles $release)

function Get-ExistingEntry([string]$path) {
    try {
        Get-Item -LiteralPath $path -Force
    } catch [System.Management.Automation.ItemNotFoundException] {
        return
    }
}

function Get-ExistingBinary([string]$path) {
    $entry = Get-ExistingEntry $path
    if ($entry -and ($entry.PSIsContainer -or ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint))) {
        throw "發佈產物的路徑類型不符：$path"
    }
    $entry
}

function Restore-Release {
    $directory = Get-ExistingEntry $stage
    if (-not $directory) { return }
    if (-not $directory.PSIsContainer -or ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "發佈暫存目錄的路徑類型不符：$stage"
    }
    $allowed = $files.Pending + $files.Previous + @($journal, $draft)
    $entries = @(Get-ChildItem -LiteralPath $stage -Force)
    foreach ($entry in $entries) {
        if ($entry.FullName -notin $allowed -or $entry.PSIsContainer -or
            ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "發佈暫存目錄含有未預期的檔案：$($entry.FullName)"
        }
    }
    $stagedFiles = @($entries | ForEach-Object FullName)
    if ($journal -in $stagedFiles) {
        $state = [IO.File]::ReadAllText($journal) | ConvertFrom-Json -AsHashtable
        if ($state.Version -isnot [string] -or $state.Version -cnotmatch '\Av[1-9][0-9]*\.[0-9]+(?:\.[0-9]+)?\z' -or
            $state.Original -isnot [array] -or
            @($state.Original | Where-Object { $_ -cnotin $sources.Keys }).Count -ne 0) {
            throw "無法辨識未完成的發佈紀錄：$journal"
        }
        $previousRelease = Get-ImeRelease $state.Version -PrivateDiscord:$PrivateDiscord
        $previousFiles = @(Get-ReleaseFiles $previousRelease)
        for ($i = $previousFiles.Count - 1; $i -ge 0; $i--) {
            $file = $previousFiles[$i]
            $destination = Get-ExistingBinary $file.Destination
            if ($file.Kind -cin $state.Original) {
                if ($file.Previous -in $stagedFiles) {
                    [IO.File]::Move($file.Previous, $file.Destination, $true)
                } elseif (-not $destination) {
                    throw "找不到原有發佈檔案或備份：$($file.Destination)"
                }
            } elseif ($destination -and ($file.Pending -notin $stagedFiles)) {
                # 新增檔案的暫存名稱已被原子移動，原有版本沒有這個檔案。
                [IO.File]::Delete($file.Destination)
            }
        }
        [IO.File]::Delete($journal)
        Write-Verbose "已復原未完成的發佈 $($state.Version)。"
    }
    foreach ($path in $allowed) {
        [IO.File]::Delete($path)
    }
    [IO.Directory]::Delete($stage)
}

function Publish-Release {
    New-Item -ItemType Directory -Path $release.Binaries -Force | Out-Null
    New-Item -ItemType Directory -Path $stage | Out-Null
    try {
        $original = @(foreach ($file in $files) {
            Copy-Item -LiteralPath $file.Source -Destination $file.Pending
            if ((Get-Item -LiteralPath $file.Pending).Length -eq 0) {
                throw "建置產物為空：$($file.Source)"
            }
            if (Get-ExistingBinary $file.Destination) { $file.Kind }
        })
        # 清單原子就緒後才能換檔，提交後才可清理原有檔案備份。
        $state = @{ Version = $release.Version; Original = $original } | ConvertTo-Json -Compress
        [IO.File]::WriteAllText($draft, $state)
        [IO.File]::Move($draft, $journal)
        foreach ($file in $files) {
            if ($file.Kind -cin $original) {
                [IO.File]::Replace($file.Pending, $file.Destination, $file.Previous)
            } else {
                [IO.File]::Move($file.Pending, $file.Destination)
            }
        }
        [IO.File]::Delete($journal)
    } catch {
        $failure = $_
        try {
            Restore-Release
        } catch {
            throw "發佈失敗：$($failure.Exception.Message)。原有檔案備份保留於 $stage。還原錯誤：$($_.Exception.Message)"
        }
        throw $failure
    }
    Restore-Release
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
    Restore-Release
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
$files.Destination
