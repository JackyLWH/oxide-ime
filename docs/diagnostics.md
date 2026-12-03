# Oxide IME 事件記錄及問題排查

Windows 安裝程式及開發註冊腳本會登錄兩個 ETW 事件記錄通道。操作及詳細通道預設啟用，各循環保留最多 4 MiB。輸入法透過 Windows API 發送本機事件，適用於不同程序內載入的 x64／x86 DLL、字庫服務與排程更新程序。可在事件檢視器的「應用程式及服務記錄」開啟，也可用下方指令讀取。

| 通道 | 預設 | 記錄範圍 |
| --- | --- | --- |
| `OxideIme/Operational` | 開啟 | COM 登錄、TSF 啟用、共用輸入狀態變更、字庫載入與異常、服務啟動、資料更新及主要錯誤。 |
| `OxideIme/Diagnostic` | 開啟 | 編輯鎖、提交次序、UTF-16 寫入及範圍讀回、候選介面、輸入焦點、字庫服務請求及 Windows 錯誤碼。 |

stage49 起使用以上通道。已儲存的舊版事件仍可在事件檢視器的原通道查看。

每筆事件含 UTC 時間、版本、宿主程式檔名、程序及執行緒識別碼、模組、操作及數值欄位。詳細記錄會統計文字長度、換行數及行尾句號數。讀回比對只限本次寫入的範圍，最多 32,768 個 UTF-16 碼元。記錄不含按鍵或字碼內容、候選文字、私人字典文字、剪貼簿內容、文件標題、網址或完整路徑。事件留在本機，由 Windows 管理查看權限。

## 讀取及重現

在開發專案根目錄開啟 PowerShell。每行輸出一筆 JSON，較新的事件在前。開發測試的記錄可寫入 `work/diagnostics/`。正式安裝後可從工作列的 **中／英 → 匯出日誌…** 取得相同的記錄。存檔視窗起初會開到目前帳戶的 Windows「下載」資料夾，可自行選擇其他位置或檔名。

```powershell
.\scripts\diagnostics.ps1 -Hours 2 -Limit 300
.\scripts\diagnostics.ps1 -Hours 1 -Limit 1000 | ConvertFrom-Json |
    Where-Object { $_.component -eq 'edit' } | Format-List
```

