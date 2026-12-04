#!/usr/bin/env python3
"""從固定版本的公開資料重建 Oxide IME 智能組句的詞表。"""

import argparse
from hashlib import sha256
from itertools import islice
import json
from pathlib import Path
import re
import sys
from tempfile import NamedTemporaryFile
from urllib.request import Request, urlopen


ROOT = Path(__file__).resolve().parents[1]
RIME_REVISION = "259f0e48bba840c3a2e0d117539e96937f3d89bc"
RIME_URL = f"https://raw.githubusercontent.com/rime/rime-cantonese/{RIME_REVISION}"
DICTIONARY = "jyut6ping3.words.dict.yaml"
ESSAY = "essay-cantonese.txt"
PUBLIC_READINGS_SHA = "f9db483f86658e06f608517502f54bcd3d43f9b7e57cf9e1b83143ef107b1a07"
SOURCES = (
    (DICTIONARY, f"{RIME_URL}/{DICTIONARY}", 2_630_257,
     "54d174ad2bb997e4a678b7b076b84e4dc5914481b32467cdea3b43e88b7d5474"),
    (ESSAY, f"{RIME_URL}/{ESSAY}", 3_416_812,
     "d08836175f598219f43c2f2f9e12e12711212dbefe08d57b2eddb7a9d9f22a5d"),
)

HAN_WORD = re.compile(
    r"[\u3007\u3400-\u4DBF\u4E00-\u9FFF\uF900-\uFAFF"
    r"\U00020000-\U0002A6DF\U0002A700-\U0002EE5F"
    r"\U0002F800-\U0002FA1F\U00030000-\U0003347F]{2,12}"
)
SYLLABLE = re.compile(r"[a-z]+[1-6]")
UNSIGNED = re.compile(r"[0-9]+")
MAX_U32 = (1 << 32) - 1
FILE_LIMIT = 16 * 1024 * 1024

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
    return data


def build_words(dictionary, essay, characters=None):
    frequency = {}
    for line in essay.decode("utf-8-sig").splitlines():
        text, count = line.split("\t")
        if not UNSIGNED.fullmatch(count):
            raise ValueError(f"Invalid essay frequency for {text!r}")
        frequency[text] = int(count)

    lines = iter(dictionary.decode("utf-8-sig").splitlines())
    if "..." not in lines:
        raise ValueError("Rime dictionary header is missing its end marker")
    rows = []
    seen = set()
    known_words = set()
    for line in lines:
        fields = line.split("\t")
        if len(fields) < 2:
            continue
        text, readings = fields[:2]
        parts = readings.split()
        if not HAN_WORD.fullmatch(text) or len(parts) != len(text):
            continue
        if not all(SYLLABLE.fullmatch(part) for part in parts):
            continue
        key = (text, " ".join(parts))
        if key not in seen:
            seen.add(key)
            rows.append(f"{text}\t{key[1]}\t{frequency.get(text, 0)}\n")
            known_words.add(text)
    if characters:
        # 公開詞頻亦收錄「你好」等未列於詞音表的常用詞。
        # 只補可用單一預設讀音逐字對齊的詞，保留現有多音詞的官方資料。
        defaults = {}
        for char, readings in characters.items():
            choices = [code for code, status in readings.items()
                       if status == "預設" and SYLLABLE.fullmatch(code)]
            if len(choices) == 1 and len(char) == 1:
                defaults[char] = choices[0]
        ranked = sorted(frequency.items(), key=lambda item: (-item[1], item[0]))
        supplement = ((text, count) for text, count in ranked
                      if count >= 100 and text not in known_words
                      and HAN_WORD.fullmatch(text)
                      and all(char in defaults for char in text))
        rows.extend(f"{text}\t{' '.join(defaults[char] for char in text)}\t{count}\n"
                    for text, count in islice(supplement, 8_000))
    return "".join(rows).encode("utf-8")


def validate_size(data):
    if not 0 < len(data) < FILE_LIMIT:
        raise ValueError(f"Invalid output size: {len(data)} bytes")


def validate_words(data):
    validate_size(data)
    if not data.endswith(b"\n") or b"\r" in data:
        raise ValueError("words.tsv must use LF line endings")
    seen = set()
    for line in data.decode("utf-8").removesuffix("\n").split("\n"):
        text, readings, count = line.split("\t")
        parts = readings.split(" ")
        if (not HAN_WORD.fullmatch(text) or len(parts) != len(text)
                or not all(SYLLABLE.fullmatch(part) for part in parts)
                or not UNSIGNED.fullmatch(count) or int(count) > MAX_U32):
            raise ValueError(f"Invalid word record: {line!r}")
        key = (text, readings)
        if key in seen:
            raise ValueError(f"Duplicate word and readings: {key!r}")
        seen.add(key)
    return len(seen)


def publish(output_dir, data_files):
    output_dir.mkdir(parents=True, exist_ok=True)
    staged_paths = []
    try:
        for name, data in data_files:
            target = output_dir / name
            staged_paths.append((stage_bytes(target, data), target))
        for staged, target in staged_paths:
            staged.replace(target)
    finally:
        for staged, _ in staged_paths:
            staged.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache-dir", type=Path, default=ROOT / "work" / "smart-data" / "sources")
    parser.add_argument("--output-dir", type=Path, default=ROOT / "assets" / "templates" / "smart")
    parser.add_argument("--offline", action="store_true", help="use only verified cached sources")
    args = parser.parse_args()
    try:
        dictionary, essay = (verified_source(args.cache_dir, source, args.offline) for source in SOURCES)
        readings = (ROOT / "assets/templates/jyut6ping3.chars.dict.csv.json").read_bytes()
        if sha256(readings).hexdigest() != PUBLIC_READINGS_SHA:
            raise ValueError("Public character readings differ from the documented snapshot")
        characters = json.loads(readings.decode("utf-8-sig"))
        words = build_words(dictionary, essay, characters)
        rows = validate_words(words)
        data_files = (("words.tsv", words),)
        publish(args.output_dir, data_files)
        print(f"{rows:,} 組詞條及讀音")
        for name, data in data_files:
            print(f"{name}\t{len(data)} bytes\t{sha256(data).hexdigest()}")
    except (OSError, ValueError, KeyError) as error:
        print(f"build-smart-data: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
