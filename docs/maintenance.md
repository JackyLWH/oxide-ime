# Oxide IME 開發及維護指南

[專案架構](#專案架構) · [建置](#建置) · [發佈](#發佈檢查清單) · [安裝](#安裝同卸載) · [字庫同模型](#字庫同模型維護) · [驗證](#驗證) · [診斷](#診斷及相容性) · [清理](#清理工作目錄)

## 專案架構

TSF DLL 喺應用程式內處理按鍵、組字同候選窗。Broker 提供字庫查詢同智能組句。Maintenance 負責登錄、登入工作階段、更新同診斷。日常操作請睇[使用手冊](guide.md)，效能數據同重現步驟見[實測報告](benchmark.md)。

| 位置 | 職責 |
| --- | --- |
| [src/engine/](../src/engine/) 及 `src/engine.rs` | 組字狀態、F4、候選及 Z／X 操作。 |
| [src/dictionary/](../src/dictionary/) 及 `src/homophone.rs` | 碼表、鍵位、字根、粵拼查詢及同音索引。 |
| [src/smart/](../src/smart/) | 智能組句、切分、詞表索引及模型。 |
| [src/tsf/](../src/tsf/) | COM 匯出、按鍵同編輯工作階段、候選及狀態介面。 |
| [src/broker/](../src/broker/) | 命名管道、查詢協議、字庫及跨宿主狀態。 |
| [src/maintenance/](../src/maintenance/) 及 [src/update/](../src/update/) | 安裝登錄、登入程序、維護視窗、公開字庫及程式更新。 |
| `src/project_files.rs`、`src/public_data.rs`、`src/win32.rs` | 路徑、共用資料格式同快取，以及 Windows API 輔助。 |
| [scripts/](../scripts/) 及 [tests/](../tests/) | 建置、診斷及隔離宿主。開發版安裝或覆蓋安裝用 `register.ps1`，解除登錄用 `unregister.ps1`。 |
| [tests/corpus/](../tests/corpus/) | 粵語測試語料同書面語測試語料。每組包括原文、讀音同編碼、核對資料，跟 Git 一齊管理。 |
| [scripts/dictionaries/](../scripts/dictionaries/) | 公開字庫生成、來源核對同更新通知。 |
| [scripts/smart/](../scripts/smart/) | 訓練語料整理同候選打分模型訓練。 |
| [scripts/eval/](../scripts/eval/) | 評測案例、量度、報告同資料包。 |
| [assets/](../assets/) 及 [data/](../data/) | 安裝範本、模型、操作圖及開發資料。 |
| `outputs/`、`work/`、`backups/` | 發行產物、建置快取同過程紀錄、必要備份。重建來源見下方清單。 |

## 建置

工具鏈由 [rust-toolchain.toml](../rust-toolchain.toml) 鎖定，喺專案根目錄用 rustup 執行 Cargo 會選用指定版本。要先裝好 Rust MSVC 嘅 `x86_64-pc-windows-msvc` 及 `i686-pc-windows-msvc` 目標、MSVC C++ 建置工具、包含 `rc.exe` 同 `mc.exe` 嘅 Windows SDK，以及 PowerShell 7。建置安裝包另需 Inno Setup 7.1 或以上，使 `ISCC.exe` 可從命令列呼叫。

~~~powershell
pwsh -NoProfile -File .\scripts\build-release.ps1 -Offline
pwsh -NoProfile -File .\scripts\build-installer.ps1 -Offline
~~~

第一條指令會建置 x64／x86 DLL、Broker 同 Maintenance。要打包可直接執行第二條，會一併建置上述元件，再產生 `outputs/OxideIme-Setup-vX.Y.exe`。發行版本及檔名由 [release-version.txt](../release-version.txt) 決定。Cargo 相依套件尚未下載時，省略 `-Offline`。`work/build/` 嘅編譯及封裝快取可重新產生。

測試用嘅 `integration-fixtures` 包含合成剪貼簿同故障注入介面，唔可以用作正式發行。

開發版嘅 `outputs/` 對應正式安裝嘅 `bin/`，開發版嘅 `data/` 對應實際用戶資料根目錄。兩者嘅字庫都可以獨立修改。打包只會讀取 `assets/templates/` 嘅公開範本，唔好將開發資料夾嘅私人詞條複製入範本或提交到 Git。

### 發佈檢查清單

- [ ] 確認目標版本及上一個正式版本，核對 `release-version.txt`、`Cargo.toml` 同 `Cargo.lock` 嘅版本號。
- [ ] 更新 [README](../README.md) 嘅下載連結、Release 連結及舊版升級範圍；同步 [使用手冊](guide.md) 嘅版本及操作說明。
- [ ] 按改動範圍更新相關文件及操作圖；只有影響評測方法或結果嘅改動先需要重測及更新實測報告。
- [ ] 核對程式改動，執行相關[驗證](#驗證)並建置正式 x64／x86 元件及安裝包；Codex 參與嘅提交須加上 `Co-authored-by: Codex <codex@users.noreply.github.com>`。
- [ ] 將經驗證嘅提交合併至 `main`，建立對應版本嘅 Git 標籤；確認安裝包從同一修訂建置，再上傳至 [GitHub Releases](https://github.com/JackyLWH/oxide-ime/releases)。
- [ ] 核對上傳後安裝包嘅檔名、大小及 SHA-256 與本機一致；確認 Release 已公開、下載連結有效及 CI 通過。完成後清理暫存，保留正式成品。

#### Release 文案範本

由 v3.8 開始使用以下範本，標題使用 `Oxide IME vX.Y`。按實際改動填寫內容及連結，保留更新內容同安裝說明。SHA-256 由 GitHub 資產顯示，無須喺文案重複列出；正式說明以 GitHub Release 為準，唔另建重複文件。

~~~markdown
## 更新內容

- 實際改動及使用上嘅分別。

## 安裝

v3.0 至 vA.B 可直接覆蓋安裝，保留字庫同設定。低於 v3.0 必須先完整卸載，會清除自訂字典及設定，請先備份。

[使用手冊](https://github.com/JackyLWH/oxide-ime/blob/vX.Y/docs/guide.md) · [實測報告](https://github.com/JackyLWH/oxide-ime/blob/vR.S/docs/benchmark.md)
~~~

其中 `vA.B` 係上一個正式版本，`vX.Y` 係本次發佈版本，`vR.S` 係最新實測報告對應嘅版本。

### 重建圖標及操作圖

原圖位於 [assets/oxide-ime.png](../assets/oxide-ime.png)。更換原圖後先執行 `pwsh -NoProfile -File scripts/build-icon.ps1` 重建 Windows 圖標，再重建使用說明。只修改操作文字時，直接修改繪圖程式同重建操作圖即可。

四張圖由 `scripts/generate-help.py` 生成，共用鍵盤同版面。需要 Python 3.9 或以上、Pillow 10 或以上同 Noto Sans CJK HK Bold。以 `--font` 指定獨立 OTF。使用標準 Noto Sans CJK Bold TTC 時預設取香港字形嘅索引 4，可用 `--font-index` 指定其他索引。[繪圖程式](../scripts/generate-help.py) · [Noto Sans CJK 官方下載說明](https://github.com/notofonts/noto-cjk/blob/main/Sans/README.md)

~~~powershell
python -B scripts/generate-help.py --font 'C:\Fonts\NotoSansCJKhk-Bold.otf' --output work/help-preview
~~~

省略 `--output` 會寫入 `assets/help/`。四張圖統一為 4800 × 3072 像素。安裝及說明視窗依下列檔名載入，倉頡／速成檔名用全形斜線。

| 頁面 | 圖片 |
| --- | --- |
| 通用操作 | [通用操作.png](../assets/help/通用操作.png) |
| 倉頡／速成 | [倉頡／速成操作.png](../assets/help/倉頡／速成操作.png) |
| 筆劃 | [筆劃操作.png](../assets/help/筆劃操作.png) |
| 粵拼 | [粵拼操作.png](../assets/help/粵拼操作.png) |

## 安裝同卸載

| 位置 | 內容 |
| --- | --- |
| `C:\Program Files\OxideIME\bin` | x64／x86 TSF DLL、Broker、Maintenance 及 `hk-candidate.bin` 模型。 |
| `C:\Program Files\OxideIME\templates` | 經安裝程式核對清單及雜湊嘅完整字庫範本。 |
| `C:\Program Files\OxideIME\licenses` | 專案 MIT 授權及隨附嘅第三方授權。 |
| `%LOCALAPPDATA%\OxideIME` | 預設用戶資料根目錄，包含 `assets/`、`dictionaries/`、`setting/` 及 `.initialized`。 |

自訂資料路徑記喺 `HKCU\Software\OxideIME\DataDirectory`。一般權限嘅 Maintenance 執行初始化並複製範本。安裝或覆蓋安裝會更新用戶 `assets/` 嘅四張操作圖及圖標。已存在嘅字庫及設定會保留，唔會補回用戶自行刪除嘅字庫。完整重置字庫會取代 `dictionaries/` 並重建 SHA-256 更新基準。

安裝時由 Maintenance 執行 x64 同 x86 嘅 `regsvr32.exe` 登錄 DLL，並以 `wevtutil.exe` 管理事件資訊清單。登入維護程序會啟動及監察 Broker。Broker 通訊時會核對對方嘅 Windows 工作階段同執行檔位置。

打包時會逐行核對[公開自訂字庫](../assets/templates/custom.dict.yaml)，只啟用四個[候選指令](guide.md#日期時間同剪貼簿候選)，全域快捷鍵範例維持註釋狀態，避免夾帶私人詞條。

安裝程式會登記香港同台灣繁體中文嘅 TSF 設定檔，再將所選設定檔加入目前帳戶嘅鍵盤清單。指定香港時會補上所需語言並確認 `0C04` 項目。自動安裝可傳入 `/INPUTLANGUAGE=hk` 或 `/INPUTLANGUAGE=tw`。可用 `tests/tsf_profile_registration_test.ps1 -Language hk` 核對登記，台灣使用 `-Language tw`。

安裝程式結束碼 `10` 表示未完成檔案核對或登錄，`11` 表示用戶資料初始化延後至登入時重試，`12` 表示未能啟用所選 Windows 鍵盤項目。

選裝 Noto Color Emoji 時，Maintenance 會核對候選框所用嘅 Direct2D 能力。支援 COLRv1 會選向量版，其餘使用 Windows 相容點陣版。候選框亦可使用 Windows 嘅 Segoe UI Emoji。選用字型會先核對 SHA-256，有同名字型時略過，靜默安裝略過字型下載。[字型授權與來源](../licenses/公用資料及字型授權.md)

卸載會停止背景程序，清理專用 COM、TSF、登入啟動、鍵盤及事件登錄。可選擇清理實際資料目錄內嘅 Oxide IME 管理項目。字型卸載依安裝紀錄核對原檔及登錄，保留來源不明、曾被替換或由其他登錄共用嘅字型。如需採證，可先用「中／英」右鍵選單嘅「匯出日誌…」儲存事件。[日誌及問題排查](#診斷及相容性)

### 安裝版本判斷

全新安裝、同版覆蓋同 v3.0 或以上嘅升級都用一般安裝流程。低於 v3.0 嘅版本要先[備份資料](guide.md#升級前備份)。用戶明確撳「是」後，安裝程式先會清理實際資料目錄內嘅管理項目，執行舊版卸載程式，並核對退出碼、登錄同殘留檔案。無法證明由 Oxide 代裝嘅字體會保留。清理失敗會停止安裝，已刪除嘅資料唔會自動復原。

## 字庫同模型維護

### 字庫成品及更新

[字庫工作流程](#字庫生成同電郵通知)每星期檢查公開來源，用啟用 `dictionary-build` 嘅 Maintenance 生成公用字庫。固定嘅國教院 CSV 以及同文堂規則放喺 `assets/dictionary-build/`。打包前會核對 Git 修訂、十二份範本嘅名稱同 SHA-256。安裝同完整重置都直接使用安裝包內嘅範本。選裝字體先需要額外下載。

用戶端預設每 30 日檢查，亦可從右鍵選單手動更新。Maintenance 先按 `.initialized` 核對用戶檔案。如有任何成員經用戶更改或刪除，會保留成組原檔。更新器會鎖定 `main` 嘅一個提交，從同一提交下載清單同需要更新嘅成品。雜湊完全相同嘅組別會略過下載。其餘組別須整組通過大小、SHA-256 同格式驗證，寫入前再核對基準。系統會喺提交基準前重新核對整組內容，寫入中斷可由交易紀錄復原。自訂字典、模糊音規則、簡轉繁私人規則同單字表都唔屬於下載項目。

常用字排名採用粵典 65% 同國教院 112 年語料 35%。兩份來源各自以 Unicode 17.0 NFC 歸一化，排除低於 0.0002% 嘅字，再各自重新正規化及加權，同分按 Unicode 碼位排序。[排名來源與雜湊](../licenses/common-ranking-manifest.json)

如需重新擷取固定語料，按[來源清單](../licenses/common-ranking-manifest.json)嘅 workbook 網址取得國教院附錄 1，核對 SHA-256。如網站限制下載，可直接用專案隨附嘅 [CSV](../assets/dictionary-build/naer-112-charcount.csv) 重建排名。如要由原始試算表擷取，就用 `python scripts/extract-naer-112-charcount.py work/naer-112.xlsx work/naer-112-charcount.csv` 讀取「112年語料字頻表」。核對後只更新 `assets/dictionary-build/naer-112-charcount.csv`，由工作流程重建排名。

### 倉頡、速成及粵拼智能組句

三種方案共用 `src/smart/` 嘅詞格搜尋及模型評分，分別保存 F4 第 8 項嘅「智能組句」。倉頡預設關閉，速成及粵拼預設開啟。倉頡開啟後，兩至五碼且未手動切分時先查普通候選。如果冇完整或預測候選、輸入滿六碼，或者已手動切分，就會嘗試整句搜尋。

組句詞庫喺用戶資料目錄嘅 `dictionaries/jyut6ping3.words.dict.csv.json`。模型位於安裝目錄 `bin/hk-candidate.bin`，開發版位於 `assets/models/hk-candidate.bin`。模型載入唔到時以詞頻評分，缺少詞表時保留普通查碼。用戶嘅常用字、粵拼單字或繁轉簡表載入唔到時會讀同名範本。

粵拼整句搜尋用詞庫路徑實際配對嘅帶調讀音評分。單字嘅預設同常用讀音成本係 0，罕見係 1，棄用係 2。索引嘅詞號同成本共用一個 32 位元欄位。搜尋時先扣成本，去重後喺完整詞條、組合、補全各組內按 `ln(組內原名次) + 路徑讀音成本總和` 由低至高穩定排序。整詞已有讀音就唔逐字扣分。倉頡同速成唔使用粵拼讀音評分。

客戶端整句請求時限為 50 ms。Broker 最多處理 45 ms，預留最後 4 ms 整理及回傳。組句搜尋逾時會顯示「已達上限」。關閉智能組句時，倉頡超過六碼或速成超過三碼，而且冇完整或預測候選，組字區會顯示原碼並隱藏候選框。

[候選預測](guide.md#預測同分段組句)用最近上屏嘅一至兩個連續漢字，喺原有匹配組別內調整排序。分段組句會先接上已確認文字，再取最後兩字。原生空格、標點、移動游標、刪除、點擊輸入區或轉換焦點都會清空前文。[模型來源、授權同重建](../licenses/智能組句資料來源.md)

### 字庫生成同電郵通知

[Oxide IME 字庫工作流程](../.github/workflows/dictionaries.yml) 喺每週日 UTC 21:17（香港及台北時間週一 05:17）排程檢查，使用 GitHub 託管嘅標準 Windows runner。亦可喺 GitHub Actions 選擇「Oxide IME 字庫」及「Run workflow」，指定 `main` 後手動執行。兩種方式都會先核對來源及範本。冇變動就略過編譯、生成同發佈，有待寄通知仍會重試。調整生成器門檻等邏輯後，可喺手動執行時啟用 `force` 強制重建。

#### 來源同發佈

[檢查腳本](../scripts/dictionaries/dictionaries.py) 按 GitHub 專案固定修訂再下載所需檔案，統一換行後比對 SHA-256。倉頡以 `cj3.txt` 最後一次更改為準，同一專案嘅其他檔案共用同一修訂。建置資料位於 [assets/dictionary-build](../assets/dictionary-build/)，包括倉頡候選修正、固定嘅國教院字頻 CSV 及三份簡轉繁規則。呢啲檔案亦會一併核對。

[來源紀錄](../scripts/dictionaries/state.json) 嘅 `sources` 記錄 GitHub 原檔嘅下載網址同修訂，粵典冇 Git 修訂就用內容雜湊識別。固定材料記喺 `materials`，十二份成品記喺 `templates`。下載檔案統一 LF 後先計位元組數同 SHA-256。原始文字碼表按有效資料行、CSV 按標題後嘅資料列、JSON 按最外層項目、模糊音按啟用規則計數。粵拼成品另列 `readings`，同一詞嘅多個讀音分開計。上游內容冇變就保留上次生成時嘅修訂。

| 組別 | 來源 | 更新嘅範本 |
| --- | --- | --- |
| 倉頡 | [Cangjie3-Plus](https://github.com/Arthurmcarthur/Cangjie3-Plus) | `cangjie3.dict.yaml` |
| 筆劃 | [Rime Stroke](https://github.com/rime/rime-stroke) | `stroke.dict.yaml` |
| 粵拼 | [CanCLID](https://github.com/CanCLID/rime-cantonese-upstream)、[Rime Cantonese](https://github.com/rime/rime-cantonese) | `jyut6ping3.chars.dict.csv.json`、`jyut6ping3.words.dict.csv.json` |
| 繁轉簡 | [OpenCC](https://github.com/BYVoid/OpenCC) | `t2s/TSCharacters.txt`、`t2s/TSPhrases.txt` |
| 簡轉繁 | OpenCC 嘅 `STPhrases.txt`、同文堂規則 | `s2t/s2t-phrase.min.json` |
| 常用字及字頻 | [粵典字頻](https://words.hk/faiman/analysis/charcount.json) 65%、國教院 112 年語料 35% | `common-rank.txt` |

有變動時，工作流程以 `dictionary-build` 功能編譯 Maintenance，喺暫存目錄重建及驗證所有組別。只有表內八個檔案可由生成器更新。[成品清單](../assets/dictionary-build/manifest.json) 記錄 `assets/templates` 內十二份範本各自嘅 SHA-256。來源、工具或驗證失敗會中止發佈。

工作流程使用 `GITHUB_TOKEN` 嘅 `contents: write` 權限直接提交到 `main`。分支規則須允許此提交。冇另設發佈分支、標籤或 Release。Maintenance 按同一修訂讀取成品清單及所選組別嘅成品。

倉頡生成後會套用[本地候選規則](../assets/dictionary-build/cangjie3-overrides.json)，只刪除指定字碼組合，並將指定候選插喺現有候選之前。規則納入輸入雜湊；如上游變更導致插入位置無法唯一識別，流程會中止發佈。

#### 通知設定

如公開專案連續 60 日冇活動，GitHub 可能停用排程。喺 **Actions → Oxide IME 字庫** 撳 **Enable workflow** 重新啟用，再撳 **Run workflow** 選擇 `main` 即可即時檢查。[GitHub 排程停用及重開說明](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/disable-and-enable-workflows)

請喺 GitHub 個人 **Settings → Notifications → Actions** 啟用電郵並選擇只收失敗通知。排程通知會送畀最後修改排程嘅帳戶。正常更新唔另寄成功信。手動測試失敗只驗證手動執行通知，排程通知要以實際 `schedule` 事件核對。

喺儲存庫嘅 **Settings → Secrets and variables → Actions** 新增六個 repository secrets。只有寄信步驟會讀取它們。

| 名稱 | 內容 |
| --- | --- |
| `SMTP_HOST` | 郵件伺服器主機名稱 |
| `SMTP_PORT` | `465` 使用 TLS，`587` 使用 STARTTLS |
| `SMTP_USERNAME`、`SMTP_PASSWORD` | SMTP 登入帳號及密碼 |
| `SMTP_FROM`、`SMTP_TO` | 寄件及收件電郵地址 |

簡轉繁規則已指定嘅詞組優先採用指定用字，唔會觸發郵件。其餘有兩個或以上候選嘅詞組會採用上游第一個候選，再套用香港用字規則。通知會按上游次序列出所有候選及實際採用嘅結果。如要改用指定用字，可喺 `STPhrasesMultiOverrideHK.json` 設定。

[choices.json](../scripts/dictionaries/choices.json) 保存當前自動選詞，[state.json](../scripts/dictionaries/state.json) 保存輸入雜湊同已通知紀錄。每個原文、候選次序同選詞結果嘅組合只計一次。每批新組合合併成一封摘要。冇新組合同待重試郵件就唔會寄信，亦唔會開 Issue。

成品提交成功後才寄信。SMTP 失敗會令作業失敗並保留待寄紀錄，下次執行即使唔使重建亦會重試。SMTP 接收郵件後，工作流程會另行提交已通知紀錄。若郵件已獲接收而紀錄提交失敗，重試可能重複寄信，請先核對收件匣及該次作業日誌。

## 驗證

[效能量度同準確率評測](benchmark.md#重跑)獨立執行。以下測試用嚟核對程式功能同相容性。

### Rust、Python 同 Windows TSF

[程式驗證](../.github/workflows/code.yml) 喺 main 收到推送或有人提交 PR 時，喺 Windows 建置 x64／x86 Release，執行 Rust、Python 3.11 或以上同隔離 TSF 測試。會執行 rustfmt、兩種架構嘅 Clippy 同 RustSec 依賴檢查。純文件改動會略過。更新 Cargo.lock 時要一併核對 `licenses/Rust/` 嘅版本目錄同授權原文。字庫排程由獨立工作流程負責。

~~~powershell
cargo fmt --all -- --check
# 須另裝 cargo-audit 0.23.0，並連線更新 RustSec 公告
cargo audit --file Cargo.lock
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

託管 runner 用 `tsf_mouse_test.py` 直接載入 DLL，唔需要安裝輸入法。`tsf_real_store_test.py`、`tsf_scope_test.py` 同 `tsf_uiless_activation_test.py` 要喺已登錄香港或台灣 Oxide 設定檔嘅 Windows 測試機執行。建置發行 DLL 後，可喺隔離資料下核對選字、滑鼠點擊、長文提交、密碼欄同 TSF 候選介面。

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

XAML 測試可加 `-LongText .\work\sample.txt`，使用指定嘅 UTF-8 合成長文。

### 候選窗繪製同引擎效能

~~~powershell
cargo test --release --locked --offline --lib benchmark_candidate_paint -- --ignored --nocapture
cargo test --release --locked --offline --lib benchmark_resident_tables -- --ignored --nocapture
~~~

第一項分別繪製兩項同九項粵拼候選，各預熱一次，再量度 100 次分層繪製，輸出排序後第 50 同第 95 筆（納秒）同像素雜湊。比較時用同一部機、字型、DPI 同 Rust 工具鏈。第二項量度四種方案查字、組句、長候選列表同記憶體。完整評測指令見[實測報告](benchmark.md#重跑)。

### 快捷鍵回歸測試

Maintenance 登入程序會監察實際資料目錄內嘅 `dictionaries/custom.dict.yaml`。設定名為 `__oxide_send_input_clipboard_raw__`，[設定範例](guide.md#全域輸入剪貼簿原文)列出接受嘅組合。設定行唔會進入候選字索引。每隔約 125 ms 檢查詞庫有冇改動。啟用後，每隔約 10 ms 用 `GetAsyncKeyState` 查詢已設定嘅主鍵，只喺主鍵由鬆開變成撳低時核對修飾鍵。換鍵時如果新主鍵已經撳住，要鬆開再撳先會觸發。輪詢唔會佔用快捷鍵，亦無法偵測按鍵衝突。兩次取樣之間嘅極短按放可能會錯過。格式錯誤時保留本次登入期間上一個有效設定。

喺互動桌面執行 `python -X utf8 -B tests/clipboard_hotkey_test.py`。測試會建置 `integration-fixtures` 版本，喺隔離目錄啟動 Maintenance 同原生 EDIT 測試框。測試期間請勿切換視窗，並預留 **Alt+V**、**Ctrl+9** 同 **Ctrl+Alt+8**。佢會檢查換鍵、錯誤設定、停用、原文、長按同鬆開再撳，唔會讀寫實際剪貼簿。

### TSF DLL panic 隔離

發行版必須使用 `panic = "unwind"`。每個 COM 或 Win32 回呼都要喺返回 Windows 前攔截 panic。涉及組字嘅入口要經過文字服務嘅回呼保護，令同步重入嘅外層操作一併失效。持有寫鎖時只清理仍屬於本次組字嘅範圍。宿主已接收文字或寫入結果未明時，清理只結束組字，避免改寫或重送。

以下測試用 `integration-fixtures` 建立有故障注入功能嘅 Release DLL，逐項喺獨立 Windows TSF 宿主執行。請使用與 DLL 位元相同嘅 Python。以下假設 `python` 為 x64，`py -3-32` 為 x86。如未有 Python Launcher，可改用對應嘅 Python 執行檔完整路徑。正式組建會排除故障注入入口。

~~~powershell
cargo build --release --locked --offline --lib --features integration-fixtures --target x86_64-pc-windows-msvc
python -X utf8 -B tests/tsf_panic_test.py work/build/cargo/x86_64-pc-windows-msvc/release/oxide_ime.dll
cargo build --release --locked --offline --lib --features integration-fixtures --target i686-pc-windows-msvc
py -3-32 -X utf8 -B tests/tsf_panic_test.py work/build/cargo/i686-pc-windows-msvc/release/oxide_ime.dll
~~~

故障案例會輸出合成 panic 訊息。測試會核對文件內容、候選關閉、同一宿主下一次上屏及 COM 物件釋放。正式使用時，事件日誌嘅 `tsf_panic` 只記錄回呼名稱，方便定位發生問題嘅入口。

### AppContainer 同組句

Broker 用首條命名管道接收查詢，交出連線前會先建立下一條管道，持續保留管道名稱。連續請求重用一條工作執行緒，並行請求可獨立處理。

- 整體上限 8 條連線，每個 PID 最多 4 條，請求標頭限時 750 ms。
- 每次連線都核對帳戶同工作階段。修改共用模式時，另核對同一程式目錄嘅 Oxide TSF DLL 有冇載入客戶端。無法核對就拒絕寫入。檢查以程序為單位，同一宿主內嘅呼叫者共用身分。

`integration-fixtures` 組建提供合成剪貼簿及隔離測試介面。發行安裝包使用預設組建。

~~~powershell
cargo build --locked --offline --release --features integration-fixtures --target-dir work/build/integration-fixtures
python -B tests/appcontainer_test.py
python -B tests/appcontainer_test.py --lpac
$build = 'work/build/integration-fixtures/release'
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe"
python -B tests/tsf_smart_test.py "$build/oxide_ime.dll" "$build/oxide-ime-broker.exe" --appcontainer --samples 0
~~~

`tsf_smart_test.py` 支援 `--asset-mode no-model`、`bad-model` 及 `no-words`，用來核對資源缺失或損壞時嘅退回行為。跑逾時相關測試時盡量讓系統維持正常負載。指定第一聲嘅長句檢查首選，無調長句檢查正確答案有冇入候選。整體準確率及量度方法見[實測報告](benchmark.md)。

### 安裝同升級測試

`python -X utf8 -B tests/installer_upgrade_test.py -v` 會喺隔離目錄編譯同執行 Inno 測試包，檢查同意、拒絕、取消、卸載失敗、殘留、全新安裝及覆蓋安裝。登錄、確認回覆同維護程序由測試替身提供，舊版卸載程式、模型同範本解壓使用真正嘅 Inno 引擎。測試結束會移除臨時安裝副本，各案例嘅 `setup.log` 同 `trace` 會保留喺 `work/install3/logs/`。

### 字庫生成驗證

喺 Windows 專案根目錄執行。以下指令按 [state.json](../scripts/dictionaries/state.json) 指定嘅修訂及雜湊重建字庫，核對十二份範本、打包清單、來源同選詞紀錄。驗證只寫入暫存目錄。

~~~powershell
python -X utf8 -B tests/test_dictionary_workflow.py -v
cargo build --release --locked --features dictionary-build --bin oxide-ime-maintenance
python -X utf8 -B scripts/dictionaries/dictionaries.py verify
~~~

`verify` 優先讀取 `work/ci-generation/inputs/` 嘅同名快照，缺少時按來源網址下載。粵典字頻會更新，若線上版本已變，須將符合紀錄嘅 `charcount.json` 放入該目錄。備齊九份上游檔案後可離線驗證。

要更新至上游最新版本，依次執行以下指令。先完成上面嘅生成器建置，確認 `check` 成功先執行 `generate`。

~~~powershell
python -X utf8 -B scripts/dictionaries/dictionaries.py check
python -X utf8 -B scripts/dictionaries/dictionaries.py generate
~~~

`check` 下載最新來源到 `work/ci-generation/inputs/`。`generate` 使用同一批輸入，更新 `assets/templates/`、`data/dictionaries/`、`data/.initialized` 同相關清單。開發副本如同舊基準及新成品都唔一致，流程會停止，避免覆寫私人修改。

本機診斷用嘅 `failure-test` 會改壞暫存副本以驗證生成器拒絕錯誤來源，預期以失敗結束。`smtp-test` 會按環境變數嘅 SMTP 設定寄出測試電郵。

## 診斷及相容性

[匯出日誌](#匯出日誌並記錄重現步驟) · [常見問題](#常見相容性) · [開發診斷](#開發環境診斷指令) · [LoL](#lol-同場對照)

### 匯出日誌並記錄重現步驟

1. 喺出問題嘅程式撳 **Win+Space**，確認已揀 Oxide IME。記低「中／英」狀態、輸入方案同相關 F4 選項。
2. 用暫存文件同測試文字重現問題，記低時間、時區、Windows 同程式版本、輸入欄類型同最短重現步驟。分開檢查組字、候選顯示、上屏同游標位置。如方便，喺記事本重複相同步驟做對照。
3. 喺工作列「中／英」圖示撳右鍵，揀「匯出日誌…」。預設儲存位置係「下載」，亦可自選位置。匯出範圍係最近七日可讀取嘅事件，最多一萬筆。請先匯出，再重啟輸入法或清空日誌。提交 `OxideIme-*.jsonl` 時附上重現步驟，並註明重啟後有冇改善。

JSONL 每行一筆，最新事件排先。每筆記錄包括 UTC 時間、Oxide 版本、宿主程式檔名、程序同執行緒識別碼、事件名稱同數值。文字相關欄位只記錄長度、換行數、範圍讀回結果等數值。

### 常見相容性

#### 密碼、PIN 與無痕視窗

Oxide 將明確標記為密碼或 PIN 嘅欄位交給應用程式處理，並略過該次按鍵診斷。Chromium 嘅密碼欄用 `IS_PRIVATE` 同停用 TSF 鍵盤嘅訊號一併辨認。只帶 `IS_PRIVATE` 嘅普通無痕欄位仍可組字。如未能取得或辨認輸入範圍，沿用一般組字行為。 [Microsoft TSF 鍵盤標記](https://learn.microsoft.com/en-us/windows/win32/tsf/predefined-compartments) · [Chromium TSF Bridge](https://chromium.googlesource.com/chromium/src/+/HEAD/ui/base/ime/win/tsf_bridge.cc)

#### Notepad++ 啟動時短暫顯示「繁體／US」

當 Windows 同時有香港 Oxide 同「繁體中文（香港特別行政區）／US」，重新開啟 Notepad++ 時，右下角可能短暫顯示「繁體／US」，再顯示返 Oxide。「繁體／US」係獨立鍵盤配置，唔係 Oxide 嘅中英模式。

#### Notepad++ 複製後首鍵直接上屏

遇到複製後首鍵直接上屏，可先採證，再開關觸控鍵盤做一次對照。 [Microsoft Windows 支援說明](https://jpwinsup.github.io/blog/2025/07/15/UserInterfaceAndApps/LanguageSupport_IME/first_key_finalized_after_copy/)

喺 Notepad++ 暫存分頁選取合成文字 `OXIDE-TEST`，切到 Oxide 倉頡中文模式。從專案根目錄執行下列命令。 [Notepad++ 採證腳本](../scripts/diagnostics/OxideIme-Npp-CopyTrace.ps1)

```powershell
.\scripts\diagnostics\OxideIme-Npp-CopyTrace.ps1 -Seconds 45 -OutputDirectory .\work\diagnostics
```

顯示「採證開始」後切返 Notepad++。對選取嘅文字撳 `Ctrl+C`，照平常速度撳一次 `f` 並觀察結果，再喺複製後五秒內撳第二次 `f`。採證結束後依提示輸入結果，保留 `OxideIme-Npp-CopyTrace-*.jsonl`。用 `copy_shortcut`、`first_probe`、`second_probe` 對照 `npp_test_key_down`、`npp_key_down` 及 `edit/preedit`。外部操作標記來自取樣。若 `key_event_status` 為 `absent_or_unsupported`，仍須參考操作者嘅觀察與通道狀態，才能判讀有否收到 TSF 回呼。

#### 全域剪貼簿快捷鍵

先確認使用緊嘅版本，再喺記事本用合成文字測試。候選指令 `zv`／`zc` 由輸入框所屬程式讀取剪貼簿，全域快捷鍵由 Maintenance 讀取。兩者可以分開排查。

1. 跟[設定步驟](guide.md#全域輸入剪貼簿原文)確認實際資料目錄、行首註解及 Tab 分隔。格式錯誤會保留上一次有效嘅組合。
2. 請先撳住修飾鍵，再撳主鍵。換鍵時已撳住嘅主鍵要先鬆開。撳放太快可能會喺兩次取樣之間錯過。
3. 如果應用程式亦有反應，請換另一組快捷鍵。輪詢唔會阻止應用程式收到原有按鍵。只有單一程式收唔到文字時，請記低有冇以系統管理員身分執行，以及焦點有冇改變。

#### Notepad++ 長文與剪貼簿候選

同一次組字首次產生剪貼簿候選時會讀取並轉換文字，後續字碼沿用同份快照。`command/clipboard` 嘅 `read_ms` 與 `conversion_ms` 可區分讀取及轉換耗時。兩者合計達 250 毫秒時亦會寫入操作通道。

受限宿主讀唔到剪貼簿時，查 `command/clipboard_unavailable`。只有宿主讀到文字後先會交畀 Broker。ConvertClipboard 旗標 0 代表簡轉繁，2 代表繁轉簡，兩者共用大小、並行用量同逾時限制。簡體模式下如 Broker 失敗，原文候選會退回本機轉換。

Notepad++ 條件相符嘅 Scintilla 編輯區可批量寫入至少 1,024 個 UTF-8 位元組嘅剪貼簿或自訂字庫候選。條件包括 UTF-8、視窗式 IME、可寫入及單一一般選取範圍。Oxide 結束組字後使用 `SCI_REPLACESEL`，其他情況沿用 TSF。重現延遲時記下自動換行、IME 模式同選區，查 `edit/scintilla_replace` 嘅 `elapsed_ms` 與 `expected_length`。 [Scintilla 取代選取範圍](https://scintilla.org/ScintillaDoc.html#SCI_REPLACESEL)

#### Chromium 與 ProseMirror 嘅多行候選

以同一段含換行同行尾句號嘅合成文字，喺一般多行文字欄同發生問題嘅富文字編輯區分別插入同取代選區。檢查原文、標點、換行、後方文字及游標，再用事件對照 TSF 寫入結果。Oxide 會先結束字根組字，適用時以 `InsertTextAtSelection` 加 `TF_IAS_NO_DEFAULT_COMPOSITION` 一次提交原文。 [Microsoft TSF 插入旗標](https://learn.microsoft.com/en-us/windows/win32/tsf/tf-ias--constants) · [Chromium TSF 文字儲存](https://chromium.googlesource.com/chromium/src/+/HEAD/ui/base/ime/win/tsf_text_store.cc)

部分 ProseMirror 編輯區可能把游標留喺預期末端之前，請分開記錄文字同游標結果。 [Chromium 插入點計算](https://chromium.googlesource.com/chromium/src/+/cad6126a9d04a7cab94a776d74721933f36cf01e/third_party/blink/renderer/core/editing/ime/input_method_controller.cc#897) · [ProseMirror DOM 變更處理](https://github.com/ProseMirror/prosemirror-view/blob/master/src/domchange.ts)

#### 首個候選窗位置同 Excel 工作表

組字起點可靠就即時顯示，否則最多等 60 ms。顯示後按版面通知更新。焦點子視窗完全喺根視窗外時，以根視窗範圍核對座標，保留多螢幕負座標。系統插入點同 IMM 組字位置都不可用時，以根視窗中心作後備。代理視窗如只試探退格，服務會喺訊息佇列核對焦點同組字後處理。正常收到按鍵回呼就取消後備事件。

如工作管理員搜尋欄嘅候選框錯位，請先記錄 Windows 版本同顯示比例。部分 XAML 焦點視窗嘅寬度或高度係零。遇到呢種情況，Oxide 會用同一視窗樹嘅根視窗核對座標。可用 `--regression zero-size-focus` [重跑定位測試](#驗證)。

先記低第一個字碼嘅位置、候選框第一次出現喺邊度，以及連續輸入時有冇移動。位置未確定時，查看 `layout/initial_wait`，再用 `layout/initial_position` 嘅 `timed_out` 同 `elapsed_ms` 分辨係收到版面通知，定係等到計時器到期。隔離測試用 `--regression initial-layout`。

初次組字時，Excel 可能先回傳公式列嘅座標。若初次候選嘅座標仍在工作表上方，Oxide 會短暫等候儲存格佈局通知，逾時則沿用可用嘅定位資訊。重現時請區分直接喺儲存格輸入與喺公式列編輯，並記錄候選首次出現嘅位置。`initial_wait` 事件嘅 `worksheet=1` 表示有工作表上緣座標。隔離宿主嘅 `--regression worksheet-anchor` 案例覆蓋儲存格通知、取消及逾時回退。 [工作表定位測試](../tests/tsf_mouse_test.py)

#### 組字請求與字庫服務重啟

- 同步組字請求未取得文字編輯權限時，檢查有冇 `E_UNEXPECTED`（`0x8000FFFF`）。對符合條件嘅未執行編輯，Oxide 會排程非同步重試。用同一 `edit_id` 比對 `edit/preedit` 嘅 `callback_ran`、`async` 及 `edit/edit_retry_complete`。若原要求延遲回呼，或用戶已離開原輸入欄，過時嘅編輯會被捨棄。 [Microsoft TSF 編輯工作階段](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfcontext-requesteditsession)
- **中／英 → 重新啟動輸入法** 會先重啟字庫服務，確認新程序回應後再停用、釋放與重新啟用 TSF。以時間核對 `broker/stop_requested`、`broker_pipe/win32_error`、`maintenance/broker_restarted` 及 `profile/restart_deactivate`、`restart_release`、`restart_activate`。 [Microsoft Windows 命名管道](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew)

### 開發環境診斷指令

從專案根目錄開啟 PowerShell。`diagnostics.ps1` 先找同版本嘅開發維護程式，再查正式安裝位置。`-Hours` 預設 24，可填 1 至 720。`-Limit` 預設 250，可填 1 至 10000。 [診斷腳本](../scripts/diagnostics.ps1)

```powershell
.\scripts\diagnostics.ps1 -Hours 2 -Limit 300
.\scripts\diagnostics.ps1 -Hours 1 -Limit 1000 |
    ConvertFrom-Json | Where-Object { $_.component -eq 'edit' } | Format-List
```

正式安裝及開發註冊均會登錄下列通道。喺 Windows 事件檢視器嘅「應用程式及服務記錄」可查看。兩個通道預設開啟，各循環保留最多 4 MiB。 [事件清單](../assets/oxide-ime-events.man)

| 通道 | 內容 |
| --- | --- |
| `OxideIme/Operational` | COM 登錄、TSF 啟用、模式變更、字庫服務、資料更新及主要錯誤。 |
| `OxideIme/Diagnostic` | 焦點、編輯工作階段、寫入同讀回、候選介面、字庫請求及其他細節。 |

- 對照同一 `pid`、`tid` 同 `details.edit_id` 嘅 `set_text`、`insert_at_selection`、`readback` 與編輯工作階段。`request_hr` 是 TSF 請求結果，`session_hr` 是工作階段結果，兩欄以無號數值表示。`exact=1` 表示當時讀回嘅 TSF 範圍與送入嘅 UTF-16 相同。宿主其後仍可能更新自己嘅文件模型。 [Microsoft TSF 編輯工作階段](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfcontext-requesteditsession)
- 字庫或更新問題可將事件時間同資料目錄嘅 `setting/last-update.txt` 比對。AppContainer 若缺少宿主事件，可查看字庫服務 `broker/request` 嘅 `client_pid`。如 LPAC 登錄事件供應者時出現 Windows 錯誤 5，請一併記低。
- 工作列「中／英」與實際模式唔一致時，可查 `tsf/mode_change`、`language_bar/mode_notify` 同 `language_bar/mode_refresh`。 [Microsoft TSF Compartments](https://learn.microsoft.com/en-us/windows/win32/tsf/compartments)

如要清空兩個通道，先匯出需要保留嘅記錄，再用 **中／英 → 清空 Oxide IME 日誌…**，或喺系統管理員 PowerShell 執行 `.\scripts\diagnostics.ps1 -Action Clear`。

### LoL 同場對照

先喺記事本確認 Oxide 可以組字同選字。喺對戰程序尚未啟動嘅實體機，從專案根目錄用 **64 位元系統管理員 PowerShell 主控台** 啟動唯讀追蹤。記下 LoL 版本及有無 Vanguard 提示。如測試期間手動重啟輸入法，請記低時間。 [LoL 唯讀追蹤腳本](../scripts/diagnostics/OxideIme-LoL-ReadOnly.ps1)

```powershell
.\scripts\diagnostics\OxideIme-LoL-ReadOnly.ps1 -CompareNative -Seconds 360 -OutputDirectory .\work\diagnostics
```

1. 顯示「追蹤已開始」後，喺追蹤視窗撳 `1`。進入練習模式，喺聊天欄揀 **Microsoft 倉頡**，試打並確認係咪能組字及選字。返到追蹤視窗撳 `Y` 或 `N`。
2. 喺追蹤視窗撳 `2`。返到同一場嘅聊天欄，從 Windows 輸入法選單切到 **Oxide IME**，用相同字碼試打，再標記結果。
3. 喺追蹤視窗撳 `3`。切返 **Microsoft 倉頡** 做相同測試及標記。聊天欄可用 `Esc` 關閉。最後喺追蹤視窗撳 Enter，保留 `OxideIme-LoL-Compare-*.jsonl`。

如要追蹤首次入場、手動重啟及切換，用同一命令省略 `-CompareNative`。依次喺追蹤視窗撳 `0` 標記桌面對照、`1` 標記首次入場、`2` 標記重啟前、`3` 標記切換前。每次試打後都回報 `Y` 或 `N`，並另記切換嘅輸入法。追蹤結束後保留 `OxideIme-LoL-ReadOnly-*.jsonl`。

判讀前先睇報告嘅 `etw`、`channels` 與 `game_already_running`，確認有冇遺失、通道讀取失敗或錯過首次載入。DLL 映射表示 Windows 曾映射檔案，TSF 啟用結果及實際試打須另外核對。Vanguard 私有日誌只記檔名、時間及大小。若需核對內容，可依 Riot 指引將相應時間嘅原始記錄交由官方支援。 [Microsoft ETW 映像載入事件](https://learn.microsoft.com/en-us/windows/win32/etw/image-load) · [Riot Windows 日誌位置](https://support.riotgames.com/en-us/riot/performance/network-system-and-logs-windows#vanguard-logs) · [Riot 日誌收集工具](https://support.riotgames.com/en-us/riot/performance/gathering-logs-riot-repair-tool-rrt)

**候選同狀態提示。** LoL 曾要求 TSF 由宿主繪製候選。Oxide 把候選同中英、繁簡同方案切換提示交給宿主介面。實際顯示由宿主決定，請分別回報顯示同輸入結果。 [Microsoft TSF UI-less 模式](https://learn.microsoft.com/en-us/windows/win32/tsf/uiless-mode-overview)

如已知故障時間，可從專案根目錄用系統管理員 PowerShell 執行 `.\scripts\diagnostics\OxideIme-LoL-LoaderTrace.ps1 -At $faultTime`。將 `$faultTime` 設為含時區嘅故障時間即可回查 Windows 已寫入嘅事件。`-WindowSeconds` 預設取前後各 30 秒，已知對戰程序時可加 `-GameProcessId`。輸出為 `OxideIme-LoL-Windows-*.jsonl`。記錄可能已輪替，請以 `protection_logs` 嘅讀取狀態及匹配數解讀。 [Windows 事件回查腳本](../scripts/diagnostics/OxideIme-LoL-LoaderTrace.ps1)

## 清理工作目錄

停止建置同測試程序後，可以移除 `work/build/` 同 `work/rebuild/`。後者存放訓練中間檔、Rime 隔離部署、評測套件同原始日誌。清理前請按[重跑指引](benchmark.md#重跑)收集量度數據，確認報告可由 `work/current/` 重建。以下目錄由 Git 忽略。由資料包重建報告只需 `work/current/` 嘅八份檔案。

| 路徑 | 用途 |
| --- | --- |
| `work/sources/training/` | 正式訓練語料、解析工具快照及去重所需嘅 dev／test 來源，獨立於評測語料 |
| `work/ci-generation/inputs/` | 字庫生成快照，重建指定版本時須保留相應嘅粵典字頻 |
| `work/sources/rime/` | 繁體詞級標準版八股文同官方配置。離線部署所需嘅固定版本方案檔放喺 `schemas/` |
| `work/current/` | 本次案例、Oxide 模糊音開／關同兩套 Rime 預設／九句組嘅逐例結果同量度清單 |
| `outputs/` | 安裝程式、四個正式程式元件同評測資料包 |

[完整來源、雜湊同重建指令](../licenses/智能組句資料來源.md)。
