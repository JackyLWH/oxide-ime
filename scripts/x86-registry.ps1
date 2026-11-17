function Get-ImeX86Server([Microsoft.Win32.RegistryKey]$Root, [string]$ClassPath) {
    $key = $Root.OpenSubKey("$ClassPath\InprocServer32")
    if ($null -eq $key) { return $null }
    try {
        $names = @($key.GetValueNames())
        if ($key.SubKeyCount -ne 0 -or @($names | Where-Object { $_ -notin @('', 'ThreadingModel') }).Count -ne 0) {
            throw '32 位元 COM 登錄包含額外資料，停止更新。'
        }
        $dll = $key.GetValue('', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $model = $key.GetValue('ThreadingModel', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if (-not $dll -or $model -ne 'Apartment' -or
            $key.GetValueKind('') -ne [Microsoft.Win32.RegistryValueKind]::String -or
            $key.GetValueKind('ThreadingModel') -ne [Microsoft.Win32.RegistryValueKind]::String) {
            throw '32 位元 COM 登錄格式不符合預期，停止更新。'
        }
        return [string]$dll
    } finally {
        $key.Dispose()
    }
}

function Set-ImeX86Server([Microsoft.Win32.RegistryKey]$Root, [string]$ClassPath, [string]$Dll) {
    if ($Dll) {
        $key = $Root.CreateSubKey("$ClassPath\InprocServer32", $true)
        if ($null -eq $key) { throw '無法建立 32 位元 COM 登錄。' }
        try {
            $key.SetValue('', $Dll, [Microsoft.Win32.RegistryValueKind]::String)
            $key.SetValue('ThreadingModel', 'Apartment', [Microsoft.Win32.RegistryValueKind]::String)
        } finally {
            $key.Dispose()
        }
    } else {
        $class = $Root.OpenSubKey($ClassPath, $true)
        if ($null -eq $class) { return }
        try {
            $server = $class.OpenSubKey('InprocServer32')
            if ($null -ne $server) {
                try {
                    if ($server.SubKeyCount -ne 0 -or @($server.GetValueNames() | Where-Object { $_ -notin @('', 'ThreadingModel') }).Count -ne 0) {
                        throw '32 位元 COM 登錄包含額外資料，不予刪除。'
                    }
                } finally {
                    $server.Dispose()
                }
            }
            $class.DeleteSubKey('InprocServer32', $false)
        } finally {
            $class.Dispose()
        }
    }
}
