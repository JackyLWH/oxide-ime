# 繁簡轉換資料

`TSCharacters.txt` 與 `TSPhrases.txt` 由本機原有 RIME 的 OpenCC `t2s.json` 使用之對應 `.ocd2` 字典唯讀轉出；來源 RIME 檔案並未更動。使用 Scoop 安裝的 OpenCC 1.4.2 `opencc_dict` 轉成文字後，供本專案 Rust 程式內建及讀取；執行輸入法不依賴 OpenCC 程式或 DLL。

OpenCC 採 Apache License 2.0，授權全文見 `LICENSE.txt`；專案首頁 <https://github.com/BYVoid/OpenCC>。
