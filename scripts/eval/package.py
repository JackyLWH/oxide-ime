"""只封裝當前版本嘅六組逐例結果、案例、重疊統計同量度清單。"""
from hashlib import sha256
import json
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED

root = Path("work/current")
version = Path("release-version.txt").read_text(encoding="utf8").strip()
schemes = ("oxide", "oxide_no_fuzzy", "jyut6ping3", "jyut6ping3_nine",
           "luna_pinyin", "luna_pinyin_nine")
names = ("cases.json", "overlap.json", *(s + ".jsonl" for s in schemes))
manifest = root / "measurements.json"
metrics = json.loads(manifest.read_bytes())
if set(metrics["inputs"]) != set(names):
    raise ValueError("量度清單同預期檔案唔一致")
for name, digest in metrics["measured_binaries"].items():
    if name != "rime.dll":
        if version not in name or sha256((Path("outputs") / name).read_bytes()).hexdigest() != digest:
            raise ValueError(f"量度組建唔一致：{name}")
for name, digest in metrics["sources"].items():
    if name.startswith(("tests/corpus/", "assets/")) and sha256(Path(name).read_bytes()).hexdigest() != digest:
        raise ValueError(f"來源有變：{name}")
expected = {**metrics["inputs"], manifest.name: sha256(manifest.read_bytes()).hexdigest()}
target = Path("outputs") / f"OxideIme-Benchmark-{version}.zip"
temp = target.with_suffix(".zip.tmp")
try:
    with ZipFile(temp, "w", compression=ZIP_DEFLATED, compresslevel=6) as bundle:
        for name in expected:
            bundle.write(root / name, name)
    with ZipFile(temp) as bundle:
        if bundle.namelist() != list(expected):
            raise ValueError("壓縮檔清單不符")
        for name, digest in expected.items():
            if sha256(bundle.read(name)).hexdigest() != digest:
                raise ValueError(f"封裝後雜湊不符：{name}")
    temp.replace(target)
finally:
    temp.unlink(missing_ok=True)
print(target, sha256(target.read_bytes()).hexdigest())
