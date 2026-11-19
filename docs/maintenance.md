# 維護 Oxide IME

| 位置 | 內容 |
| --- | --- |
| `src/` | 倉頡字庫、轉換和粵拼引擎，Windows TSF、候選窗、字庫服務及維護程式。 |
| `src/maintenance/` | 登入及重啟協調、使用者資料初始化、事件通道和維護介面。Windows PowerShell 原始碼在建置時內嵌入維護程式。 |
| `scripts/` | 開發建置、註冊、資源重建及讀取診斷記錄的腳本。 |
| `installer/` | Inno Setup 的安裝、升級及解除安裝設定。 |
| `assets/` | 圖示、COM 匯出定義與事件 Manifest。事件訊息資源編入維護程式。 |
| `data/` | 開發字庫、公開快照及資料範本。安裝包的公用倉頡來自上游快照。 |
| `tools/` | 固定 RIME 資料的重建程式，及 Windows／LoL 診斷工具。 |
| `third_party/` | librime 標頭與授權，以及常用字和粵拼的固定上游資料。 |
| `tests/` | Windows、AppContainer 及 RIME 的隔離測試和樣本。 |
| `licenses/` | 發佈用資料來源與第三方授權說明。 |
| `outputs/` | 正式發佈的 DLL、字庫服務、開發用維護程式及安裝包。 |
| `work/` | 編譯快取、上游快照、暫存安裝內容、回歸樣本及驗證原始輸出。 |

## 建置

版本由 `release-version.txt` 指定。需要 x64／x86 Rust MSVC 目標、MSVC 和含有 `rc.exe` 和 `mc.exe` 的 Windows SDK。安裝程式使用 Inno Setup 7.1 或以上，可用 `scoop install extras/inno-setup` 安裝。需要離線使用已取得的 Cargo 相依套件時加 `-Offline`。

~~~powershell
pwsh -NoProfile -File .\scripts\build-release.ps1 -Offline
pwsh -NoProfile -File .\scripts\build-installer.ps1 -Offline
~~~

第二個命令從 Cangjie3-Plus 的同一個官方 Git 提交取得字庫與 MIT 授權。輸出的資料檔頭記錄原始提交。已取得同一個經驗證的上游快照時，可用 `-PublicSnapshot` 指定該資料夾。安裝版維護程式會一併內嵌公用資料和初始範本，用以初始化每個登入者的資料目錄。公開安裝程式檔名為 `OxideIme-Setup.exe`。

## PowerShell 腳本

| 腳本 | 使用位置 |
| --- | --- |
| `release-info.ps1` | 統一解析組建及測試用的版本與檔名。 |
| `build-release.ps1` | 建置 x64／x86 DLL、Broker 和 Maintenance。 |
| `build-installer.ps1` | 取得公用倉頡、收集授權、建置附初始資料的 Maintenance，再編譯 Inno Setup。 |
| `build-icon.ps1` | 由原始 PNG 重建 ICO。 |
| `msvc.ps1` | 尋找 MSVC 建置環境，供 XAML 與入口探針測試。 |
| `register.ps1`、`update-dll.ps1`、`unregister.ps1` | 管理員從開發目錄更新或移除 TSF 登錄，委由 Maintenance 執行。 |
| `sandbox-broker.ps1` | 開發版以一般使用者權限執行沙盒字庫服務。正式版由登入維護程序啟動 Broker。 |
| `diagnostics.ps1`、`src/maintenance/events.ps1` | 從開發目錄讀取或管理事件檢視器通道，共用維護程式的事件讀取邏輯。 |
| `src/maintenance/dialogs.ps1` | 選擇資料目錄、更新項目、匯出日誌及設定指定程式的視窗。 |
| `src/maintenance/registration.ps1` | 安裝、升級及解除安裝的 Windows 系統登錄和事件通道設定。 |
| `tests/tsf_xaml_test.ps1`、`tests/tsf_x86_test.ps1` | x64／x86 XAML 宿主測試與 x86 獨立 COM 登錄測試。 |
| `tools/diagnostics/` 中的兩個 LoL 追蹤腳本及 `build-entry-probe.ps1` | LoL 入口及系統事件診斷，留作開發排查。 |

原本的獨立 LoL 復原執行檔、安裝管理腳本和公用更新排程腳本已由 Maintenance 接管。Inno Setup 執行受保護的 Maintenance 做 x64／x86 註冊及清理。使用者資料初始化和背景更新由登入者以一般權限執行。自訂資料路徑用 `HKCU\Software\OxideIME\DataDirectory` 定位。從開發目錄執行時沿用專案的資料及測試目錄。

## 驗證

~~~powershell
cargo test --locked --offline --lib -- --skip real_dictionary_matches_observed_rime_candidates
cargo test --locked --offline --target i686-pc-windows-msvc --lib -- --skip real_dictionary_matches_observed_rime_candidates
cargo clippy --locked --offline --all-targets -- -D warnings
cargo clippy --locked --offline --target i686-pc-windows-msvc --all-targets -- -D warnings
python -B .\tools\rime\build_data.py --check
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
