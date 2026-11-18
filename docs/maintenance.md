# 維護 Oxide IME

| 目錄 | 內容 |
| --- | --- |
| `src/engine.rs`、`src/dictionary/` | 組字、候選與選項，以及倉頡碼表的重新載入。碼表解析與查詢在 `src/dictionary.rs`。 |
| `src/tsf/` | Windows COM、原生組字、候選窗、狀態浮標及工作列圖示。 |
| `src/diagnostics.rs`、`assets/rust-ime-events.man` | ETW 事件供應者及 Windows 事件通道。 |
| `src/broker/` | 沙盒字庫的客戶端、服務端、通訊格式、命名管道、共用模式及剪貼簿轉換權限。 |
| `assets/` | 原始圖標、生成的 ICO 及 Windows 資源定義。 |
| `data/` | 正式字庫、模糊音設定、繁簡轉換表及粵拼資料。 |
| `scripts/`、`tests/` | 發行、安裝與 Windows 整合測試。 |
| `tools/rime/` | 粵拼資料的原始來源、授權及可重現的重建工具。 |
| `outputs/` | 發行用 x64／x86 DLL、字庫服務及安裝程式。 |
| `work/`、`backups/` | 建置與驗證產物、安裝前設定備份。此兩目錄與 `outputs/` 均不納入 Git。 |

`release-version.txt` 指定預設發行版本。正式建置需要 x64／x86 的 Rust MSVC 目標、MSVC 建置工具及附有 `rc.exe` 與 `mc.exe` 的 Windows SDK。已取得 Cargo 相依套件時，可加 `-Offline`。發行腳本會建立兩個 DLL 及 x64 字庫服務，均靜態連結 MSVC 執行階段。每次發行使用新的版本檔名。

```powershell
pwsh -NoProfile -File .\scripts\build-release.ps1 -Offline
```

安裝程式使用 Inno Setup 7.1 或以上。可用 `scoop install extras/inno-setup` 安裝建置工具，然後執行 `pwsh -NoProfile -File .\scripts\build-installer.ps1`。建置使用上游 Cangjie3-Plus 的同一 Git 提交取得 `cj3.txt` 與授權，轉成輸入引擎的 Tab 字典格式。來源修訂寫在資料檔頭。

正式安裝預設每星期日 04:00 由 Windows 工作排程器以 LocalService 執行 `oxide_ime_broker_stageXX.exe --update-public`。它只寫入 `public-updates`。更新週期儲存在 data/update-interval.txt，更新選項儲存在 `data/update-policy.txt`。更新分組各有一份發佈檔案，驗證後以同一磁碟區的重新命名套用。失敗的分組沿用上一版，其他分組可正常更新。GitHub 來源先取得修訂編號，同一來源的所有檔案均從該修訂下載。

- 粵拼更新核對 Rime 字典和 CanCLID 讀音的所有字音配對，處理直接數值權重。字典維持原修訂時可用既有 librime 同音排序，有新字典時依讀音分類、常用排名、權重及字典次序排序。
- 香港排名沿用 manifest 的粵典、Cifu、香港外字表及中大現有資料版本。中大正式原始統計表尚未確認對應來源，該部分固定使用現有快照。
- 公用倉頡更新使用 Cangjie3-Plus。發佈至公用快照；使用者自行替換的碼表及附加詞庫優先依 [安裝說明](installation.md) 讀取。

日後發行時將 `release-version.txt` 改為下一個版本，再執行上面的建置腳本。註冊、更新與測試會自動讀取版本。若只想生成另一個名稱的正式產物，可傳入 `-Version stage46`。

## 驗證

從專案根目錄執行：

```powershell
cargo fmt --all -- --check
cargo test --offline -- --test-threads=1
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline --target i686-pc-windows-msvc -- --test-threads=1
cargo clippy --offline --all-targets --target i686-pc-windows-msvc -- -D warnings
cargo test --offline candidate_window_shows_and_hides_without_activation -- --ignored --test-threads=1
pwsh -NoProfile -File .\tests\update_dll_test.ps1
pwsh -NoProfile -File .\tests\x86_registry_test.ps1
```

更新模擬測試驗證 Windows 登錄與沙盒服務在失敗時能回退。正式版本建置後，可測試 TSF 的文字儲存、滑鼠選字及 UIElement。以下測試使用隔離桌面或合成詞條。XAML 測試需要先註冊與發行版本相符的 DLL。

```powershell
. .\scripts\release-info.ps1
$release = Get-ImeRelease
python .\tests\tsf_real_store_test.py
python .\tests\tsf_privacy_test.py
python .\tests\tsf_mouse_test.py $release.Dll
python .\tests\tsf_uiless_activation_test.py
pwsh -NoProfile -File .\tests\tsf_xaml_test.ps1
pwsh -NoProfile -File .\tests\tsf_x86_test.ps1
```

沙盒整合測試須使用 `integration-fixtures` 生成的 DLL 及字庫服務。測試版包含合成剪貼簿及測試專用剪貼簿授權接口，切勿安裝為正式版。`--registered-dll` 額外驗證 Windows 可載入正式 DLL，以及沙盒能透過已安裝的正式文字服務輸入。

```powershell
cargo build --release --offline --features integration-fixtures --target-dir work/fixture-target
python .\tests\appcontainer_test.py .\work\fixture-target\release\oxide_ime.dll .\work\fixture-target\release\oxide-ime-broker.exe --registered-dll $release.Dll
```

測試 x86 LPAC 時另加 `--target i686-pc-windows-msvc --lib` 建置 x86 測試 DLL。用 x64 測試版字庫服務，並傳入 `--lpac --python-root <32 位元 Python 的安裝目錄>`。本機現有測試執行環境放在 `work/toolchain/python-x86/`。

可加 `-- --skip real_dictionary_matches_observed_rime_candidates` 執行略過專案碼表的 Rust 單元測試。AppContainer 測試使用合成詞條驗證讀取隔離、候選快照及跨程序模式。剪貼簿轉換字典更新方式見 [資料說明](../data/clipboard_s2t/README.md)。舊版內嵌的字型可從 Git 歷史找回，現用版本從 Windows 讀取字型。圖標可執行 `scripts/build-icon.ps1` 重建。


沿用 COM 類別、TSF 設定檔、安裝程式 AppId 及 RustIme 事件通道。原有安裝保留 Program Files 下的舊路徑，首次安裝使用 Oxide IME 目錄。使用者選擇的資料目錄存於 HKCU\Software\RustIme 的 DataDirectory，預設使用 %LOCALAPPDATA%\RustIme\data。
