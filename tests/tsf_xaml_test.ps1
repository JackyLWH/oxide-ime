param(
    [string]$Dll
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
. (Join-Path $root 'scripts\release-info.ps1')
if (-not $Dll) { $Dll = (Get-ImeRelease).Dll }
$dllPath = (Resolve-Path -LiteralPath $Dll).Path
$server = 'HKLM:\SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32'
$registered = (Get-Item -LiteralPath $server).GetValue('')
if (-not $registered -or [IO.Path]::GetFullPath($registered) -ne $dllPath) {
    throw '測試 DLL 與目前註冊的輸入法不同。'
}
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere -PathType Leaf)) { throw '找不到 Visual Studio 安裝查詢工具。' }
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or -not $vs) { throw '找不到 MSVC x64 建置工具。' }
$vcvars = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
if (-not (Test-Path -LiteralPath $vcvars -PathType Leaf)) { throw '找不到 vcvars64.bat。' }

$testWork = Join-Path $root 'work\tsf-xaml-test'
$bin = Join-Path $testWork 'bin'
$fixture = Join-Path $testWork 'fixture'
New-Item -ItemType Directory -Force -Path $bin, (Join-Path $fixture 'outputs'), (Join-Path $fixture 'data') | Out-Null
$exe = Join-Path $bin 'tsf_xaml_test.exe'
$obj = Join-Path $bin 'tsf_xaml_test.obj'
$source = Join-Path $PSScriptRoot 'tsf_xaml_test.cpp'
$manifest = Join-Path $PSScriptRoot 'tsf_xaml_test.manifest'
$command = 'call "{0}" >nul && cl.exe /nologo /std:c++20 /utf-8 /EHsc /MD /DUNICODE /D_UNICODE /I"!WindowsSdkDir!Include\!WindowsSDKVersion!cppwinrt" /Fo"{1}" "{2}" /Fe:"{3}" /link /MANIFEST:EMBED /MANIFESTINPUT:"{4}" user32.lib runtimeobject.lib windowsapp.lib ole32.lib uuid.lib' -f $vcvars, $obj, $source, $exe, $manifest
& $env:ComSpec /d /v:on /c $command
if ($LASTEXITCODE -ne 0) { throw '無法建置 XAML 測試宿主。' }

$fixtureDll = Join-Path $fixture 'outputs\rust_ime_fixture.dll'
Copy-Item -LiteralPath $dllPath -Destination $fixtureDll -Force
$utf8 = [Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText((Join-Path $fixture 'data\cangjie3.dict.yaml'), "---`n...`n日`ta`n曰`ta`n", $utf8)
[IO.File]::WriteAllText((Join-Path $fixture 'data\cangjie3_custom.dict.yaml'), "---`n...`n第一行。\n第二行🙂。\n最後一行。`tz`n", $utf8)
& $exe --registered $dllPath
if ($LASTEXITCODE -ne 0) { throw '已註冊的輸入法未通過沉浸式載入測試。' }
& $exe --fixture $fixtureDll
if ($LASTEXITCODE -ne 0) { throw '沉浸式 XAML 輸入測試失敗。' }
