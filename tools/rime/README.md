# RIME 資料重建

這裏保留原 RIME 維護工作所用的公開來源、授權及重建方法。Oxide IME 執行時使用 `data/homophone/` 的資料，無需 Python、Lua 或 librime。此處工具的輸出集中在 `work/rime/`，只在人工比對後才更新正式資料。

| 重建項目 | 固定輸入及算法 |
| --- | --- |
| `common_chars.lua` | [常用字來源清單](../../third_party/rime-data/common-ranking/manifest.json)保存粵典字頻與單字表、中大排名、Cifu 及香港外字表。加權倒數名次使用 `k=60`，粵典 60%、中大 30%、Cifu 10%。相同字頻取相同名次，純補收字放在後面。漢字名稱範圍依 [Unicode 16.0 DerivedName](https://www.unicode.org/Public/16.0.0/ucd/extracted/DerivedName.txt) 固定。 |
| `pronunciation.tsv` | [粵拼來源清單](../../third_party/rime-data/pronunciation/manifest.json)及 [原始讀音資料說明](../../third_party/rime-data/pronunciation/README.md)。保留原始 CSV 次序，逐項核對字、完整讀音與 Rust 使用的粵拼字典一致。 |
| `native-order.tsv` | 使用專案內固定粵拼字典、拼寫方案和讀音資料，以 librime `Memory:dictiter_lookup` 記錄同音候選次序。 |

在專案根目錄執行：

```powershell
python -B .\tools\rime\build_data.py --check
python -B .\tools\rime\check_native_order.py --check --dll-dir "<含有 x64 rime.dll 的小狼毫目錄>"
```

第一個命令可附 `ranking` 或 `pronunciation` 單獨重建。來源 SHA-256 和位元組數會在使用前核對。第二個命令以臨時方案載入支援 Lua 的小狼毫核心，實測版本為小狼毫 0.17.4。它只載入指定的 DLL，方案、使用者目錄、共用資料目錄及日誌位置都在專案內建立。測試不讀取正式 RIME 設定、私人詞典或系統剪貼簿。

`--check` 要求重建資料同現有資料一致，會保留輸出供比對。基準包含 7,728 個排序字、34,362 筆讀音及 867 組查詢的 53,750 筆原生排序。日常調整模糊音用 `data/homophone.fuzzy.yaml`，毋須重建固定的 RIME 基準。

附帶的 `rime_api.h` 來自 [librime 1.17.0](https://github.com/rime/librime/blob/1.17.0/src/rime_api.h)，保留 [BSD 授權](../../third_party/librime/LICENSE)。字頻及讀音來源的授權隨各資料夾保留。舊工作涉及的長文相容性結論已整理到 [RIME 參考](../../docs/rime-reference.md)。
