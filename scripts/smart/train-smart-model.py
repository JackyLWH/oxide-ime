#!/usr/bin/env python3
"""由公開語料訓練 Oxide IME 的定點字級候選打分模型。"""

import argparse
from collections import Counter
from hashlib import sha256
from itertools import groupby
import json
from math import log10
from pathlib import Path
from struct import Struct
from tempfile import NamedTemporaryFile

from smart_corpora import (ORAL_SOURCE_WEIGHTS, ROOT, WORK, WRITTEN_SOURCES,
                           load_corpus, prepare, verified_sources, write_corpus)


HEADER = Struct("<8s4I")
SCALAR = Struct("<I")
SCORE = Struct("<h")
ROW = Struct("<QIHh")
EDGE = Struct("<Hh")
UNKNOWN = 1
BEGIN = 2
MAX_BYTES = 16 * 1024 * 1024
MIN_SUPPORT = (0, 0, 0.25, 1.0, 2.0)


def source_scales(sources, oral):
    spoken = [name for name in sources if name in ORAL_SOURCE_WEIGHTS]
    written = [name for name in sources if name in WRITTEN_SOURCES]
    if len(spoken) + len(written) != len(sources):
        raise ValueError("訓練資料包含未知來源")
    if not spoken or not written or not 0 < oral < 1:
        raise ValueError("需要兩種語域的訓練資料，口語權重須介乎 0 與 1 之間且不含端點")
    mass = sum(sources[name] for name in spoken)
    oral_weight = sum(ORAL_SOURCE_WEIGHTS[name] for name in spoken)
    written_scale = mass * (1 - oral) / (oral * sum(sources[name] for name in written))
    return {
        **{
            name: mass * ORAL_SOURCE_WEIGHTS[name] / (oral_weight * sources[name])
            for name in spoken
        },
        **dict.fromkeys(written, written_scale),
    }


def count_ngrams(documents, alphabet, scales, order):
    counts = [Counter() for _ in range(order + 1)]
    masks = [(1 << (16 * size)) - 1 for size in range(order + 1)]
    for document in documents:
        scale = scales[document.source]
        for text in document.spans:
            history = BEGIN
            length = 1
            for char in text:
                symbol = alphabet.get(char, UNKNOWN)
                history = (history << 16 | symbol) & masks[order]
                length = min(length + 1, order)
                counts[1][symbol] += scale
                for size in range(2, length + 1):
                    counts[size][history & masks[size]] += scale
    return counts


