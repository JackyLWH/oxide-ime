# Oxide IME

Oxide IME v2.0 是以 Rust 和 Windows 原生 Text Services Framework（TSF）實作的輸入法，支援倉頡三代、速成、筆劃及粵拼。x64 Windows 可在 64 位元及 32 位元應用程式使用。智能組句、字庫查詢、粵語同音搜尋、文字轉換、日期時間、剪貼簿候選及多行自訂詞條由本機處理。

## 安裝

從 GitHub Releases 下載並執行公開版安裝程式。程式安裝在 `C:\Program Files\OxideIME`，使用者資料預設放在 `%LOCALAPPDATA%\OxideIME`。首次安裝可另選資料位置、自動更新項目及選用字型。「常用字及字頻」更新預設停用，可在安裝時或「定期更新設定」啟用。覆蓋安裝會保留詞庫及設定，並更新程式和使用說明圖片。 [下載最新公開版](https://github.com/JackyLWH/oxide-ime/releases/latest)

在「Windows 輸入法語言」選擇與 Windows 首選語言相符的香港或台灣繁體中文。首次安裝預選香港，覆蓋安裝預選上次安裝的語言。安裝程式會把所選 Oxide IME 項目加入目前使用者的鍵盤清單。

「選用字型」會列出尚未安裝的 TeX Gyre Termes、TW-Kai 及 Noto Color Emoji。勾選後會下載並安裝。安裝程式會檢查候選框所用的 Direct2D 繪圖能力，支援 COLRv1 時下載 Noto 向量版，否則下載 Windows 相容點陣版。候選框優先使用可繪製的 Noto Color Emoji，否則使用 Windows 內建的 Segoe UI Emoji。旗幟能否彩色顯示取決於字型支援。

在輸入區按 **Win+Space** 選 Oxide IME。操作說明可從工作列 **中／英** 右鍵選單的「使用說明」離線查看。相同選單亦提供程式及字庫更新、定期更新設定、完整重置字庫與日誌功能。

右鍵選單的「檢查更新」會查詢 GitHub 的正式程式版本，有新版本時可開啟下載頁。「更新詞庫」會依各組字庫的設定檢查公開資料來源。

四種輸入方案共用 `dictionaries/custom.dict.yaml` 的字碼。候選依序顯示普通字庫完整匹配、自訂詞庫完整匹配、普通字庫預測匹配、自訂詞庫預測匹配。特殊指令跟隨自訂詞庫的排序。剪貼簿原文與簡轉繁候選在倉頡、速成及筆劃用 `zv` 查詢，在粵拼用 `zc` 查詢。倉頡普通候選每頁兩項，速成、筆劃、粵拼及 Z／X 同音候選每頁九項。按空格立即上屏目前選取的候選，亦可用主鍵盤上排數字選取當頁候選。

選取文字後開始組字，字根會取代選區。按 Esc 會清走字根，原先的選取文字維持已刪除。

解除安裝時可以獨立選擇「移除由 Oxide IME 安裝的字體」及刪除使用者資料。字體選項預設勾選，只移除有安裝紀錄且未被替換的字體。自行安裝及舊版未留下紀錄的字體會保留。使用者資料預設保留。選擇刪除資料會移除目前資料目錄的 `dictionaries`、`setting`、`assets`、`logs` 同 `.initialized`。其他同層項目會保留。卸載後可依 Windows 提示重開機，完成仍在使用中的程式檔案清理。

## 開發

版本由 [release-version.txt](release-version.txt) 指定。請使用 Windows Rust MSVC 工具鏈、Windows SDK 及 Inno Setup。建置指令、重建資料來源和回歸測試見 [開發及維護](docs/maintenance.md)。事件記錄和相容性調查見 [事件記錄及問題排查](docs/diagnostics.md)。

智能組句支援倉頡、速成連打及粵拼全拼、簡拼和混合輸入。離線候選打分模型以香港粵語口語為主，輔以香港立法會逐字稿、中文維基新聞及 MozTW 例句等繁體書面語料。三個方案各自保存 F4「智能組句」設定，倉頡預設關閉，速成和粵拼預設開啟。組字區以單引號 `'` 標示碼段，亦可手動指定切分。組字中按 `Ctrl+←／→` 修正個別片段。搜尋時間或工作量用盡時，候選框顯示「已達上限」。

速成及筆劃各有獨立的 F4「候選預測」，預設關閉。開啟後，會參考同一輸入框內最近由 Oxide 上屏的一至兩個字，在原有匹配組別內重新排序。速成的「智能組句」可以獨立開關。粵拼候選在每個有配對讀音的中文字上方顯示完整粵拼及聲調，上屏維持候選原文。 [操作及測試](docs/maintenance.md#倉頡速成及粵拼智能組句)

公用字庫、智能組句模型及選用字型的授權與來源載於以下文件。 [公用資料及字型授權](licenses/公用資料及字型授權.md) · [粵拼資料來源](licenses/粵拼資料來源.md) · [智能組句資料來源](assets/templates/smart/SOURCES.md)

## 貢獻者（Contributors）

Oxide IME 的所有程式碼由 OpenAI Codex 提供。

- [OpenAI Codex](https://github.com/openai/codex)
