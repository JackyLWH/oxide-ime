# 智能組句資料來源

## 粵拼詞表

粵語計算語言學基礎建設組（CanCLID）及 Rime Cantonese 貢獻者提供詞條、讀音及用詞頻次，依 CC BY 4.0 授權。Oxide IME 保留 2 至 12 個漢字且可逐字對齊帶調讀音的詞條，合併同詞同讀音的重複項目，保留上游次序。詞頻取自同修訂的頻次表，缺項為 0。頻次表另補入最多 8,000 個頻次達 100、未有詞音而每字只有一個預設讀音的詞。補音使用專案的公用粵拼 JSON，SHA-256 為 `f9db483f86658e06f608517502f54bcd3d43f9b7e57cf9e1b83143ef107b1a07`。 [Rime Cantonese README](https://raw.githubusercontent.com/rime/rime-cantonese/259f0e48bba840c3a2e0d117539e96937f3d89bc/README.md) · [CC BY 4.0 授權全文](https://creativecommons.org/licenses/by/4.0/legalcode.zh-hant)

固定修訂為 `259f0e48bba840c3a2e0d117539e96937f3d89bc`。

| 上游檔案 | 位元組 | SHA-256 |
| --- | ---: | --- |
| [jyut6ping3.words.dict.yaml](https://raw.githubusercontent.com/rime/rime-cantonese/259f0e48bba840c3a2e0d117539e96937f3d89bc/jyut6ping3.words.dict.yaml) | 2,630,257 | `54d174ad2bb997e4a678b7b076b84e4dc5914481b32467cdea3b43e88b7d5474` |
| [essay-cantonese.txt](https://raw.githubusercontent.com/rime/rime-cantonese/259f0e48bba840c3a2e0d117539e96937f3d89bc/essay-cantonese.txt) | 3,416,812 | `d08836175f598219f43c2f2f9e12e12711212dbefe08d57b2eddb7a9d9f22a5d` |

## 香港粵語搭配模型

模型資料由 Fcitx Libime Jyutping 提供，源於 libpinyin 及 rime-jyutping 發布的資料，依 GPL-3.0-or-later 授權。Oxide IME 使用 2018-01-03 封包內的 `hk.arpa`，以 16 位元定點數儲存原有的一元詞分數、回退值和二元詞分數。原始可讀資料可從下表取得。 [Fcitx 授權聲明](https://github.com/fcitx/libime-jyutping#readme) · [上游封包版本與雜湊](https://github.com/fcitx/libime-jyutping/blob/master/data/CMakeLists.txt) · [GNU GPL v3 授權全文](https://www.gnu.org/licenses/gpl-3.0.html)

| 上游檔案 | 位元組 | SHA-256 |
| --- | ---: | --- |
| [jyutping-model-20180103.tar.xz](https://download.fcitx-im.org/data/jyutping-model-20180103.tar.xz) | 11,006,680 | `4f07229e2080f0ee30ce51b016409f260af82a58dd406a01ea5981b59ca87071` |

## 重建

在 Oxide IME 原始碼根目錄用 Python 3.9 或更新版本執行。工具使用 Python 標準函式庫，下載缺少的原始檔至 `work/smart-data/sources/`，逐一核對大小和 SHA-256，在驗證產物格式及大小後寫入 `assets/templates/smart/`。

```powershell
python scripts/build-smart-data.py
```

離線重建可先把上表三份原始檔以原檔名放入 `work/smart-data/sources/`，或沿用已下載的快取。以下命令將重建結果寫至獨立目錄，方便核對雜湊。

```powershell
python scripts/build-smart-data.py --offline --output-dir work/smart-data/rebuilt
Get-FileHash -Algorithm SHA256 work/smart-data/rebuilt/words.tsv,work/smart-data/rebuilt/hk-bigram.bin
```

| 產物 | 資料筆數 | 位元組 | SHA-256 |
| --- | --- | ---: | --- |
| `words.tsv` | 110,360 組詞條和讀音 | 3,118,923 | `7bcd52f6a03c9c5d3d9217f320e99f9ce6781304e5a271cca525147eef63ebdf` |
| `hk-bigram.bin` | 227,403 個一元詞、1,379,350 組二元詞 | 12,819,826 | `5fef48f51828b5ffa3f8157cfae4a5e09034c67d2458f9e559e7562079ef7bf7` |

`words.tsv` 每列以 Tab 分隔文字、以空格分隔的帶調粵拼，以及非負整數詞頻，採 UTF-8、LF，無欄名。`hk-bigram.bin` 採 `OXNGRAM1` 版式及小端序，詞彙按 UTF-8 位元組排序。每個詞的一元分數及回退值各佔 16 位元，接續詞按詞彙編號排序，以 32 位元編號及 16 位元分數儲存。分數為 ARPA 的以 10 為底對數乘 1000 後四捨五入，正好一半時取相鄰偶數，缺少的回退值以 0 表示。
