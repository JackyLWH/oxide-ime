# Oxide IME 3.0 香港粵語優先評測

## 結論

採用 C。粵語優先嘅驗證集同最終測試均以 C 首選最多。三份粵語共 4,560 次輸入，B 相對 A 多中 147 次，C 再多 41 次。C 相對 A 有 255 次由未中變成首選，亦有 67 次失去首選。只睇新增及原有獨立粵語保留集，排除 test6，淨增仍有 127 次。全拼三組均有改善。純簡拼首選只多 1 次，未解決長句歧義。

代價係 C 喺粵語前九比 B 少 34 次，仍然比 A 多 223 次。粵語 P95 增加 1.21 ms，逾時由 14 增至 22 次。書面語首選比 A 少 72 次，前九少 101 次。結果唔代表所有使用場景都會改善，尤其係長句簡拼同純書面語。模型共用，但只有粵拼嘅正式解碼權重改成 0.9／0.3，其他輸入方案冇改解碼權重。

例如粵語全拼「咁大單嘢你都唔知」由第 2 升到首位，「不過玩咗陣佢話有少少頭暈」由第 3 升到首位。「你拉我過嚟做咩嘢啫」由首位跌到第 3，「我哋係佢嘅朋友」由首位跌到第 2。

## 選擇原則

粵語首選整段命中數優先，同分先睇前九。書面語另列作代價評估，唔將兩個語域合計揀模型。先鎖定來源同權重，再跑最終測試。今次基準係本機提交 `112a88a`，同[上輪](model-v3.0.md)嘅 B 一致。三組共用同一個 x64 Release 解碼器、相同詞表、切分、41 ms 搜尋時限同測試次序。粵拼詞展開束寬 64，句搜尋束寬 24，無前文、唔用模糊音、唔限香港字。測試係離線整段輸入，唔包括 IPC、冷啟動或候選窗繪畫。

## 實際可用資料

保留[原有七個來源](../../licenses/智能組句資料來源.md)嘅清洗結果。原有粵語包括 HKCanCor 117,981 字、Tatoeba 粵語 145,003 字、冚唪唥 25,574 字。書面語包括立法會逐字稿 1,223,494 字、維基新聞 2,577,651 字、MozTW 37,401 字、Tatoeba 中文轉繁 856,063 字。新增來源按下表次序去重。原始連結指向固定修訂。

