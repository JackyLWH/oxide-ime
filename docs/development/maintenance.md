# 開發及維護 Oxide IME

[建置](#建置) · [安裝與升級](#安裝版本判斷) · [操作圖](#重建圖標及操作圖) · [驗證](#驗證) · [程式碼位置](#程式碼及開發資源)

## 建置

在專案根目錄操作。需要 Rust MSVC 的 `x86_64-pc-windows-msvc` 及 `i686-pc-windows-msvc` 目標、MSVC C++ 建置工具、包含 `rc.exe` 和 `mc.exe` 的 Windows SDK，以及 PowerShell 7。建置安裝包另需 Inno Setup 7.1 或以上，使 `ISCC.exe` 可從命令列呼叫。

~~~powershell
pwsh -NoProfile -File .\scripts\build-release.ps1 -Offline
pwsh -NoProfile -File .\scripts\build-installer.ps1 -Offline
~~~

第一條建置 x64／x86 DLL、字庫 Broker 和維護程式。第二條已包含相同建置，再產生 `outputs/OxideIme-Setup-vX.Y.exe`。發行版本及檔名由 [release-version.txt](../../release-version.txt) 決定。Cargo 相依套件尚未下載時，省略 `-Offline`。`work/build/` 的編譯及封裝快取可重新產生。

公開發佈時從相應的 Git 標籤建置，將同版本的公開安裝包上傳至 [GitHub Releases](https://github.com/JackyLWH/oxide-ime/releases)。發佈說明以 GitHub Release 為準，不另建重複文件；發佈前核對說明，並用正式組建驗證安裝包。測試用嘅 `integration-fixtures` 包含合成剪貼簿同故障注入介面，唔可以用作發行。

開發版嘅 `outputs/` 對應正式安裝嘅 `bin/`，開發版嘅 `data/` 對應實際使用者資料根目錄。兩者嘅字庫都可以獨立修改。打包只會讀取 `assets/templates/` 嘅公開範本，唔好將開發資料夾嘅私人詞條複製入範本或提交到 Git。

## 安裝、資料及解除安裝

| 位置 | 內容 |
| --- | --- |
| `C:\Program Files\OxideIME\bin` | x64／x86 TSF DLL、Broker、Maintenance 及 `hk-candidate.bin` 模型。 |
| `C:\Program Files\OxideIME\templates` | 經安裝程式核對清單及雜湊的完整字庫範本。 |
| `C:\Program Files\OxideIME\licenses` | 專案 MIT 授權及隨附的第三方授權。 |
| `%LOCALAPPDATA%\OxideIME` | 預設使用者資料根目錄，包含 `assets/`、`dictionaries/`、`setting/` 及 `.initialized`。 |

自訂資料路徑記於 `HKCU\Software\OxideIME\DataDirectory`。一般權限的 Maintenance 執行初始化並複製範本。安裝或覆蓋安裝會更新使用者 `assets/` 的四張操作圖及圖標。已存在的詞庫及設定會保留，使用者自行刪除的既有字庫也維持刪除狀態。完整重置字庫會取代 `dictionaries/` 並重建 SHA-256 更新基準。

正式安裝以受保護的 Maintenance 執行兩種位元架構的 `regsvr32.exe` 登錄 DLL，並以 `wevtutil.exe` 管理事件資訊清單。登入維護程序會啟動及監察 Broker。Broker 通訊會核對對方的 Windows 工作階段與執行檔位置。

公開版 `custom.dict.yaml` 範本只啟用以下四個候選指令。兩欄之間係一個 Tab。剪貼簿指令喺粵拼會自動用 `zc`，其他方案沿用 `zv`。刪除或註釋任何一行，對應嘅候選就會停用。

~~~text
__oxide_clipboard_raw__	zv
__oxide_clipboard_s2t__	zv
__oxide_time__	ztime
__oxide_date__	zdate
#__oxide_send_input_clipboard_raw__	Alt+V
~~~

最後一行係預設停用嘅全域快捷鍵範例。移除行首嘅 `#` 先會啟用。打包檢查會逐行比對範本，避免啟用快捷鍵或夾帶私人詞條。

安裝程式登記香港及台灣繁體中文的 TSF 設定檔，並把選定設定檔加入目前帳戶的鍵盤清單。指定香港時會補上所需語言並確認 `0C04` 項目。自動安裝可傳入 `/INPUTLANGUAGE=hk` 或 `/INPUTLANGUAGE=tw`。可用 `tests/tsf_profile_registration_test.ps1 -Language hk` 核對登記，台灣使用 `-Language tw`。

安裝程式結束碼 `10` 表示未完成檔案核對或登錄，`11` 表示使用者資料初始化延後至登入時重試，`12` 表示未能啟用所選 Windows 鍵盤項目。

選裝 Noto Color Emoji 時，Maintenance 會核對候選框所用的 Direct2D 能力。支援 COLRv1 會選向量版，其餘使用 Windows 相容點陣版。候選框也可使用 Windows 的 Segoe UI Emoji。選用字型會先核對 SHA-256，有同名字型時略過，靜默安裝略過字型下載。[字型授權與來源](../../licenses/公用資料及字型授權.md)

卸載會停止背景程序，清理專用 COM、TSF、登入啟動、鍵盤及事件登錄。可選擇清理實際資料目錄內的 Oxide IME 管理項目。字型卸載依安裝紀錄核對原檔及登錄，保留來源不明、曾被替換或由其他登錄共用的字型。需要採證時可先從中／英右鍵選單的「匯出日誌…」儲存事件。[日誌及問題排查](../diagnostics.md)

## 重建圖標及操作圖

原圖位於 [assets/oxide-ime.png](../../assets/oxide-ime.png)。更換原圖後先執行 `pwsh -NoProfile -File scripts/build-icon.ps1` 重建 Windows 圖標，再重建使用說明。只修改操作文字時，直接修改繪圖程式同重建操作圖即可。

四張圖使用同一組鍵盤和版面，由 `scripts/generate-help.py` 生成。需要 Python 3.9 或以上、Pillow 10 或以上和 Noto Sans CJK HK Bold。以 `--font` 指定獨立 OTF。使用標準 Noto Sans CJK Bold TTC 時預設取香港字形的索引 4，可用 `--font-index` 指定其他索引。[繪圖程式](../../scripts/generate-help.py) · [Noto Sans CJK 官方下載說明](https://github.com/notofonts/noto-cjk/blob/main/Sans/README.md)

~~~powershell
python -B scripts/generate-help.py --font 'C:\Fonts\NotoSansCJKhk-Bold.otf' --output work/help-preview
~~~

省略 `--output` 會寫入 `assets/help/`。四張圖統一為 4800 × 3072 像素。安裝及說明視窗依下列檔名載入，倉頡／速成檔名用全形斜線。

| 頁面 | 圖片 |
| --- | --- |
| 通用操作 | [通用操作.png](../../assets/help/通用操作.png) |
| 倉頡／速成 | [倉頡／速成操作.png](../../assets/help/倉頡／速成操作.png) |
| 筆劃 | [筆劃操作.png](../../assets/help/筆劃操作.png) |
| 粵拼 | [粵拼操作.png](../../assets/help/粵拼操作.png) |

## 字庫成品及更新

[字庫工作流程](dictionary-workflow.md)每星期檢查公開來源，使用啟用 `dictionary-build` 功能嘅 Maintenance 生成公用字庫。固定嘅國教院 CSV 同同文堂規則放喺 `assets/dictionary-build/`。每次打包先核對目前 Git 修訂、十二份範本嘅名稱及 SHA-256。安裝同完整重置都直接使用安裝包內嘅範本。選裝字體先需要額外下載。

用戶端預設每 30 日檢查，亦可從右鍵選單手動更新。Maintenance 先按 `.initialized` 核對用戶檔案。如有任何成員經用戶更改或刪除，會保留成組原檔。更新器會鎖定 `main` 嘅一個提交，從同一提交下載清單同需要更新嘅成品。雜湊完全相同嘅組別會略過下載。其餘組別須整組通過大小、SHA-256 同格式驗證，寫入前再核對基準。系統會喺提交基準前重新核對整組內容，寫入中斷可由交易紀錄復原。自訂字典、模糊音規則、簡轉繁私人規則同單字表均不屬於下載項目。

常用字排名沿用粵典 65% 同國教院 112 年語料 35%。兩份來源各自以 Unicode 17.0 NFC 歸一化，排除低於 0.0002% 嘅字，再各自重新正規化及加權，同分按 Unicode 碼位排序。[排名來源與雜湊](../../licenses/common-ranking-manifest.json)

如需重新擷取固定語料，先核對[國教院附錄 1](https://teric.naer.edu.tw/wSite/DoDownload?xmlId=2068770&fileName=1761555949158&format=xlsx)嘅 SHA-256，再用 `python scripts/extract-naer-112-charcount.py work/naer-112.xlsx work/naer-112-charcount.csv` 讀取「112年語料字頻表」。核對後只更新 `assets/dictionary-build/naer-112-charcount.csv`，由工作流程重建排名。

## 安裝版本判斷

v3.3 沿用 v3.0 嘅相容性分界。安裝測試從 `release-version.txt` 讀取目標版本，分開測試由 v3.0 或 v3.1 升級同原版本覆蓋安裝。

低於 3.0 時必須明確撳「是」先可以繼續。安裝程式核對版本、固定安裝路徑、卸載命令同執行檔。確認後鎖定安裝，停止相關程序，以桌面使用者權限清理實際資料目錄內嘅管理項，並保留其他檔案。舊維護程式支援清理參數時會啟用資料同字體兩項。最早兩版冇字體收據，唔會刪除無法證明歸屬嘅字體。之後執行舊 Inno 卸載程式，核對退出碼、登錄同殘留檔案。未清乾淨就停止，唔會覆蓋未移除嘅 DLL。如卸載途中失敗，已刪除嘅資料唔會自動復原，請先備份。全新或已安裝 3.0 或以上版本沿用一般安裝流程。

`python -X utf8 -B tests/installer_upgrade_test.py -v` 會喺隔離目錄編譯同執行 Inno 測試包，檢查同意、拒絕、取消、卸載失敗、殘留、全新安裝及覆蓋安裝。登錄、確認回覆同維護程序由測試替身提供，舊版卸載程式、模型同範本解壓使用真正嘅 Inno 引擎。測試結束會移除臨時安裝副本，各案例嘅 `setup.log` 同 `trace` 會保留喺 `work/install3/logs/`。

## 倉頡、速成及粵拼智能組句

三種方案共用 `src/smart/` 的詞格搜尋及模型評分，分別保存 F4 第 8 項的「智能組句」。倉頡預設關閉，速成及粵拼預設開啟。倉頡開啟後，兩至五碼且未手動切分時先查普通候選。無完整或預測候選、達六碼，或手動切分後，便嘗試整句搜尋。

組句詞庫是使用者 `dictionaries/jyut6ping3.words.dict.csv.json`。模型位於安裝目錄 `bin/hk-candidate.bin`，開發版位於 `assets/models/hk-candidate.bin`。模型不能載入時以詞頻評分，缺少詞表時保留普通查碼。使用者的常用字、粵拼單字或繁轉簡表不能載入時會讀同名範本。

客戶端整句請求時限為 50 ms。Broker 最多處理 45 ms，預留最後 4 ms 整理及回傳。組句搜尋逾時會顯示「已達上限」。關閉智能組句時，倉頡超過六碼或速成超過三碼，且無完整或預測候選，組字區會顯示原碼並隱藏候選框。

速成、粵拼嘅 F4 第 9 項同筆劃嘅第 8 項各有獨立嘅「候選預測」，三項都預設開啟。已有嘅設定會保留。啟用時，在普通字庫原有匹配組別內，以最近由 Oxide 上屏的最多兩個連續漢字協助排序。粵拼智能組句亦使用此記憶，分段確認時會先接上已確認文字，再取最後兩個連續漢字。應用程式原生空格、標點、移動、刪除、點擊輸入區或焦點切換會清空前文。有配對讀音的粵拼候選會依實際配對的音節顯示逐字注音。[模型來源、授權及重建](../../licenses/智能組句資料來源.md)

## 驗證

### Rust、診斷及 Windows TSF

~~~powershell
cargo fmt --all -- --check
cargo test --release --locked --offline --all-targets -- --test-threads=1
cargo test --release --locked --offline --target i686-pc-windows-msvc --all-targets -- --test-threads=1
cargo clippy --release --locked --offline --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks
foreach ($target in 'x86_64-pc-windows-msvc','i686-pc-windows-msvc') {
    cargo clippy --release --locked --offline --all-targets --all-features --target $target -- -D warnings -D clippy::undocumented_unsafe_blocks
}
python -X utf8 -B -m unittest discover -s tests -p 'test_*.py'
pwsh -NoProfile -File .\tests\lol_readonly_trace_test.ps1
pwsh -NoProfile -File .\tests\tsf_xaml_test.ps1 -FixtureOnly
pwsh -NoProfile -File .\tests\tsf_xaml_test.ps1 -Architecture x86 -FixtureOnly
~~~

建置發行 DLL 後，可在隔離資料下核對選字、滑鼠點擊、長文提交、密碼欄和 TSF 候選介面。

~~~powershell
. .\scripts\release-info.ps1
$release = Get-ImeRelease
python -B .\tests\tsf_real_store_test.py $release.Dll
python -B .\tests\tsf_privacy_test.py $release.Dll
python -B .\tests\tsf_scope_test.py $release.Dll
python -B .\tests\tsf_mouse_test.py $release.Dll
python -B .\tests\tsf_mouse_test.py $release.Dll --regression initial-layout
python -B .\tests\tsf_mouse_test.py $release.Dll --regression zero-size-focus
python -B .\tests\tsf_mouse_test.py $release.Dll --regression worksheet-anchor
python -B .\tests\tsf_uiless_activation_test.py $release.Dll
~~~

XAML 測試可加 `-LongText .\work\sample.txt`，使用指定的 UTF-8 合成長文。

### 受限宿主嘅剪貼簿候選

`zv`（粵拼用 `zc`）只由輸入所在嘅宿主讀取剪貼簿。讀唔到就唔會發出轉換要求。受限宿主取得文字後，沿用已驗證身分嘅 Broker 連線，傳送該次文字快照。ConvertClipboard 旗標 0 代表簡轉繁，2 代表繁轉簡。兩者共用相同大小、並行用量限制同逾時。簡體模式第一項優先用 Broker 繁轉簡結果，服務失敗先沿用本機轉換。Broker 唔會代讀剪貼簿。

### 首次候選定位

組字起點有有效文字範圍就即時顯示。首次缺少版面、文字範圍被裁切或座標超出焦點視窗時，等 TSF 版面通知，最多等一個 60 ms 計時器週期。到期時再讀組字起點，仍未有效先用後備位置。Excel 工作表會保留公式列座標作最後後備。候選顯示後沿用組字起點，後續輸入及翻頁唔重設計時器。版面通知仍可跟隨捲動更新位置。

### 全域剪貼簿快捷鍵

Maintenance 登入程序會監察實際資料目錄內嘅 `dictionaries/custom.dict.yaml`。設定名為 `__oxide_send_input_clipboard_raw__`，[設定範例](../guide.md#全域輸入剪貼簿原文)列出接受嘅組合。設定行唔會進入候選字索引。每隔約 125 ms 檢查詞庫有冇改動。啟用後，每隔約 10 ms 用 `GetAsyncKeyState` 查詢已設定嘅主鍵，只喺主鍵由鬆開變成撳低時核對修飾鍵。換鍵時如果新主鍵已經撳住，要鬆開再撳先會觸發。輪詢唔會佔用快捷鍵，亦無法偵測按鍵衝突。兩次取樣之間嘅極短按放可能會錯過。格式錯誤時保留本次登入期間上一個有效設定。

喺互動桌面執行 `python -X utf8 -B tests/clipboard_hotkey_test.py`。測試會建置 `integration-fixtures` 版本，喺隔離目錄啟動 Maintenance 同原生 EDIT 測試框。測試期間請勿切換視窗，並預留 **Alt+V**、**Ctrl+9** 同 **Ctrl+Alt+8**。佢會檢查換鍵、錯誤設定、停用、原文、長按同鬆開再撳，唔會讀寫實際剪貼簿。

### TSF DLL 的 panic 隔離

發行版必須使用 `panic = "unwind"`。每個 COM 或 Win32 回呼都要在返回 Windows 前攔截 panic。涉及組字的入口要經過文字服務的回呼保護，令同步重入的外層操作一併失效。持有寫鎖時只清理仍屬於本次組字的範圍。宿主已接收文字或寫入結果未明時，清理只結束組字，避免改寫或重送。

以下測試用 `integration-fixtures` 建立有故障注入功能的 Release DLL，逐項在獨立 Windows TSF 宿主執行。請使用與 DLL 位元相同的 Python。以下假設 `python` 為 x64，`py -3-32` 為 x86。如未有 Python Launcher，可改用對應嘅 Python 執行檔完整路徑。正式組建會排除故障注入入口。

~~~powershell
cargo build --release --locked --offline --lib --features integration-fixtures --target x86_64-pc-windows-msvc
python -X utf8 -B tests/tsf_panic_test.py work/build/cargo/x86_64-pc-windows-msvc/release/oxide_ime.dll
cargo build --release --locked --offline --lib --features integration-fixtures --target i686-pc-windows-msvc
py -3-32 -X utf8 -B tests/tsf_panic_test.py work/build/cargo/i686-pc-windows-msvc/release/oxide_ime.dll
~~~

故障案例會輸出合成 panic 訊息。測試會核對文件內容、候選關閉、同一宿主下一次上屏及 COM 物件釋放。正式使用時，事件日誌的 `tsf_panic` 只記錄回呼名稱，方便定位發生問題的入口。

### AppContainer 與組句

`integration-fixtures` 組建提供合成剪貼簿及隔離測試介面。發行安裝包使用預設組建。

~~~powershell
cargo build --locked --offline --release --features integration-fixtures --target-dir work/build/integration-fixtures
python -B tests/appcontainer_test.py
python -B tests/appcontainer_test.py --lpac
$build = 'work/build/integration-fixtures/release'
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe"
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe" --appcontainer --samples 0
~~~

`tsf_smart_test.py` 支援 `--asset-mode no-model`、`bad-model` 及 `no-words`，用來核對資源缺失或損壞時的退回行為。跑逾時相關測試時盡量讓系統維持正常負載。完整資源測試會分別核對指定第一聲 `jyuv` 同無調 `jyu` 嘅長句首選。現行模型有[已知嘅無調排名問題](../research/hk-corpus.md)，測試會繼續驗證其他宿主操作，最後仍會回報失敗。

評測用獨立資料核對倉頡、速成、粵拼的首選、前九項、字錯率及解碼延遲。模型選擇用 `--split dev`，最後驗收用 `--split test`。`--unseen-only` 排除目標全文曾出現在訓練片段的案例。比較模型時可加 `--extra-training` 排除基準模型的訓練片段，並用 `--exclude-cases` 排除已用於驗證的目標全文。

~~~powershell
python -B scripts/smart/train-smart-model.py --offline --prepare-only --corpus work/candidate-model/expanded/corpus.jsonl
python -B scripts/smart/benchmark-smart-input.py work/candidate-model/expanded/corpus.jsonl work/smart-tests/cases.json --split test
$env:OXIDE_SMART_BENCHMARK = (Resolve-Path work/smart-tests/cases.json).Path
cargo test --locked --offline --release --lib benchmark_held_out_sentences -- --ignored --nocapture
~~~

## 程式碼及開發資源

| 位置 | 職責 |
| --- | --- |
| [src/engine/](../../src/engine/) 及 `src/engine.rs` | 組字狀態、F4、候選及 Z／X 操作。 |
| [src/dictionary/](../../src/dictionary/) 及 `src/homophone.rs` | 碼表、鍵位、字根、粵拼查詢及同音索引。 |
| [src/smart/](../../src/smart/) | 智能組句、切分、詞表索引及模型。 |
| [src/tsf/](../../src/tsf/) | COM 匯出、按鍵與編輯工作階段、候選及狀態介面。 |
| [src/broker/](../../src/broker/) | 命名管道、查詢協議、字庫及跨宿主狀態。 |
| [src/maintenance/](../../src/maintenance/) 及 [src/update/](../../src/update/) | 安裝登錄、登入程序、維護視窗、公開字庫及程式更新。 |
| `src/project_files.rs`、`src/public_data.rs`、`src/win32.rs` | 路徑、共用資料格式與快取，以及 Windows API 輔助。 |
| [scripts/](../../scripts/) 及 [tests/](../../tests/) | 建置、診斷及隔離宿主。開發版安裝或覆蓋安裝用 `register.ps1`，解除登錄用 `unregister.ps1`。 |
| [scripts/smart/](../../scripts/smart/) | 組句詞庫重建、模型訓練及評測。 |
| [assets/](../../assets/) 及 [data/](../../data/) | 安裝範本、模型、操作圖及開發資料。 |
| `outputs/`、`work/`、`backups/` | 發行產物、建置快取與過程紀錄、必要備份。重建來源見下方清單。 |

## 清理工作目錄

停用開發版測試宿主後，可以清走 `work/build/` 嘅編譯快取，下次建置會重新生成。請保留以下固定快照，避免上游更新後無法重建同一版本。

| 路徑 | 用途 |
| --- | --- |
| `work/candidate-model/sources/` | 粵語同書面語原始語料、解析工具快照 |
| `work/corpus30/cmn.bz2` | Tatoeba 中文語料 |
| `work/yue30/21-train.json` | CCPC Base 粵語訓練集 |
| `work/smart-data/sources/` | 組句詞表嘅字典同詞頻快照 |

[完整來源、雜湊同重建指令](../../licenses/智能組句資料來源.md)。如需重播歷史實驗，先將本機 `work/retention-check/evidence.zip` 所需嘅項目按相對路徑解壓到獨立測試目錄，避免覆蓋現有資料。存檔可能包含本機診斷資料，唔應加入 Git 或安裝包。
