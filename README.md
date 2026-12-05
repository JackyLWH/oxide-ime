# Oxide IME

Oxide IME 是以 Rust 和 Windows 原生 Text Services Framework（TSF）實作的中文輸入法，支援倉頡三代、速成、筆劃及粵拼。候選查詢、智能組句、同音搜尋及文字轉換均在本機處理。

## 安裝及開始輸入

適用於 x64 Windows 10（組建 19041 或更新版本）及 Windows 11，支援在 64 位元及 32 位元應用程式輸入。

1. 下載並執行相應版本的 `OxideIme-Setup-vX.Y.exe`。 [GitHub Releases](https://github.com/JackyLWH/oxide-ime/releases)
2. 選擇香港或台灣繁體中文。安裝時可自訂資料目錄、詞庫更新項目，並選裝缺少的 TeX Gyre Termes、TW-Kai 或 Noto Color Emoji。
3. 在輸入框按 **Win+Space** 選擇 Oxide IME。工作列顯示「英」時，單按 **Shift** 切換至中文。按 **F4**，選第 **7** 項循環切換輸入方案。

在工作列的 **中／英** 圖示按右鍵，選「使用說明」可離線查看四張操作圖。[通用操作](assets/help/通用操作.png) · [倉頡／速成](assets/help/倉頡／速成操作.png) · [筆劃](assets/help/筆劃操作.png) · [粵拼](assets/help/粵拼操作.png)

## 輸入方案

| 方案 | 輸入方式 | 每頁一般候選 |
| --- | --- | --- |
| 倉頡 | 倉頡三代取碼。F4 第 8 項可啟用智能組句，預設關閉。 | 2 |
| 速成 | 取倉頡首尾碼，可連打詞句。智能組句預設開啟，候選預測可獨立開關。 | 9 |
| 筆劃 | 用 `U I O J K` 或小鍵盤 `7 8 9 4 5` 輸入橫、豎、撇、點、折。`L` 或小鍵盤 `6` 配對任意一筆。 | 9 |
| 粵拼 | 支援全拼、簡拼及混合輸入，候選上方顯示實際配對的讀音。智能組句預設開啟。 | 9 |

空格上屏目前選字，也可用主鍵盤上排數字直接選取當頁候選。倉頡、速成及筆劃可按 **Z** 查看同音字及目前方案的完整字根，再按 **X** 逐個讀音查絕對同音。同音候選一律每頁 9 項。

四種方案均支援 `ztime` 和 `zdate`。剪貼簿候選在倉頡、速成及筆劃用 `zv`，在粵拼用 `zc`。繁體模式原文直出，按 **Ctrl+/** 可切換至打繁出簡。

## 詞庫、更新及卸載

- 程式安裝於 `C:\Program Files\OxideIME`。資料預設位於 `%LOCALAPPDATA%\OxideIME`，可從中／英右鍵選單的「開啟資料目錄」查看實際位置。
- 四種方案共用 `dictionaries/custom.dict.yaml`。自訂詞條每行用 Tab 分隔文字與字碼，長文可用 `\n` 表示換行。
- **檢查更新** 查詢程式發佈版本。**更新詞庫** 依已啟用的詞庫組別查詢上游，保留已修改或刪除的詞庫。常用字及字頻預設停用，可在 **定期更新設定** 開啟。
- 覆蓋安裝會更新操作圖，並保留使用者詞庫及設定。**完整重置字庫** 會以安裝範本取代整個 `dictionaries`，包括自訂詞條。
- 卸載時資料預設保留。可分別選擇清理 Oxide IME 管理的資料，以及移除有代裝紀錄且未被替換的字體。

## 開發及排查

- 發行建置、安裝路徑、字庫與模型重建、操作圖生成及回歸測試。[開發及維護](docs/maintenance.md)
- 事件記錄、問題重現、Notepad++、Chromium 及 LoL 相容性。[日誌及問題排查](docs/diagnostics.md)

## 授權與貢獻者

Oxide IME 本身以 MIT 授權提供。隨附的第三方函式庫、公用資料、模型語料和字型各按其授權條款使用。[MIT 授權](LICENSE) · [第三方授權與資料來源](licenses/) · [智能組句資料來源](licenses/智能組句資料來源.md)

Oxide IME 的所有程式碼由 [OpenAI Codex](https://github.com/openai/codex) 提供。
