# rust-ime

以 Rust 和 Windows 原生 Text Services Framework（TSF）製作的個人倉頡三代輸入法，提供 x64 及 x86 文字服務。倉頡碼表、自訂詞條、按鍵與候選顯示參考本機原有 RIME 設定；原 RIME 目錄只作唯讀參考。

目前提供倉頡查字、粵語同音搜尋、粵拼反查、日期時間、剪貼簿候選、Google 配色候選窗、F4 設定選單及自訂長文／多行詞條。候選只顯示縮略文字，上屏時透過 TSF 一次寫入完整內容，不模擬逐字按鍵；剪貼簿候選只讀取文字，不會修改剪貼簿。

目前版本為 `outputs\rust_ime_stage33.dll`（x64）及 `outputs\rust_ime_stage33_x86.dll`（x86），Windows 依程式架構載入對應的 DLL。候選窗與 Shift 中英浮標採用一致的圓角灰框、純藍色選取框及正常字重灰階平滑文字。候選框以透明分層視窗平滑外框，並以較高解析度繪製文字及選取框後縮細；無法建立分層畫面時會回退至 GDI 繪製。候選窗與字根之間留有少量間距，靠近螢幕邊緣時會自動避讓，並在組字期間固定位置。右下角中英狀態以微軟雅黑繪製透明背景字樣，依工作列淺色或深色主題使用黑字或白字。

組字期間會提供 TSF 實線底線屬性，提交或取消時清除。應用程式仍會自行決定如何顯示此屬性；新版在 Notepad++ 的實際底線顯示有待確認。

先前版本已修正候選視窗的滑鼠命中及搶焦點問題，並登記工作管理員使用的沉浸式 TSF 能力。已在 Windows 記事本以滑鼠實測選字與點擊其他位置取消，亦已由使用者確認工作管理員搜尋框能輸入中文，以及放大後的輸入法圖標大小合適。新版的實際外觀和間歇閃爍改善情況仍待使用者於日常輸入時確認。

工作管理員搜尋框使用沉浸式 TSF，但舊版沒有登記該能力，Windows 因而沒有載入文字服務。登記後，獨立原生 XAML 文字框的測試可以啟用輸入法、組字及提交；重新開機後，使用者亦確認工作管理員搜尋框可以輸入「日」，並觀察到該程序載入新版 DLL。

## 專案目錄

| 目錄 | 內容 |
| --- | --- |
| `src/`、`assets/` | Rust 程式及圖標資源；較長模組的單元測試放在對應子目錄。 |
| `data/` | 倉頡碼表、自訂詞條及繁簡轉換資料。 |
| `scripts/`、`tests/` | 安裝、更新及自動驗證工具。 |
| `outputs/` | 已安裝的 DLL、沙盒字庫程序及保留的回退版本。 |
| `assets/reference/` | 使用者提供的參考圖片及其他字型樣式，不納入 Git。舊版字型素材保留在 `assets/fonts/`。 |
| `work/` | 建置快取和診斷結果；舊階段紀錄放在 `work/history/`。 |
| `backups/` | 安裝前的系統設定及其他備份。 |

`outputs/`、`work/` 和 `backups/` 均不納入 Git。與 RIME 比對使用 `work/` 內的隔離副本和合成詞條，不修改原 RIME 目錄。

## 更新及測試

以下命令會將本機註冊切換至新版，加入 Windows 輸入指示器、UIElement、沉浸式模式及組字顯示屬性所需的 TSF 類別，並設定沙盒字庫服務的登入排程。

1. 在系統管理員 PowerShell 執行以下命令。此命令切換註冊指向，不覆蓋正在使用的舊 DLL。

   ```powershell
   pwsh -NoProfile -ExecutionPolicy Bypass -File "%USERPROFILE%\Documents\Codex\general\rust-ime-20261116-055114\scripts\update-dll.ps1"
   ```

