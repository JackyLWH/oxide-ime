# Oxide IME 文件

[下載及開始使用](../README.md) · [使用手冊](guide.md) · [問題排查](diagnostics.md) · [版本紀錄](#版本紀錄)

## 使用及設定

| 想做嘅事 | 睇邊度 |
| --- | --- |
| 查鍵位及 F4 選項 | [通用操作](../assets/help/通用操作.png) · [倉頡／速成](../assets/help/倉頡／速成操作.png) · [筆劃](../assets/help/筆劃操作.png) · [粵拼](../assets/help/粵拼操作.png) |
| 打聲調、改碼、分段揀字 | [輸入方案](guide.md#輸入方案) · [揀字同改碼](guide.md#揀字同改碼) · [預測同分段組句](guide.md#預測同分段組句) |
| 查同音字或完整字根 | [同音搜尋](guide.md#同音搜尋) |
| 設定常用短句、日期、時間或剪貼簿 | [自訂詞條](guide.md#自訂詞條) · [全域剪貼簿快捷鍵](guide.md#全域輸入剪貼簿原文) |
| 備份、更新或重置字庫 | [升級前備份](guide.md#升級前備份) · [管理詞庫](guide.md#管理詞庫) |
| 打唔到字或候選框位置唔啱 | [問題排查](diagnostics.md) · [匯出日誌](diagnostics.md#匯出日誌並記錄重現步驟) |

## 版本紀錄

- [v3.3](https://github.com/JackyLWH/oxide-ime/releases/tag/v3.3)　候選預測加入詞庫配對、統一取消組字行為、加快大量候選查詢。
- [v3.2](https://github.com/JackyLWH/oxide-ime/releases/tag/v3.2)　減少記憶體用量、加快首次速成查字、修正候選框定位。
- [v3.1](https://github.com/JackyLWH/oxide-ime/releases/tag/v3.1)　調整全域剪貼簿快捷鍵、移除指定程式重啟設定。
- [v3.0](https://github.com/JackyLWH/oxide-ime/releases/tag/v3.0)　智能組句、前文預測、字庫更新及舊版卸載安排。

## 開發及維護

- [建置、安裝及程式碼位置](development/maintenance.md) · [回歸測試](development/maintenance.md#驗證) · [重建操作圖](development/maintenance.md#重建圖標及操作圖)
- [公開字庫生成及通知](development/dictionary-workflow.md) · [診斷指令](diagnostics.md#開發環境的診斷指令)
- [MIT 授權](../LICENSE) · [第三方授權](../licenses/) · [公用資料及字型來源](../licenses/公用資料及字型授權.md) · [正式模型來源及重建](../licenses/智能組句資料來源.md)

## 模型同評測

| 報告 | 內容 |
| --- | --- |
| [記憶體同速度](research/memory-benchmark.md) | 各輪優化前後嘅 Broker 用量、首次查字同組句延遲 |
| [香港粵語優先評測](research/hk-corpus.md) | 現行模型嘅語料來源、權重同取捨 |
| [粵拼前文預測](research/jyutping-context.md) | 比較有冇前文時，短詞嘅首選、前九命中率同延遲 |
| [粵拼候選重排實驗](research/jyutping-audit.md) | 追蹤候選喺邊個步驟被淘汰，以及未採用嘅排序方案 |
| [初期語料實驗](research/model-v3.0.md) | 舊模型嘅比較基準 |

各輪嘅案例、解碼設定同測試環境有差異，請喺同一輪內比較數字。報告內嘅 `work/` 路徑係當時嘅工作位置，部分測例、採證紀錄同實驗腳本只喺本機存檔，唔會跟 Git 或安裝包發佈。
