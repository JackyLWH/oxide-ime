# 安裝及使用 Rust IME

執行 `RustIme-Setup-stageXX.exe`。安裝程式支援 Windows 10 2004 或之後的 x64 Windows，並註冊 64 位元及 32 位元輸入法。選擇要每週更新的公用資料，以及要下載的缺少字型。跳過字型安裝時會使用 Windows 後備字型。

重新開啟要打字的程式，在文字區按 **Win+Space** 選 **Rust IME（測試版）**。如未列出，到 Windows **設定 → 時間與語言 → 語言與地區 → 中文（繁體，台灣）→ 語言選項 → 新增鍵盤** 選取。按一下 Shift 切換中英。中文模式輸入 `a` 再按空白鍵，應上屏「日」。

**Shift** 切換目前中英，**Ctrl+/** 切換目前繁簡，同一個登入工作階段的程式會共用這兩項狀態。「繁」原文直出，「簡」把繁體轉為簡體。未組字時按 **F4** 可設定「預設輸入模式」，該項在下次登入時生效。

## 自訂詞庫

| 檔案 | 用途 |
| --- | --- |
| `%LOCALAPPDATA%\RustIme\data\cangjie3_custom.dict.yaml` | 附加個人詞條。 |
| `%LOCALAPPDATA%\RustIme\data\cangjie3.dict.yaml` | 選用完整碼表，優先於安裝及下載的公用碼表。 |
| `%LOCALAPPDATA%\RustIme\data\homophone.fuzzy.yaml` | 自訂同音及粵拼的模糊音規則。 |

可自行建立目錄及檔案。字典使用 UTF-8，`...` 之後每行依次填詞條、Tab、小寫編碼，詞條內的 `\n` 表示換行。儲存後下一次輸入會讀取新版本。AppContainer 應用透過同一登入者的本機字庫服務取得候選和選字結果。

## 更新及解除安裝

安裝程式提供四個獨立的更新選項，每星期日 04:00 檢查選用的公用資料。取消項目會停止更新並保留最後成功版本。更新結果見 `Program Files\Rust IME\public-updates\last-update.txt`。若需立即檢查，可在 Windows 工作排程器執行 `RustImePublicData`。

再次執行安裝程式可修改更新選項，使用較新版安裝程式可升級。來自開發腳本的原有登錄須先用該專案的 `unregister.ps1` 解除，再執行安裝程式。個人詞庫可自行複製到上述目錄。

在 Windows **設定 → 應用程式 → 已安裝的應用程式** 解除安裝 Rust IME。登入者的詞庫、模式偏好及選裝字型會保留。

## 日誌

Rust IME 的一般事件位於 Windows 事件檢視器的 **應用程式及服務記錄 → RustIme → Operational**。可在安裝目錄執行 `powershell -NoProfile -File .\scripts\diagnostics.ps1` 讀取近 24 小時的結構化記錄。排查輸入問題時，以系統管理員執行腳本並加上 `-Action Enable`，重現一次後以 `-Action Disable` 結束詳細記錄。