詳細通道會在平常輸入時收集診斷資料。對於明確標記的密碼或 PIN 欄，輸入法會把按鍵交給應用程式，且不記錄該次按鍵。讀取輸入範圍失敗或無法辨識時，維持一般組字行為。Chromium 的密碼欄以 `IS_PRIVATE` 與 `GUID_COMPARTMENT_KEYBOARD_DISABLED` 兩項訊號一併辨認，單有 `IS_PRIVATE` 的無痕模式普通欄位仍可組字。清空兩個通道由同一個提升權限的維護程序處理。 [Windows TSF 鍵盤標記](https://learn.microsoft.com/en-us/windows/win32/tsf/predefined-compartments) · [Chromium 的 TSF Bridge](https://chromium.googlesource.com/chromium/src/+/HEAD/ui/base/ime/win/tsf_bridge.cc)

工作列的 **中／英 → 清空 Oxide IME 日誌…** 可清空兩個通道。請先匯出需要保留的事件。也可在系統管理員 PowerShell 執行 `.\scripts\diagnostics.ps1 -Action Clear`。

相同 PID、TID 及 `edit_id` 可對照 `set_text`／`insert_at_selection`、`readback` 與編輯工作階段結果。`request_hr` 是請求編輯工作階段的 HRESULT，`session_hr` 是工作階段工作結果。兩者均為無號數值，`0` 代表成功。`readback.exact=1` 代表 TSF 寫入範圍當時與輸入法的 UTF-16 完全一致，宿主讀取並更新自己的文件模型可能在工作階段釋放後發生。

字庫服務用戶端的 `phase` 依次為檢查參數（0）、連線（1）、核對服務程序身分（5）、送出請求（2）、讀取回應標頭（3）及讀取回應內容（4）。字庫 `invalid_table.table` 為主碼表（0）或附加詞庫（1）。表格行號從 1 開始，標頭結束標記缺失時以 0 表示。可用事件時間對照使用者資料目錄的 `setting/last-update.txt`，查看公開來源、修訂及下載細節。

若工作列的「中／英」與實際輸入不同，可對照 `tsf/mode_change`、`language_bar/mode_notify` 和 `language_bar/mode_refresh`。stage51 將中英變更透過 TSF 全域通知交予其他執行緒。各指示器以字庫服務的共用狀態更新工作列。詳見 [Microsoft TSF Compartments](https://learn.microsoft.com/en-us/windows/win32/tsf/compartments)。

本機一般 AppContainer 可以寫入事件。更受限的 LPAC 測試宿主在註冊 ETW 時收到 Windows 錯誤 5。這類宿主可用詳細通道中的字庫服務事件及 `client_pid` 追查查詢。

## Notepad++ 複製選取文字後首鍵直接上屏

實機採證顯示首鍵直接上屏時，記錄沒有該鍵的組字回呼。第二鍵在相同編輯區和中文模式下即時完成同步組字。開啟再關閉工作列的「觸控鍵盤」後，首鍵恢復正常。微軟已將複製後首鍵意外上屏的症狀定位到 Windows 觸控鍵盤，並記錄可能在再次登入後復發。經常使用觸控鍵盤時，可在每次登入後開關一次。很少使用時，微軟亦提供清除當前帳戶兩個觸控鍵盤設定值後重新登入的做法。 [Microsoft Windows 支援說明](https://jpwinsup.github.io/blog/2025/07/15/UserInterfaceAndApps/LanguageSupport_IME/first_key_finalized_after_copy/)

在發生問題的電腦開啟 Notepad++ 暫存分頁，以合成文字 `OXIDE-TEST` 建立選取範圍，保持 Oxide 倉頡中文模式。在 [採證腳本](../scripts/diagnostics/OxideIme-Npp-CopyTrace.ps1) 同一資料夾開啟 PowerShell 並執行下列指令。

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\OxideIme-Npp-CopyTrace.ps1
```

顯示「採證開始」後切回 Notepad++，對選取的測試文字按 `Ctrl+C`，照平常速度按一次 `f`。觀察首鍵結果後，在複製後五秒內再按一次 `f`。回 PowerShell 輸入測試結果，交回同一資料夾產生的 `OxideIme-Npp-CopyTrace-*.jsonl`。

採證預設 45 秒。`editor_focus` 和 `editor_end` 標示 Notepad++ 編輯區在前景的區間。`copy_shortcut`、`first_probe` 和 `second_probe` 是約定操作的取樣標記。已安裝支援此採證的 Oxide DLL 時，`npp_test_key_down` 和 `npp_key_down` 記錄通過輸入範圍檢查的兩種 TSF 按下回呼。`eaten` 為 TSF 是否攔截該次操作，`ctrl` 為 TSF 看到的 Ctrl 狀態。對照事件的 UTC 時間、PID、TID 和 `probe` 辨認同一按鍵。`message_ms` 來自執行緒最近取出的訊息，可和外部標記的 `observed_ms` 一併參考。`composing_before` 和 `composing_after` 代表 TSF 組字狀態，`ascii_before` 和 `ascii_after` 為 Oxide 的中英模式，值 `-1` 代表工作階段不存在。 [GetMessageTime 文件](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getmessagetime)

`decision` 依次為交給引擎（0）、處理中（1）、缺少文件脈絡（2）、脈絡失焦（3）、Shift（4）、無輸入工作階段（5）、未對應操作（6）、引擎放行（7）及等待宿主編輯（8）。可對照同一執行緒的 `preedit` 請求及工作階段結果。`absent_or_unsupported` 表示本次沒有詳細按鍵回呼。已裝舊版、輸入範圍檢查提前放行或 TSF 未發出相符回呼，都可能出現此狀態。外部按鍵標記透過取樣取得，應同時看操作者的觀察結果。 [GetAsyncKeyState 文件](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getasynckeystate)

## 組字時出現 0x8000FFFF

2026 年 11 月 19 日 09:59:16（台灣時間）Chrome 的 `edit/preedit` 同時記下 `request_hr=0x8000FFFF`（`E_UNEXPECTED`）及 `session_hr=0x00040300`（`TF_S_ASYNC`）。同步組字請求在取得文字編輯權限前失敗。記錄可定位到 TSF 請求，宿主內部的觸發條件仍待確認。

stage50 對這類無法同步取得編輯鎖的組字要求排程一次非同步重試。原要求即使延遲回呼也會忽略，切走後的舊回呼亦會作廢。以同一 `edit_id` 對照 `preedit` 的 `callback_ran`、`async` 與 `preedit_retry_complete`，可確認重試有否寫入組字。候選視窗隨宿主視窗被銷毀時，下次顯示會重建。詳見 [Microsoft TSF 編輯工作階段](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfcontext-requesteditsession)。

## 字庫服務重啟失敗

stage52 曾在手動重啟時留下舊服務。新程序建立命名管道收到 Windows 錯誤 5，舊程序其後仍收到查詢。可按程序識別碼對照 `broker_pipe/win32_error`、`broker/start_failed` 和 `broker/request`。 [Microsoft CreateNamedPipeW](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew)

自 stage53 起，新程序通知同一帳戶和登入工作階段的舊服務停止。可查閱舊程序的 `broker/stop_requested`。重啟指令會核對命名管道的回應確實來自新程序，然後再停用及重新啟用 TSF。

## LoL 顯示及重載

### Vanguard 更新後的唯讀追蹤

2026 年 11 月 28 日收到新回報。更新 Vanguard 後，Oxide IME 和小狼毫在 LoL 都無法透過重啟或切換恢復輸入。此前的重啟成功只適用於當時的版本。LeagueToolkit 在同一時期報告模組 DLL 載入失敗。其載入途徑與 Windows 載入 TSF 文字服務不同，仍需在實機對照。 [LeagueToolkit 討論 #1101](https://github.com/orgs/LeagueToolkit/discussions/1101) · [LeagueToolkit Issue #1100](https://github.com/LeagueToolkit/ltk-manager/issues/1100) · [Riot 公告](https://support.riotgames.com/en-us/riot/performance/game-memory-access-removed-for-third-party-apps/)

在實體機將 [OxideIme-LoL-ReadOnly.ps1](../scripts/diagnostics/OxideIme-LoL-ReadOnly.ps1) 放到可寫入的資料夾。停留在對戰大廳，確認遊戲對戰視窗尚未開啟，再用 64 位元系統管理員 PowerShell 從該資料夾執行。若啟用了 Oxide IME 的自動重啟規則，記下設定及等候秒數，便於核對首次載入期間的自動重啟。

```powershell
.\OxideIme-LoL-ReadOnly.ps1 -Seconds 360
```

1. 顯示「追蹤已開始」後，在追蹤視窗按 `0`。到記事本測試已選用的輸入法，再回追蹤視窗按 `Y`（成功）或 `N`（失敗）。
2. 在追蹤視窗按 `1`，隨即進入練習模式。首次開啟聊天時，確認已選用的輸入法處於中文模式，以普通字碼測試組字及選字，再按 Esc 關閉聊天。回追蹤視窗按 `Y` 或 `N`。
3. 保留同一場遊戲。在追蹤視窗按 `2`，由工作列手動重啟 Oxide IME，回遊戲測試，再到追蹤視窗按 `Y` 或 `N`。
4. 在追蹤視窗按 `3`，切到另一款輸入法再切回，回遊戲測試，回報 `Y` 或 `N`。如直接切到小狼毫測試，交回報告時註明是哪一款輸入法。
5. 在追蹤視窗按 Enter，等完成後交回顯示的 JSONL。另開新一場並從進場前全程用小狼毫，可獨立觀察它的首次載入。使用小狼毫自身的重啟功能前同樣按 `2`。請一併記下 LoL 版本，以及當時出現的 Vanguard 提示。

追蹤使用 Windows 事件、已登錄 DLL 的磁碟版 PE 欄位、服務狀態及 Vanguard 日誌檔案資料。兩個暫時 ETW 工作階段各有時間及容量上限，正常完成只留下篩選後的 JSONL。事件一律使用 UTC 並保留次毫秒精度。按鍵標籤只在追蹤視窗有焦點時讀取。JSONL 不包含遊戲聊天、輸入內容、完整檔案路徑或記憶體絕對位址。Vanguard 私有日誌只記檔名和時間。如需核對私有事件，可按 Riot 指引將對應時段的原始日誌交由官方支援查閱。 [Riot Windows 日誌位置](https://support.riotgames.com/en-us/riot/performance/network-system-and-logs-windows#vanguard-logs) · [Riot Repair Tool](https://support.riotgames.com/en-us/riot/performance/gathering-logs-riot-repair-tool-rrt)

| 記錄 | 證據及判讀 |
| --- | --- |
| `image_map`、`image_unload` | Windows 核心觀察到 DLL 映射或卸載。映射本身無法確認入口已成功執行。 |
| `access_violation` | 以同 PID、映射時間範圍和 PE 入口核對 Windows 事件。`entry_known` 為 `true` 才能判定是否落在入口。`entry_instruction` 和 `entry_address` 分別是指令與存取位址的核對結果。 |
| `com_apartment`、`com_class_not_registered` | `id=49` 是宿主執行緒的 COM apartment 初始化事件，可按 PID、TID 核對。類別未登錄及 Oxide `com/create_factory` 失敗會另行記錄。 |
| `windows_tsf`、`tsf/activate` | Windows 記錄指定 TIP 進入或返回啟用流程，`id=19/20` 無 HRESULT。Oxide `tsf/activate` 有 HRESULT，`0` 表示成功。小狼毫的實際輸入結果可與同一階段的 `Y` 或 `N` 核對。 |
| `profile/restart_*`、`marker`、`outcome` | 前者來自 Oxide 自身日誌。後兩者標記實測操作及結果，用同一遊戲 PID 比較重啟和切換前後。 |
| `windows`、`vanguard` | Windows 事件包含可取得的 Code Integrity、Security Mitigations、WER、Vanguard 服務或已登錄事件通道。Sysmon 只讀取電腦原有的映像載入事件。 |

先看報告開頭的 `etw`、`channels` 和 `game_already_running`。追蹤啟用失敗、事件遺失、檔案達容量上限、事件格式無法解碼或開得太晚，都會降低結果的證明力。零筆封鎖事件只表示所查通道在該時段沒有相符紀錄。 [Microsoft ETW 存取違規事件](https://learn.microsoft.com/en-us/windows/win32/etw/pagefault-typegroup1) · [Microsoft App Control 事件](https://learn.microsoft.com/en-us/windows/security/application-security/application-control/app-control-for-business/operations/event-id-explanations)

| 新實機追蹤可能出現的情況 | 與舊版的差異 |
| --- | --- |
| 首次和重啟後皆無 `image_map`，同時有宿主啟用嘗試或明確的載入錯誤 | 故障可能已提前至映射前。先核對追蹤完整性、前景輸入法及有無原先已載入的映像。 |
| 首次和重啟後均映射、在 PE 入口違規及卸載 | 入口故障持續出現，舊紀錄中的重啟成功這次未出現。 |
| 重啟後有映射，入口沒有相符的違規，但 COM 或 TSF 回報失敗 | 根據錯誤碼調查載入後的初始化階段。 |
| Oxide 已成功啟用 TSF，但遊戲仍不能輸入 | 比較同 PID 的啟用、提交及實測結果，定位後續輸入階段。 |

### 原生倉頡與 Oxide 同場對照

同一支 [唯讀工具](../scripts/diagnostics/OxideIme-LoL-ReadOnly.ps1) 加上 `-CompareNative` 便使用同場對照模式。在實體機進入練習模式前，從 64 位元系統管理員 PowerShell 啟動。

```powershell
.\OxideIme-LoL-ReadOnly.ps1 -CompareNative -Seconds 360
```

1. 追蹤視窗按 `1`，進入練習模式。在遊戲聊天框用 Windows 的輸入法選單選 Microsoft 倉頡，試打一個中文字。返回追蹤視窗按 `Y`（成功）或 `N`（失敗）。
2. 追蹤視窗按 `2`。回到同一場的同一聊天框，從輸入法選單切至 Oxide，試打相同字碼，再回來標記結果。
3. 追蹤視窗按 `3`。回遊戲切回 Microsoft 倉頡，再做一次相同測試及標記。按 Enter 產生 `OxideIme-LoL-Compare-*.jsonl`。

在三段測試中使用選單切換，並維持同一遊戲程序。可按 Esc 關閉聊天，無需送出任何訊息。若已設定 LoL 自動重啟，可暫停該條規則，或記下等候秒數供比對。

同場模式另外記錄 Windows TSF 焦點事件及已知輸入法設定檔事件。`host` 可辨認事件來自 LoL 或 Windows 輸入程序。`microsoft_cangjie` 是倉頡設定檔 GUID，`microsoft_cht` 是與速成共用的微軟繁中服務 CLSID。`identity` 將兩者分開。測試機的微軟繁中服務登錄為程序外 COM 伺服器 `ChtIME.exe`。工具會依實測電腦的登錄資料觀測該程序。相關事件可能由 Windows 輸入程序發出，需按時間和同場操作核對。 [Microsoft 的設定檔及服務 GUID](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdperp/f09de18b-902c-413c-bbd7-4560a4493d2a)

#### 2026 年 11 月 28 日 21:12 同場追蹤

同一場 LoL（PID 8084、TSF 執行緒 7044），兩組 ETW 均無回報遺失。時間為台灣時間。

| 時間 | 可核對的事件 |
| --- | --- |
| 21:12:08–19 | Microsoft 繁中服務完成 `ActivateTIP` 流程，原生倉頡試打成功。 |
| 21:12:23–38 | 標記切到 Oxide。微軟繁中服務在 21:12:26 停用，LoL 繼續收到 TSF 焦點事件，未錄得 Oxide 啟用、DLL 映射或存取違規。試打標記為失敗。 |
| 21:12:41–49 | 同一遊戲執行緒再次啟用微軟繁中服務，之後試打成功。JSONL 沒有第三段標記，所以最後的成功仍標在第二段。 |

測試者確認最後曾手動切回微軟倉頡，但忘記按第三段標記。原生服務重新啟用和最後一次試打成功的時序與這項操作吻合。整段無相符的 Windows 封鎖事件，也沒有足以確認 Oxide 載入請求是否發出或遭拒的設定檔或載入事件。 [Microsoft TSF 執行緒管理](https://learn.microsoft.com/en-us/windows/win32/tsf/thread-manager)

### 2026 年 11 月 28 日 20:06 的實機結果

追蹤從台灣時間 20:06:46 至 20:08:16，早於對戰程序 PID 6084 啟動。兩個 ETW 工作階段皆正常停止，沒有回報事件或緩衝遺失，亦未達檔案容量上限。Windows 組建為 `26300.9974`，與 11 月 19 日的 stage49 和 stage52 對照相同。Vanguard 檔案版本為 `1.19.3-24+20261125.145021`。

| 台灣時間 | 實機觀察 |
| --- | --- |
| 20:06:50–51 | Notepad++（PID 17996）記錄 Oxide 的三次上屏和讀回，桌面測試成功。 |
| 20:06:56–58 | LoL 啟動，記錄 COM apartment 和 TSF 執行緒初始化。兩次執行緒啟用開始事件的旗標分別為 `0x00000004`、`0x80000021`。 |
| 20:07:12 | 首次入場測試回報輸入失敗。 |
| 20:07:20、20:07:40 | 兩次 Oxide 重啟的設定檔停用、釋放和重新啟用均回傳 `S_OK`。Notepad++ 錄得重新啟用成功。LoL 全段沒有 Oxide 或小狼毫的映射、卸載、指定 TIP 啟用或入口違規事件。 |
| 20:07:50–20:08:09 | 記下切換階段，輸入仍失敗。JSONL 未標記切換的輸入法，也沒有單獨的小狼毫首次入場對照。 |

`0x00000004` 是 `TF_TMAE_UIELEMENTENABLEDONLY`，舊實測成功重載的 Oxide 同樣收到此旗標。`0x80000021` 包含兩個有文件的旗標，會將該次文字服務啟用及鍵盤配置同步延至執行緒獲得焦點。這個事件只對應單次呼叫，未能解釋後續一直觀察不到 TIP 啟用的原因。 [Microsoft ActivateEx 文件](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfthreadmgrex-activateex)

這次故障最早可定位至指定 TIP 啟用及 DLL 映射之前，與舊實測先映射、入口違規、卸載的順序不同。Windows 的 Code Integrity、Security Mitigations、WER、Application 及 System 在查詢時段均沒有相符事件。Vanguard 私有日誌仍只核對到相關時段的檔案資料。無法以現有追蹤判定是 LoL 或 TSF 未發起載入，抑或載入請求在映射之前被拒，也未確認涉及特定簽署規則。

### 2026 年 11 月 19 日的實機對照

當時已實測用 **中／英 → 重新啟動輸入法** 恢復輸入。Oxide 先備妥字庫服務，再停用、嘗試釋放和重新啟用 TSF。Windows 在停用一刻可能短暫顯示另一個輸入法。

舊小狼毫實機紀錄同樣在 `weasel.dll` 的 PE 入口錄得指令與被存取位址重合，之後 DLL 卸載及重新載入，操作回報為恢復輸入。Oxide stage52 的實機紀錄亦錄得入口違規和卸載，重載後同一遊戲 PID 的 `tsf/activate` 回傳 `0`。

正式版可在 **中／英 → 指定程式重啟設定…** 新增或移除規則，也可調整每個程式的前景等待時間。未儲存過規則時，預設為 `League of Legends.exe` 在前景持續 1.5 秒。登入後的維護程序會重新讀取設定。符合規則的新遊戲程序在前景達到指定時間，且正在使用 Oxide IME 時，便會重啟一次。`Alt+Tab` 回到同一對戰程序時會沿用原狀態。可在事件檢視器核對 `profile/restart_deactivate`、`profile/restart_release` 和 `profile/restart_activate`。

此前追蹤依序錄得對戰程序載入已登錄的 DLL、DLL 的 PE 入口指令發生存取違規，以及 DLL 隨即卸載。當時 TSF 尚未啟用輸入服務。stage52、stage53 的監察以 Windows ETW 比對這組事件。 [ETW 載入及卸載事件](https://learn.microsoft.com/en-us/windows/win32/etw/image-load) · [ETW 存取違規事件](https://learn.microsoft.com/en-us/windows/win32/etw/pagefault-typegroup1)

要調查首次載入，請從系統管理員 PowerShell 執行進階追蹤腳本，再進入練習模式開啟聊天。可加 `-Seconds 120` 延長追蹤，或以 `-OutputDirectory` 指定儲存位置。出現問題後可回到追蹤視窗按 Enter 結束。腳本會查閱同一段時間的 Code Integrity、Security Mitigations 及 WER 記錄，輸出匹配的檔名、事件編號及數值欄位。`protection_logs` 表示各通道能否讀取及匹配數，`source=protection` 是匹配事件。零筆代表在該段時間的可讀通道中未找到相符事件。 [LoL 進階追蹤工具](../scripts/diagnostics/OxideIme-LoL-LoaderTrace.ps1) · [Windows 防護事件](https://learn.microsoft.com/en-us/defender-endpoint/exploit-protection#review-exploit-protection-events-in-windows-event-viewer)

### 首次載入的入口頁面

Stage49 與 stage52 的實體機追蹤均在各自的 PE 入口出現存取違規。可用 `OxideIme-LoL-EntryProbe-v3.exe` 在同一段追蹤取樣已登錄 x64 DLL 入口頁面的狀態。工具只執行 Windows 事件追蹤及頁面屬性查詢。Windows 拒絕查詢時會記錄錯誤碼。

1. 將工具放在有寫入權限的資料夾，從該處開啟系統管理員 PowerShell。選取 Oxide IME 後執行下列命令。

   ```powershell
   .\OxideIme-LoL-EntryProbe-v3.exe 120 | Tee-Object -FilePath .\OxideIme-LoL-Entry-v3.jsonl
   ```

2. 看到 `"kind":"ready"` 後進入練習模式，首次開啟聊天並嘗試打字。等候 `"kind":"done"` 後，保留 `OxideIme-LoL-Entry-v3.jsonl`。

工具即時輸出載入、故障及卸載事件，並定期寫出已取得的頁面樣本。v3 在首次載入之前較頻繁要求 ETW 送達事件。用 `observed_filetime` 和 `load` 的 `filetime` 可量度延遲。`progress` 表示外層計時仍在進行。時間到後，通常數秒內會出現 `done`。若取樣程序卡住，外層程序會停止該次取樣並輸出 `forced_stop: true`。這種情況仍可分析此前已輸出的記錄。

以 `attempt` 對照載入、頁面取樣、故障及卸載的 `filetime`。`page` 每列收合連續相同的取樣結果。取樣時間應在載入和卸載之間，並核對 `same_allocation` 是否為 `true`，以及 `type` 是否為 `16777216`（`MEM_IMAGE`）。`protect` 的 `32` 代表可執行、可讀，`4` 代表可讀寫而不可執行，`2` 代表唯讀。取樣間隔設為 15 毫秒，實際最大間隔記在 `max_gap_100ns`。只在故障兩側都取得足夠接近的同一映射樣本時，才以它們判斷當時可能的頁面狀態。 [Windows 頁面屬性查詢](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-virtualqueryex) · [Windows 記憶體保護常數](https://learn.microsoft.com/en-us/windows/win32/memory/memory-protection-constants)

可從專案根目錄執行 `.\scripts\diagnostics\build-entry-probe.ps1` 重建工具。需要現有的 x64 MSVC 建置工具和 Windows SDK。

LoL 追蹤顯示，遊戲要求自行繪製輸入法介面。stage50 把中英、繁簡、粵拼／倉頡等狀態文字經標準閱讀提示介面交予宿主。遊戲的顯示效果由宿主決定。詳見 [Microsoft TSF UI-less 模式](https://learn.microsoft.com/en-us/windows/win32/tsf/uiless-mode-overview)。

#### 實體機 v3 追蹤結果

2026 年 11 月 19 日 18:24:29（台灣時間）的追蹤正常完成，沒有 ETW 事件或緩衝遺失。登錄 DLL 的入口 RVA 是 `0x1BFF20`，與 stage53 成品相符。

| 首次載入後 | 觀察結果 |
| --- | --- |
| 230.39 毫秒 | 最後一次取樣為 `PAGE_EXECUTE_READ`。 |
| 245.81 毫秒 | 同一個映射頁面首次取樣為 `PAGE_READWRITE`。 |
| 247.81 毫秒 | 在 PE 入口發生存取違規。ETW 的指令位址與違規位址均符合入口。 |
| 338.86 毫秒 | 卸載前最後一次取樣仍為 `PAGE_READWRITE`。 |
| 346.96 毫秒 | DLL 卸載。 |

故障前後的頁面均已提交且屬於原有 DLL 映射。這組時間和位址符合 Windows 嘗試執行不可執行頁面時的存取違規。同一遊戲程序約 17.46 秒後重載，隨後約 39.32 秒內的 2,290 筆頁面樣本均為可執行、可讀。 [ETW 存取違規事件](https://learn.microsoft.com/en-us/windows/win32/etw/pagefault-typegroup1) · [Windows 執行存取違規](https://learn.microsoft.com/en-us/shows/inside/access-violation-c0000005-execute)

stage53 檔案的入口位於可執行、可讀的 `.text`，入口所在的 4 KiB 頁面沒有 PE 基底重定位目標。以本機獨立 Windows 測試程序載入成品三次均成功，映射中的入口取樣均為可執行、可讀。此前 stage49 與 stage52 的追蹤在 Windows Code Integrity、Security Mitigations 及 WER 通道沒有相關事件。權限變更發起者及有否涉及簽署規則仍待查證。 [Microsoft PE 格式](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format)

同一場的 `_r3dlog.txt` 於 18:24:28.671 開始記錄。首次入口違規約在開啟日誌後 0.783 秒，早於渲染器初始化記錄（1.031 秒）及聊天工作階段載入記錄（2.492 秒）。三份對戰日誌沒有記錄 DLL 頁面權限變更；`_netlog.txt` 及 `_netstats.csv` 記載的是對戰網絡與統計資料。可按 18:24:29（UTC+8）對照同一場的 Vanguard 記錄。 [Riot Windows 日誌位置](https://support.riotgames.com/en-us/riot/performance/network-system-and-logs-windows#vanguard-logs)

收到的 `vgc_2026-11-19_18-21-58.log` 最後修改於 18:43:12。故障時間介乎檔名所示時間與最後修改時間。檔案為二進位格式，未能核對個別事件。可向 Riot 支援提供原始 `vgc` 日誌及 v3 追蹤，請對照 18:24:29.454（UTC+8）的 DLL 入口違規。 [Riot 日誌收集及提交指引](https://support.riotgames.com/en-us/riot/performance/gathering-logs-riot-repair-tool-rrt)

要回查本次故障，可在實測電腦以系統管理員 PowerShell 執行下列指令。從放置新版 `OxideIme-LoL-LoaderTrace.ps1` 的資料夾執行即可。

```powershell
.\OxideIme-LoL-LoaderTrace.ps1 -At '2026-11-19T18:24:29.454+08:00' -GameProcessId 5352
```

`-At` 讀取指定時間前後各 30 秒已寫入的 Windows 事件，產生 `OxideIme-LoL-Windows-*.jsonl`。回查涵蓋 Code Integrity、Security Mitigations、WER、應用程式錯誤及電腦原有的 Sysmon。Sysmon 事件 10 記錄哪個程序開啟了遊戲程序，可提供後續檢查的線索。各通道的 `read` 與 `matches` 分別表示能否讀取及有幾筆相關事件。歷史記錄可能已輪替，零筆只能用於描述查詢結果。 [Windows 防護事件](https://learn.microsoft.com/en-us/defender-endpoint/exploit-protection#review-exploit-protection-events-in-windows-event-viewer) · [Microsoft Sysmon 事件](https://learn.microsoft.com/en-us/sysinternals/downloads/sysmon)

## 多行候選的句號與游標

使用回報的 873 字、7 行候選測試。stage34 的原生 Chromium 多行富文字欄逐字與原文一致。在同版本 Chromium 的 ProseMirror 測試欄，`compositionend` 仍回報原有的五個換行前句號，編輯器的文件模型則把它們移到最後一行。模型結果與回報的錯位完全一致。

相容性修正在第一個 TSF 編輯工作階段清除並結束字根組字，再以 `InsertTextAtSelection` 整段插入原本的選字內容，並指定 `TF_IAS_NO_DEFAULT_COMPOSITION`。這讓 Chromium 以普通文字插入傳遞多行文字。每次選字只提交一次完整內容。補充平面字元、原有換行及標點皆沿用原字串。測試亦覆蓋宿主拒絕寫入時還原原先選取的文字。

使用 Chromium 157 重現另一個狀況。候選全文和後方原文均正確，ProseMirror 的文件模型和 DOM 游標卻停在預期位置之前 6 格。沒有使用段落節點的富文字欄和一般多行文字欄位置正確。插入前保留開頭及 15 字後文，插入和替換選取範圍均可重現。

六格與候選的六個換行吻合。Chromium 用提交字串的 UTF-16 長度計算插入點，富文字段落在該位置映射可能佔用額外的分隔位置。將 LF 換成 CRLF 的對照測試會讓 ProseMirror 的游標回到末端，但同時令普通文字欄多走六格。 [Chromium 插入點計算](https://chromium.googlesource.com/chromium/src/+/cad6126a9d04a7cab94a776d74721933f36cf01e/third_party/blink/renderer/core/editing/ime/input_method_controller.cc#897)

v1.0 以標準 TSF 完成多行寫入與插入點定位。部分含段落節點的 ProseMirror 編輯區仍可能將游標停在預期末端前方。這是已知相容性限制。[Chromium TSF 文字儲存](https://chromium.googlesource.com/chromium/src/+/HEAD/ui/base/ime/win/tsf_text_store.cc)

以同一個 `zs` 詞條在 Chrome 及 Edge 比對文件模型及 DOM。ProseMirror 替換選取範圍時，候選原文、句號、換行及後方文字均正確，插入點實測為 872，預期為 878。一般文字欄及原生富文字欄的插入點正確。x64 和 x86 隔離 XAML 宿主亦通過原文、句號、換行、後文及插入點檢查。

先前在 Chrome 158 實測以滑鼠由左右兩個方向拖選單段文字，以及用 Ctrl+A 選取全文。組字會取代選區，空格確認後上屏。現行版本按 Esc 會清走字根，原先選取的文字維持已刪除。

介面參考可查閱 [Microsoft TSF 的插入旗標](https://learn.microsoft.com/en-us/windows/win32/tsf/tf-ias--constants)、[Chromium 的 TSF 文字儲存實作](https://chromium.googlesource.com/chromium/src/+/HEAD/ui/base/ime/win/tsf_text_store.cc) 及 [ProseMirror 的 DOM 變更處理](https://github.com/ProseMirror/prosemirror-view/blob/master/src/domchange.ts)。

## 剪貼簿長文

stage40 在 `z` 產生剪貼簿候選時便讀取並轉換文字，續輸入 `v` 時重用快照。詳細通道的 `command/clipboard` 分別記下 `read_ms` 和 `conversion_ms`，兩者合計達 250 毫秒時也會寫入一般通道。

Notepad++ 8.9.9.1 的 Scintilla 在 TSF 編輯工作階段釋放後，逐字處理 Windows 送出的 IME 結果。以 26,955 個 Unicode 字元、70 個換行的合成文字測試，stage39 在啟用自動換行時花了約 152 秒處理該結果。[Notepad++ 的 Scintilla 實作](https://github.com/notepad-plus-plus/notepad-plus-plus/blob/v8.9.9.1/scintilla/win32/ScintillaWin.cxx#L1522-L1534)

長文批量寫入適用於頂層視窗類別為 `Notepad++`、當前執行緒焦點為 `Scintilla` 的編輯區，且須符合 UTF-8、視窗式 IME、單一一般選取範圍等條件。至少 1,024 個 UTF-8 位元組的剪貼簿及自訂字庫候選會先結束 TSF 組字，再由 `SCI_REPLACESEL` 寫入或取代選取範圍。其他宿主及編輯情況使用 TSF。詳細通道的 `edit/scintilla_replace` 記下批量寫入耗時、長度及長度檢查結果。批量寫入或 TSF 編輯工作階段耗時達 250 毫秒時，也可在一般通道查閱 `elapsed_ms`。[Scintilla 編輯介面](https://scintilla.org/ScintillaDoc.html#SCI_REPLACESEL)

同一份合成文字覆蓋原文插入及轉換後取代選取文字。實測批量寫入約 10 至 25 毫秒，全文逐位元組相符，兩種操作均可用一次 `Ctrl+Z` 還原。合成剪貼簿的測試亦確認 `z` 首次轉換約 20 至 31 毫秒，`v` 沿用同份快照。

stage41 移除先前在文件末尾插入時額外指定捲動位置的指令。選字後游標位於插入文字的結尾，畫面隨 Scintilla 本身的捲動規則調整。同一份 71 行合成文字在開啟自動換行時完整寫入，畫面停留在文字中段。[Notepad++ 的原生貼上命令](https://github.com/notepad-plus-plus/notepad-plus-plus/blob/v8.9.9.1/scintilla/src/Editor.cxx#L6361-L6367) · [批量替換命令](https://github.com/notepad-plus-plus/notepad-plus-plus/blob/v8.9.9.1/scintilla/src/Editor.cxx#L6482-L6494)