def shorter(history):
    return history & ((1 << (16 * ((history.bit_length() - 1) // 16))) - 1)


def conditional(rows, unigrams, history, symbol):
    factor = 1.0
    while history:
        if history in rows:
            probability, backoff = rows[history]
            if symbol in probability:
                return factor * probability[symbol]
            factor *= backoff
        history = shorter(history)
    return factor * unigrams[symbol]


def train_rows(counts, unigrams, smoothing):
    rows = {}
    for size in range(2, len(counts)):
        ngrams = counts[size]
        keys = sorted(ngrams)
        for history, keys_for_history in groupby(keys, key=lambda key: key >> 16):
            items = [(key & 0xffff, ngrams[key]) for key in keys_for_history]
            total = sum(count for _, count in items)
            if smoothing == "witten-bell":
                denominator = total + len(items)
                weights = {symbol: count / denominator for symbol, count in items
                           if count >= MIN_SUPPORT[size]}
            else:
                weights = {symbol: (count - min(0.75, count / 2)) / total for symbol, count in items
                           if count >= MIN_SUPPORT[size]}
            if not weights:
                continue
            backoff = 1.0 - sum(weights.values())
            lower = shorter(history)
            probabilities = {
                symbol: weight + backoff * conditional(rows, unigrams, lower, symbol)
                for symbol, weight in weights.items()
            }
            rows[history] = (probabilities, backoff)
        counts[size].clear()
    return rows


def quantize(probability):
    return max(-32768, min(0, round(log10(probability) * 1000)))


def compile_model(documents, order, oral, smoothing, *, scales=source_scales):
    documents = [doc for doc in documents if doc.split == "train"]
    characters = Counter()
    sizes = Counter()
    for document in documents:
        for text in document.spans:
            characters.update(text)
            sizes[document.source] += len(text)
    # 保留多次見到的字，單次出現字合併至未知字，提高低頻回退的穩定性。
    selected = sorted(char for char, count in characters.items() if count >= 2)
    if not 0 < len(selected) <= 65533:
        raise ValueError("模型字表大小超出限制")
    alphabet = {char: index for index, char in enumerate(selected, start=3)}
    counts = count_ngrams(documents, alphabet, scales(sizes, oral), order)
    counts[1][UNKNOWN] += 0.5
    denominator = sum(counts[1].values())
    unigrams = {symbol: count / denominator for symbol, count in counts[1].items()}
    rows = train_rows(counts, unigrams, smoothing)
    edges = sum(len(probabilities) for probabilities, _ in rows.values())
    length = HEADER.size + 4 * len(selected) + 2 * (len(selected) + 3) + ROW.size * len(rows) + EDGE.size * edges
    if not rows or length > MAX_BYTES:
        raise ValueError(f"模型長度超出限制（{length:,} 位元組）")
    data = bytearray(HEADER.pack(b"OXCHLM01", len(selected), len(rows), edges, order))
    for char in selected:
        data.extend(SCALAR.pack(ord(char)))
    for symbol in range(len(selected) + 3):
        data.extend(SCORE.pack(quantize(unigrams[symbol]) if symbol in unigrams else -32768))
    start = 0
    for history, (children, backoff) in sorted(rows.items()):
        data.extend(ROW.pack(history, start, len(children), quantize(backoff)))
        start += len(children)
    for _, (children, _) in sorted(rows.items()):
        for symbol, probability in sorted(children.items()):
            data.extend(EDGE.pack(symbol, quantize(probability)))
    return bytes(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sources", type=Path, default=WORK / "sources/training")
    parser.add_argument("--corpus", type=Path, help="指定實驗語料，省略時使用 正式模型嘅訓練語料")
    parser.add_argument("--output", type=Path,
                        default=ROOT / "assets/models/hk-candidate.bin")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--prepare", action="store_true", help="重新核對來源及整理訓練、驗證和測試資料")
    parser.add_argument("--prepare-only", action="store_true")
    parser.add_argument("--order", type=int, choices=(2, 3, 4), default=3)
    parser.add_argument("--oral", type=float, default=0.60)
    parser.add_argument("--smoothing", choices=("absolute", "witten-bell"), default="witten-bell")
    args = parser.parse_args()

    production = args.corpus is None
    if production:
        args.corpus = WORK / "rebuild/train.jsonl"
    if args.prepare_only or args.prepare or not args.corpus.is_file():
        verified_sources(args.sources, args.offline)
        docs = prepare(args.sources)
        if production:
            from training_pool import release_pool
            docs = release_pool(docs, args.sources / "cmn.bz2")
        summary = write_corpus(args.corpus, docs)
        print(json.dumps(summary, ensure_ascii=False), flush=True)
    if args.prepare_only:
        return

    docs = load_corpus(args.corpus)
    scales = source_scales
    if production:
        from training_pool import production_docs, weighted_scales
        docs = production_docs(list(docs), args.sources)

        def scales(sizes, oral):
            return weighted_scales(sizes, oral, {"parallel": 60}, source_scales)

    data = compile_model(docs, args.order, args.oral, args.smoothing, scales=scales)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    temporary = None
    try:
        with NamedTemporaryFile(dir=args.output.parent, delete=False) as file:
            temporary = Path(file.name)
            file.write(data)
        temporary.replace(args.output)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)
    _, alphabet, contexts, ngrams, order = HEADER.unpack_from(data)
    print(f"{args.output.name}: {alphabet:,} 字、{contexts:,} 上下文、{ngrams:,} 搭配，{order} 元")
    print(f"{len(data):,} 位元組  SHA-256 {sha256(data).hexdigest()}")


if __name__ == "__main__":
    main()
