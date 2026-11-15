# rust-ime

以 Rust 和 Windows 原生 Text Services Framework（TSF）開發的個人輸入法。
目前範圍為 x64 最小原型：註冊、啟用及固定文字上屏；倉頡查字和候選功能留待後續階段。
已選用此輸入法時，在支援 TSF 的 x64 桌面文字欄位按 **F9**，應插入 `測試：倉頡三代`。
其他按鍵會交還應用程式；搭配 Shift、Ctrl、Alt 或 Windows 鍵的 F9 不攔截。

此階段沒有倉頡查字、組字、候選框或中英切換，不能當作日常倉頡輸入法使用。

## 開發環境

- Windows x64、Rust `x86_64-pc-windows-msvc`、MSVC x64、Windows SDK。
- 本次已檢查：Rust 1.100.0、MSVC 14.52.37025、Windows SDK 10.0.26100.0；目前未發現缺少的建置工具。
- 不需下載 Rust 套件；建置產物及原始驗證紀錄放在 `work/`。

```powershell
cargo test --offline -- --test-threads=1
cargo build --release --offline
Copy-Item .\work\target\release\rust_ime.dll .\outputs\rust_ime_current.dll
```

測試包含 COM 類別工廠、文字服務生命週期、模擬 TSF 編輯成功及失敗，以及 Windows TSF 管理員初始化。
模擬測試不能代替下列實際註冊與輸入測試。

已註冊並為目前使用者啟用本輸入法後，也可執行 `python .\tests\tsf_real_store_test.py`。此選用整合測試使用已安裝的 Python，在獨立程序內載入正式 DLL、建立 Windows TSF 和記憶體文字儲存，再直接呼叫服務的按鍵處理，確認每次完整提交及連續輸入；不操作使用者文件或剪貼簿。

## 註冊及人工測試

1. 從專案根目錄完成上述建置；DLL 註冊後請不要移動或直接覆蓋它。
2. 以**系統管理員身分**開啟 x64 PowerShell，切換到專案根目錄，執行 `pwsh -NoProfile -ExecutionPolicy Bypass -File .\scripts\register.ps1`。註冊會建立此專案的機器層級 COM 與 TSF 設定；請關閉 regsvr32 結果視窗，失敗時記錄顯示的錯誤。
3. 在 Windows 輸入法選單確認 **Rust IME（測試版）** 是否已可選用。如尚未出現，開啟「設定 → 時間與語言 → 語言與地區」，在繁體中文的「語言選項 → 鍵盤」新增此輸入法；必要時可新增「中文（繁體，台灣）」語言，再新增輸入法。如清單尚未更新，登出再登入後重試。本次開發機已將原型加入現有「繁體中文（香港）」的清單，並保留原有輸入法。
4. 開啟一個 x64 桌面文字編輯程式，例如記事本，點進可編輯文字區；用 Windows 輸入法選單選擇 **Rust IME（測試版）**。
5. 單獨按 F9，應出現一次 `測試：倉頡三代`；再按一般字母，應正常輸入。檢查輸入法切回原本的項目後，一般輸入是否正常。

測試成功的條件是 Windows 選單確實能選到本輸入法，並在目標程式中實際看到完整固定文字。僅編譯或註冊成功不等於通過。
目前僅提供 x64 DLL；32 位元程式、應用程式容器及特殊保護輸入欄位不在本階段保證範圍。

## 解除註冊及重新建置

先將輸入法切回原本的項目，在 Windows 語言選項中移除 **Rust IME（測試版）**，並關閉測試過的應用程式。以系統管理員 PowerShell 在專案目錄執行 `pwsh -NoProfile -ExecutionPolicy Bypass -File .\scripts\unregister.ps1`；請關閉 regsvr32 的結果視窗。若 DLL 仍被其他程式使用，需關閉那些程式或登出後才能替換 DLL。
再次安裝時先解除註冊，再重新建置、複製 DLL 並註冊；不可覆寫仍被載入的 DLL。若要將已註冊的舊版切換到新建置的 `outputs\rust_ime_current.dll`，以系統管理員執行 `pwsh -NoProfile -ExecutionPolicy Bypass -File .\scripts\update-dll.ps1`，然後重新開啟測試程式。若目前註冊的已是 `rust_ime_current.dll` 且檔案仍被使用，需先關閉使用它的程式或登出，才能複製新版。

本次開發機的系統層級 COM 與 TSF 設定已同步至正式版 `rust_ime_current.dll`，不再需要使用者層級覆寫；初版已移至 `backups/`。已開啟的程式可能繼續使用載入中的舊版，重新開啟程式後才會載入正式版。

程式只經 TSF 編輯介面一次提交文字，不模擬逐字按鍵，也不操作剪貼簿。原始 RIME 目錄在本階段只讀取設定，未修改或複製字庫。
