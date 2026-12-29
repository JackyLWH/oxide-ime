"""將本次量度數值同載入證據保存為 JSON，唔需要永久保留除錯日誌。"""

import json
import re
import sys
from pathlib import Path

from results import (
    DEFAULTS as defaults, INPUTS, MANIFEST, NINE as nine, RIME as rime_groups,
    ROOT as root, fingerprint, iter_results, load_metrics,
)


def log(name):
    return (root.parent / "rebuild" / f"{name}.log").read_text(encoding="utf-8-sig")


def rime_evidence(scheme):
    probe = log(scheme)
    mapping = log(scheme + "-map")
    model = "zh-hant-t-essay-bgw"
    limit = 9 if scheme in nine else 1
    expected = f"{scheme} max_sentences {limit}"
    if not (
        expected in probe.splitlines() and expected in mapping.splitlines()
        and f"use grammar: {model}" in probe
        and re.search(r"gram_db\.cc:\d+\] loading gram db: .*zh-hant-t-essay-bgw\.gram", probe)
        and re.search(r"gram_db\.cc:\d+\] found double array image", probe)
        and f"{model}.gram" in mapping
        and scheme in mapping
    ):
        raise ValueError(f"{scheme} 缺少八股文載入證據")
    return {
        "language": model,
        "max_sentences": limit,
        "double_array": int(re.search(r"gram_db\.cc:\d+\] found double array image of size (\d+)", probe)[1]),
        "mapped_bytes": int(re.search(r"rss=(\d+)", mapping)[1]),
    }


def shared_data(folder):
    shared = root.parent / "rebuild" / folder / "shared"
    return {p.relative_to(shared).as_posix(): fingerprint(p)
            for p in sorted(shared.rglob("*")) if p.is_file()}


def verify_nine(metrics):
    if (shared_data("stock-nine") != metrics["rime_data"]
            or log("rime-nine-sha256").strip() != metrics["measured_binaries"]["rime.dll"]):
        raise ValueError("九句組嘅 Rime DLL 或資料同預設組唔一致")


def update_results(metrics, schemes):
    cases = json.loads((root / "cases.json").read_bytes())
    for scheme in schemes:
        for _ in iter_results(scheme, cases):
            pass
        name = scheme + ".jsonl"
        metrics["inputs"][name] = fingerprint(root / name)
    MANIFEST.write_text(json.dumps(metrics, ensure_ascii=False, indent=2), encoding="utf8")


if sys.argv[1:] == ["--nine-only"]:
    metrics = load_metrics(replacing={s + ".jsonl" for s in nine})
    verify_nine(metrics)
    for scheme in defaults:
        if metrics["models"][scheme]["max_sentences"] != 1:
            raise ValueError(scheme)
    for scheme in nine:
        metrics["models"][scheme] = rime_evidence(scheme)
    update_results(metrics, nine)
    sys.exit(0)


if sys.argv[1:] in (["--no-fuzzy-only"], ["--fuzzy-only"]):
    # 只用既有語料同基準，唔讀取或重建 Rime 部署同 Windows 量度日誌。
    result = "oxide_no_fuzzy.jsonl" if sys.argv[1] == "--no-fuzzy-only" else "oxide.jsonl"
    metrics = load_metrics(replacing={result})
    for name, digest in metrics["sources"].items():
        if not name.startswith("work/") and fingerprint(Path(name)) != digest:
            raise ValueError(f"評測來源已變更：{name}")
    update_results(metrics, [Path(result).stem])
    sys.exit(0)

version = Path("release-version.txt").read_text(encoding="utf8").strip()
binaries = [
    f"oxide_ime_{version}.dll", f"oxide_ime_{version}_x86.dll",
    f"oxide_ime_broker_{version}.exe", f"oxide_ime_maintenance_{version}.exe",
]
snapshot = root.parent / "rebuild/performance.json"
release = {name: fingerprint(Path("outputs") / name) for name in binaries}
sources = {
    file.as_posix(): fingerprint(file)
    for folder in (Path("tests/corpus"), Path("assets/templates"), Path("assets/models"))
    for file in sorted(folder.rglob("*")) if file.is_file()
}
identity = {"release": release, "data": sources}
if sys.argv[1:] == ["--snapshot"]:
    snapshot.write_text(json.dumps(identity), encoding="utf8")
    sys.exit(0)
if json.loads(snapshot.read_bytes()) != identity:
    raise ValueError("量度期間 Release、字庫、模型或語料有變動")

ipc = log("ipc")
performance = {
    "memory": re.findall(r"工作集 ([\d.]+) MiB，私有認可 ([\d.]+)", ipc),
    "ipc": [row.split() for row in ipc.splitlines() if row.startswith(("first ", "warm "))],
    "lookup": [row.split()[1:] for row in log("lookup").splitlines() if row.startswith("ns ")],
    "tsf": [
        re.findall(r"更新（(\w+)，(\d+) 筆）　P50 ([\d.]+) ms，P95 ([\d.]+) ms，P99 [\d.]+ ms，(\d+) 筆", log(f"tsf{i}"))
        for i in (1, 2)
    ],
}
if sys.argv[1:] == ["--performance-only"]:
    metrics = load_metrics()
    if sources != {k: v for k, v in metrics["sources"].items() if not k.startswith("work/")}:
        raise ValueError("字庫、模型或測試語料同準確率量度唔一致")
    metrics["measured_binaries"] = {**release, "rime.dll": metrics["measured_binaries"]["rime.dll"]}
elif not sys.argv[1:]:
    metrics = {
        "measured_binaries": {**release, "rime.dll": log("rime-sha256").strip()},
        "sources": sources,
        "rime_data": shared_data("stock"),
        "models": {s: rime_evidence(s) for s in rime_groups},
        "inputs": {name: fingerprint(root / name) for name in INPUTS},
    }
    verify_nine(metrics)
    for name in ("grammar.yaml", "zh-hant-t-essay-bgw.gram"):
        metrics["sources"][f"work/sources/rime/{name}"] = metrics["rime_data"][name]
else:
    raise ValueError("參數無效")
metrics.update(performance)
if (len(metrics["lookup"]) != 11 or len(metrics["memory"]) != 12
        or any(len(r) != 6 or any(row[1] != "40" for row in r) for r in metrics["tsf"])
        or any(sum(row[:2] == [tag, kind] and len(row) == width for row in metrics["ipc"]) != count
               for kind in ("字", "句") for tag, width, count in (("first", 4, 6), ("warm", 32, 12)))):
    raise ValueError("量度未完成")
MANIFEST.write_text(json.dumps(metrics, ensure_ascii=False, indent=2), encoding="utf8")
