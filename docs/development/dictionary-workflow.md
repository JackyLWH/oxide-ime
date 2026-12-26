# 字庫生成與電郵通知

[Oxide IME 字庫工作流程](../../.github/workflows/dictionaries.yml) 在每週日 UTC 21:17（香港及台北時間週一 05:17）排程檢查，使用 GitHub 託管的標準 Windows runner。也可在 GitHub Actions 選擇「Oxide IME 字庫」及「Run workflow」，指定 `main` 後手動執行。兩種方式都會先核對來源及範本。冇變動就略過編譯、生成同發佈，有待寄通知仍會重試。調整生成器門檻等邏輯後，可喺手動執行時啟用 `force` 強制重建。

## 來源和發佈

[檢查腳本](../../scripts/dictionaries/dictionaries.py) 按 GitHub 專案固定修訂再下載所需檔案，統一換行後比對 SHA-256。倉頡碼表首行的修訂只跟隨 `cj3.txt` 的最後一次更改。建置資料位於 [assets/dictionary-build](../../assets/dictionary-build/)，包括倉頡候選修正、固定的國教院字頻 CSV 及三份簡轉繁規則。這些檔案也參與比對。

| 組別 | 來源 | 更新的範本 |
| --- | --- | --- |
| 倉頡 | [Cangjie3-Plus](https://github.com/Arthurmcarthur/Cangjie3-Plus) | `cangjie3.dict.yaml` |
| 筆劃 | [Rime Stroke](https://github.com/rime/rime-stroke) | `stroke.dict.yaml` |
| 粵拼 | [CanCLID](https://github.com/CanCLID/rime-cantonese-upstream)、[Rime Cantonese](https://github.com/rime/rime-cantonese) | `jyut6ping3.chars.dict.csv.json`、`jyut6ping3.words.dict.csv.json` |
| 繁轉簡 | [OpenCC](https://github.com/BYVoid/OpenCC) | `t2s/TSCharacters.txt`、`t2s/TSPhrases.txt` |
| 簡轉繁 | OpenCC 的 `STPhrases.txt`、同文堂規則 | `s2t/s2t-phrase.min.json` |
| 常用字及字頻 | [粵典字頻](https://words.hk/faiman/analysis/charcount.json) 65%、國教院 112 年語料 35% | `common-rank.txt` |

有變動時，工作流程以 `dictionary-build` 功能編譯 Maintenance，在暫存目錄重建及驗證所有組別。只有表內八個檔案可由生成器更新。[成品清單](../../assets/dictionary-build/manifest.json) 記錄 `assets/templates` 內十二份範本各自的 SHA-256。來源、工具或驗證失敗會中止發佈。

工作流程使用 `GITHUB_TOKEN` 的 `contents: write` 權限直接提交到 `main`。分支規則須允許此提交。沒有另設發佈分支、標籤或 Release。Maintenance 按同一修訂讀取成品清單及所選組別的成品。

倉頡生成後會套用[本地候選規則](../../assets/dictionary-build/cangjie3-overrides.json)，只刪除指定字碼組合，並將指定候選插在現有候選之前。規則納入輸入雜湊；如上游變更導致插入位置無法唯一識別，流程會中止發佈。

## 通知設定

如公開倉庫連續 60 日冇活動，GitHub 可能停用排程。喺 **Actions → Oxide IME 字庫** 撳 **Enable workflow** 重新啟用，再撳 **Run workflow** 選擇 `main` 即可即時檢查。[GitHub 排程停用及重開說明](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/disable-and-enable-workflows)

請喺 GitHub 個人 **Settings → Notifications → Actions** 啟用電郵並選擇只收失敗通知。排程通知會送畀最後修改排程嘅帳戶。正常更新唔另寄成功信。手動測試失敗只驗證手動執行通知，排程通知要以實際 `schedule` 事件核對。

在倉庫的 **Settings → Secrets and variables → Actions** 新增六個 repository secrets。只有寄信步驟會讀取它們。

| 名稱 | 內容 |
| --- | --- |
| `SMTP_HOST` | 郵件伺服器主機名稱 |
| `SMTP_PORT` | `465` 使用 TLS，`587` 使用 STARTTLS |
| `SMTP_USERNAME`、`SMTP_PASSWORD` | SMTP 登入帳號及密碼 |
| `SMTP_FROM`、`SMTP_TO` | 寄件及收件電郵地址 |

簡轉繁規則已指定的詞組優先採用指定用字，不會觸發郵件。其餘有兩個或以上候選的詞組會採用上游第一個候選，再套用香港用字規則。通知會按上游次序列出所有候選及實際採用的結果。若要改用指定用字，可在 `STPhrasesMultiOverrideHK.json` 設定。

[choices.json](../../scripts/dictionaries/choices.json) 保存當前自動選詞，[state.json](../../scripts/dictionaries/state.json) 保存輸入雜湊和已通知紀錄。每個原文、候選順序與選詞結果的組合只計一次。每批新組合合併成一封摘要。沒有新組合及待重試郵件就不寄信，也不開 Issue。

成品提交成功後才寄信。SMTP 失敗會令作業失敗並保留待寄紀錄，下次執行 即使毋須重建也會重試。SMTP 接收郵件後，工作流程會另行提交已通知紀錄。若郵件已獲接收而紀錄提交失敗，重試可能重複寄信，請先核對收件匣及該次作業日誌。

## 本機驗證

GitHub Actions 只提供正常更新流程。本機命令列另外保留兩個專用診斷指令。`failure-test` 會破壞暫存副本以驗證生成器拒絕錯誤來源，預期以失敗結束。`smtp-test` 會用環境變數嘅實際 SMTP 設定寄出電郵，唔屬於下方離線單元測試。

在 Windows 專案根目錄執行以下指令。測試使用隔離目錄及模擬 SMTP。第二條只下載及核對來源，暫存資料位於 `work/ci-generation`。

~~~powershell
python -B tests/test_dictionary_workflow.py -v
python -B scripts/dictionaries/dictionaries.py check
~~~

如要驗證實際生成，可將範本、建置資料和狀態複製到新的暫存目錄。以下指令只更新副本，不提交或寄信。

~~~powershell
$copy = Join-Path 'work/ci-generation' ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path "$copy/assets", "$copy/scripts/dictionaries" -Force | Out-Null
Copy-Item -Recurse assets/templates, assets/dictionary-build -Destination "$copy/assets"
Copy-Item scripts/dictionaries/*.json -Destination "$copy/scripts/dictionaries"
cargo build --release --locked --features dictionary-build --bin oxide-ime-maintenance
python -B scripts/dictionaries/dictionaries.py generate --repo $copy
python -B scripts/dictionaries/dictionaries.py check --repo $copy
~~~

安裝及下載用嘅 `assets/templates/` 同開發用嘅 `data/dictionaries/` 各自獨立。工作流程只更新公開範本。手動同步開發用字庫時，要先確認開發副本同公開範本逐個位元組一致，先至可以更新 `data/.initialized` 入面對應嘅 SHA-256。唔好用私人修改重寫基準。

相同來源再次檢查應顯示 `changed=false`。沒有待寄通知時亦會顯示 `pending=false`。
