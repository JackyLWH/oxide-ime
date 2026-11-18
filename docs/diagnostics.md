# Rust IME 事件記錄及問題排查

Windows 安裝程式及開發註冊腳本會登錄兩個 ETW 事件記錄通道。每個通道可循環保留最多 4 MiB。輸入法透過 Windows API 發送本機事件，適用於不同程序內載入的 x64／x86 DLL、字庫服務與排程更新程序。可在事件檢視器的「應用程式及服務記錄」開啟，也可用下方指令讀取。

| 通道 | 預設 | 記錄範圍 |
| --- | --- | --- |
| `RustIme/Operational` | 開啟 | COM 登錄、TSF 啟用、中英及繁簡狀態變更、字庫載入與異常、服務啟動、資料更新及主要錯誤。 |
| `RustIme/Diagnostic` | 關閉 | 編輯鎖、提交次序、UTF-16 寫入及範圍讀回、候選介面、輸入焦點、字庫服務請求及 Windows 錯誤碼。 |

每筆事件含 UTC 時間、版本、宿主程式檔名、程序及執行緒識別碼、模組、操作及數值欄位。詳細記錄會統計文字長度、換行數及行尾句號數。讀回比對只限本次寫入的範圍，最多 32,768 個 UTF-16 碼元。記錄不含按鍵或字碼內容、候選文字、私人字典文字、剪貼簿內容、文件標題、網址或完整路徑。事件留在本機，由 Windows 管理查看權限。

## 讀取及重現

在專案或安裝目錄開啟 PowerShell。每行輸出一筆 JSON，較新的事件在前。如需保留開發測試結果，可將輸出寫入專案 `work/`。

```powershell
.\scripts\diagnostics.ps1 -Hours 2 -Limit 300
.\scripts\diagnostics.ps1 -Hours 1 -Limit 1000 | ConvertFrom-Json |
    Where-Object { $_.component -eq 'edit' } | Format-List
```

如需詳細資訊，在系統管理員 PowerShell 依次執行。

1. 執行 `.\scripts\diagnostics.ps1 -Action Enable`。
2. 在出問題的程式只重現一次，記下大約時間及所用程式。
3. 執行 `.\scripts\diagnostics.ps1 -Action Disable` 停止收集，然後用讀取指令查看已儲存的詳細事件。

相同 PID、TID 及 `edit_id` 可對照 `set_text`／`insert_at_selection`、`readback` 與編輯工作階段結果。`request_hr` 是請求編輯工作階段的 HRESULT，`session_hr` 是工作階段工作結果。兩者均為無號數值，`0` 代表成功。`readback.exact=1` 代表 TSF 寫入範圍當時與輸入法的 UTF-16 完全一致，宿主讀取並更新自己的文件模型可能在工作階段釋放後發生。

字庫服務的 `phase` 依次為參數、連線、送出請求、讀取回應標頭及讀取回應內容（0 至 4）。字庫 `invalid_table.table` 為公用碼表（0）或附加詞庫（1）。表格行號從 1 開始，標頭結束標記缺失時以 0 表示。可用事件時間對照 `public-updates/last-update.txt` 的公開來源、修訂及下載細節。

本機一般 AppContainer 可以寫入事件。更受限的 LPAC 測試宿主在註冊 ETW 時收到 Windows 錯誤 5。這類宿主可用詳細通道中的字庫服務事件及 `client_pid` 追查查詢。

## 多行候選的句號錯位

使用回報的 873 字、7 行候選測試。stage34 的原生 Chromium 多行富文字欄逐字與原文一致。在同版本 Chromium 的 ProseMirror 測試欄，`compositionend` 仍回報原有的五個換行前句號，編輯器的文件模型則把它們移到最後一行。模型結果與回報的錯位完全一致。

相容性修正在第一個 TSF 編輯工作階段清除並結束字根組字，再以 `InsertTextAtSelection` 整段插入原本的選字內容，並指定 `TF_IAS_NO_DEFAULT_COMPOSITION`。這讓 Chromium 以普通文字插入傳遞多行文字。每次選字只提交一次完整內容。補充平面字元、原有換行及標點皆沿用原字串。測試亦覆蓋宿主拒絕寫入時還原原先選取的文字。

介面參考可查閱 [Microsoft TSF 的插入旗標](https://learn.microsoft.com/en-us/windows/win32/tsf/tf-ias--constants)、[Chromium 的 TSF 文字儲存實作](https://chromium.googlesource.com/chromium/src/+/HEAD/ui/base/ime/win/tsf_text_store.cc) 及 [ProseMirror 的 DOM 變更處理](https://github.com/ProseMirror/prosemirror-view/blob/master/src/domchange.ts)。

## 剪貼簿長文

從 stage39 起，輸入完整的 `zv` 才讀取剪貼簿。Notepad++ 的多行候選使用單次 TSF 範圍替換。任何宿主的 TSF 編輯工作階段耗時達 250 毫秒，都可在一般通道查看 `elapsed_ms`。
