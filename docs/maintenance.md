# 維護 Oxide IME

| 位置 | 內容 |
| --- | --- |
| `src/engine.rs`、`src/engine/` | 組字狀態、候選查詢及 F4 選項。Z／X 回查及選取歷史在 `homophones.rs`，讀音索引在 `src/homophone.rs`。 |
| `src/dictionary.rs`、`src/dictionary/` | 碼表載入、索引、候選排序及字庫快取。`mode.rs` 維護輸入方案、筆劃按鍵，以及倉頡、速成和筆劃的字根對照。 |
| `src/smart/` | 共用智能組句、粵拼切分、詞表索引及模型評分。 |
| `src/public_data.rs` | 公用資料檔名、保留原欄位次序的字庫 JSON 解析及資料快取。 |
| `src/tsf/` | DLL 的 COM 匯出、Windows 輸入服務及原生介面。 |
| `src/tsf/service/` | 輸入服務的焦點、按鍵、組字和候選呈現。`keys/dispatch.rs` 接收按鍵回呼，`input.rs` 處理組字編輯及重試。 |
| `src/broker/` | 字庫服務的命名管道、通訊協議、客戶端及工作階段狀態。 |
| `src/maintenance/` | 登入及重啟協調、使用者資料初始化、原生維護視窗、事件日誌及 TSF 安裝管理。 |
| `src/update/` | 公開資料下載、詞庫重建及驗證、檔案發佈與中斷復原、程式版本查詢。共用 HTTPS 選項在 `download.rs`。 |
| `src/project_files.rs`、`src/project_files/` | 共用路徑、發行元件檔名及檔案讀寫。 |
| `src/win32.rs`、`src/win32/` | 共用 Windows API、原生資源管理及登錄檔操作。 |
| `scripts/` | 開發建置、註冊及診斷腳本。`setup.iss` 管理安裝、升級及解除安裝。 |
| `assets/` | 編譯用圖示、COM 匯出定義、維護視窗資源、事件資訊清單和初始字庫範本。四張說明原圖存於 `assets/help/`。重建來源位於 `assets/templates/build/`。 |
| `data/` | 開發用資料，初始結構等同 `%LOCALAPPDATA%\OxideIME\`。 |
| `tests/` | Windows、AppContainer 及 RIME 的隔離測試和樣本。 |
| `licenses/` | 安裝程式加入 `C:\Program Files\OxideIME\licenses\` 的授權與來源說明。 |
| `outputs/` | 正式發佈的 DLL、字庫服務、開發用維護程式及安裝包。 |
| `work/` | 上游原始快照、回歸樣本及驗證原始輸出。`work/build/` 是可重建的編譯及封裝快取。模型和組句詞庫的固定原始快照分別在 `work/candidate-model/sources/` 和 `work/smart-data/sources/`。 |
| `backups/` | 已封存的安裝包及必要備份。 |

## 建置

版本由 `release-version.txt` 指定。需要 x64／x86 Rust MSVC 目標、MSVC 和含有 `rc.exe` 和 `mc.exe` 的 Windows SDK。安裝程式使用 Inno Setup 7.1 或以上，可用 `scoop install extras/inno-setup` 安裝。需要離線使用已取得的 Cargo 相依套件時加 `-Offline`。

使用 `pwsh -NoProfile -File .\scripts\build-release.ps1 -Offline` 建置 DLL、Broker 及 Maintenance。如要同時產生安裝包，執行 `pwsh -NoProfile -File .\scripts\build-installer.ps1 -Offline`，當中已包含相同的發行建置。

安裝包包含四個發行元件、`assets/models/hk-candidate.bin`、授權、`assets/templates/` 的完整字庫範本及五張圖片資源。模型與程式元件安裝在 `C:\Program Files\OxideIME\bin`。安裝程式核對範本清單後發佈至受保護的 `C:\Program Files\OxideIME\templates`。一般權限的 Maintenance 在首次初始化時將範本複製到使用者資料的 `dictionaries/`，並將原始 PNG 寫入 `assets/`。覆蓋安裝會更新圖片和安裝範本，並發佈尚未記錄的新增範本。既有檔案、設定及使用者已刪除的字庫保留原有狀態。

公開安裝包使用預設建置，產物名稱依 `release-version.txt` 決定，例如 `outputs/OxideIme-Setup-v2.0.exe`。每次發佈從對應的 Git 標籤建置，並將版本相符的公開版上傳至 GitHub Releases。自用版可另外建置帶有 Discord 通知的安裝包，留在本機。

~~~powershell
pwsh -NoProfile -File .\scripts\build-installer.ps1 -Offline -PrivateDiscord
~~~

自用安裝包檔名以 `-Private.exe` 結尾，使用獨立編譯快取。通知中的主機名稱預設取自 Windows 電腦名稱，自用建置前可設定 `OXIDE_IME_DISCORD_HOST` 環境變數更改顯示名稱。在自用版的 **中／英 → 輸入 Discord Webhook 網址…** 貼上完整網址。設定以 UTF-8 純文字儲存在資料目錄的 `setting/discord-webhook.txt`，留空並儲存會停用通知。通知僅包含新識別到的公開詞組和選詞結果。

`work/build/` 內的 Cargo 快取與 Inno Setup 暫存清單可在建置結束後清理，下次執行建置指令時會重新產生。

## 重建字庫範本

- 倉頡沿用 Maintenance 的 `--stage-cangjie <work/快照目錄>`，從 Cangjie3-Plus 的同一 Git 提交取得字庫及 MIT 授權。將核對過的字典放入 `assets/templates/cangjie3.dict.yaml`。
- 筆劃取自 Rime Stroke 的 stroke.dict.yaml。更新前驗證詞條及五類筆劃碼，保留整份碼表及原表次序。
- 粵拼單字庫用 Maintenance 的 `--rebuild-jyutping <char.csv> <jyut6ping3.words.dict.yaml> <新輸出檔案>` 重建。組句詞庫由 `scripts/build-smart-data.py` 以固定公開來源重建。手動及定期的「粵拼」更新取 CanCLID 原始字音，以及 Rime Cantonese 同一修訂的詞音及詞頻表，再重建並同批發佈兩份粵拼 JSON。 [組句詞庫重建](../licenses/智能組句資料來源.md)
- 簡轉繁更新以 OpenCC 官方 `STPhrases.txt` 和 `dictionaries/build/s2t-rules/` 的同文堂規則重建及發佈詞組 JSON。同文堂的指定選詞優先。其餘詞組如有兩個候選，採用 OpenCC 第一個候選，再套用同文堂的字形規則。三個或更多候選仍需在 `STPhrasesMultiOverrideHK.json` 指定選詞。
- 繁轉簡兩份 OpenCC TXT 可透過公用資料更新取得。
- 常用字更新以粵典最新字頻佔 65%，國家教育研究院 112 年語料佔 35%。兩份來源分別以 Unicode 17.0 NFC 合併漢字，排除低於各自漢字總字頻 0.0003% 的字頻，再按保留總量標準化及加權。同分時按 Unicode 碼位排序。 [來源與檔案雜湊](../licenses/common-ranking-manifest.json)
- 「常用字及字頻」更新預設停用。使用者可在首次安裝或「定期更新設定」勾選啟用。手動及定期更新均依儲存的選項執行，覆蓋安裝會保留原有設定。
- 從 v1.0 升級後，啟用「常用字及字頻」並執行手動或定期公用資料更新，可替換符合已記錄 SHA-256 的原有排名。更新前及發佈時均會核對使用者排名的 SHA-256。首次安裝使用隨附的排名。
- 正式安裝在使用者資料目錄的 `.initialized` 保存 SHA-256。更新只替換符合基準的檔案。安裝程式以一般權限執行 `--initialize <更新選項> [--data-directory <目錄>]`。安裝結束碼 `10` 表示機器登錄失敗，`11` 表示機器登錄完成、帳戶資料須在登入時重試。

### 重建常用字排名

先核對 [國家教育研究院附錄 1](https://teric.naer.edu.tw/wSite/DoDownload?xmlId=2068770&fileName=1761555949158&format=xlsx) 的 SHA-256。使用 `openpyxl` 執行下列開發工具，從工作表 `112年語料字頻表` 擷取原順序的 `字` 和 `字頻` 欄。核對輸出後同步存為 `assets/templates/build/naer-112-charcount.csv` 及 `data/dictionaries/build/naer-112-charcount.csv`。

~~~powershell
python .\scripts\extract-naer-112-charcount.py .\work\naer-112.xlsx .\work\naer-112-charcount.csv
~~~

Maintenance 從 `<DataDirectory>/dictionaries/build/naer-112-charcount.csv` 讀取 112 年語料字頻。建置後以 [粵典字頻 JSON](https://words.hk/faiman/analysis/charcount.json) 執行 `--rebuild-ranking <charcount.json> <新輸出檔案>`，與更新器使用同一個重建流程。核對輸出後同步發佈至 `assets/templates/common-rank.txt` 與 `data/dictionaries/common-rank.txt`，並更新開發資料的 `data/.initialized` 及來源清單 SHA-256。

## PowerShell 腳本

| 腳本 | 使用位置 |
| --- | --- |
| `release-info.ps1` | 統一解析組建及測試用的版本與檔名。 |
| `build-release.ps1` | 建置 x64／x86 DLL、Broker 和 Maintenance。四個產物備妥後再發佈，發佈失敗時復原既有檔案。 |
| `build-installer.ps1` | 核對公用倉頡來源、建置附初始資料的發行元件，再編譯 `setup.iss`。 |
| `build-icon.ps1` | 由原始 PNG 重建 ICO。 |
| `msvc.ps1` | 尋找 MSVC 建置環境，供 XAML 與入口探針測試。 |
| `register.ps1`、`update-dll.ps1`、`unregister.ps1` | 管理員從開發目錄更新或移除 TSF 登錄，委由 Maintenance 執行。登錄非預設版時，解除登錄也使用相同的 `-Version`。 |
| `sandbox-broker.ps1` | 開發版以一般使用者權限執行沙盒字庫服務。正式版由登入維護程序啟動 Broker。 |
| `diagnostics.ps1` | 從開發目錄呼叫 Maintenance 的 `--events` 介面，讀取或管理事件檢視器通道。 |
| `tests/tsf_xaml_test.ps1`、`tests/tsf_x86_test.ps1` | x64／x86 XAML 宿主測試與 x86 獨立 COM 登錄測試。 |
| `scripts/diagnostics/OxideIme-LoL-ReadOnly.ps1` | LoL 首次載入、重啟與切換輸入法的唯讀事件追蹤。 |
| `scripts/diagnostics/` 內其餘 LoL 程式 | 既有 LoL 診斷及歷史紀錄回查，留作開發排查。 |

原本的獨立 LoL 復原執行檔、安裝管理腳本和公用更新排程腳本已由 Maintenance 接管。Inno Setup 執行受保護的 Maintenance 做 x64／x86 註冊及清理。使用者資料初始化和背景更新由登入者以一般權限執行。自訂資料路徑用 `HKCU\Software\OxideIME\DataDirectory` 定位。從開發目錄執行時，讀取的詞庫、更新設定和套用的公用更新都位於專案的 `data/`。

使用者資料包含 assets/、dictionaries/、setting/ 及 .initialized。事件記錄位於 Windows 事件檢視器，匯出視窗預設開到目前帳戶的「下載」資料夾。完整重置字庫時使用受保護範本替換 dictionaries/，重建 SHA-256 基準，並重新啟動字庫服務。

正式安裝和維護使用 Rust 與 Windows API。正式程式以系統的 `regsvr32.exe` 載入兩種位元架構的 TSF DLL，並以 `wevtutil.exe` 註冊事件資訊清單，或從一般權限視窗提升權限管理事件通道。PowerShell 腳本保留在開發目錄。

正式版的登入維護程序會在字庫程序退出後重啟字庫服務。連線時用 Windows 回報的程序身分驗證其工作階段及程式位置。執行開發登錄時，請使用可信且權限受控的專案目錄。只需測試輸入流程時，可用下列隔離宿主測試。

安裝程式登記香港與台灣的 TSF 設定檔，並為安裝的使用者啟用所選項目。選擇香港時，會補上缺少的香港語言，並確認 `0C04` 列在該語言的鍵盤清單。Windows 合併顯示繁中語言時，以香港作為該組的名稱，保留使用者原有鍵盤。自動安裝可用 `/INPUTLANGUAGE=hk` 或 `/INPUTLANGUAGE=tw` 選擇。安裝後可用 `tests/tsf_profile_registration_test.ps1 -Language hk` 核對，台灣則用 `-Language tw`。

勾選 Noto Color Emoji 時，安裝程式會以維護程式檢查候選框所用的 Direct2D 繪圖能力。支援 COLRv1 時下載 2.057 向量版，未能確認支援時下載同版號的 Windows 相容點陣版。安裝程式核對 SHA-256 後登記為 Windows 字型。有同名字型時會略過。下載失敗時可繼續安裝，靜默安裝會略過選用字型。 [向量版](https://github.com/googlefonts/noto-emoji/blob/e20cbc2bbec1926686be9f9bee7d1d2cfa1fea0e/2D/fonts/Noto-COLRv1.ttf) · [點陣版](https://github.com/googlefonts/noto-emoji/blob/e20cbc2bbec1926686be9f9bee7d1d2cfa1fea0e/2D/fonts/NotoColorEmoji_WindowsCompatible.ttf) · [字型授權](../licenses/Noto-Color-Emoji-OFL-1.1.txt)

候選框用 DirectWrite 及 Direct2D 以實際顯示尺寸繪製彩色 Emoji。Emoji 字號為 19 pt，一般文字沿用 17 pt。系統沒有 Noto Color Emoji，或目前繪圖介面無法處理已安裝的向量版時，會使用 Segoe UI Emoji。

Maintenance 發佈新字體時會保留所有同名現有檔案及登錄。代裝完成後，`HKLM\SOFTWARE\OxideIME\InstalledFonts` 保存檔案識別碼、變更時間、SHA-256 及 Windows 登錄檔名。覆蓋安裝沿用原紀錄。卸載時預設勾選「移除由 Oxide IME 安裝的字體」，並以相同預設處理靜默卸載。核對紀錄及登錄後才卸載字體資源，刪除前再次核對檔案。已替換、共用登錄、無有效紀錄或目前無法安全刪除的字體會保留。

解除安裝時，Maintenance 會先停止字庫及登入維護程序，並使用桌面登入帳戶的 `DataDirectory` 定位可選的資料清理。資料路徑或上層含有 junction 等重新解析點時會保留該資料路徑。指定同層項目若是連結，只移除連結。Maintenance 亦會移除專屬 COM、TSF 登錄、鍵盤項目、登入啟動及事件通道。個別錯誤會寫入卸載紀錄。

## 驗證

~~~powershell
cargo test --locked --offline --all-targets -- --test-threads=1
cargo test --locked --offline --target i686-pc-windows-msvc --all-targets -- --test-threads=1
cargo clippy --locked --offline --all-targets -- -D warnings
cargo clippy --locked --offline --target i686-pc-windows-msvc --all-targets -- -D warnings
python -B -m unittest discover -s tests -p 'test_*.py'
pwsh -NoProfile -File .\tests\lol_readonly_trace_test.ps1
pwsh -NoProfile -File .\tests\tsf_xaml_test.ps1 -FixtureOnly
pwsh -NoProfile -File .\tests\tsf_x86_test.ps1 -FixtureOnly
~~~

從開發產物使用隔離字庫測試上屏、滑鼠及 TSF 自繪候選。

~~~powershell
. .\scripts\release-info.ps1
$release = Get-ImeRelease
python -B .\tests\tsf_real_store_test.py $release.Dll
python -B .\tests\tsf_privacy_test.py $release.Dll
python -B .\tests\tsf_scope_test.py $release.Dll
python -B .\tests\tsf_mouse_test.py $release.Dll
python -B .\tests\tsf_uiless_activation_test.py $release.Dll
~~~

如需用指定合成長文測試 XAML 上屏，可傳入 UTF-8 文字檔，例如 `pwsh -NoProfile -File .\tests\tsf_xaml_test.ps1 -FixtureOnly -LongText .\work\sample.txt`。

AppContainer 驗證使用 `integration-fixtures` 組建。此測試功能產生合成剪貼簿和專用接口，僅供隔離測試。

~~~powershell
cargo build --release --offline --features integration-fixtures --target-dir work/build/integration-fixtures
python -B .\tests\appcontainer_test.py
~~~

另可加 `--registered-dll` 核對目前 Windows 登記的相同版本。32 位元 LPAC 可用 x86 DLL、x64 Broker 及對應的 x86 Python 進行。正式安裝回歸涵蓋預設與自訂資料根目錄、Broker 執行中的覆蓋安裝、既有使用者資料及解除安裝。

## 倉頡、速成及粵拼智能組句

倉頡、速成與粵拼共用 `src/smart/` 的詞格搜尋及評分，組句詞庫從 `<DataDirectory>/dictionaries/jyut6ping3.words.dict.csv.json` 讀取。Broker 在背景載入詞庫及 `bin/hk-candidate.bin`，開發版模型位於 `assets/models/hk-candidate.bin`。模型缺失或損壞時以詞頻組句，缺少詞表則回到原有查碼。使用者的排名、單字讀音或繁轉簡詞表無法載入時，回讀安裝目錄 `templates/` 的同名範本。

三種方案的 F4 第 8 項為「智能組句」，設定各自保存，跨程序同步。倉頡預設關閉，速成及粵拼預設開啟。倉頡開啟時，五個字根以內先查原字庫，完整及預測候選皆無才試組句，超過五個字根直接嘗試組句。例如 `onfvnd` 可組「你好」。速成可用 `ofvd` 組「你好」，粵拼可用全拼 `sikfaan` 組「食飯」，或用簡拼 `ghfc`、混合拼法 `gungheifc` 組「恭喜發財」。

智能組句請求的客戶端管道時限為 50 ms，Broker 為 45 ms，預留最後 4 ms 整理及送回結果。搜尋到時限時，候選框只顯示「已達上限」，已找到的整句亦會捨棄。關閉智能組句時，倉頡超過六碼、速成超過三碼且沒有完整或預測候選，組字區直接顯示原始碼，候選框隱藏。

組字區依目前選中的整句候選，以單引號 `'` 顯示各字的碼段。手動輸入單引號會保留目前候選及選取位置，繼續輸入時按指定位置切分。按方向鍵移到要修正的整句候選，再按 `Ctrl+←／→` 進入局部選字。用空格、數字鍵或滑鼠固定片段，選取整句後一次上屏。剛固定片段時按 Backspace 可撤銷。按 Enter 會提交實際輸入的原碼，包含手動輸入的單引號。 [資料來源、授權及重建](../licenses/智能組句資料來源.md)

