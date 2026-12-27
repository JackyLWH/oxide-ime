"""由原始逐例結果生成報告表格。首輪逐例計分，兩輪量延遲同穩定性。"""

import json
import math
from hashlib import sha256
from collections import defaultdict
from pathlib import Path
from statistics import median

w = Path("work/current")
cases = json.loads((w / "cases.json").read_text(encoding="utf8"))
exact, inside = map(set, json.loads((w / "overlap.json").read_text(encoding="utf8")))
oxide_modes = {"oxide": "開", "oxide_no_fuzzy": "關"}
names = {
    "oxide": "Oxide 粵拼（模糊音開）",
    "oxide_no_fuzzy": "Oxide 粵拼（模糊音關）",
    "jyut6ping3": "Rime 粵拼＋八股文",
    "luna_pinyin": "朙月拼音＋八股文",
}
groups = {"cantonese": "粵語測試語料", "chinese": "書面語測試語料"}
modes = ["全拼", "混拼", "簡拼"]
rows = defaultdict(list)
out = []


def title(s):
    out.extend(["", "## " + s, ""])


def table(header):
    out.extend(["", "|" + header + "|", "|" + "---|" * (header.count("|") + 1)])


def line(*cells):
    out.append("|" + "|".join(map(str, cells)) + "|")


def rate(a, b):
    precision = 4 if 0 < 100 * a / b < 0.005 else 2
    return f"{a}/{b}（{100 * a / b:.{precision}f}%）"


def p(xs, q):
    return sorted(xs)[math.ceil(q * len(xs)) - 1]


def timing(xs):
    return f"{median(xs):.3f} / {p(xs, 0.95):.3f}"


def score(records):
    n = len(records)
    return [rate(sum(0 < r[0] <= k for r in records), n) for k in (1, 9)]


def detail(records, scheme):
    n = len(records)
    return [
        *score(records),
        rate(sum(r[1] == "time" for r in records), n)
        if scheme in oxide_modes
        else "不適用",
        rate(sum(r[1] not in ("ok", "time") for r in records), n),
        timing([us / 1000 for r in records for us in r[2]]),
    ]


def hash_candidates(values):
    return sha256(json.dumps(values, ensure_ascii=False).encode()).digest()


metrics = json.loads((w / "measurements.json").read_text(encoding="utf8"))
for scheme in names:
    if scheme + ".jsonl" not in metrics["inputs"]:
        raise ValueError(f"缺少已核對嘅評測結果：{scheme}")
for filename, digest in metrics["inputs"].items():
    if sha256((w / filename).read_bytes()).hexdigest() != digest:
        raise ValueError(f"評測資料唔屬於同一輪：{filename}")
repeat = {}
for scheme in names:
    if scheme not in oxide_modes:
        proof = metrics["models"][scheme]
        assert proof["language"] == "zh-hant-t-essay-bgw"
        assert proof["mapped_bytes"] > 0 and proof["double_array"] > 0
    first = {}
    changed = 0
    n = 0
    with (w / (scheme + ".jsonl")).open(encoding="utf8") as f:
        for raw in f:
            rnd, i, j, status, us, values = json.loads(raw)
            assert 0 <= i < len(cases) and us >= 0
            case = cases[i]
            assert rnd in (0, 1) and len(values) <= 9
            kind = case["kind"]
            assert scheme in oxide_modes or kind != "前文"
            assert 0 <= j < (2 if kind == "前文" else 3)
            t = case["text"]
            rank = values.index(t) + 1 if status == "ok" and t in values else 0
            key = (i, j)
            if rnd == 0:
                assert key not in first
                record = (rank, status, [us])
                first[key] = (hash_candidates(values), record)
                rows[scheme, case["group"], kind, j].append(record)
            else:
                values0, record = first[key]
                assert len(record[2]) == 1
                record[2].append(us)
                changed += int(values0 != hash_candidates(values) or record[1] != status)
                n += 1
    assert (
        n
        == len(first)
        == sum(
            3 if c["kind"] != "前文" else 2 if scheme in oxide_modes else 0 for c in cases
        )
    )
    repeat[scheme] = rate(changed, n)


def gather(scheme, kind):
    return [r for g in groups for j in range(3) for r in rows[scheme, g, kind, j]]


title("整體命中")
out.append(
    "合併兩份語料，每個目標嘅三種拼寫各佔一次。片段另計，唔同整段混合。每格為命中數／測試數及百分比。"
)
table("範圍|方案|Top-1|Top-9")
for kind in ("句", "2", "3", "4"):
    for scheme, name in names.items():
        line(
            "整段" if kind == "句" else kind + "字片段",
            name,
            *score(gather(scheme, kind)),
        )
title("模糊音對照")
out.append("每組合併全拼、混拼及簡拼。前文預測另外量度。延遲係兩輪離線引擎時間中位數 / P95，單位為毫秒。")
table("語域|範圍|模糊音|Top-1|Top-9|逾時|其他失敗|引擎 ms")
for g, label in groups.items():
    for kind in ("句", "2", "3", "4"):
        for scheme, fuzzy in oxide_modes.items():
            records = [r for j in range(3) for r in rows[scheme, g, kind, j]]
            line(label, "整段" if kind == "句" else kind + "字片段", fuzzy, *detail(records, scheme))
