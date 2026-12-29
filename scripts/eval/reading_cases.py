"""為離線讀音評分實驗準備獨立粵拼清單，唔覆寫正式評測。"""
import hashlib
import json
from pathlib import Path

from fragments import original_boundaries, unique_spans

root = Path("tests/corpus")
out = Path("work/reading")
out.mkdir(parents=True, exist_ok=True)
chars = json.loads(Path("assets/templates/jyut6ping3.chars.dict.csv.json").read_bytes())
cases = []
for group in ("cantonese", "chinese"):
    raw = (root / f"{group}.txt").read_bytes()
    rows = json.loads((root / f"{group}-inputs.json").read_bytes())
    meta = json.loads((root / f"{group}-input-metadata.json").read_bytes())
    assert hashlib.sha256(raw).hexdigest() == meta["sha256"]
    lengths = [len(r["code"]) for r in rows]
    assert (len(rows), min(lengths), max(lengths)) == (meta["segments"], meta["min_keys"], meta["max_keys"])
    boundaries = original_boundaries(raw.decode("utf-8-sig"), rows)
    seen = set()
    offset = 0
    for i, r in enumerate(rows):
        text = r["text"]
        y = r["jyutping"].split()
        assert r["code"] == "".join(y)
        for c, unit in zip(text, y, strict=True):
            assert any(k[:-1] == unit for k in chars[c]), (c, unit)
        for kind, a, b in [("句", 0, len(text)), *((str(b-a), a, b) for a, b in unique_spans(text, offset, boundaries, seen))]:
            units = y[a:b]
            forms = ["".join(units), "".join(u[0] if j % 3 == 1 else u for j, u in enumerate(units)), "".join(u[0] for u in units)]
            cases.append(dict(group=group, row=i, kind=kind, text=text[a:b], y=forms))
        offset += len(text)
(out / "cases.json").write_bytes(json.dumps(cases, ensure_ascii=False).encode())