|來源|性質及授權|保留段數|漢字數|入選|
|---|---|---:|---:|---|
|[R. Kwok CCPC Base](https://huggingface.co/datasets/raptorkwok/cantonese-chinese-parallel-corpus-base/tree/5e047fe1764e50868b22ae6f1c191ede448f4f26)|平行例句粵語欄，CC0|113,492|990,023|是|
|[CanCLID 張悅楷](https://huggingface.co/datasets/CanCLID/zoengjyutgaai/tree/829b30725811cabe9b8e2fd0513966470b304f12)|《三國演義》講古轉錄，CC0|83,649|725,864|否|
|[Pangeanic 粵英](https://huggingface.co/datasets/Pangeanic/Cantonese-English-Machine-Translation-Corpus-text/tree/a663f337514c35e82ce37c316f0bcbec637bd23e)|譯文，CC BY 4.0|371,845|5,317,947|否|
|[Pangeanic 粵日](https://huggingface.co/datasets/Pangeanic/Cantonese-Japanese-Machine-Translation-Corpus-text/tree/5e8616171e0117102d29910a842ee7ba4a8c05ab)|譯文，CC BY 4.0|120,359|1,357,816|否|
|[him0413](https://huggingface.co/datasets/him0413/cantonese-qa-instructions/tree/1671785ca3259ec7f9bcefa1e80c178c237b9528)|合成問答，MIT|9,507|92,630|否|

五批新增共 8,484,280 字。資格依據係資料集發佈者標明嘅 [CC0](https://creativecommons.org/publicdomain/zero/1.0/)、[CC BY](https://creativecommons.org/licenses/by/4.0/) 或 MIT。只分發入選模型嘅量化統計分數，原文唔入安裝包。CCPC 選用 Base 版，唔混用另列非商業條款嘅版本。授權核對以原始資料卡為準，無法獨立保證每條原句嘅上游權屬。

新來源先選包含粵語提示字嘅句子，排除含 http 或 @ 嘅行，NFC 正規化後按非漢字分段，留 3 至 48 字。由舊到新跨來源排除完全重複嘅片段，再剔除含四字或以上開發／保留目標嘅片段。篩選可以混入書面片段，亦可能漏走冇提示字嘅生活用語。去重冇做語意近似比對。唔將講古、翻譯或合成例句當作自然錄音。

## 驗證集

舊粵語 360 段、新粵語 180 段、書面語 360 段，每段三種拼法。分批完成後按命中數合併。模型全部用字級三元 Witten–Bell，門檻同原有演算法一致。為免大語料靠字數改變剪枝強度，新方案統一將權重後嘅計數總量定為 150 萬，冇截斷訓練字數。基準原有效總量係 1,442,790。語料對照包括呢個正規化差異，唔可以將全部增益歸功於單一來源。

|組別|粵語佔比|粵語內比例（原三份／平行／講古／英／日／合成）|粵語首選、前九 / 1,620|書面首選、前九 / 1,080|
|---|---:|---|---:|---:|
|A|20%|100/0/0/0/0/0|294、518|284、465|
|P|60%|40/60/0/0/0/0|352、616|255、444|
|PS|60%|40/45/15/0/0/0|349、618|253、444|
|TR|60%|35/40/10/10/5/0|332、611|258、451|
|QA|60%|30/40/10/10/5/5|331、610|258、453|
|High|80%|30/40/10/10/5/5|346、623|228、412|
|Mid|40%|30/40/10/10/5/5|302、586|270、466|

P 首選最高，PS 只差 3 次，唔足以證明講古普遍有害。各組唔係完整交叉窮舉，呢度只比較所列配方。P 粵語 1,278,581 字，書面語 4,694,609 字。全模型權重為平行例句 36%、HKCanCor 12%、Tatoeba 粵語 9.6%、冚唪唥 2.4%、書面 40%（按各來源保留字數分配）。同上輪比例相反嘅結果來自粵語優先評測，並非預先要求兩種語料各自達到某個字數。

B 用 P 配原有語言模型／詞頻權重 0.8／0.4。C 只改粵拼解碼排序。驗證粵語首選及前九，0.6／0.3 得 352、616，0.7／0.5 得 313、597，0.9／0.3 得 362、631，所以 C 用 0.9／0.3。A 3,510,996 bytes，B、C 共用 4,166,376 bytes。

## 最終測試

新增粵語從 Base 嘅 test 分割選 400 段，驗證取自 validation，兩者均未用嚟計頻。新增書面語從未採用嘅原有 test 分割另抽 400 段。每段 5 至 14 字，兩組都排除訓練見過嘅整段。原有粵語 487 段、書面 493 段，另保留 test6 及 test7 全集作外部對照。後兩者有短句自然重疊，唔視為全新盲測。每段全拼、每三音節縮寫第二個、全部縮寫各測一次，gw、kw、ng 保留兩碼。自動取音未逐句人工校正。每格順序為 **首選 · 前九 · P95 毫秒 · 逾時次數**。逾時計未命中。P95 按耗時排序取第 ⌈0.95n⌉ 筆，包含逾時。每組一輪，微小時間差受 VM 負載影響。

|組別|拼法|A 原模型|B 新語料|C 新語料加調權|
|---|---|---|---|---|
|新增粵語|全拼|115/400 (28.75%) · 207/400 (51.75%) · 14.13 · 0|166/400 (41.50%) · 280/400 (70.00%) · 13.73 · 0|178/400 (44.50%) · 273/400 (68.25%) · 13.29 · 0|
|新增粵語|混拼|41/400 (10.25%) · 84/400 (21.00%) · 13.90 · 0|61/400 (15.25%) · 134/400 (33.50%) · 14.23 · 0|66/400 (16.50%) · 136/400 (34.00%) · 13.77 · 0|
|新增粵語|簡拼|5/400 (1.25%) · 6/400 (1.50%) · 13.61 · 0|4/400 (1.00%) · 10/400 (2.50%) · 13.50 · 0|4/400 (1.00%) · 12/400 (3.00%) · 13.54 · 0|
|新增粵語|合計|161/1200 (13.42%) · 297/1200 (24.75%) · 13.86 · 0|231/1200 (19.25%) · 424/1200 (35.33%) · 13.96 · 0|248/1200 (20.67%) · 421/1200 (35.08%) · 13.55 · 0|
|新增書面語|全拼|228/400 (57.00%) · 330/400 (82.50%) · 15.70 · 0|213/400 (53.25%) · 320/400 (80.00%) · 16.17 · 0|218/400 (54.50%) · 311/400 (77.75%) · 15.98 · 1|
|新增書面語|混拼|100/400 (25.00%) · 190/400 (47.50%) · 15.51 · 1|86/400 (21.50%) · 171/400 (42.75%) · 15.25 · 0|91/400 (22.75%) · 173/400 (43.25%) · 14.89 · 1|
|新增書面語|簡拼|4/400 (1.00%) · 9/400 (2.25%) · 15.39 · 0|3/400 (0.75%) · 6/400 (1.50%) · 14.83 · 0|3/400 (0.75%) · 8/400 (2.00%) · 14.50 · 2|
|新增書面語|合計|332/1200 (27.67%) · 529/1200 (44.08%) · 15.62 · 1|302/1200 (25.17%) · 497/1200 (41.42%) · 15.44 · 0|312/1200 (26.00%) · 492/1200 (41.00%) · 15.02 · 4|
|原粵語|全拼|194/487 (39.84%) · 316/487 (64.89%) · 13.46 · 0|208/487 (42.71%) · 343/487 (70.43%) · 13.81 · 0|221/487 (45.38%) · 342/487 (70.23%) · 12.54 · 0|
|原粵語|混拼|74/487 (15.20%) · 141/487 (28.95%) · 13.50 · 0|83/487 (17.04%) · 165/487 (33.88%) · 13.63 · 0|88/487 (18.07%) · 168/487 (34.50%) · 13.03 · 0|
|原粵語|簡拼|6/487 (1.23%) · 14/487 (2.87%) · 14.16 · 0|4/487 (0.82%) · 18/487 (3.70%) · 13.39 · 0|5/487 (1.03%) · 18/487 (3.70%) · 13.06 · 0|
|原粵語|合計|274/1461 (18.75%) · 471/1461 (32.24%) · 13.67 · 0|295/1461 (20.19%) · 526/1461 (36.00%) · 13.62 · 0|314/1461 (21.49%) · 528/1461 (36.14%) · 12.97 · 0|
|原書面語|全拼|283/493 (57.40%) · 386/493 (78.30%) · 15.24 · 0|263/493 (53.35%) · 379/493 (76.88%) · 15.03 · 0|274/493 (55.58%) · 378/493 (76.67%) · 16.18 · 0|
|原書面語|混拼|112/493 (22.72%) · 210/493 (42.60%) · 14.71 · 3|98/493 (19.88%) · 198/493 (40.16%) · 14.49 · 0|100/493 (20.28%) · 195/493 (39.55%) · 15.32 · 0|
|原書面語|簡拼|7/493 (1.42%) · 18/493 (3.65%) · 14.41 · 0|5/493 (1.01%) · 13/493 (2.64%) · 13.83 · 0|5/493 (1.01%) · 15/493 (3.04%) · 14.74 · 0|
|原書面語|合計|402/1479 (27.18%) · 614/1479 (41.51%) · 14.79 · 3|366/1479 (24.75%) · 590/1479 (39.89%) · 14.48 · 0|379/1479 (25.63%) · 588/1479 (39.76%) · 15.24 · 0|
|test6|全拼|210/633 (33.18%) · 365/633 (57.66%) · 28.76 · 6|249/633 (39.34%) · 408/633 (64.45%) · 27.27 · 3|247/633 (39.02%) · 384/633 (60.66%) · 28.73 · 6|
|test6|混拼|44/633 (6.95%) · 119/633 (18.80%) · 28.09 · 5|58/633 (9.16%) · 147/633 (23.22%) · 28.26 · 6|65/633 (10.27%) · 140/633 (22.12%) · 30.16 · 8|
|test6|簡拼|4/633 (0.63%) · 8/633 (1.26%) · 28.44 · 3|7/633 (1.11%) · 12/633 (1.90%) · 27.62 · 3|7/633 (1.11%) · 10/633 (1.58%) · 30.61 · 8|
|test6|合計|258/1899 (13.59%) · 492/1899 (25.91%) · 28.44 · 14|314/1899 (16.54%) · 567/1899 (29.86%) · 27.92 · 12|319/1899 (16.80%) · 534/1899 (28.12%) · 29.61 · 22|
|test7|全拼|264/652 (40.49%) · 417/652 (63.96%) · 26.76 · 1|250/652 (38.34%) · 406/652 (62.27%) · 27.14 · 5|244/652 (37.42%) · 404/652 (61.96%) · 24.95 · 0|
|test7|混拼|69/652 (10.58%) · 143/652 (21.93%) · 26.70 · 5|66/652 (10.12%) · 130/652 (19.94%) · 26.65 · 5|61/652 (9.36%) · 120/652 (18.40%) · 25.38 · 0|
|test7|簡拼|5/652 (0.77%) · 10/652 (1.53%) · 27.10 · 3|4/652 (0.61%) · 7/652 (1.07%) · 25.62 · 1|4/652 (0.61%) · 8/652 (1.23%) · 25.49 · 0|
|test7|合計|338/1956 (17.28%) · 570/1956 (29.14%) · 26.76 · 9|320/1956 (16.36%) · 543/1956 (27.76%) · 26.59 · 11|309/1956 (15.80%) · 532/1956 (27.20%) · 25.16 · 0|
|粵語三組|全拼|519/1520 (34.14%) · 888/1520 (58.42%) · 22.94 · 6|623/1520 (40.99%) · 1031/1520 (67.83%) · 23.33 · 3|646/1520 (42.50%) · 999/1520 (65.72%) · 23.87 · 6|
|粵語三組|混拼|159/1520 (10.46%) · 344/1520 (22.63%) · 22.81 · 5|202/1520 (13.29%) · 446/1520 (29.34%) · 23.42 · 6|219/1520 (14.41%) · 444/1520 (29.21%) · 23.96 · 8|
|粵語三組|簡拼|15/1520 (0.99%) · 28/1520 (1.84%) · 22.94 · 3|15/1520 (0.99%) · 40/1520 (2.63%) · 23.22 · 3|16/1520 (1.05%) · 40/1520 (2.63%) · 25.33 · 8|
|粵語三組|合計|693/4560 (15.20%) · 1260/4560 (27.63%) · 22.94 · 14|840/4560 (18.42%) · 1517/4560 (33.27%) · 23.31 · 12|881/4560 (19.32%) · 1483/4560 (32.52%) · 24.15 · 22|
|書面語三組|全拼|775/1545 (50.16%) · 1133/1545 (73.33%) · 22.26 · 1|726/1545 (46.99%) · 1105/1545 (71.52%) · 22.00 · 5|736/1545 (47.64%) · 1093/1545 (70.74%) · 21.49 · 1|
|書面語三組|混拼|281/1545 (18.19%) · 543/1545 (35.15%) · 22.71 · 9|250/1545 (16.18%) · 499/1545 (32.30%) · 21.61 · 5|252/1545 (16.31%) · 488/1545 (31.59%) · 21.83 · 1|
|書面語三組|簡拼|16/1545 (1.04%) · 37/1545 (2.39%) · 22.53 · 3|12/1545 (0.78%) · 26/1545 (1.68%) · 21.84 · 1|12/1545 (0.78%) · 31/1545 (2.01%) · 21.89 · 2|
|書面語三組|合計|1072/4635 (23.13%) · 1713/4635 (36.96%) · 22.43 · 13|988/4635 (21.32%) · 1630/4635 (35.17%) · 21.87 · 11|1000/4635 (21.57%) · 1612/4635 (34.78%) · 21.83 · 4|

## 回歸同交付

- x64 同 x86 各 221 項一般測試、3 項另啟測試同 18 個 panic 隔離案例通過。另通過 Python 22 項、Inno 隔離安裝流程 8 組、格式及 Clippy、桌面 TSF、XAML、密碼欄、滑鼠、全域剪貼簿快捷鍵、AppContainer、LPAC、模型缺失／損壞同缺詞庫回退。
- **兩次原驗收未過，係同一個書面語排名退步。** 桌面同沙盒嘅 92 鍵測試要求「年輕士兵展現出色的軍事才華曾效力於多個歐洲國家」排首位，實際排第二，首位係「效力與」。額外診斷將無調 jyu 改做 jyuv（jyu1），兩邊都回復首位，其餘智能輸入流程均通過。原測試冇改，亦冇用呢句調參。按粵語首選優先原則，保留 C 作本機測試包。
- 正式重建模型同實測 P 雜湊一致。由安裝包抽出模型、Broker、兩個 DLL 同建置檔逐一核對相同。未在使用中帳戶執行卸載／安裝。安裝包 SHA-256 `fb1cd23f00f37e8a71275983232a93c2f4c02bd13de21a54f7e787c0f754ad51`。

## 重建同驗證

正式模型只需原有七個來源同 CCPC Base 嘅 train.json。跟[重建說明](../../licenses/智能組句資料來源.md)操作即可。安裝包唔會附上實驗原文。完整實驗另需下列原始快照，放喺 `work/yue30`。Parquet 讀取使用 DuckDB 2.0.1，正式模型重建唔需要 DuckDB。

|本機檔名|上游路徑|SHA-256|
|---|---|---|
|21-train.json|Base train.json|38e6e62d3b73380d6222e8f458d4ca2d9ca72c31c8ba6c6faedc0001f7a90db6|
|21-validation.json|Base validation.json|1be5fbde9ae9186a2d16639165d14246a2e580c559f2696e685f5e4d10b7d57a|
|21-test.json|Base test.json|952e1b0fb4208feb8cfb4bf713720c5908c9e46279b55aa7c508cb75b9fff617|
|14.csv|opus/saamgwokjinji/metadata.csv|bdbee5e5cc54c6d233efce7a32a9a6d4951ee070f1feafac782a990c77c185f0|
|26-train.parquet|粵英 train.parquet|223afbefe005e7c95e7171de75d0f5dd67d94ea927265991d3825bee97f80ee2|
|27-train.parquet|粵日 train.parquet|c7e512f70a9d1afe71dab96ab4d65a53dad3c3ff36c8200cb9b211b637bd2f25|
|55-train.jsonl|data/train.jsonl|35b7bbedff3adddf079823f4255e87f5dadd77bfa4f154506f8bdd8651c0cf04d|

重跑完整實驗前，先從[本機存檔](../README.md#模型同評測)還原上輪嘅 `work/corpus30/{train.jsonl,dev.json,final.json}` 同 `work/candidate-model/expanded/final/corpus.jsonl`。基準 `base.bin` 為提交 `112a88a` 嘅 `assets/models/hk-candidate.bin`。實驗唔會改動正式模型。先用 validation-all.json 評測配方，揀定後先用 final.json。原有驗證案例分首 120 段同餘下 240 段兩批量度，重新執行可合併。最終案例 SHA-256 為 `6b169bdac103f2e645f44759084a12d1b87a7f6c7ccb46d67e1cb84e360d079a`。

~~~powershell
$w = 'work/yue30'
python -B scripts/smart/hk_experiment.py prepare p ps tr qa high mid
python -B scripts/smart/hk_benchmark.py prepare
$env:OXIDE_BENCH_ROWS = '1'
$env:OXIDE_SMART_BENCHMARK = "$w/validation-all.json"
foreach ($model in 'base','p','ps','tr','qa','high','mid') {
    $env:OXIDE_SMART_MODEL = "$w/$model.bin"
    $env:OXIDE_SMART_WEIGHTS = '0.8/0.4'
    cargo test --locked --offline --release --lib benchmark_held_out_sentences -- --ignored --nocapture *> "$w/validation-$model.log"
    if ($LASTEXITCODE) { throw $model }
}
$env:OXIDE_SMART_MODEL = "$w/p.bin"
$env:OXIDE_SMART_WEIGHTS = '0.7/0.5 0.9/0.3 0.6/0.3'
cargo test --locked --offline --release --lib benchmark_held_out_sentences -- --ignored --nocapture *> "$w/validation-tune.log"
if ($LASTEXITCODE) { throw 'tune' }
$env:OXIDE_SMART_BENCHMARK = "$w/final.json"
foreach ($item in 'A base 0.8/0.4','B p 0.8/0.4','C p 0.9/0.3') {
    $tag,$model,$env:OXIDE_SMART_WEIGHTS = $item.Split(' ')
    $env:OXIDE_SMART_MODEL = "$w/$model.bin"
    cargo test --locked --offline --release --lib benchmark_held_out_sentences -- --ignored --nocapture *> "$w/final-$tag.log"
    if ($LASTEXITCODE) { throw $tag }
}
python -X utf8 scripts/smart/hk_benchmark.py report
~~~

## 附件來源逐項篩查

表中「未核實」表示本輪冇足夠依據納入，唔代表資料永久不可用。按原清單編號，HK Content Corpus 嘅八個子來源同樣按原文權利篩查。

|編號|原始入口|判斷|
|---|---|---|
|1|[Cantonese Sentences](https://huggingface.co/datasets/raptorkwok/cantonese_sentences)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|2|[HK Content Corpus](https://zenodo.org/records/16882352)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|3|[LIHKG Corpus](https://huggingface.co/datasets/AlienKevin/LIHKG)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|4|[粵文維基百科](https://dumps.wikimedia.org/zh_yuewiki/)|涉及維基或作品個別授權；百科文本亦有同外部保留集同源嘅風險，未採用|
|5|[Wiki-Yue High Quality](https://huggingface.co/datasets/ming030890/wiki-yue-high-quality)|涉及維基或作品個別授權；百科文本亦有同外部保留集同源嘅風險，未採用|
|6|[Cantonese Web Data](https://huggingface.co/datasets/jed351/Cantonese-Web-Data)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|7|[香港立法會語料](https://huggingface.co/datasets/laubonghaudoi/legco-speech)|轉寫集標 CC0，原始會議影片再利用範圍未釐清。7、10 係同源，67 係原站|
|8|[YueData](https://aclanthology.org/2025.findings-emnlp.102/)|論文授權唔等於取得整批轉錄文字再發佈權|
|9|[Cantonese LLM Data](https://huggingface.co/datasets/Zeteng/cantonese-llm-data)|NC 或 ND 限制，唔納入可自由再發佈產品|
|10|[香港立法會語音](https://huggingface.co/datasets/laubonghaudoi/legco-speech)|轉寫集標 CC0，原始會議影片再利用範圍未釐清。7、10 係同源，67 係原站|
|11|[WenetSpeech-Yue](https://huggingface.co/datasets/ASLP-lab/WenetSpeech-Yue)|NC 或 ND 限制，唔納入可自由再發佈產品|
|12|[Mozilla Common Voice](https://mozilladatacollective.com/datasets/cmu5x3i5w00d6o107yvwox9lg)|Common Voice 未取得相應版本及使用條款一致嘅可核實粵語快照|
|13|[IARPA Babel Cantonese](https://catalog.ldc.upenn.edu/LDC2016S02)|須另取得資料授權或簽署申請|
|14|[張悅楷講古](https://huggingface.co/datasets/CanCLID/zoengjyutgaai)|實測 CC0《三國演義》逐句文本；唔使用其他現代作品或音頻|
|15|[MDCC](https://github.com/HLTCHKUST/cantonese-asr)|須另取得資料授權或簽署申請|
|16|[CantoMap](https://github.com/gwinterstein/CantoMap)|原站指對話錄音及轉錄須學術申請，程式碼 GPL 唔代替資料許可|
|17|[SpiCE Corpus](https://spice-corpus.readthedocs.io/en/stable/)|未核實可再發佈模型嘅原始文本授權，未用|
|18|[SBS Cantonese](https://huggingface.co/datasets/AlienKevin/sbs_cantonese)|NC 或 ND 限制，唔納入可自由再發佈產品|
|19|[CanTone](https://huggingface.co/datasets/AlienKevin/cantone)|字音、詞表、工具或頻次資料，唔當作獨立連續語料|
|20|[MYCanCor](https://github.com/liesenf/MYCanCor)|未核實可再發佈模型嘅原始文本授權，未用|
|21|[Cantonese-Chinese Parallel Corpus Base](https://huggingface.co/datasets/raptorkwok/cantonese-chinese-parallel-corpus-base)|採 Base 嘅 CC0 快照，只用 train 嘅 yue 欄訓練，另兩個分割分別驗證及測試|
|22|[Cantonese-Chinese Parallel Corpus](https://huggingface.co/datasets/raptorkwok/cantonese-chinese-parallel-corpus)|NC 或 ND 限制，唔納入可自由再發佈產品|
|23|[HKAllen Parallel Corpus](https://huggingface.co/datasets/HKAllen/cantonese-chinese-parallel-corpus)|涉及維基或作品個別授權；百科文本亦有同外部保留集同源嘅風險，未採用|
|24|[Words.hk Parallel Corpus](https://github.com/ayaka14732/wordshk-parallel-corpus)|粵典及其平行集另有非商業資料條款，唔延伸現有字頻用途|
|25|[Tatoeba](https://tatoeba.org/en/downloads)|保留原有訓練切分，唔重複加入|
|26|[Pangeanic Cantonese-English](https://huggingface.co/datasets/Pangeanic/Cantonese-English-Machine-Translation-Corpus-text)|實測 CC BY 4.0 粵語 source 欄，排除非粵語標記句，譯文獨立計數|
|27|[Pangeanic Cantonese-Japanese](https://huggingface.co/datasets/Pangeanic/Cantonese-Japanese-Machine-Translation-Corpus-text)|實測 CC BY 4.0 粵語 source 欄，排除非粵語標記句，譯文獨立計數|
|28|[EMCJ Corpus](https://corpus.eduhk.hk/EMCJCorpus/)|未核實可再發佈模型嘅原始文本授權，未用|
|29|[Cantonese-Mandarin Translations](https://modelscope.cn/datasets/pengzhendong/cantonese-mandarin-translations)|NC 或 ND 限制，唔納入可自由再發佈產品|
|30|[HKCanCor 香港粵語語料庫](https://github.com/fcbond/hkcancor)|保留原有訓練切分，唔重複加入|
|31|[HKCC 二十世紀中期香港粵語語料庫](https://hkcc.eduhk.hk/)|未核實可再發佈模型嘅原始文本授權，未用|
|32|[Contemporary Spoken Cantonese Corpus](https://cscc.netlify.app/)|未核實可再發佈模型嘅原始文本授權，未用|
|33|[Hong Kong Mid-1990s Newspaper Column Corpus](https://hkmncc.netlify.app/)|未核實可再發佈模型嘅原始文本授權，未用|
|34|[PolyU Corpus of Spoken Chinese](https://libguides.lib.cuhk.edu.hk/cantonese_studies/E_Resources)|未核實可再發佈模型嘅原始文本授權，未用|
|35|[香港粵語英語外來詞語料](https://libguides.lib.cuhk.edu.hk/cantonese_studies/E_Resources)|未核實可再發佈模型嘅原始文本授權，未用|
|36|[Child Heritage Chinese Corpus](https://talkbank.org/0share/rules.html)|共用 TalkBank 入口，CC BY-NC-SA 及商業模型限制，唔加入|
|37|[Guthrie Bilingual Corpus](https://talkbank.org/0share/rules.html)|共用 TalkBank 入口，CC BY-NC-SA 及商業模型限制，唔加入|
|38|[HKU-70 Corpus](https://talkbank.org/0share/rules.html)|共用 TalkBank 入口，CC BY-NC-SA 及商業模型限制，唔加入|
|39|[Lee-Wong-Leung Corpus](https://talkbank.org/0share/rules.html)|共用 TalkBank 入口，CC BY-NC-SA 及商業模型限制，唔加入|
|40|[EACMC Corpus](https://talkbank.org/0share/rules.html)|共用 TalkBank 入口，CC BY-NC-SA 及商業模型限制，唔加入|
|41|[Yip-Matthews Bilingual Corpus](https://talkbank.org/0share/rules.html)|共用 TalkBank 入口，CC BY-NC-SA 及商業模型限制，唔加入|
|42|[粵典 Words.hk](https://words.hk/faiman/analysis/)|粵典及其平行集另有非商業資料條款，唔延伸現有字頻用途|
|43|[CC-Canto](https://www.cccanto.org/)|字音、詞表、工具或頻次資料，唔當作獨立連續語料|
|44|[Rime Cantonese](https://github.com/rime/rime-cantonese)|字音、詞表、工具或頻次資料，唔當作獨立連續語料|
|45|[Cifu](https://github.com/gwinterstein/Cifu)|字音、詞表、工具或頻次資料，唔當作獨立連續語料|
|46|[香港語言學學會粵拼詞表](https://corpus.eduhk.hk/JPwordlist/)|字音、詞表、工具或頻次資料，唔當作獨立連續語料（原入口未能直接讀取）|
|47|[ToJyutping](https://github.com/CanCLID/ToJyutping)|字音、詞表、工具或頻次資料，唔當作獨立連續語料|
|48|[PyCantonese](https://pycantonese.org/)|字音、詞表、工具或頻次資料，唔當作獨立連續語料|
|49|[G2P Cantonese Aggregate](https://huggingface.co/datasets/Naozumi0512/g2p-Cantonese-aggregate)|字音、詞表、工具或頻次資料，唔當作獨立連續語料|
|50|[十九世紀粵語基督教典籍資料庫](https://www.polyu.edu.hk/cbs/hkchristdb/)|歷史文本，同現代香港輸入差距大，亦未確認電子版授權|
|51|[早期粵語口語文獻資料庫](https://database.shss.hkust.edu.hk/Candbase/)|歷史文本，同現代香港輸入差距大，亦未確認電子版授權|
|52|[早期粵語標註語料庫](https://database.shss.hkust.edu.hk/Cantag/)|歷史文本，同現代香港輸入差距大，亦未確認電子版授權|
|53|[早期粵語聖經資料庫](https://corpus.eduhk.hk/cantobible/)|歷史文本，同現代香港輸入差距大，亦未確認電子版授權|
|54|[Lingnaam Cantonese CoT QA](https://huggingface.co/datasets/CanCLID/lingnaam-cantonese-cot-qa)|NC 或 ND 限制，唔納入可自由再發佈產品|
|55|[Cantonese QA Instructions](https://huggingface.co/datasets/him0413/cantonese-qa-instructions)|實測 MIT 合成問答，只讀 train，獨立加權|
|56|[Cantonese Prototype Roleplay](https://huggingface.co/datasets/AhYin/Cantonese-Prototype-Roleplay-Dataset)|NC 或 ND 限制，唔納入可自由再發佈產品|
|57|[Yue-Benchmark](https://huggingface.co/datasets/BillBao/Yue-Benchmark)|基準評測資料，唔訓練|
|58|[HKMMLU](https://huggingface.co/datasets/chuxuecao/HKMMLU)|基準評測資料，唔訓練|
|59|[Yue-STS](https://huggingface.co/datasets/hon9kon9ize/yue-sts)|基準評測資料，唔訓練|
|60|[Multimodal Yue Benchmark](https://huggingface.co/datasets/J017athan/Multimodal-Yue-Benchmark)|基準評測資料，唔訓練|
|61|[連登](https://lihkg.com/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|62|[高登](https://forum.hkgolden.com/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|63|[香港討論區](https://www.discuss.com.hk/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權（原入口未能直接讀取）|
|64|[親子王國](https://www.baby-kingdom.com/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|65|[OpenRice](https://www.openrice.com/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權（原入口未能直接讀取）|
|66|[香港電台](https://www.rthk.hk/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|67|[香港立法會](https://www.legco.gov.hk/)|轉寫集標 CC0，原始會議影片再利用範圍未釐清。7、10 係同源，67 係原站（原入口未能直接讀取）|
|68|[香港記憶](https://www.hkmemory.hk/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|69|[SBS Cantonese](https://www.sbs.com.au/language/chinese/zh-hant)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|70|[YouTube](https://www.youtube.com/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|
|71|[Internet Archive](https://archive.org/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權（原入口未能直接讀取）|
|72|[維基文庫](https://zh.wikisource.org/)|涉及維基或作品個別授權；百科文本亦有同外部保留集同源嘅風險，未採用|
|73|[Common Crawl](https://commoncrawl.org/)|聚合或平台，未核實逐篇改編再發佈權；唔用平台標籤代替原作者授權|

另外七個搜尋入口只用作索引，唔另計語料。

- [Hugging Face 粵語](https://huggingface.co/datasets?language=language:yue)
- [CanCLID](https://huggingface.co/CanCLID/datasets)
- [Awesome Cantonese NLP](https://github.com/CanCLID/awesome-cantonese-nlp)
- [中大粵語研究資源](https://libguides.lib.cuhk.edu.hk/cantonese_studies/E_Resources)
- [Zenodo](https://zenodo.org/search?q=cantonese)
- [粵語參考資料大全](https://github.com/wordshk/yue_references)
- [ModelScope](https://modelscope.cn/datasets)
