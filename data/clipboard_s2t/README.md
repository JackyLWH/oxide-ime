# 剪貼簿簡轉繁字典

這是從原 RIME 唯讀複製的私人簡轉繁規則。`source/` 的三份 JSON 是來源；`custom.txt` 和 `standard.txt` 由來源產生，供 Rust 輸入引擎使用。資料已保存在本地 Git，分享或推送整個儲存庫前請先檢查內容。

修改本專案的 JSON 後，在專案根目錄執行：

```powershell
python .\scripts\update-clipboard-dictionaries.py
```

下一次讀取剪貼簿時會重新載入有變動的文字字典。自訂字典優先於標準字典，每份字典內採最長前綴，轉換結果不會再次轉換。重建器不接受空鍵值及 NUL、空格、Tab、換行；程式不會修改原 RIME 資料。
