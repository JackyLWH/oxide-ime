param(
    [Parameter(Mandatory)]
    [ValidateSet('hk', 'tw')]
    [string]$Language
)
$ErrorActionPreference = 'Stop'
$id = '{4BD0700E-5DD1-4310-A9D2-F3D579D54730}'
$profile = '{21A75529-20A1-4CF2-B7D8-1BB94267E1C9}'
$class = "SOFTWARE\Classes\CLSID\$id"
$profiles = "SOFTWARE\Microsoft\CTF\TIP\$id\LanguageProfile"
$selected = @{hk='0C04'; tw='0404'}[$Language]
$other = if ($Language -eq 'hk') { '0404' } else { '0C04' }

$views = @{}
try {
    foreach ($view in 'Registry64', 'Registry32') {
        $views[$view] = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', $view)
    }
    $registry = $views.Registry64
    $key = $registry.OpenSubKey($class)
    if (!$key) { throw '找不到 Oxide COM 登記。' }
    try {
        if ($key.GetValue('InputLanguage') -cne $Language) { throw "安裝未儲存所選語言 $Language。" }
    } finally { $key.Dispose() }
    $dlls = @{}
    foreach ($view in $views.Keys) {
        $key = $views[$view].OpenSubKey("$class\InprocServer32")
        if (!$key) { throw "找不到 $view COM 登記。" }
        try {
            $dlls[$view] = $key.GetValue('')
            if (!(Test-Path -LiteralPath $dlls[$view] -PathType Leaf)) { throw "找不到 $view DLL。" }
        } finally { $key.Dispose() }
    }
    if ($dlls.Registry32 -eq $dlls.Registry64 -or $dlls.Registry32 -notlike '*_x86.dll') {
        throw 'x64 與 x86 應使用各自的 DLL。'
    }
    foreach ($languageId in $selected, $other) {
        $key = $registry.OpenSubKey("$profiles\0x0000$($languageId.ToLowerInvariant())\$profile")
        if (!$key) { throw "找不到 $languageId 的 TSF 設定檔。" }
        try {
            if ($key.GetValue('IconFile') -ne $dlls.Registry64) { throw "$languageId 圖示指向錯誤版本。" }
        } finally { $key.Dispose() }
    }
    $languages = Get-WinUserLanguageList
    $selectedTip = '{0}:{1}{2}' -f $selected,$id,$profile
    $otherTip = '{0}:{1}{2}' -f $other,$id,$profile
    if ($selectedTip -notin $languages.InputMethodTips -or $otherTip -in $languages.InputMethodTips) {
        throw '使用者的 Windows 鍵盤清單應只包含所選的 Oxide 語言。'
    }
    if ($Language -eq 'hk') {
        $mappedTags = @($languages | Where-Object { $selectedTip -in $_.InputMethodTips } |
            ForEach-Object LanguageTag)
        if ($mappedTags.Count -ne 1 -or $mappedTags[0] -notin 'zh-Hant-HK', 'zh-HK') {
            throw 'Oxide 0C04 必須列在 Windows 香港繁體中文的鍵盤清單。'
        }
    }
    "PASS: $Language 及其圖示、x64／x86 登記、目前使用者鍵盤清單。"
} finally {
    foreach ($view in $views.Values) { $view.Dispose() }
}
