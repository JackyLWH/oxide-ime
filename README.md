# rust-ime

以 Rust 和 Windows 原生 Text Services Framework（TSF）開發的個人輸入法。
目前範圍為 x64 最小原型：註冊、啟用及固定文字上屏；倉頡查字和候選功能留待後續階段。

## 開發環境

- Windows x64、Rust `x86_64-pc-windows-msvc`、MSVC x64、Windows SDK。
- 本次已檢查：Rust 1.100.0、MSVC 14.52.37025、Windows SDK 10.0.26100.0；目前未發現缺少的建置工具。
- 不需下載 Rust 套件；建置產物及原始驗證紀錄放在 `work/`。

```powershell
cargo build --offline
```
