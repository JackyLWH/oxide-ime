# 智能組句資料來源

## 粵拼詞表

粵語計算語言學基礎建設組（CanCLID）及 Rime Cantonese 貢獻者提供詞條、讀音及用詞頻次，依 CC BY 4.0 授權。Oxide IME 保留 2 至 12 個漢字且可逐字對齊帶調讀音的詞條，合併同詞同讀音的重複項目，保留上游次序。詞頻取自同修訂的頻次表，缺項為 0。頻次表另補入最多 8,000 個頻次達 100、未有詞音而每字只有一個預設讀音的詞。補音使用專案的公用粵拼 JSON，SHA-256 為 `f9db483f86658e06f608517502f54bcd3d43f9b7e57cf9e1b83143ef107b1a07`。 [Rime Cantonese README](https://raw.githubusercontent.com/rime/rime-cantonese/259f0e48bba840c3a2e0d117539e96937f3d89bc/README.md) · [CC BY 4.0 授權全文](https://creativecommons.org/licenses/by/4.0/legalcode.zh-hant)

固定修訂為 `259f0e48bba840c3a2e0d117539e96937f3d89bc`。

| 上游檔案 | 位元組 | SHA-256 |
| --- | ---: | --- |
| [jyut6ping3.words.dict.yaml](https://raw.githubusercontent.com/rime/rime-cantonese/259f0e48bba840c3a2e0d117539e96937f3d89bc/jyut6ping3.words.dict.yaml) | 2,630,257 | `54d174ad2bb997e4a678b7b076b84e4dc5914481b32467cdea3b43e88b7d5474` |
| [essay-cantonese.txt](https://raw.githubusercontent.com/rime/rime-cantonese/259f0e48bba840c3a2e0d117539e96937f3d89bc/essay-cantonese.txt) | 3,416,812 | `d08836175f598219f43c2f2f9e12e12711212dbefe08d57b2eddb7a9d9f22a5d` |

## 候選打分模型

`hk-candidate.bin` 的 N-gram 分數由 Oxide IME 從原始文字計數及訓練。口語域涵蓋香港粵語對話、短例句及原創讀本。書面域合併香港立法會繁體逐字稿、中文維基新聞及 MozTW 繁體例句，共 3,994,274 個訓練漢字。選定的模型採三元字級 Witten–Bell 插值，正規化後口語權重 60%，書面語 40%。口語域內分別採 HKCanCor 50%、Tatoeba 40%、冚唪唥讀本 10%。Rust 解碼器以每次組字的原始繁體候選、公開詞頻與字碼匹配品質打分。[平滑方法的實驗比較](https://arxiv.org/abs/cmp-lg/9606011)

| 語料 | 用途 | 來源及授權 |
| --- | --- | --- |
| 香港粵語語料庫（HKCanCor） | 香港粵語錄音轉錄 | Kang-Kwong Luke、May L. Y. Wong，〈The Hong Kong Cantonese Corpus: Design and Uses〉，CC BY 4.0。[固定修訂](https://github.com/fcbond/hkcancor/tree/39aeadf920e0b5ca93d0ad7792c59e740e7bdd65) |
| Tatoeba 粵語短例句 | 補足常用對話句式 | Tatoeba 粵語貢獻者，CC BY 2.0 FR。原始匯出檔內的句子編號可查原文及作者。[資料下載及授權](https://tatoeba.org/en/downloads) · [CC BY 2.0 FR](https://creativecommons.org/licenses/by/2.0/fr/) |
| 冚唪唥粵文讀本 | 補足生活口語及對話 | Hambaanglaang 及各讀本作者。採用原創且授權明確的讀本，CC BY 4.0。[資料及授權](https://github.com/hblhk/stories/tree/6556d819a5fb1a914eb9dc1bb1e976ddb5ff3e99) · [作者目錄](https://github.com/hblhk/stories/blob/6556d819a5fb1a914eb9dc1bb1e976ddb5ff3e99/legacy/utils/storylist.csv) |
| HK-LegiCoST | 香港繁體書面語 | Cihan Xiao、Henry Li Xinyuan、Jinyi Yang、Dongji Gao、Matthew Wiesner、Kevin Duh、Sanjeev Khudanpur，CC BY 4.0。[資料集](https://huggingface.co/datasets/Borrison/hk-legicost/tree/340bd1917399d31286108bd8b8182686b9e8fa79) · [原始論文](https://arxiv.org/abs/2306.11252) |
| 中文維基新聞 | 各地新聞及通用書面表達 | 中文維基新聞，CC BY 4.0。訓練使用 2026-11-01 的公開轉儲，抽取已發布的新聞正文及連結顯示文字，去除來源章節、模板及轉載標記文章。[版權政策](https://zh.wikinews.org/wiki/Wikinews:版權資訊) · [固定轉儲](https://dumps.wikimedia.org/zhwikinews/20261101/) |
| MozTW 繁體中文 CC0 句庫 | 日常用語及書面短句 | MozTW 及句庫貢獻者，CC0 1.0。採用 `setences.txt`、`cvsprint_201902.txt`、`tg_common_voice.txt`、`lms.txt` 及 `gov_press_release.txt`。[固定修訂及來源](https://github.com/moztw/cc0-sentences/tree/b473f2a3ee52920dce26d86cc02117479e257c18/zh-TW) |

前處理使用 Unicode NFC，按標點及非漢字字元分段。維基新聞使用 MIT 授權的 MWParserFromHell 固定修訂解析，再按本專案的公用字詞規則統一為繁體。語料按錄音、故事、例句區塊、會議或新聞文章分開，先保留測試及驗證組，再移除跨組重複文字。三份書面來源用共同的字數尺度計頻。訓練程式保存各語料及解析工具的固定網址、原檔位元組數及 SHA-256。[訓練語料清單](../../../scripts/smart_corpora.py)

## 重建

在 Oxide IME 原始碼根目錄用 Python 3.9 或以上版本執行。訓練語料快取在 `work/candidate-model/sources/`，詞表快取在 `work/smart-data/sources/`。Tatoeba 每週更新匯出檔，重建這次發行的模型須沿用 SHA-256 相符的原始快照。

~~~powershell
python -B scripts/build-smart-data.py --offline --output-dir work/candidate-model/rebuilt
python -B scripts/train-smart-model.py --offline --prepare --output work/candidate-model/rebuilt/hk-candidate.bin
Get-FileHash -Algorithm SHA256 -LiteralPath work/candidate-model/rebuilt/words.tsv,work/candidate-model/rebuilt/hk-candidate.bin
~~~

`words.tsv` 每列以 Tab 分隔文字、帶調粵拼和非負整數詞頻，採 UTF-8、LF，共 110,360 組詞條及讀音，3,118,923 位元組，SHA-256 為 `7bcd52f6a03c9c5d3d9217f320e99f9ce6781304e5a271cca525147eef63ebdf`。

候選模型採 `OXCHLM01` 版式及小端序，包含 Unicode 字表、一元機率、可回退的上下文及接續字。機率取以 10 為底對數，乘 1,000 後四捨五入至有號 16 位元。Broker 驗證大小、字表及索引後載入，無法載入時以既有詞頻查詢。

模型含 4,653 個字、48,890 個上下文和 253,631 個接續記錄，合計 1,824,712 位元組，SHA-256 為 `efb30e773e384387f0d4d256b1c05cfb6608ed384e0337978325af4251a8f087`。
