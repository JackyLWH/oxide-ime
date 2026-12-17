"""只供離線無調全拼比較，用字表及詞表檢查讀音，唔改正式排序。"""
import argparse
from functools import lru_cache
import json
from pathlib import Path

from smart_corpora import ROOT
from collections import Counter, defaultdict
from math import ceil, log
from time import perf_counter_ns


def reading_cost():
    root = ROOT / "assets/templates"
    chars = json.loads((root / "jyut6ping3.chars.dict.csv.json").read_bytes())
    words = json.loads((root / "jyut6ping3.words.dict.csv.json").read_bytes())
    penalty = {"預設": 0, "常用": 0, "罕見": 1, "棄用": 2}

    @lru_cache(maxsize=65536)
    def readings(text):
        if len(text) > 1:
            return {''.join(s[:-1] for s in seq.split()): 0 for seq in words.get(text, {})}
        result = {}
        for spelling, label in chars.get(text, {}).items():
            base = spelling[:-1]
            result[base] = min(result.get(base, 2), penalty[label])
        return result

    def cost(text, code):
        # 每個文字位置保留各個輸入碼位置嘅最低代價，避免貪心切錯音節。
        states = [{} for _ in range(len(text) + 1)]
        states[0][0] = 0
        for i, row in enumerate(states[:-1]):
            if not row:
                continue
            for end in range(i + 1, min(i + 4, len(text)) + 1):
                for key, value in readings(text[i:end]).items():
                    for pos, previous in row.items():
                        if code.startswith(key, pos):
                            j = pos + len(key)
                            states[end][j] = min(states[end].get(j, float("inf")), previous + value)
        return states[-1].get(len(code), 1)

    return cost


def rerank(items, code, cost):
    groups = defaultdict(list)
    ordered = [text for text, _, _ in items]
    for index, (text, direct, prediction) in enumerate(items):
        score = log(index + 1) + 2 * cost(text, code)
        groups[direct, prediction].append((index, score, text))
    for group in groups.values():
        for old, new in zip(group, sorted(group, key=lambda entry: entry[1])):
            ordered[old[0]] = new[2]
    return ordered


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cases", type=Path)
    parser.add_argument("trace", type=Path)
    args = parser.parse_args()
    cost = reading_cost()
    cases = json.loads(args.cases.read_bytes())
    logs = args.trace.read_text(encoding="utf-8-sig").splitlines()
    rows = (json.loads(line[6:]) for line in logs if line.startswith("audit "))
    counts, times = defaultdict(Counter), defaultdict(list)
    for index, (case, (number, _, items)) in enumerate(zip(cases, rows, strict=True)):
        if number != index or case["mode"] != "jyutping":
            raise ValueError("請使用同序嘅粵拼全拼案例同追蹤")
        group = case["domain"]
        before = [text for text, _, _ in items]
        start = perf_counter_ns()
        after = rerank(items, case["code"], cost)
        times[group].append((perf_counter_ns() - start) / 1e6)
        for k in (1, 9):
            counts[group][f"原前{k}"] += case["text"] in before[:k]
            counts[group][f"新前{k}"] += case["text"] in after[:k]
    for group, samples in times.items():
        ms = sorted(samples)[ceil(.95 * len(samples)) - 1]
        print(group, len(samples), dict(counts[group]), f"重排 P95 {ms:.3f} ms")


if __name__ == "__main__":
    main()