title("語料核對")
table("語域|目標|數量|完整訓練片段|訓練片段包含目標（含完整）")
for g, label in groups.items():
    for k in ("句", "2", "3", "4"):
        texts = [c["text"] for c in cases if c["group"] == g and c["kind"] == k]
        line(
            label,
            k if k == "句" else k + "字片段",
            len(texts),
            sum(t in exact for t in texts),
            sum(t in inside for t in texts),
        )
title("整段輸入")
out.append(
    "逾時同其他失敗（空候選或請求失敗）分開計，兩者都計入命中率分母。有候選但答案不符只計未命中。末欄係兩輪引擎時間嘅中位數 / P95（ms）。"
)
for g, label in groups.items():
    out.append("\n### " + label + "整段")
    table("拼寫|方案|Top-1|Top-9|逾時|其他失敗|引擎 ms")
    for j, mode in enumerate(modes):
        for s, name in names.items():
            line(mode, name, *detail(rows[s, g, "句", j], s))
title("二至四字片段命中率")
out.append("每份語料獨立去重，保留片段第一次出現時嘅讀音。逐個片段單獨輸入，唔提供前文。")
for g, label in groups.items():
    out.append("\n### " + label + "片段")
    table("字數|拼寫|方案|Top-1|Top-9|逾時|其他失敗|引擎 ms")
    for k in ("2", "3", "4"):
        for j, mode in enumerate(modes):
            for s, name in names.items():
                line(k, mode, name, *detail(rows[s, g, k, j], s))
title("Oxide 前文預測")
out.append(
    "每段取最後一字嘅全拼，分別關閉同開啟候選預測。提供同一段前面最多兩個正確漢字，模擬已上屏前文。Rime 兩方案冇相同嘅 Oxide 前文入口，呢項不適用。"
)
table("語域|前文預測|模糊音|Top-1|Top-9|逾時|其他失敗|引擎 ms")
for g, label in groups.items():
    for j in [0, 1]:
        for scheme, fuzzy in oxide_modes.items():
            line(label, ["關", "開"][j], fuzzy, *detail(rows[scheme, g, "前文", j], scheme))
title("重複量度")
out.append(
    "兩輪前九項內容、次序或狀態有變嘅請求比例（Oxide 包括前文測試）為 "
    + "、".join(names[k] + " " + v for k, v in repeat.items())
    + "。"
)
title("Windows 同離線延遲")
ipc = metrics["ipc"]
ram = metrics["memory"]
assert len(ram) == 12
out.append(
    "12 次全新 Broker 程序暖機後嘅記憶體中位數，工作集 %.1f MiB，私人提交量 %.1f MiB。唔包括宿主、Maintenance 或磁碟快取。"
    % tuple(median(map(float, x)) for x in zip(*ram))
)
table("Broker 首項|啟動至有效答案 ms|首次成功往返 ms|暖機往返 ms")
for kind in ("字", "句"):
    first = [list(map(float, values)) for tag, k, *values in ipc if tag == "first" and k == kind]
    warm = [float(v) / 1000 for tag, k, *values in ipc if tag == "warm" and k == kind for v in values]
    assert len(first) == 6 and len(warm) == 360
    line(
        "hongvv" if kind == "字" else "neihou",
        timing([x[0] for x in first]),
        timing([x[1] / 1000 for x in first]),
        timing(warm),
    )
out.append(
    "\n每格為中位數 / P95，每種首項 6 次（P95 即最大值），暖機各 360 次。程序啟動起計，每隔約 2 ms 再試至取得有效答案；首次成功往返只計最後一次請求。每次重新連接命名管道，無清除 Windows 檔案快取。"
)
table("離線操作|樣本數|P50 ms|P95 ms")
for label, n, a, b in metrics["lookup"]:
    line(label, n, f"{int(a) / 1e6:.4f}", f"{int(b) / 1e6:.4f}")
out.append(
    "\nlookup 依次用倉頡 a、onf，速成 of、qo，筆劃 uiou、uioi，粵拼 ngo、si。wide 為大量候選。其餘係直接呼叫組句器，固定短碼重複 40 輪，唔包含介面。呢張表用排序後零起點索引 ⌊n×p⌋，其餘 P95 用最近秩。"
)
table("TSF 最後一鍵|第一輪 P50 / P95 ms|第二輪 P50 / P95 ms|未見目標 / 樣本")
logs = metrics["tsf"]
assert len(logs[0]) == len(logs[1]) == 6
for a, b in zip(*logs):
    assert a[0] == b[0]
    line(
        a[0],
        a[2] + " / " + a[3],
        b[2] + " / " + b[3],
        str(int(a[4]) + int(b[4])) + "/" + str(int(a[1]) + int(b[1])),
    )
out.append(
    "\nWindows TSF 隔離宿主量度暖機後最後一鍵至 UIElement 更新，包含輸入服務同實際 Broker 通訊，唔包括螢幕繪製。呢批短碼唔代表長句，亦唔可以直接同離線整段時間相減。"
)
path = Path("docs/benchmark.md")
marker = "<!-- results -->"
end_marker = "<!-- /results -->"
intro, generated = path.read_text(encoding="utf8").split(marker, 1)
_, reproduce = generated.split(end_marker, 1)
path.write_text(
    intro + marker + "\n" + "\n".join(out) + "\n\n" + end_marker + reproduce,
    encoding="utf8",
    newline="\n",
)