2. 完全關閉並重新開啟 Notepad++ 或 Windows 記事本，開新空白文件，點進文字區，用 **Win+Space** 選擇 **Rust IME（測試版）**。建議先關閉 Caps Lock。
3. 預設為英文模式：先單獨按一次 **Shift** 切換中文。檢查右下角自訂圖標與透明背景的「中／英」字樣，以及文字游標旁短暫顯示、與候選窗風格一致的「中」或「英」。按 `a`，預編輯應顯示「日」；檢查 Notepad++ 的組字下方有否實線，以及候選框外緣和字體是否平滑。候選窗應為圓角灰框、白底藍色選中項，右下角有細小頁碼而沒有箭頭。再輸入 `b`、按 Backspace，候選窗左上角應保持原位，並觀察有否閃爍或彩邊；按 `2` 應上屏「曰」。重新輸入 `a`，連按兩次右方向鍵後頁碼應變成 `2`，按 `1` 應上屏「昌」。
4. 按 `a`、`b`，按 **Backspace** 應退回一碼；按 **Esc** 應取消未完成組字。再輸入 `a`，以滑鼠左鍵點候選應上屏；再輸入 `a` 並點編輯區其他位置或切換程式，未完成字根應清除。組字期間測試 Tab、Page Up／Page Down、小鍵盤數字及標點，均不應輸入。
5. 按 `a` 後單獨按 **Shift**，應上屏原始碼 `a` 並切回英文；接著輸入英文字母應直接上屏。再次單獨按 Shift 可切回中文。
6. 參照 `data\cangjie3_custom.dict.yaml` 中一筆含 `\n` 的自訂詞條，輸入其編碼並選字。候選窗只應顯示縮略文字，上屏後應是完整長文且有換行。可在記事本與 Notepad++ 各測一次。
7. 按 **F4** 開啟五項設定，可按 `1`–`5` 或滑鼠點選，也可用方向鍵及空白鍵／Enter 切換；再按 F4 或 Esc 關閉。選「全字」後輸入 `mls`，首個候選應可選到「𠀀」；選「簡」後輸入 `shike` 並按空白鍵，應輸出「发」，切回「繁」後同碼選字應保留「髮」。亦可按 **Ctrl+/** 切換繁簡，包括在組字途中切換；游標旁會短暫顯示「繁」或「簡」。
8. F4 將「標點」切到「。，」後，按句號應輸出「。」；將「字形」切到「全角」後，未組字時按 `1` 應輸出「１」。
9. 完全關閉並重新開啟工作管理員，點進搜尋框，選取 Rust IME，按 Shift 切中文後輸入 `a` 並選字。確認可輸入、選字及搜尋。
10. 在專案字典加入或修改一筆測試詞條並儲存，回到已開啟的記事本重新輸入其編碼，確認新詞條生效；不必重新開啟記事本。完成後可移除測試詞條並再次儲存。
11. 輸入 `az` 應顯示「日」及同音字，接著按 `x` 應顯示第一個完整讀音的同音字；用方向鍵選取後再按 `z` 可繼續查該字的同音，Backspace 會還原上一層。輸入 `zdate`、`ztime` 可選日期、時間。複製一段測試文字後輸入 `zv`，可選原文或簡轉繁結果；選取後應完整上屏，剪貼簿內容保持原樣。

測試後可按需要把選項切回「香港字」「繁」「半角」「．，」。

如需暫時回到先前已安裝的版本，關閉測試程式，以系統管理員 PowerShell 執行以下命令，再重新開啟程式：

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File "%USERPROFILE%\Documents\Codex\general\rust-ime-20261116-055114\scripts\update-dll.ps1" -Version stage28
```

另保留 `stage32`、`stage31`、`stage30`、`stage29`、`stage22`、`stage20`、`stage19`、`stage18`、`stage17` 和 `stage14` 的兩個架構供回退；第 22 版及之前在 Microsoft Store 搜尋框的候選視窗可能被遮擋。回退至第 19 版或之前會停用沙盒字庫服務。更新腳本也接受其他 `stage數字` 版本；第 20 版及之後的對應 DLL 和字庫程序必須先放在 `outputs/`，缺少時會停止並顯示檔名。

全新安裝時，分別執行 `cargo build --release --offline` 及 `cargo build --release --offline --target i686-pc-windows-msvc`。將 `work\target\release\rust_ime.dll` 複製到 `outputs\rust_ime_stage33.dll`，`work\target\i686-pc-windows-msvc\release\rust_ime.dll` 複製到 `outputs\rust_ime_stage33_x86.dll`，以及 `work\target\release\rust-ime-broker.exe` 複製到 `outputs\rust_ime_broker_stage33.exe`，再以系統管理員執行 `scripts\register.ps1`。如 Windows 選單尚未出現此輸入法，至「設定 → 時間與語言 → 語言與地區」的繁體中文語言選項新增鍵盤，必要時登出再登入。

## 按鍵

| 按鍵 | 行為 |
| --- | --- |
| 單獨 Shift；或未組字時 Ctrl+Shift+2 | 切換中英。中文組字中切到英文時，先提交原始編碼。 |
| F4 | 未組字時開啟或關閉設定。用數字鍵、方向鍵或空白鍵／Enter 操作。第六項「私人詞典」只在沙盒應用顯示。 |
| Ctrl+/ | 切換繁簡，短暫顯示「繁／簡」；組字期間亦可使用，並即時更新候選。 |
| \` | 中文模式下，未組字時進入「粵拼模式」。再按一次或按 Esc 即清除未完成的拼音。選字、提交原碼或取消而返回倉頡時，均會短暫顯示「倉頡模式」。 |
| Ctrl+\` | 暫時切換本次反查的模糊／精確模式，顯示「模糊拼音」或「精確拼音」。 |
| a–z | 中文模式下輸入倉頡碼；支援現有碼表的編碼補全。 |
| 1、2 或空白鍵 | 選取本頁第一、第二個候選，或以空白鍵選目前候選。 |
| 左／上、右／下 | 移動目前候選。 |
| Page Up／Page Down | 組字期間封鎖；方向鍵移到前後候選時會自動翻頁，每頁兩個候選。 |
| Backspace、Esc | 刪除最後一碼、取消組字。 |
| Enter | 提交原始編碼，保留輸入時的英文字母大小寫。 |

同音搜尋固定開啟：在倉頡候選上按 `z` 查粵語同音，按 `x` 依次查來源字的完整讀音；選中其他同音字再按 `z` 可繼續查詢。退格會還原各層原本選中的候選。預設採用原 RIME 的字音、字頻和同音次序。

粵拼反查會在文字區顯示拼音字母，例如輸入 `ngo`，首選為「我」。可省略聲調，或依次用 `v`、`x`、`q`、`vv`、`xx`、`qq` 指定第 1 至第 6 聲。`ngoxx` 為第五聲。精確模式只接受標準拼法，指定聲調時亦須吻合。數字鍵 1、2 繼續用於選字。

編輯專案的 `data/homophone.fuzzy.yaml` 可同時調整同音搜尋和粵拼反查。`enabled: false` 停用模糊音。每條 `derive/正則式/替換/` 保留原拼法並產生額外拼法，按清單次序執行，支援擷取群組（例如 `$1`）和前後查找。規則套用到帶聲調的標準粵拼。用單引號包規則可保留反斜線。儲存後，下次查字會自動讀取。格式有誤時沿用上一份有效設定。

反查以香港常用字的次序優先，再按字表的 `sort: by_weight` 使用直接數值權重。現用字表未指定預設詞頻表，百分比權重乘以零，與 librime 的行為一致。預設同音規則保留隔離 RIME 匯出的候選次序，自訂規則則由 Rust 即時建索引。

`zdate` 輸出本機日期 `日/月/年`，`ztime` 輸出本機時間 `時:分:秒`。`zv` 第一個候選為剪貼簿原文（簡體模式則繁轉簡），第二個候選為依專案私人規則簡轉繁；文字包含換行或表情符號時亦完整提交。與原 RIME 一樣，輸入命令前綴 `z` 時若應用程式預先載入候選，便可能讀取剪貼簿；同一次組字沿用同一份快照。只會讀取 Windows 容許該宿主讀取的 Unicode 文字，不寫入或清空剪貼簿。更新簡轉繁規則的方法見 [data/clipboard_s2t/README.md](data/clipboard_s2t/README.md)。

中英模式依參考設定預設為英文。右下角由 Windows 原生輸入指示器顯示「中／英」；Windows 要求模式狀態以圖標提供，因此輸入法用微軟雅黑動態繪製透明背景字樣。按 Shift 時，插入點右上方另有短暫提示。一般候選窗位於文字插入點附近；若應用程式沒有提供文字位置，會嘗試使用系統插入點或該控制項的角落。特殊保護欄位及尚未列出的 RIME 擴充功能不在此原型的保證範圍。

## AppContainer 與私人字典

受 AppContainer 和 LPAC 限制的程式可在其權限容許載入 TSF 時使用輸入法。安裝程序只授權沙盒讀取兩個輸入法 DLL；不修改 `data/` 字典的檔案權限。以目前使用者的有限權限執行的字庫服務在登入後自動啟動，沙盒透過限於本機和同一登入工作階段的具名管道查字。**預設沙盒只可查詢基本碼表，不載入私人自訂字典；一般桌面程式仍可使用私人詞條。**查詢先傳送縮略候選，選取時才取得完整詞條；候選快照限於提出查詢的程序，字庫服務不記錄輸入內容。字典儲存後仍會自動重新載入；服務暫時無法連線時顯示「字庫未連線」，原有組字不會誤上屏。

在沙盒應用開始中文輸入時，會短暫顯示「沙盒應用」。未組字時按 F4，選第六項「私人詞典」，再在字庫服務的確認視窗按「是」。首次預設為關。服務按 Windows 提供的 AppContainer SID 保存選擇，重新開啟應用或重新登入仍記得。共用同一個 Windows 沙盒身分的程序使用同一設定。舊版的全域授權不會帶入新版。

只有獲授權的沙盒應用可查詢私人詞條和私人簡轉繁結果。即使你沒有在該應用打字，獲授權的應用仍可能反覆查碼以收集內容。再次在同一應用的 F4 選單關閉授權，即時恢復只可查基本碼表。字庫服務會驗證沙盒身分，且由服務本身顯示確認視窗。

日期、時間、同音搜尋及粵拼反查均可在沙盒使用。`zv` 由沙盒中的輸入法在 Windows 容許時唯讀取得剪貼簿，在授權開啟時才將文字交給本機服務套用私人轉換規則。字庫服務本身不會讀取剪貼簿，亦不記錄查詢。單次服務轉換的文字及回應各有 64 MiB 上限。

目前已登記鍵盤文字服務、系統匣、UIElement 及沉浸式能力；x86 和 x64 的獨立 XAML 測試均已驗證實際載入與輸入。登入／安全桌面需要另外實作和驗證安全模式；未經驗證前不宣告支援。部分程式可能自行處理鍵盤而不使用標準文字輸入介面，不能單靠登記保證相容。

沙盒整合測試使用合成詞條和測試專用的授權接口，驗證預設關閉、個別授權、服務重啟後保留狀態及 F4 顯示。要檢查實際確認視窗，可在 Microsoft Store 的搜尋欄切到 Rust IME，按 F4 選「私人詞典」，再按「否」查看設定是否保持關閉。

設計參考小狼毫 0.17.4 的獨立 [WeaselServer](https://github.com/rime/weasel/blob/0.17.4/WeaselServer/WeaselServerApp.cpp) 和[本機具名管道](https://github.com/rime/weasel/blob/0.17.4/WeaselIPC/PipeChannel.cpp)。以合成資料啟動真正的 AppContainer 和 LPAC 程序，已驗證 x64／x86 TSF 的組字、宿主接收候選通知和內容、選字、長文、字典重載和斷線恢復；不同應用程式的 TSF 權限與自身輸入介面仍可能有差異。

Microsoft Store 先前可組字但候選視窗被遮擋，原因是建立候選視窗時沒有指定目前輸入視窗作為擁有者。修正後已在 Microsoft Store 實測中文組字、候選顯示、滑鼠選字及 F4 選單；宿主自行繪製候選時的首次通知亦已修正並通過隔離測試。

候選文字使用 17 點、字型原有的字寬及間距，以及灰階平滑。西文字型優先使用已安裝的 TeX Gyre Termes Regular，後備為 Times New Roman。中文字型優先使用已安裝的 TW-Kai（全字庫正楷體），再用 SimKai（KaiTi）及 KaiU（標楷體）補足缺字。DLL 不附帶字型檔。文字區的字根及應用程式自行繪製的候選仍由應用程式決定外觀。

「香港字」依原 RIME 規則保留基本多文種平面及 U+1F000–U+1FFFF 的字元；「全字」解除此過濾。「簡」只將原文繁轉簡；「繁」直接輸出原文，不進行簡轉繁。全角及標點依原有設定轉換，部分中文標點會提供候選。

## 自訂詞條

編輯專案內的 `data\cangjie3_custom.dict.yaml`，保留現有 `...` 分隔行。Rust 直接載入基本及自訂字表，基本字表已移除它不讀取的 YAML 欄位。每筆另佔一行：第一欄是完整內容，第二欄是小寫英文字母編碼，兩欄之間必須用一個 **Tab**，不是空格。內容中的兩個字元 `\n` 代表上屏時換行；例如下面的 `<Tab>` 須換成真正的 Tab：

```text
第一行\n第二行<Tab>example
```

儲存為 UTF-8 後，已開啟的程式會在後續輸入時自動檢查並重新載入字庫。若正在選字，已顯示的候選先按原字庫提交，之後採用新字庫；格式無效或檔案仍在寫入時保留上一份有效字庫，修正並儲存後再自動載入。此檔包含個人詞條，已納入**本地 Git 歷史**，分享或推送整個儲存庫前請自行確認內容。修改專案副本不會同步到原 RIME。

字典內 `__rime_clipboard_raw__`、`__rime_clipboard_s2t__`、`__rime_time__`、`__rime_date__` 是保留的命令標記，請保留其編碼欄位；輸入法會以動態候選取代標記，不會把標記本身上屏。

## 建置與自動驗證

開發環境已確認：Windows x64、rustup 1.29.3、rustc 1.100.0、Cargo 1.100.0、`x86_64-pc-windows-msvc` 和 `i686-pc-windows-msvc` 目標、MSVC 14.52.37025 的 x64／x86 建置工具及 Windows SDK 10.0.26100.0。建置及驗證的原始輸出放在 `work/`。

開發時曾以 Scoop 安裝 OpenCC 1.4.2，將原 RIME 繁簡字典唯讀轉出供 Rust 內建；輸入法執行時不依賴 OpenCC 程式或 DLL。

```powershell
cargo fmt --check
cargo test --offline -- --test-threads=1
cargo clippy --offline --all-targets -- -D warnings
cargo build --release --offline
cargo test --offline --target i686-pc-windows-msvc -- --test-threads=1
cargo clippy --offline --all-targets --target i686-pc-windows-msvc -- -D warnings
cargo build --release --offline --target i686-pc-windows-msvc
```

候選窗測試會在不可見的獨立 Windows 桌面建立視窗，可另行執行：

```powershell
cargo test --offline candidate_window_shows_and_hides_without_activation -- --ignored --test-threads=1
```

Rust 單元測試使用合成自訂詞條；比對倉頡候選順序時只讀取基本碼表。註冊過此輸入法且已備妥新版 DLL 後，可執行 `python .\tests\tsf_real_store_test.py`。此測試在獨立程序載入新版 DLL，以 Windows TSF 管理員、記憶體文字儲存、`work/` 內的碼表副本及合成詞條驗證輸入與重新載入；不複製或修改個人自訂字典，也不使用剪貼簿。可用 `python .\tests\tsf_privacy_test.py` 檢查建立測試資料時沒有讀取或複製個人自訂字典。另可執行 `python .\tests\tsf_mouse_test.py .\outputs\rust_ime_stage33.dll`，在不可見的獨立桌面驗證滑鼠選字、焦點取消，以及宿主自行繪製 UIElement 的情況。

沙盒整合測試需要獨立建置只回傳合成剪貼簿內容的測試版，不會讀取或修改系統剪貼簿：

```powershell
cargo build --release --offline --features integration-fixtures --target-dir work/fixture-target
python .\tests\appcontainer_test.py .\work\fixture-target\release\rust_ime.dll .\work\fixture-target\release\rust-ime-broker.exe
```

加上 `--lpac` 可測試有基本 COM／登錄讀取能力的 LPAC。測試會在 `work/` 暫時複製目前 Python 執行環境並授予該副本讀取權限，結束後移除測試資料及臨時 AppContainer 設定。若要驗證 x86 DLL，另以 `--target i686-pc-windows-msvc` 建置同一測試特性，提供 x86 測試 DLL、x64 字庫程序及 `--python-root` 指向 32 位元 Python；傳入 `--registered-dll` 可額外檢查正式 COM 載入和實際私人字典、轉換規則的拒絕存取，不讀取其內容。**不要將啟用 `integration-fixtures` 的測試 DLL 安裝為正式版。**

新版已註冊後，可執行 `python .\tests\tsf_uiless_activation_test.py`，使用 `work/` 內的合成字典驗證 Windows 在只接受 UIElement 的 TSF 執行緒啟用輸入法並處理中文組字。

可執行 `pwsh -NoProfile -File .\tests\tsf_xaml_test.ps1`，以 MSVC 和 Windows SDK 建置隔離的 XAML 測試宿主，驗證已註冊的 DLL 能在沉浸式執行緒載入；另用 `work/` 內的測試字庫，透過 TSF 介面驗證 XAML 文字框的組字、選字及取消。此測試不操作使用者視窗，也不修改個人詞條。

可執行 `pwsh -NoProfile -File .\tests\tsf_x86_test.ps1`，以 32 位元 XAML 宿主驗證 Windows 載入已註冊的 x86 DLL，以及合成字典的組字、選字、取消與隔離 COM 登錄。`pwsh -NoProfile -File .\tests\x86_registry_test.ps1` 則驗證 32 位元登錄更新及對額外資料的保護。

自動測試不能取代上面的實機鍵盤與候選窗測試。發行版連結時目前會出現 MSVC 的 LNK4104 匯出符號警告，但 DLL 建置與自動測試均成功。

可執行 `pwsh -NoProfile -File .\tests\update_dll_test.ps1`，以模擬登錄值驗證更新及失敗回復；測試不修改真正的登錄。

重新產生 DLL 後，不要直接覆蓋正在使用或已註冊的檔案；先確認 DLL 未被載入，或使用新檔名並相應更新註冊腳本。解除註冊時先切回原輸入法、關閉使用過的程式，並以系統管理員執行 `scripts\unregister.ps1`。
