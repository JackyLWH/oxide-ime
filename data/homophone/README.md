# 粵拼同音資料

這些資料是原 RIME 現用同音功能的公開字音與排序資料；不包含自訂詞典或剪貼簿內容。Rust 輸入引擎使用資料本身，不執行 Lua 或依賴 RIME 程序。

- `pronunciation.tsv`：字、完整粵拼及原讀音分類，來源為 [rime-cantonese 上游詞表](https://github.com/CanCLID/rime-cantonese-upstream)，採 CC BY 4.0；來源說明見 [原始讀音資料說明](../../tools/rime/sources/pronunciation/README.md)。
- `jyut6ping3.chars.dict.yaml` 和 `sorted_jyutping_no_tone.schema.yaml`：原 RIME 現用粵拼字典及拼寫規則的唯讀副本。Rust 以字典正文建立粵拼反查索引，按直接數值權重排序。現用字典未指定預設詞頻表，百分比權重在 librime 中為零。
- `common_chars.lua`：原 RIME 的香港用字綜合排名資料，只讀取字序，不執行 Lua。檔頭列出各來源及授權；Cifu 使用 GPL-3.0，香港外字資料使用 CC BY 4.0，授權見 [Cifu](../../tools/rime/sources/common-ranking/Cifu-LICENSE) 及 [香港外字表](../../tools/rime/sources/common-ranking/suppchara-license.md)。
- `native-order.tsv`：以合成自訂詞典及隔離 RIME 設定，依現用拼寫規則導出的粵拼查詢次序；每行依次為無調查詢碼、字、標準帶調讀音。共 53,750 筆，SHA-256 為 `dcdd71361d75ebcb50e67fed60fcad3e9c02a0f8b95164927dbb8cf46abd2f89`。

可調整上一層的 `homophone.fuzzy.yaml` 以套用新規則。預設同音規則使用匯出的候選次序，修改規則後按新拼法重建索引。`sorted_jyutping_no_tone.schema.yaml` 是參考副本，單獨修改它或原 RIME 設定不會更改 Rust IME 的模糊音規則。

來源、重建指令及隔離工具見 [RIME 資料重建](../../tools/rime/README.md)。
