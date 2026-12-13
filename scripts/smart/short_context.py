"""量度同一粵語句尾一至四字，有／冇已上屏前文嘅首選、首九及 P95。"""
import argparse
from collections import defaultdict
import json
import math
from pathlib import Path

from evaluate_corpus import BENCH, read
from smart_corpora import ROOT


def cases(rows, codes):
    for row in rows:
        if row["domain"] not in ("hk/full", "oral/full"):
            continue
        text = row["text"]
        for size in range(1, min(5, len(text))):
            target = text[-size:]
            yield text[:-size][-2:], "".join(codes[c] for c in target), target


def continuous(rows):
    # 固定循環模擬分段；每次假定前段已正確揀字。
    for index, row in enumerate(rows):
        text = row["text"]
        units = row["jyutping"].split()
        if len(units) != len(text):
            raise ValueError("粵拼同文字未能逐字對齊")
        start = 0
        while start < len(text):
            end = min(start + 2 + index % 3, len(text))
            yield text[max(0, start-2):start], "".join(units[start:end]), text[start:end]
            start = end
            index += 1


def summarize(inputs, log):
    seen = set()
    groups = defaultdict(list)
    for line in log.splitlines():
        if not line.startswith("short "):
            continue
        _, index, enabled, rank, micros = line.split()
        i = int(index)
        if not 0 <= i < len(inputs) or (i, enabled) in seen or enabled not in ("true", "false"):
            raise ValueError("案例編號重複或狀態無效")
        seen.add((i, enabled))
        n = len(inputs[i][2])
        result = int(rank), int(micros)
        groups[enabled, str(n)].append(result)
        if n >= 2:
            groups[enabled, "2–4"].append(result)
    if not inputs or len(seen) != len(inputs) * 2:
        raise ValueError("缺少開關對照結果")
    for key, scores in sorted(groups.items()):
        n = len(scores)
        p95 = sorted(t for _, t in scores)[math.ceil(0.95 * n) - 1]
        print(*key, n, sum(r == 1 for r, _ in scores), sum(1 <= r <= 9 for r, _ in scores), p95 / 1000)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--log", type=Path, help="提供測試日誌就統計結果，否則輸出案例")
    parser.add_argument("--continuous", action="store_true", help="用帶音節嘅輸入檔模擬二至四字連續輸入")
    args = parser.parse_args()
    if args.log:
        summarize(read(args.input), args.log.read_text(encoding="utf-8-sig"))
    elif args.continuous:
        print(json.dumps(list(continuous(read(args.input)))))
    else:
        table = BENCH["load_codes"](ROOT / "assets/templates")["jyutping"]
        print(json.dumps(list(cases(read(args.input), table))))
