#!/usr/bin/env python3
"""從固定版本的公開資料重建 Oxide IME 智能組句的詞表。"""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
from tempfile import NamedTemporaryFile
from urllib.request import Request, urlopen


ROOT = Path(__file__).resolve().parents[2]
RIME_REVISION = "f4fc87a8e7aff7450e4fe8edeef6cc03af1753db"
RIME_URL = f"https://raw.githubusercontent.com/rime/rime-cantonese/{RIME_REVISION}"
DICTIONARY = "jyut6ping3.words.dict.yaml"
ESSAY = "essay-cantonese.txt"
PUBLIC_READINGS_SHA = "db3f991ef276b8a4fa05d27757ac76fbbfa6e8f60e9000c6819132c53eeb3cd2"
SOURCES = (
    (DICTIONARY, f"{RIME_URL}/{DICTIONARY}", 5_933_635,
     "2a5fefcc3b64aa5bfba0e108ee752af13a5cd68c671db681861026fed8904811"),
    (ESSAY, f"{RIME_URL}/{ESSAY}", 2_919_789,
     "c165c3a5b540b2967da9ab777ca8bfcaec09bdc554914961ce5f158821a598cd"),
)

WORDS = "jyut6ping3.words.dict.csv.json"

def stage_bytes(path, data):
    temp_path = None
    try:
        with NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}.", delete=False) as staged:
            temp_path = Path(staged.name)
            staged.write(data)
    except OSError:
        if temp_path is not None:
            temp_path.unlink(missing_ok=True)
        raise
    return temp_path


def verified_source(cache_dir, source, offline):
    name, url, size, expected_sha = source
    path = cache_dir / name
    try:
        with path.open("rb") as cached:
            data = cached.read(size + 1)
        downloaded = False
    except FileNotFoundError:
        if offline:
            raise ValueError(f"Offline cache is missing {path}") from None
        request = Request(url, headers={"User-Agent": "Mozilla/5.0"})
        with urlopen(request, timeout=60) as response:
            data = response.read(size + 1)
        downloaded = True

    actual_sha = sha256(data).hexdigest()
    if len(data) != size or actual_sha != expected_sha:
        raise ValueError(
            f"{name}: SHA-256/size mismatch (expected {expected_sha}, {size} bytes; "
            f"read {actual_sha}, {len(data)} bytes). "
            f"Remove {path} and rerun without --offline to refresh the cache."
        )
    if downloaded:
        cache_dir.mkdir(parents=True, exist_ok=True)
        temp_path = stage_bytes(path, data)
        try:
            temp_path.replace(path)
        finally:
            temp_path.unlink(missing_ok=True)
    return path.resolve()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache-dir", type=Path, default=ROOT / "work/sources/words")
    parser.add_argument("--output-dir", type=Path, default=ROOT / "assets" / "templates")
    parser.add_argument("--maintenance", type=Path, help="path to the rebuilt Oxide IME maintenance EXE")
    parser.add_argument("--offline", action="store_true", help="use only verified cached sources")
    args = parser.parse_args()
    try:
        dictionary, essay = (verified_source(args.cache_dir, source, args.offline) for source in SOURCES)
        readings = ROOT / "assets/templates/jyut6ping3.chars.dict.csv.json"
        if sha256(readings.read_bytes()).hexdigest() != PUBLIC_READINGS_SHA:
            raise ValueError("Public character readings differ from the documented snapshot")
        maintenance = args.maintenance or ROOT / "work/build/cargo/release/oxide-ime-maintenance.exe"
        if not args.maintenance:
            command = ["cargo", "build", "--release", "--locked", "--features", "dictionary-build",
                       "--bin", "oxide-ime-maintenance"]
            if args.offline:
                command.append("--offline")
            subprocess.run(command, cwd=ROOT, check=True)
        args.output_dir.mkdir(parents=True, exist_ok=True)
        target = (args.output_dir / WORDS).resolve()
        with NamedTemporaryFile(dir=target.parent, delete=False) as staged:
            staged_path = Path(staged.name)
        staged_path.unlink()
        try:
            subprocess.run([str(maintenance.resolve()), "--rebuild-jyutping-words", str(dictionary),
                            str(essay), str(readings), str(staged_path)], check=True)
            data = staged_path.read_bytes()
            words = json.loads(data)
            staged_path.replace(target)
        finally:
            staged_path.unlink(missing_ok=True)
        print(f"{len(words):,} 詞，{sum(map(len, words.values())):,} 組詞條及讀音")
        print(f"{WORDS}\t{len(data)} bytes\t{sha256(data).hexdigest()}")
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"build-smart-data: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
