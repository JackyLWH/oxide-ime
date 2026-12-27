"""將本次量度數值同載入證據保存為 JSON，唔需要永久保留除錯日誌。"""

import json
import re
import sys
from hashlib import sha256
from pathlib import Path

root = Path("work/current")


def log(name):
    return (root.parent / "rebuild" / f"{name}.log").read_text(encoding="utf-8-sig")


def rime_evidence(scheme):
    probe = log(scheme)
    mapping = log(scheme + "-map")
    model = "zh-hant-t-essay-bgw"
    if not (
        f"use grammar: {model}" in probe
        and re.search(r"gram_db\.cc:\d+\] loading gram db: .*zh-hant-t-essay-bgw\.gram", probe)
        and re.search(r"gram_db\.cc:\d+\] found double array image", probe)
        and f"{model}.gram" in mapping
        and scheme in mapping
    ):
        raise ValueError(f"{scheme} 缺少八股文載入證據")
    return {
        "language": model,
        "double_array": int(re.search(r"gram_db\.cc:\d+\] found double array image of size (\d+)", probe)[1]),
        "mapped_bytes": int(re.search(r"rss=(\d+)", mapping)[1]),
    }


def fingerprint(path):
    return sha256(path.read_bytes()).hexdigest()


if sys.argv[1:] == ["--no-fuzzy-only"]:
    # 只用既有語料同基準，唔讀取或重建 Rime 部署同 Windows 量度日誌。
    manifest = root / "measurements.json"
    metrics = json.loads(manifest.read_text(encoding="utf8"))
    result = "oxide_no_fuzzy.jsonl"
    for name, digest in metrics["sources"].items():
        if fingerprint(Path(name)) != digest:
            raise ValueError(f"評測來源已變更：{name}")
    for name, digest in metrics["inputs"].items():
        if name != result and fingerprint(root / name) != digest:
            raise ValueError(f"基準已變更：{name}")
    cases = json.loads((root / "cases.json").read_text(encoding="utf8"))
    with (root / result).open(encoding="utf8") as stream:
        for rnd in range(2):
            for i, case in enumerate(cases):
                for j in range(2 if case["kind"] == "前文" else 3):
                    row = json.loads(next(stream))
                    if row[:3] != [rnd, i, j] or len(row[5]) > 9:
                        raise ValueError(f"案例次序或候選數量有誤：{rnd}, {i}, {j}")
        if stream.read():
            raise ValueError("對照組有多餘案例")
    metrics["inputs"][result] = fingerprint(root / result)
    manifest.write_text(json.dumps(metrics, ensure_ascii=False, indent=2), encoding="utf8")
    sys.exit(0)

ipc = log("ipc")
version = Path("release-version.txt").read_text(encoding="utf8").strip()
binaries = [
    f"oxide_ime_{version}.dll", f"oxide_ime_{version}_x86.dll",
    f"oxide_ime_broker_{version}.exe", f"oxide_ime_maintenance_{version}.exe",
]
metrics = {
    "measured_binaries": {
        **{name: fingerprint(Path("outputs") / name) for name in binaries},
        "rime.dll": log("rime-sha256").strip(),
    },
    "sources": {
        file.as_posix(): fingerprint(file)
        for folder in (Path("work/sources"), Path("work/eval-input"), Path("assets/templates"), Path("assets/models"))
        for file in sorted(folder.rglob("*")) if file.is_file()
    },
    "rime_data": {
        file.relative_to(root.parent / "rebuild/stock/shared").as_posix(): fingerprint(file)
        for file in sorted((root.parent / "rebuild/stock/shared").rglob("*")) if file.is_file()
    },
    "models": {s: rime_evidence(s) for s in ("jyut6ping3", "luna_pinyin")},
    "memory": re.findall(r"工作集 ([\d.]+) MiB，私有認可 ([\d.]+)", ipc),
    "ipc": [row.split() for row in ipc.splitlines() if row.startswith(("first ", "warm "))],
    "lookup": [row.split()[1:] for row in log("lookup").splitlines() if row.startswith("ns ")],
    "tsf": [
        re.findall(r"更新（(\w+)，(\d+) 筆）　P50 ([\d.]+) ms，P95 ([\d.]+) ms，P99 [\d.]+ ms，(\d+) 筆", log(f"tsf{i}"))
        for i in (1, 2)
    ],
    "inputs": {
        name: fingerprint(root / name)
        for name in ("cases.json", "overlap.json", "oxide.jsonl", "oxide_no_fuzzy.jsonl", "jyut6ping3.jsonl", "luna_pinyin.jsonl")
    },
}
if len(metrics["lookup"]) != 11 or len(metrics["memory"]) != 12 or any(len(r) != 6 for r in metrics["tsf"]):
    raise ValueError("量度未完成")
(root / "measurements.json").write_text(json.dumps(metrics, ensure_ascii=False, indent=2), encoding="utf8")
