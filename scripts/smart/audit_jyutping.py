"""離線比較粵拼前綴淘汰位置及字詞混合重排。只處理公開語料。"""
import argparse
from collections import Counter, defaultdict
import json
from math import ceil, log, log10
from pathlib import Path
from time import perf_counter_ns

from hk_experiment import OLD, production_docs
from smart_corpora import ROOT, load_corpus


def tokens(text, words):
    start = 0
    while start < len(text):
        piece = next((text[start:start+n] for n in (4, 3, 2)
                      if start+n <= len(text) and text[start:start+n] in words), text[start])
        yield piece
        start += len(piece)


def word_scorer():
    path = ROOT / "assets/templates/jyut6ping3.words.dict.csv.json"
    words = {t for t in json.loads(path.read_bytes()) if len(t) <= 4}
    frequency, pairs, history = Counter(), Counter(), Counter()
    for doc in production_docs(list(load_corpus(OLD / "train.jsonl"))):
        mass = 3 if doc.source in ("hkcancor", "tatoeba", "parallel", "hbl") else 1
        for text in doc.spans:
            previous = "^"
            for token in tokens(text, words):
                frequency[token] += mass
                pairs[previous, token] += mass
                history[previous] += mass
                previous = token[-2:]
    total = sum(frequency.values())

    def score(text, context):
        previous = context[-2:] or "^"
        result = 0
        for token in tokens(text, words):
            base = (frequency[token] + 0.2) / total
            result += log10((pairs[previous, token] + 30 * base) / (history[previous] + 30))
            previous = token[-2:]
        return result

    return score


def reorder(items, context, score):
    groups = defaultdict(list)
    for i, (text, direct, prediction) in enumerate(items):
        value = -log(i+1) + 0.2 * score(text, context)
        groups[direct, prediction].append((i, text, value))
    result = [None] * len(items)
    for group in groups.values():
        for (i, _, _), (_, text, _) in zip(group, sorted(group, key=lambda item: -item[2])):
            result[i] = text
    return result


def classify(target, steps, texts):
    if target in texts:
        rank = texts.index(target) + 1
        return "首位" if rank == 1 else "前九其餘" if rank <= 9 else "第十以後"
    generated, ranked, survived = steps
    if survived == len(target):
        return "完整文字前綴曾保留"
    if ranked > survived:
        return "句路徑"
    return "詞條排序" if generated > ranked else "未見下一段"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cases", type=Path)
    parser.add_argument("log", type=Path)
    parser.add_argument("--rerank", action="store_true")
    args = parser.parse_args()
    cases = json.loads(args.cases.read_bytes())
    score = word_scorer() if args.rerank else None
    groups = defaultdict(Counter)
    times = defaultdict(list)
    count = 0
    for line in args.log.read_text(encoding="utf-8-sig").splitlines():
        if not line.startswith("audit "):
            continue
        index, steps, items = json.loads(line[6:])
        if index != count:
            raise ValueError("案例次序有誤，請每次只測一組權重")
        count += 1
        case = cases[index]
        group, target = case["domain"], case["text"]
        texts = [item[0] for item in items]
        result = groups[group]
        if score is None:
            result[classify(target, steps, texts)] += 1
        else:
            start = perf_counter_ns()
            after = reorder(items, case.get("context", ""), score)
            times[group].append((perf_counter_ns() - start) / 1e6)
            for k in (1, 9):
                result[f"原前{k}"] += target in texts[:k]
                result[f"新前{k}"] += target in after[:k]
    if count != len(cases) or not count:
        raise ValueError("案例數量不符")
    for group, values in groups.items():
        if times[group]:
            samples = sorted(times[group])
            values["重排P95_ms"] = round(samples[ceil(.95 * len(samples))-1], 3)
        print(group, dict(values))


if __name__ == "__main__":
    main()
