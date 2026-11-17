$ErrorActionPreference = 'Stop'
. (Join-Path (Split-Path $PSScriptRoot -Parent) 'scripts\x86-registry.ps1')
$root = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::CurrentUser, [Microsoft.Win32.RegistryView]::Registry32)
$classPath = 'Software\RustImeRegistryTests\' + [guid]::NewGuid().ToString()
$serverPath = "$classPath\InprocServer32"
try {
    if ($null -ne (Get-ImeX86Server $root $classPath)) { throw '測試項目不應已存在。' }
    Set-ImeX86Server $root $classPath 'C:\example\first.dll'
    if ((Get-ImeX86Server $root $classPath) -ne 'C:\example\first.dll') { throw '未能建立 32 位元登錄。' }
    Set-ImeX86Server $root $classPath 'C:\example\second.dll'
    if ((Get-ImeX86Server $root $classPath) -ne 'C:\example\second.dll') { throw '未能更新 32 位元登錄。' }
    $server = $root.OpenSubKey($serverPath, $true)
    try { $server.SetValue('Unrelated', 'preserve') } finally { $server.Dispose() }
    try { Get-ImeX86Server $root $classPath; throw '應拒絕含額外資料的登錄。' }
    catch { if ($_.Exception.Message -notmatch '包含額外資料') { throw } }
    try { Set-ImeX86Server $root $classPath $null; throw '不應刪除含額外資料的登錄。' }
    catch { if ($_.Exception.Message -notmatch '包含額外資料') { throw } }
    $server = $root.OpenSubKey($serverPath, $true)
    try {
        if ($server.GetValue('Unrelated') -ne 'preserve') { throw '額外資料未獲保留。' }
        $server.DeleteValue('Unrelated')
    } finally { $server.Dispose() }
    Set-ImeX86Server $root $classPath $null
    if ($null -ne (Get-ImeX86Server $root $classPath)) { throw '未能移除測試登錄。' }
    '32 位元 COM 登錄建立、更新、移除及保護額外資料：OK'
} finally {
    $class = $root.OpenSubKey($classPath, $true)
    if ($null -ne $class) {
        try {
            $server = $class.OpenSubKey('InprocServer32', $true)
            if ($null -ne $server) {
                try { $server.DeleteValue('Unrelated', $false) } finally { $server.Dispose() }
                $class.DeleteSubKey('InprocServer32', $false)
            }
        } finally { $class.Dispose() }
        $root.DeleteSubKey($classPath, $false)
    }
    $root.Dispose()
}
