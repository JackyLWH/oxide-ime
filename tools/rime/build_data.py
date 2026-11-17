"""用固定來源重建香港常用字排序及粵拼讀音表。"""
import argparse
from collections import Counter, defaultdict
import csv
from fractions import Fraction
from functools import cache
import json
import re

from project import HOMOPHONE, verified_source, write_result


WEIGHTS = {"WordsHK": 60, "CUHK": 30, "Written": 4, "SpokenAdult": 4,
           "SpokenChildren": 1, "AdultToChild": 1}
GENRES = ("Written", "SpokenAdult", "SpokenChildren", "AdultToChild")
GRADES = {grade: i for i, grade in enumerate(("A", "1", "2", "B", "3", "4", "C", "5", "6"))}
READING_RANKS = {"預設": 1, "常用": 2, "罕見": 3, "棄用": 4}
# 按 Unicode 16.0 DerivedName 固定原排序的漢字範圍，避免 Python 更新後改變碼表。
UNIFIED = (
    (0x3400, 0x4DBF), (0x4E00, 0x9FFF), (0x20000, 0x2A6DF), (0x2A700, 0x2B739),
    (0x2B740, 0x2B81D), (0x2B820, 0x2CEA1), (0x2CEB0, 0x2EBE0), (0x2EBF0, 0x2EE5D),
    (0x30000, 0x3134A), (0x31350, 0x323AF),
)
COMPATIBILITY = ((0xF900, 0xFA6D), (0xFA70, 0xFAD9), (0x2F800, 0x2FA1D))


@cache
def is_unified_han(char):
    code = ord(char)
    return any(start <= code <= end for start, end in UNIFIED)


def is_han(char):
    return len(char) == 1 and (
        char == "〇" or is_unified_han(char) or any(start <= ord(char) <= end for start, end in COMPATIBILITY)
    )


def frequency_ranks(counts):
    ranks = {}
    previous = None
    for index, char in enumerate(sorted(counts, key=lambda char: (-counts[char], ord(char))), 1):
        if counts[char] != previous:
            rank = index
            previous = counts[char]
        ranks[char] = rank
    return ranks


def common_ranking():
    source = verified_source("common-ranking")
    historical = (source / "cuhk-rank.txt").read_text(encoding="utf-8").splitlines()
    if len(historical) != 4627 or len(set(historical)) != len(historical) or not all(map(is_han, historical)):
        raise ValueError("中大來源的字數或格式已改變。")
    wordshk = json.loads((source / "wordshk-charcount.json").read_bytes())
    lexicon = {char for char in json.loads((source / "wordshk-charlist.json").read_bytes()) if is_han(char)}
    counts = {"WordsHK": {char: freq for char, freq in wordshk.items() if is_han(char)}}
    counts.update({genre: Counter() for genre in GENRES})
    with (source / "Cifu-v1.txt").open(encoding="utf-8", newline="") as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            # 沿用 Cifu 抽取規則。同一詞中重複的漢字也計入次數。
            chars = Counter(char for char in row["Word"] if is_unified_han(char))
            for genre in GENRES:
                frequency = int(row[genre])
                if frequency < 0:
                    raise ValueError("Cifu 原始頻率不能為負。")
                if frequency:
                    counts[genre].update({char: frequency * occurrences for char, occurrences in chars.items()})
    if not all(isinstance(freq, int) and freq > 0 for group in counts.values() for freq in group.values()):
        raise ValueError("無效的字頻。")

    grades = defaultdict(list)
    grade = None
    for line in (source / "suppchara.txt").read_text(encoding="utf-8-sig").splitlines():
        if heading := re.match(r"【(.+)級】", line):
            grade = heading[1]
        if (row := re.match(r"^([0-9A-Fa-f]+)\t(\S)", line)) and grade in GRADES:
            char = chr(int(row[1], 16))
            if char != row[2] or not is_han(char):
                raise ValueError("香港外字表的字元與碼位不符。")
            grades[char].append(GRADES[grade])

    ranks = {key: frequency_ranks(values) for key, values in counts.items()}
    ranks["CUHK"] = {char: i for i, char in enumerate(historical, 1)}
    chars = set(historical) | lexicon | set(grades)
    for group in counts.values():
        chars.update(group)
    infinity = float("inf")

    def order(char):
        score = sum(Fraction(weight, 100 * (60 + ranks[key][char]))
                    for key, weight in WEIGHTS.items() if char in ranks[key])
        if score:
            return (0, -score, ranks["WordsHK"].get(char, infinity), ranks["CUHK"].get(char, infinity), ord(char))
        return (1, min(grades[char], default=infinity), char not in lexicon, ord(char))

    ranked = sorted(chars, key=order)
    header = f"""-- 香港用字綜合排名（2026-10-17），{len(ranked):,} 字；不是官方頻率表。
-- RRF k=60：粵典字頻 60%、原有 CUHK 排名 30%、Cifu 四類語料合計 10%。
-- 同頻同名次；沒有頻率／舊排名證據的補收字置末，不當作高頻字。
-- Words.hk: public domain, https://words.hk/faiman/analysis/charcount/
-- Cifu: Lai & Winterstein (2020), GPL-3.0, https://github.com/gwinterstein/Cifu
-- 香港外字補收: 內木一郎 suppchara v1.8, CC BY 4.0,
-- https://github.com/ichitenfont/suppchara （只用香港 A/B/C/1–6 級）
-- 來源及重建方法見 tools/rime/README.md。
return {{
"""
    return header + "".join(f'    "{char}",\n' for char in ranked) + "}\n", len(ranked)


def pronunciation():
    source = verified_source("pronunciation")
    rows, seen = [], set()
    with (source / "char.csv").open(encoding="utf-8-sig", newline="") as stream:
        for line_number, row in enumerate(csv.reader(stream), 1):
            if len(row) != 6:
                raise ValueError(f"讀音 CSV 第 {line_number} 行應有六欄。")
            char, reading, rank = row[:3]
            if (len(char) != 1 or char in "\t\r\n\0" or not re.fullmatch(r"[a-z]+[1-6](?: [a-z]+[1-6])*", reading)
                    or rank not in READING_RANKS or (char, reading) in seen):
                raise ValueError(f"讀音 CSV 第 {line_number} 行有無效或重複資料。")
            seen.add((char, reading))
            rows.append(f"{char}\t{reading}\t{READING_RANKS[rank]}\n")
    dictionary = (HOMOPHONE / "jyut6ping3.chars.dict.yaml").read_text(encoding="utf-8-sig")
    _, marker, body = dictionary.partition("\n...\n")
    pairs = [tuple(line.split("\t")[:2]) for line in body.splitlines() if line.strip() and not line.startswith("#")]
    if not marker or not pairs or len(pairs) != len(set(pairs)) or set(pairs) != seen:
        raise ValueError("粵拼字典正文同讀音 CSV 的字音配對不一致。")
    return "".join(rows), len(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dataset", nargs="?", choices=("all", "ranking", "pronunciation"), default="all")
    parser.add_argument("--check", action="store_true", help="同 data/homophone 中的現用資料比對。")
    args = parser.parse_args()
    for dataset, filename, build in (
        ("ranking", "common_chars.lua", common_ranking),
        ("pronunciation", "pronunciation.tsv", pronunciation),
    ):
        if args.dataset in ("all", dataset):
            contents, count = build()
            output = write_result(filename, contents, args.check)
            print(f"{filename}：{count:,} 筆，{output}")


if __name__ == "__main__":
    main()
