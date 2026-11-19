# 維護 Oxide IME

| 位置 | 內容 |
| --- | --- |
| `src/` | 倉頡字庫、轉換和粵拼引擎，Windows TSF、候選窗、字庫服務及維護程式。 |
| `src/maintenance/` | 登入及重啟協調、使用者資料初始化、事件通道和維護介面。Windows PowerShell 原始碼在建置時內嵌入維護程式。 |
| `scripts/` | 開發建置、註冊及診斷腳本。`setup.iss` 管理安裝、升級及解除安裝。 |
| `assets/` | 編譯用圖示、COM 匯出定義、事件資訊清單、公用資料及初始範本。 |
| `data/` | 開發用資料，初始結構等同 `%LOCALAPPDATA%\OxideIME\data\`。 |
| `tools/` | Windows／LoL 診斷工具原始碼。 |
| `tests/` | Windows、AppContainer 及 RIME 的隔離測試和樣本。 |
| `licenses/` | 安裝程式原樣加入 `C:\Program Files\OxideIME\licenses\` 的授權與來源說明。 |
| `outputs/` | 正式發佈的 DLL、字庫服務、開發用維護程式及安裝包。 |
| `work/` | 編譯快取、上游快照、暫存安裝內容、回歸樣本及驗證原始輸出。 |

## 建置

版本由 `release-version.txt` 指定。需要 x64／x86 Rust MSVC 目標、MSVC 和含有 `rc.exe` 和 `mc.exe` 的 Windows SDK。安裝程式使用 Inno Setup 7.1 或以上，可用 `scoop install extras/inno-setup` 安裝。需要離線使用已取得的 Cargo 相依套件時加 `-Offline`。

~~~powershell
pwsh -NoProfile -File .\scripts\build-release.ps1 -Offline
pwsh -NoProfile -File .\scripts\build-installer.ps1 -Offline
~~~

第二個命令從 Cangjie3-Plus 的同一個官方 Git 提交取得字庫與 MIT 授權。輸出的資料檔頭記錄原始提交。已取得同一個經驗證的上游快照時，可用 `-PublicSnapshot` 指定該資料夾。安裝版維護程式內嵌這份倉頡快照、`assets/public-data/` 的公用資料及 `assets/templates/` 的初始範本。公開安裝程式檔名為 `OxideIme-Setup.exe`。變更公用來源或 Rust 相依套件時，同步更新 `licenses/` 的來源說明和授權。

## PowerShell 腳本

| 腳本 | 使用位置 |
| --- | --- |
| `release-info.ps1` | 統一解析組建及測試用的版本與檔名。 |
| `build-release.ps1` | 建置 x64／x86 DLL、Broker 和 Maintenance。 |
| `build-installer.ps1` | 取得公用倉頡、核對授權、建置附初始資料的 Maintenance，再編譯 `setup.iss`。 |
| `build-icon.ps1` | 由原始 PNG 重建 ICO。 |
| `msvc.ps1` | 尋找 MSVC 建置環境，供 XAML 與入口探針測試。 |
| `register.ps1`、`update-dll.ps1`、`unregister.ps1` | 管理員從開發目錄更新或移除 TSF 登錄，委由 Maintenance 執行。 |
| `sandbox-broker.ps1` | 開發版以一般使用者權限執行沙盒字庫服務。正式版由登入維護程序啟動 Broker。 |
| `diagnostics.ps1`、`src/maintenance/events.ps1` | 從開發目錄讀取或管理事件檢視器通道，共用維護程式的事件讀取邏輯。 |
| `update-clipboard-dictionaries.py` | 以 `--source-dir` 指定 JSON 規則，輸出開發用 `data/clipboard_s2t/`。 |
| `src/maintenance/dialogs.ps1` | 選擇資料目錄、更新項目、匯出日誌及設定指定程式的視窗。 |
| `src/maintenance/registration.ps1` | 安裝、升級及解除安裝的 Windows 系統登錄和事件通道設定。 |
| `tests/tsf_xaml_test.ps1`、`tests/tsf_x86_test.ps1` | x64／x86 XAML 宿主測試與 x86 獨立 COM 登錄測試。 |
| `tools/diagnostics/` 中的兩個 LoL 追蹤腳本及 `build-entry-probe.ps1` | LoL 入口及系統事件診斷，留作開發排查。 |

原本的獨立 LoL 復原執行檔、安裝管理腳本和公用更新排程腳本已由 Maintenance 接管。Inno Setup 執行受保護的 Maintenance 做 x64／x86 註冊及清理。使用者資料初始化和背景更新由登入者以一般權限執行。自訂資料路徑用 `HKCU\Software\OxideIME\DataDirectory` 定位。從開發目錄執行時，讀取的詞庫、更新設定和套用的公用更新都位於專案的 `data/`。

## 驗證

~~~powershell
cargo test --locked --offline --lib
cargo test --locked --offline --target i686-pc-windows-msvc --lib
cargo clippy --locked --offline --all-targets -- -D warnings
cargo clippy --locked --offline --target i686-pc-windows-msvc --all-targets -- -D warnings
pwsh -NoProfile -File .\tests\tsf_xaml_test.ps1 -FixtureOnly
pwsh -NoProfile -File .\tests\tsf_x86_test.ps1 -FixtureOnly
~~~

從開發產物使用隔離字庫測試上屏、滑鼠及 TSF 自繪候選。

~~~powershell
. .\scripts\release-info.ps1
$release = Get-ImeRelease
python -B .\tests\tsf_real_store_test.py $release.Dll
pwsh -NoProfile -File .\tests\tsf_xaml_test.ps1 -FixtureOnly -LongText .\work\regression\zs.txt
python -B .\tests\tsf_privacy_test.py $release.Dll
python -B .\tests\tsf_mouse_test.py $release.Dll
python -B .\tests\tsf_uiless_activation_test.py $release.Dll
~~~

AppContainer 驗證使用 `integration-fixtures` 組建。此測試功能產生合成剪貼簿和專用接口，僅供隔離測試。

~~~powershell
cargo build --release --offline --features integration-fixtures --target-dir work/fixture-target
python -B .\tests\appcontainer_test.py .\work\fixture-target\release\oxide_ime.dll .\work\fixture-target\release\oxide-ime-broker.exe
~~~

另可加 `--registered-dll` 核對目前 Windows 登記的相同版本。32 位元 LPAC 可用 x86 DLL、x64 Broker 及對應的 x86 Python 進行。開發主機以外的完整安裝、重裝及解除安裝可按 [安裝說明](installation.md) 驗證。
