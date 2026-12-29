"""由原文和逐字無調讀音產生固定評測清單，不按候選結果篩選。"""

import collections
import hashlib
import json
import re
import sys
from pathlib import Path

from fragments import original_boundaries, unique_spans

w = Path("work/current")
sys.path.insert(0, str(w.parent / "rebuild/lib"))
from pypinyin import lazy_pinyin

root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("tests/corpus")
w.mkdir(parents=True, exist_ok=True)
chars = json.loads(
    Path("assets/templates/jyut6ping3.chars.dict.csv.json").read_text(encoding="utf8")
)
luna = collections.defaultdict(set)
for line in (
    (w.parent / "rebuild/stock/shared/luna_pinyin.dict.yaml").read_text(encoding="utf8").splitlines()
):
    fields = line.split("\t")
    if len(fields) >= 2 and len(fields[0]) == 1:
        luna[fields[0]].add(fields[1])
cases = []


def forms(units):
    return [
        "".join(units),
        "".join(u[0] if i % 3 == 1 else u for i, u in enumerate(units)),
        "".join(u[0] for u in units),
    ]


for group in ("cantonese", "chinese"):
    raw = (root / (group + ".txt")).read_bytes()
    meta = json.loads((root / (group + "-input-metadata.json")).read_text())
    assert hashlib.sha256(raw).hexdigest() == meta["sha256"]
    rows = json.loads((root / (group + "-inputs.json")).read_text(encoding="utf8"))
    boundaries = original_boundaries(raw.decode("utf-8-sig"), rows)
    offset = 0
    assert len(rows) == meta["segments"] and all(r["split"] == group for r in rows)
    missing = collections.Counter()
    seen = set()
    for i, r in enumerate(rows):
        t = r["text"]
        y = r["jyutping"].split()
        m = [
            "di" if c == "哋" else u.replace("ü", "v")
            for c, u in zip(t, lazy_pinyin(t), strict=True)
        ]
        assert len(y) == len(t) == len(m) and "".join(y) == r["code"]
        for c, v in zip(t, m):
            if v not in luna[c]:
                missing[c + v] += 1
        for c, v in zip(t, y):
            if not any(k[:-1] == v for k in chars.get(c, {})):
                missing[c + v] += 1

        def add(kind, start, end):
            a, b = y[start:end], m[start:end]
            assert all(re.fullmatch("[a-z]+", u) for u in a + b), (t, a, b)
            cases.append(
                dict(
                    group=group,
                    row=i,
                    start=start,
                    kind=kind,
                    text=t[start:end],
                    y=forms(a),
                    m=forms(b),
                    context=t[max(0, start - 2) : start],
                )
            )

        add("句", 0, len(t))
        for start, end in unique_spans(t, offset, boundaries, seen):
            add(str(end - start), start, end)
        add("前文", len(t) - 1, len(t))
        offset += len(t)
    print(group, len(rows), missing, flush=True)
    if missing:
        raise ValueError("請先核對缺少嘅字音")
(w / "cases.json").write_text(json.dumps(cases, ensure_ascii=False), encoding="utf8")
