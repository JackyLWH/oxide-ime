"""正式評測嘅方案、逐例結果同量度清單。"""

import json
from hashlib import sha256
from pathlib import Path

ROOT = Path("work/current")
MANIFEST = ROOT / "measurements.json"
OXIDE = {"oxide": "開", "oxide_no_fuzzy": "關"}
DEFAULTS = ("jyut6ping3", "luna_pinyin")
NINE = tuple(s + "_nine" for s in DEFAULTS)
RIME = DEFAULTS + NINE
INPUTS = ("cases.json", *(s + ".jsonl" for s in (*OXIDE, *RIME)))


def iter_results(scheme, cases):
    """兩輪須用相同嘅案例同拼寫次序。只有 Oxide 測前文。"""
    with (ROOT / f"{scheme}.jsonl").open(encoding="utf8") as stream:
        for rnd in range(2):
            for i, case in enumerate(cases):
                context = case["kind"] == "前文"
                if context and scheme not in OXIDE:
                    continue
                for j in range(2 if context else 3):
                    raw = stream.readline()
                    if not raw:
                        raise ValueError(f"{scheme} 缺少案例：{rnd}, {i}, {j}")
                    row = json.loads(raw)
                    if row[:3] != [rnd, i, j] or len(row) != 6 or row[4] < 0 or len(row[5]) > 9:
                        raise ValueError(f"{scheme} 案例次序、延遲或候選數量有誤：{rnd}, {i}, {j}")
                    yield row
        if stream.read():
            raise ValueError(f"{scheme} 有多餘案例")


def fingerprint(path):
    h = sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def load_metrics(*, replacing=()):
    metrics = json.loads(MANIFEST.read_bytes())
    if set(metrics["inputs"]) != set(INPUTS):
        raise ValueError("量度清單同預期檔案唔一致")
    for name, digest in metrics["inputs"].items():
        if name not in replacing and fingerprint(ROOT / name) != digest:
            raise ValueError(f"評測資料雜湊不符：{name}")
    return metrics
