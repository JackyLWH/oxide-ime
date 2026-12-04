#!/usr/bin/env python3
"""從固定版本的公開資料重建 Oxide IME 智能組句的詞表和模型。"""

import argparse
from decimal import Decimal, DecimalException, ROUND_HALF_EVEN
from hashlib import sha256
from io import BytesIO, TextIOWrapper
from itertools import islice
import json
from pathlib import Path
import re
from struct import Struct, unpack_from
import sys
import tarfile
from tempfile import NamedTemporaryFile
from urllib.request import Request, urlopen


ROOT = Path(__file__).resolve().parents[1]
RIME_REVISION = "259f0e48bba840c3a2e0d117539e96937f3d89bc"
RIME_URL = f"https://raw.githubusercontent.com/rime/rime-cantonese/{RIME_REVISION}"
DICTIONARY = "jyut6ping3.words.dict.yaml"
ESSAY = "essay-cantonese.txt"
ARPA_ARCHIVE = "jyutping-model-20180103.tar.xz"
PUBLIC_READINGS_SHA = "f9db483f86658e06f608517502f54bcd3d43f9b7e57cf9e1b83143ef107b1a07"
SOURCES = (
    (DICTIONARY, f"{RIME_URL}/{DICTIONARY}", 2_630_257,
     "54d174ad2bb997e4a678b7b076b84e4dc5914481b32467cdea3b43e88b7d5474"),
    (ESSAY, f"{RIME_URL}/{ESSAY}", 3_416_812,
     "d08836175f598219f43c2f2f9e12e12711212dbefe08d57b2eddb7a9d9f22a5d"),
    (ARPA_ARCHIVE, f"https://download.fcitx-im.org/data/{ARPA_ARCHIVE}?verify=full20261204",
     11_006_680, "4f07229e2080f0ee30ce51b016409f260af82a58dd406a01ea5981b59ca87071"),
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

MAGIC = b"OXNGRAM1"
HEADER = Struct("<8sIII")
OFFSET = Struct("<I")
UNIGRAM = Struct("<hh")
BIGRAM = Struct("<Ih")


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


def quantize(value):
    try:
        score = Decimal(value).scaleb(3).to_integral_value(rounding=ROUND_HALF_EVEN)
        if -32768 <= score <= 32767:
            return int(score)
    except DecimalException:
        pass
    raise ValueError(f"ARPA score outside i16 range: {value!r}")


def read_arpa_count(lines, order):
    prefix = f"ngram {order}="
    line = next(lines, "")
    count = line.removeprefix(prefix)
    if line == count or not UNSIGNED.fullmatch(count):
        raise ValueError(f"Missing ARPA {order}-gram count")
    return int(count)


def bigram_layout(words, bigrams, string_size):
    strings = HEADER.size + (words + 1) * OFFSET.size
    unigrams = strings + string_size
    buckets = unigrams + words * UNIGRAM.size
    entries = buckets + (words + 1) * OFFSET.size
    total = entries + bigrams * BIGRAM.size
    return strings, unigrams, buckets, entries, total


def build_bigram(arpa):
    lines = filter(None, map(str.strip, arpa))
    if next(lines, "") != "\\data\\":
        raise ValueError("Missing ARPA data header")
    word_count = read_arpa_count(lines, 1)
    pair_count = read_arpa_count(lines, 2)
    if not word_count or not pair_count or bigram_layout(word_count, pair_count, 0)[4] >= FILE_LIMIT:
        raise ValueError("ARPA n-gram counts cannot fit in the output format")
    if next(lines, "") != r"\1-grams:":
        raise ValueError("Missing ARPA 1-gram section")

    unigrams = {}
    for line in islice(lines, word_count):
        score, word, *backoff = line.split()
        word = word.encode("utf-8")
        if word in unigrams or len(backoff) > 1:
            raise ValueError(f"Invalid ARPA 1-gram: {line!r}")
        unigrams[word] = (quantize(score), quantize(backoff[0]) if backoff else 0)
    if len(unigrams) != word_count or next(lines, "") != r"\2-grams:":
        raise ValueError("ARPA 1-gram count or 2-gram section does not match the header")

    words = sorted(unigrams)
    word_ids = {word: index for index, word in enumerate(words)}
    buckets = [[] for _ in words]
    for line in islice(lines, pair_count):
        score, left, right = line.split()
        left_id = word_ids.get(left.encode("utf-8"))
        right_id = word_ids.get(right.encode("utf-8"))
        if left_id is None or right_id is None:
            raise ValueError(f"ARPA 2-gram references an unknown word: {line!r}")
        buckets[left_id].append((right_id, quantize(score)))
    if next(lines, "") != "\\end\\" or next(lines, None) is not None:
        raise ValueError("ARPA 2-gram count or end marker does not match the header")

    string_size = sum(map(len, words))
    strings, scores, bucket_offsets, entries, total = bigram_layout(word_count, pair_count, string_size)
    if total >= FILE_LIMIT:
        raise ValueError(f"Model exceeds the output size limit: {total} bytes")
    data = bytearray(total)
    HEADER.pack_into(data, 0, MAGIC, word_count, pair_count, string_size)
    string_offset = 0
    pair_offset = 0
    for word_id, (word, bucket) in enumerate(zip(words, buckets)):
        OFFSET.pack_into(data, HEADER.size + word_id * OFFSET.size, string_offset)
        data[strings + string_offset:strings + string_offset + len(word)] = word
        string_offset += len(word)
        UNIGRAM.pack_into(data, scores + word_id * UNIGRAM.size, *unigrams[word])
        OFFSET.pack_into(data, bucket_offsets + word_id * OFFSET.size, pair_offset)
        for right_id, score in sorted(bucket):
            BIGRAM.pack_into(data, entries + pair_offset * BIGRAM.size, right_id, score)
            pair_offset += 1
    OFFSET.pack_into(data, HEADER.size + word_count * OFFSET.size, string_offset)
    OFFSET.pack_into(data, bucket_offsets + word_count * OFFSET.size, pair_offset)
    return bytes(data)


def validate_bigram(data):
    validate_size(data)
    if len(data) < HEADER.size:
        raise ValueError("Missing model header")
    magic, words, bigrams, string_size = HEADER.unpack_from(data)
    strings, _, buckets, entries, total = bigram_layout(words, bigrams, string_size)
    if magic != MAGIC or not words or not bigrams or total != len(data):
        raise ValueError("Invalid model header or length")

    word_offsets = unpack_from(f"<{words + 1}I", data, HEADER.size)
    pair_offsets = unpack_from(f"<{words + 1}I", data, buckets)
    if word_offsets[0] != 0 or word_offsets[-1] != string_size:
        raise ValueError("Invalid model string table bounds")
    if pair_offsets[0] != 0 or pair_offsets[-1] != bigrams:
        raise ValueError("Invalid model bigram table bounds")

    previous = b""
    for start, end in zip(word_offsets, word_offsets[1:]):
        if not start < end <= string_size:
            raise ValueError("Invalid model string offset")
        token = data[strings + start:strings + end]
        token.decode("utf-8")
        if token <= previous:
            raise ValueError("Model tokens must be unique and sorted by UTF-8 bytes")
        previous = token
    for start, end in zip(pair_offsets, pair_offsets[1:]):
        if not start <= end <= bigrams:
            raise ValueError("Invalid model bigram offset")
        previous_id = -1
        for pair_id in range(start, end):
            (right_id,) = OFFSET.unpack_from(data, entries + pair_id * BIGRAM.size)
            if not previous_id < right_id < words:
                raise ValueError("Model next-word IDs must be unique and sorted within each bucket")
            previous_id = right_id
    return words, bigrams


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
        dictionary, essay, archive = (verified_source(args.cache_dir, source, args.offline) for source in SOURCES)
        readings = (ROOT / "assets/templates/jyut6ping3.chars.dict.csv.json").read_bytes()
        if sha256(readings).hexdigest() != PUBLIC_READINGS_SHA:
            raise ValueError("Public character readings differ from the documented snapshot")
        characters = json.loads(readings.decode("utf-8-sig"))
        words = build_words(dictionary, essay, characters)
        with tarfile.open(fileobj=BytesIO(archive), mode="r:xz") as source_tar:
            member = source_tar.getmember("hk.arpa")
            if not member.isfile():
                raise ValueError("ARPA archive does not contain a regular hk.arpa file")
            with TextIOWrapper(source_tar.extractfile(member), encoding="utf-8") as arpa:
                bigram = build_bigram(arpa)

        rows = validate_words(words)
        vocabulary, pairs = validate_bigram(bigram)
        data_files = (("words.tsv", words), ("hk-bigram.bin", bigram))
        publish(args.output_dir, data_files)
        print(f"{rows:,} word/readings records, {vocabulary:,} model words, {pairs:,} bigrams")
        for name, data in data_files:
            print(f"{name}\t{len(data)} bytes\t{sha256(data).hexdigest()}")
    except (OSError, ValueError, tarfile.TarError, KeyError) as error:
        print(f"build-smart-data: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
