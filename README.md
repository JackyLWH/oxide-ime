# Oxide IME

Oxide IME 係一款 Windows 中文輸入法，支援**倉頡三代、速成、筆劃同粵拼**。安裝包附有字庫同組句模型，查字、智能組句同繁簡轉換都可以離線使用。

**[下載 Oxide IME v3.4 安裝程式](https://github.com/JackyLWH/oxide-ime/releases/download/v3.4/OxideIme-Setup-v3.4.exe)** · [呢版有咩更新？](https://github.com/JackyLWH/oxide-ime/releases/tag/v3.4) · [使用手冊](docs/guide.md) · [觀看使用示範影片](assets/demo.mp4)

適用於 x64 Windows 10（組建 19041 或以上）同 Windows 11，支援 32 位元同 64 位元應用程式。

> **舊版用戶請留意**　v3.0 至 v3.3 可以直接覆蓋安裝。低於 v3.0 嘅版本需要完整卸載，會刪除自訂字典同設定。請先[備份資料](docs/guide.md#升級前備份)。

![粵拼智能組句示範：香港輸入法](assets/jyutping-demo.png)
## 使用示範影片



https://github.com/user-attachments/assets/0235e0fe-d189-4587-9e01-f98609ff16c7


## 第一次使用

1. 執行安裝程式，揀「繁體中文（香港）」或「繁體中文（台灣）」。其餘選項可保留預設值。
2. 開啟記事本，撳 **Win+Space** 揀 **Oxide IME**。如果工作列顯示「英」，單獨撳一下 **Shift** 切換到「中」。
3. 撳 **F4**，喺第 **7** 項「輸入方案」揀慣用方案。試打下表嘅字碼，再撳候選編號揀字。

| 輸入方案 | 試打一個字 | 點樣輸入 |
| --- | --- | --- |
| [倉頡三代](assets/help/倉頡／速成操作.png) | `onf` → 你 | 按倉頡字根取碼 |
| [速成](assets/help/倉頡／速成操作.png) | `of` → 你 | 取倉頡首尾兩碼 |
| [筆劃](assets/help/筆劃操作.png) | `u` → 一 | 用 `U I O J K` 輸入橫、豎、撇、點、折 |
| [粵拼](assets/help/粵拼操作.png) | `ngo` → 我 | 可以唔打聲調，亦支援簡拼同混拼 |

## 常用操作

| 操作 | 按鍵 |
| --- | --- |
| 切換中／英 | 單獨撳 **Shift** |
| 切換繁／簡 | `Ctrl+/` |
| 揀字 | **↑／↓** 揀候選，**空格** 確認，或直接撳主鍵盤上排嘅候選編號 |
| 翻頁 | **Ctrl+↑／↓** |
| 取消組字 | **Esc**（唔會還原已取代嘅選取文字） |
| 更改輸入方案同設定 | **F4** |

喺工作列嘅「中／英」圖示撳右鍵，揀「使用說明」，就可以離線睇[通用操作圖](assets/help/通用操作.png)同各方案嘅鍵位。

[自訂詞條](docs/guide.md#自訂詞條) · [同音搜尋](docs/guide.md#同音搜尋) · [剪貼簿快捷鍵](docs/guide.md#全域輸入剪貼簿原文) · [問題排查](docs/guide.md#問題排查) · [開發及維護](docs/maintenance.md) · [實測報告](docs/benchmark.md)

## 授權及貢獻者

Oxide IME 以 Rust 同 Windows 原生 TSF 開發，採用 [MIT 授權](LICENSE)。[第三方元件及資料](licenses/)各自沿用原有授權。

Oxide IME 嘅所有程式碼都由 [OpenAI Codex](https://github.com/openai/codex) 提供。
