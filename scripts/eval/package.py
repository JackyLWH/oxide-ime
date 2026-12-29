"""封裝兩份 Oxide、四份 Rime 逐例結果、案例同量度清單。"""
from hashlib import sha256
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED

from results import MANIFEST, ROOT, fingerprint, load_metrics

version = Path("release-version.txt").read_text(encoding="utf8").strip()
metrics = load_metrics()
for name, digest in metrics["measured_binaries"].items():
    if name != "rime.dll":
        if version not in name or fingerprint(Path("outputs") / name) != digest:
            raise ValueError(f"量度組建唔一致：{name}")
for name, digest in metrics["sources"].items():
    if name.startswith(("tests/corpus/", "assets/")) and fingerprint(Path(name)) != digest:
        raise ValueError(f"來源有變：{name}")
expected = {**metrics["inputs"], MANIFEST.name: fingerprint(MANIFEST)}
target = Path("outputs") / f"OxideIme-Benchmark-{version}.zip"
temp = target.with_suffix(".zip.tmp")
try:
    with ZipFile(temp, "w", compression=ZIP_DEFLATED, compresslevel=6) as bundle:
        for name in expected:
            bundle.write(ROOT / name, name)
    with ZipFile(temp) as bundle:
        if bundle.namelist() != list(expected):
            raise ValueError("壓縮檔清單不符")
        for name, digest in expected.items():
            if sha256(bundle.read(name)).hexdigest() != digest:
                raise ValueError(f"封裝後雜湊不符：{name}")
    temp.replace(target)
finally:
    temp.unlink(missing_ok=True)
print(target, fingerprint(target))