速成的 F4 第 9 項及筆劃第 8 項各有獨立的「候選預測」，預設關閉。開啟時，普通候選在同一匹配組別內按常用字排名及模型的前文分數排列。前文只暫存最近由 Oxide 上屏的兩個連續漢字。原生空格、標點、移動、刪除、滑鼠點擊輸入區及焦點切換會清空前文。用空格選字則記錄該次上屏的字。沒有可用前文或模型時，採用原有排序。

粵拼的候選框逐字顯示查碼或組句實際選中的讀音及聲調。簡拼及模糊音同樣顯示完整讀音。帶注音的漢字略加字距，較長的注音會縮窄至字格內。注音、候選編號與頁碼共用候選框的英文字型選擇。無配對讀音的自訂短碼及指令照常顯示原候選，所有選字操作只上屏候選文字。

使用隔離測試組建核對整句、聲調與 F4 開關。在正常負載下單獨執行有計時的宿主測試。

~~~powershell
cargo build --locked --offline --release --features integration-fixtures --target-dir work/build/smart-tests
$build = 'work/build/smart-tests/release'
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe"
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe" --appcontainer --samples 0
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe" --asset-mode no-model --samples 0
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe" --asset-mode bad-model --samples 0
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe" --asset-mode no-words --samples 0
~~~

評測將保留測試語料轉為倉頡、速成、粵拼全拼及混合拼法的固定案例，分開量度整句首選、前九項、字錯率和暖機解碼延遲。模型選擇使用 `--split dev`，最後用 `--split test` 核對。

加上 `--unseen-only` 可另行核對整段目標文字從未出現在任何訓練片段中的案例。比較兩份語料時可用 `--extra-training` 一併排除基準模型的訓練片段，並用 `--exclude-cases` 排除驗證集用過的目標全文。用 `--min-chars 13 --max-chars 20` 可量度較長片段，評測沿用解碼器的字碼長度上限。

~~~powershell
python -B scripts/train-smart-model.py --offline --prepare-only
python -B scripts/benchmark-smart-input.py work/candidate-model/expanded/corpus.jsonl work/smart-tests/cases.json --split test
$env:OXIDE_SMART_BENCHMARK = (Resolve-Path work/smart-tests/cases.json).Path
cargo test --locked --offline --release --lib benchmark_held_out_sentences -- --ignored --nocapture
~~~
