# 維護 Rust IME

| 目錄 | 內容 |
| --- | --- |
| `src/engine.rs`、`src/dictionary/` | 組字、候選與選項，以及倉頡碼表的重新載入。碼表解析與查詢在 `src/dictionary.rs`。 |
| `src/tsf/` | Windows COM、原生組字、候選窗、狀態浮標及工作列圖示。 |
| `src/broker/` | 沙盒字庫的客戶端、服務端、通訊格式、命名管道及應用授權。 |
| `assets/` | 原始圖標、生成的 ICO 及 Windows 資源定義。 |
| `data/` | 正式字庫、模糊音設定、繁簡轉換表及粵拼資料。 |
| `scripts/`、`tests/` | 發行、安裝與 Windows 整合測試。 |
| `tools/rime/` | 粵拼資料的原始來源、授權及可重現的重建工具。 |
| `outputs/` | 當前發行的 x64／x86 DLL、字庫服務及上個可回退版本。 |
| `work/`、`backups/` | 建置與驗證產物、安裝前設定備份。此兩目錄與 `outputs/` 均不納入 Git。 |

`release-version.txt` 指定預設發行版本。正式建置需要 x64／x86 的 Rust MSVC 目標、MSVC 建置工具及 Windows SDK。已取得 Cargo 相依套件時，可加 `-Offline`。發行腳本會建立兩個 DLL 及 x64 字庫服務，不覆蓋已存在的同名產物。

```powershell
pwsh -NoProfile -File .\scripts\build-release.ps1 -Offline
```

日後發行時將 `release-version.txt` 改為下一個版本，再執行上面的建置腳本。註冊、更新與測試會自動讀取版本。若只想生成另一個名稱的正式產物，可傳入 `-Version stage35`。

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

沙盒整合測試須使用 `integration-fixtures` 生成的 DLL 及字庫服務。測試版包含合成剪貼簿及測試專用授權接口，切勿安裝為正式版。`--registered-dll` 額外驗證 Windows 可載入正式 DLL，以及直接讀取實際私人字典仍被拒絕。

```powershell
cargo build --release --offline --features integration-fixtures --target-dir work/fixture-target
python .\tests\appcontainer_test.py .\work\fixture-target\release\rust_ime.dll .\work\fixture-target\release\rust-ime-broker.exe --registered-dll $release.Dll
```

測試 x86 LPAC 時另加 `--target i686-pc-windows-msvc --lib` 建置 x86 測試 DLL。用 x64 測試版字庫服務，並傳入 `--lpac --python-root <32 位元 Python 的安裝目錄>`。本機現有測試執行環境放在 `work/toolchain/python-x86/`。

Rust 單元測試只讀取基本碼表與已納入版本管理的合成測試資料。剪貼簿轉換字典更新方式見 [資料說明](../data/clipboard_s2t/README.md)。舊版內嵌的字型可從 Git 歷史找回，現用版本從 Windows 讀取字型。圖標可執行 `scripts/build-icon.ps1` 重建。
