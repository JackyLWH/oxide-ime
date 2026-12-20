# Oxide IME 診斷手冊

[匯出日誌](#匯出日誌並記錄重現步驟) · [應用程式相容性](#常見相容性) · [剪貼簿快捷鍵](#全域剪貼簿快捷鍵) · [開發診斷](#開發環境的診斷指令) · [LoL](#lol-同場對照)

如果打唔到中文，先喺記事本試一次。撳 **Win+Space** 揀 Oxide IME，確認工作列顯示「中」。如顯示「英」，單獨撳一下 **Shift**。如果只喺某個程式出問題，請記低程式名稱同輸入欄位置，先匯出日誌，再試「重新啟動輸入法」。

## 匯出日誌並記錄重現步驟

1. 在發生問題的應用程式按 **Win+Space** 確認選用 Oxide IME，記下工作列顯示「中」或「英」、輸入方案，以及會影響重現的 F4 選項。
2. 用暫存文件和合成文字重現一次。記下發生時間與時區、Windows 和應用程式版本、輸入欄類型，以及規律出現問題的最短步驟。分別記下有否組字、顯示候選、正確上屏或正確定位游標。若方便，用相同步驟在記事本對照。
3. 在工作列右鍵點 **中／英 → 匯出日誌…**。預設開啟目前帳戶的「下載」資料夾，可自選位置。將產生的 `OxideIme-*.jsonl` 與重現步驟一併提供。介面會匯出最近七天的可讀事件，最多一萬筆。先匯出再重啟輸入法或清空日誌，並註明這些操作是否改變結果。

JSONL 每行一筆，較新的事件在前。一般匯出包含 UTC 時間、Oxide 版本、宿主程式檔名、程序和執行緒識別碼，以及事件名稱和數值。文字相關欄位只保留長度、換行數及範圍讀回是否相符等數值。

## 常見相容性

### 密碼、PIN 與無痕視窗

Oxide 將明確標記為密碼或 PIN 的欄位交給應用程式處理，並略過該次按鍵診斷。Chromium 的密碼欄用 `IS_PRIVATE` 與停用 TSF 鍵盤的訊號一併辨認。只帶 `IS_PRIVATE` 的普通無痕欄位仍可組字。若無法取得或辨認輸入範圍，沿用一般組字行為。 [Microsoft TSF 鍵盤標記](https://learn.microsoft.com/en-us/windows/win32/tsf/predefined-compartments) · [Chromium TSF Bridge](https://chromium.googlesource.com/chromium/src/+/HEAD/ui/base/ime/win/tsf_bridge.cc)

### Notepad++ 啟動時短暫顯示「繁體／US」

當 Windows 同時有香港 Oxide 同「繁體中文（香港特別行政區）／US」，重新開啟 Notepad++ 時，右下角可能短暫顯示「繁體／US」，再顯示返 Oxide。「繁體／US」係獨立鍵盤配置，唔係 Oxide 嘅中英模式。

| 對照操作 | 觀察結果 |
| --- | --- |
| 香港 Oxide，保留香港 US，從工作列或桌面捷徑重開 Notepad++ | 短暫顯示「繁體／US」 |
| 香港 Oxide，最小化再切返已開啟嘅視窗 | 未見閃動 |
| 香港 Oxide，暫時移除香港 US，再重開 Notepad++ | 未見閃動 |
| 改用 Oxide 台灣設定檔，重開 Notepad++ | 未見閃動 |
| 改用小狼毫，從工作列重開 Notepad++ | 未見閃動 |

遇到相同現象，可暫時移除「繁體／US」，保留香港 Oxide，再用相同步驟重開程式作對照。TSF 追蹤未見 Oxide 比小狼毫明顯遲啟用，但未能確定 Windows 為何短暫顯示「繁體／US」。

### Notepad++ 複製後首鍵直接上屏

既往實測在首鍵直接上屏時未錄得該鍵的組字回呼，第二鍵在相同編輯區恢復組字。開啟再關閉 Windows「觸控鍵盤」後，當次實測恢復。微軟亦記錄這類複製後首鍵意外上屏與觸控鍵盤有關，重新登入後可能復發。遇到相同症狀可先採證，再開關觸控鍵盤做一次對照。 [Microsoft Windows 支援說明](https://jpwinsup.github.io/blog/2025/07/15/UserInterfaceAndApps/LanguageSupport_IME/first_key_finalized_after_copy/)

在 Notepad++ 暫存分頁選取合成文字 `OXIDE-TEST`，切到 Oxide 倉頡中文模式。從專案根目錄執行下列命令。 [Notepad++ 採證腳本](../scripts/diagnostics/OxideIme-Npp-CopyTrace.ps1)

```powershell
.\scripts\diagnostics\OxideIme-Npp-CopyTrace.ps1 -Seconds 45 -OutputDirectory .\work\diagnostics
```

顯示「採證開始」後切回 Notepad++。對選取的文字按 `Ctrl+C`，照平常速度按一次 `f` 並觀察結果，再在複製後五秒內按第二次 `f`。採證結束後依提示輸入結果，保留 `OxideIme-Npp-CopyTrace-*.jsonl`。用 `copy_shortcut`、`first_probe`、`second_probe` 對照 `npp_test_key_down`、`npp_key_down` 及 `edit/preedit`。外部操作標記來自取樣。若 `key_event_status` 為 `absent_or_unsupported`，仍須參考操作者的觀察與通道狀態，才能判讀有否收到 TSF 回呼。

### 全域剪貼簿快捷鍵

先確認使用緊嘅版本，再喺記事本用合成文字測試。候選指令 `zv`／`zc` 由輸入框所屬程式讀取剪貼簿，全域快捷鍵由 Maintenance 讀取。兩者可以分開排查。

1. 跟[設定步驟](guide.md#全域輸入剪貼簿原文)確認實際資料目錄、行首註解及 Tab 分隔。格式錯誤會保留上一次有效嘅組合。
2. v3.1 起請先撳住修飾鍵，再撳主鍵。換鍵時已撳住嘅主鍵要先鬆開。撳放太快可能會喺兩次取樣之間錯過。
3. 如果應用程式亦有反應，請換另一組快捷鍵。輪詢唔會阻止應用程式收到原有按鍵。只有單一程式收唔到文字時，請記低有冇以系統管理員身分執行，以及焦點有冇改變。

### Notepad++ 長文與剪貼簿候選

同一次組字首次產生剪貼簿候選時會讀取並轉換文字，後續字碼沿用同份快照。`command/clipboard` 的 `read_ms` 與 `conversion_ms` 可區分讀取及轉換耗時。兩者合計達 250 毫秒時亦會寫入操作通道。

受限宿主出現剪貼簿候選異常時，先查 `command/clipboard_unavailable`。宿主攞唔到剪貼簿就唔會要求 Broker 轉換。宿主讀到內容後，再核對 Broker 嘅請求及回應。

Notepad++ 條件相符的 Scintilla 編輯區可批量寫入至少 1,024 個 UTF-8 位元組的剪貼簿或自訂字庫候選。條件包括 UTF-8、視窗式 IME、可寫入及單一一般選取範圍。Oxide 結束組字後使用 `SCI_REPLACESEL`，其他情況沿用 TSF。既往合成長文測試可完整插入及取代選區，兩者各可用一次 `Ctrl+Z` 還原。重現延遲時記下自動換行、IME 模式和選區，查 `edit/scintilla_replace` 的 `elapsed_ms` 與 `expected_length`。 [Scintilla 取代選取範圍](https://scintilla.org/ScintillaDoc.html#SCI_REPLACESEL)

### Chromium 與 ProseMirror 的多行候選

以同一段含換行和行尾句號的合成文字，在一般多行文字欄和發生問題的富文字編輯區分別插入與取代選區。檢查原文、標點、換行、後方文字及游標，再用事件對照 TSF 寫入結果。Oxide 會先結束字根組字，適用時以 `InsertTextAtSelection` 加 `TF_IAS_NO_DEFAULT_COMPOSITION` 一次提交原文。 [Microsoft TSF 插入旗標](https://learn.microsoft.com/en-us/windows/win32/tsf/tf-ias--constants) · [Chromium TSF 文字儲存](https://chromium.googlesource.com/chromium/src/+/HEAD/ui/base/ime/win/tsf_text_store.cc)

既往測試曾在 ProseMirror 的文件模型看到行尾句號移位，同一版本 Chromium 的原生欄位保留原文。改用上述提交方式後的測試保留了文字、換行和句號，但部分使用段落節點的 ProseMirror 編輯區仍可能把游標留在預期末端前方。既往對照中，一般文字欄與原生富文字欄的插入點正確。 [Chromium 插入點計算](https://chromium.googlesource.com/chromium/src/+/cad6126a9d04a7cab94a776d74721933f36cf01e/third_party/blink/renderer/core/editing/ime/input_method_controller.cc#897) · [ProseMirror DOM 變更處理](https://github.com/ProseMirror/prosemirror-view/blob/master/src/domchange.ts)

### 首個候選窗位置同 Excel 工作表

如工作管理員搜尋欄嘅候選框錯位，請先確認已使用 v3.2 或更新版本。部分 XAML 焦點視窗嘅寬度或高度係零。遇到呢種情況，Oxide 會用同一視窗樹嘅根視窗核對座標。可用 `--regression zero-size-focus` [重跑定位測試](development/maintenance.md#驗證)。

先記低第一個字碼嘅位置、候選框第一次出現喺邊度，以及連續輸入時有冇移動。文字範圍可靠時會即時顯示，毋須等待。位置未確定時，查看 `layout/initial_wait`，再用 `layout/initial_position` 嘅 `timed_out` 同 `elapsed_ms` 分辨係收到版面通知，定係等到計時器到期。隔離測試用 `--regression initial-layout`。

初次組字時，Excel 可能先回傳公式列的座標。若初次候選的座標仍在工作表上方，Oxide 會短暫等候儲存格佈局通知，逾時則沿用可用的定位資訊。重現時請區分直接在儲存格輸入與在公式列編輯，並記錄候選首次出現的位置。`initial_wait` 事件嘅 `worksheet=1` 表示有工作表上緣座標。隔離宿主的 `--regression worksheet-anchor` 案例覆蓋儲存格通知、取消及逾時回退。 [工作表定位測試](../tests/tsf_mouse_test.py)

### 組字請求與字庫服務重啟

- 以往在同步組字請求未取得文字編輯權限時曾錄得 `E_UNEXPECTED`（`0x8000FFFF`）。對符合條件的未執行編輯，Oxide 會排程非同步重試。用同一 `edit_id` 比對 `edit/preedit` 的 `callback_ran`、`async` 及 `edit/edit_retry_complete`。若原要求延遲回呼，或使用者已離開原輸入欄，過時的編輯會被捨棄。 [Microsoft TSF 編輯工作階段](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfcontext-requesteditsession)
- **中／英 → 重新啟動輸入法** 會先重啟字庫服務，確認新程序回應後再停用、釋放與重新啟用 TSF。以時間核對 `broker/stop_requested`、`broker_pipe/win32_error`、`maintenance/broker_restarted` 及 `profile/restart_deactivate`、`restart_release`、`restart_activate`。 [Microsoft Windows 命名管道](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew)

## 開發環境的診斷指令

從專案根目錄開啟 PowerShell。`diagnostics.ps1` 先找同版本的開發維護程式，再查正式安裝位置。`-Hours` 預設 24，可填 1 至 720。`-Limit` 預設 250，可填 1 至 10000。 [診斷腳本](../scripts/diagnostics.ps1)

```powershell
.\scripts\diagnostics.ps1 -Hours 2 -Limit 300
.\scripts\diagnostics.ps1 -Hours 1 -Limit 1000 |
    ConvertFrom-Json | Where-Object { $_.component -eq 'edit' } | Format-List
```

正式安裝及開發註冊均會登錄下列通道。在 Windows 事件檢視器的「應用程式及服務記錄」可查看。兩個通道預設開啟，各循環保留最多 4 MiB。 [事件清單](../assets/oxide-ime-events.man)

| 通道 | 內容 |
| --- | --- |
| `OxideIme/Operational` | COM 登錄、TSF 啟用、模式變更、字庫服務、資料更新及主要錯誤。 |
| `OxideIme/Diagnostic` | 焦點、編輯工作階段、寫入和讀回、候選介面、字庫請求及其他細節。 |

- 對照同一 `pid`、`tid` 和 `details.edit_id` 的 `set_text`、`insert_at_selection`、`readback` 與編輯工作階段。`request_hr` 是 TSF 請求結果，`session_hr` 是工作階段結果，兩欄以無號數值表示。`exact=1` 表示當時讀回的 TSF 範圍與送入的 UTF-16 相同。宿主其後仍可能更新自己的文件模型。 [Microsoft TSF 編輯工作階段](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfcontext-requesteditsession)
- 字庫或更新問題可將事件時間與資料目錄的 `setting/last-update.txt` 比對。AppContainer 若缺少宿主事件，可查看字庫服務 `broker/request` 的 `client_pid`。以往較受限的 LPAC 測試曾在登錄事件供應者時收到 Windows 錯誤 5。
- 工作列「中／英」與實際模式不一致時，可查 `tsf/mode_change`、`language_bar/mode_notify` 和 `language_bar/mode_refresh`。 [Microsoft TSF Compartments](https://learn.microsoft.com/en-us/windows/win32/tsf/compartments)

如要清空兩個通道，先匯出需要保留的記錄，再用 **中／英 → 清空 Oxide IME 日誌…**，或在系統管理員 PowerShell 執行 `.\scripts\diagnostics.ps1 -Action Clear`。

## LoL 同場對照

先在記事本確認 Oxide 可以組字和選字。在對戰程序尚未啟動的實體機，從專案根目錄用 **64 位元系統管理員 PowerShell 主控台** 啟動唯讀追蹤。記下 LoL 版本及有無 Vanguard 提示。如測試期間手動重啟輸入法，請記低時間。 [LoL 唯讀追蹤腳本](../scripts/diagnostics/OxideIme-LoL-ReadOnly.ps1)

```powershell
.\scripts\diagnostics\OxideIme-LoL-ReadOnly.ps1 -CompareNative -Seconds 360 -OutputDirectory .\work\diagnostics
```

1. 顯示「追蹤已開始」後，在追蹤視窗按 `1`。進入練習模式，在聊天欄選 **Microsoft 倉頡**，試打並確認是否能組字及選字。回追蹤視窗按 `Y` 或 `N`。
2. 在追蹤視窗按 `2`。回同一場、同一聊天欄，從 Windows 輸入法選單切到 **Oxide IME**，用相同字碼試打，再標記結果。
3. 在追蹤視窗按 `3`。切回 **Microsoft 倉頡** 做相同測試及標記。聊天欄可用 `Esc` 關閉。最後在追蹤視窗按 Enter，保留 `OxideIme-LoL-Compare-*.jsonl`。

若要追蹤首次入場、手動重啟及切換，用同一命令省略 `-CompareNative`。依次在追蹤視窗按 `0` 標記桌面對照、`1` 標記首次入場、`2` 標記重啟前、`3` 標記切換前。每次試打後都回報 `Y` 或 `N`，並另記切換的輸入法。追蹤結束後保留 `OxideIme-LoL-ReadOnly-*.jsonl`。

判讀前先看報告的 `etw`、`channels` 與 `game_already_running`，確認有無遺失、通道讀取失敗或錯過首次載入。DLL 映射表示 Windows 曾映射檔案，TSF 啟用結果及實際試打須另外核對。Vanguard 私有日誌只記檔名、時間及大小。若需核對內容，可依 Riot 指引將相應時間的原始記錄交由官方支援。 [Microsoft ETW 映像載入事件](https://learn.microsoft.com/en-us/windows/win32/etw/image-load) · [Riot Windows 日誌位置](https://support.riotgames.com/en-us/riot/performance/network-system-and-logs-windows#vanguard-logs) · [Riot 日誌收集工具](https://support.riotgames.com/en-us/riot/performance/gathering-logs-riot-repair-tool-rrt)

**既往實測與限制。** 同場比對曾錄得 Microsoft 倉頡試打成功。切到 Oxide 時輸入失敗，當時仍有 TSF 焦點事件，未錄得 Oxide 啟用或 DLL 映射。測試者回報切回 Microsoft 倉頡後恢復試打，與原生服務重新啟用的時序吻合，該次切回未在報告中標記。較早的 Oxide 與小狼毫實測曾錄得 DLL 映射、入口存取違規及卸載，重新載入後恢復輸入。也曾出現 Oxide 重啟後可在桌面程式重新啟用、LoL 仍無法輸入的情況。上述結果各自對應當時的測試環境，現有證據無法判定載入請求有否發出或被拒，也無法確認 Vanguard 是否介入。

**候選與狀態提示。** LoL 曾要求 TSF 由宿主繪製候選。Oxide 把候選與中英、繁簡和方案切換提示交給宿主介面。實際顯示由宿主決定，請分別回報顯示與輸入結果。 [Microsoft TSF UI-less 模式](https://learn.microsoft.com/en-us/windows/win32/tsf/uiless-mode-overview)

若已知故障時間，可從專案根目錄用系統管理員 PowerShell 執行 `.\scripts\diagnostics\OxideIme-LoL-LoaderTrace.ps1 -At $faultTime`。將 `$faultTime` 設為含時區的故障時間即可回查 Windows 已寫入的事件。`-WindowSeconds` 預設取前後各 30 秒，已知對戰程序時可加 `-GameProcessId`。輸出為 `OxideIme-LoL-Windows-*.jsonl`。記錄可能已輪替，請以 `protection_logs` 的讀取狀態及匹配數解讀。 [Windows 事件回查腳本](../scripts/diagnostics/OxideIme-LoL-LoaderTrace.ps1)
