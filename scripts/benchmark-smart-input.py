"""把已分好的公開語料轉為智能組句的固定評測案例。"""
import argparse
from collections import defaultdict
import json
import random
import re
from pathlib import Path

from smart_corpora import load_corpus


def load_codes(templates):
    cangjie, quick, jyutping = {}, {}, {}
    for line in (templates / "cangjie3.dict.yaml").read_text(encoding="utf-8-sig").splitlines():
        fields = line.split("\t")
        if len(fields) >= 2 and len(fields[0]) == 1 and re.fullmatch("[a-z]+", fields[1]):
            text, code = fields[:2]
            cangjie.setdefault(text, code)
            quick.setdefault(text, code if len(code) == 1 else code[0] + code[-1])
    characters = json.loads(
        (templates / "jyut6ping3.chars.dict.csv.json").read_text(encoding="utf-8")
    )
    for text, readings in characters.items():
        ordered = sorted(
            readings.items(),
            key=lambda item: ("預設", "常用", "罕見", "棄用").index(item[1]),
        )
        first = next((code for code, _ in ordered if re.fullmatch("[a-z]+[1-6]", code)), None)
        if first:
            jyutping[text] = first[:-1]
    return {"cangjie": cangjie, "quick": quick, "jyutping": jyutping}


def sentences(documents):
    for _, entries in documents:
        for _, tokens in entries:
            text = "".join(tokens)
            for start in range(0, len(text), 12):
                part = text[start:start + 12]
                if len(part) >= 3:
                    yield part


def initial(syllable):
    onset = syllable[:2]
    return onset if onset in ("gw", "kw", "ng") else syllable[0]


def source_cases(path, split, codes, count):
    groups = {}
    for document in load_corpus(path):
        if document.split != split:
            continue
        key = ("written" if document.source == "legicost" else "oral", document.source)
        spans = list(dict.fromkeys(text[:12] for text in document.spans if len(text) >= 4))
        random.Random(document.name).shuffle(spans)
        groups.setdefault(key, []).extend(spans[:30])
    for (domain, source), texts in sorted(groups.items()):
        texts = list(dict.fromkeys(texts))
        random.Random(f"{source}/{split}/oxide-ime").shuffle(texts)
        for mode, lookup in codes.items():
            samples = 0
            for text in texts:
                if any(char not in lookup for char in text):
                    continue
                units = [lookup[char] for char in text]
                code = "".join(units)
                if len(code) > 72 or (mode == "cangjie" and len(code) <= 5):
                    continue
                yield dict(split=split, domain=f"{domain}/{source}", mode=mode, code=code, text=text)
                if mode == "jyutping":
                    mixed = "".join(initial(unit) if i % 3 == 1 else unit for i, unit in enumerate(units))
                    if mixed != code:
                        yield dict(split=split, domain=f"{domain}/{source}/mixed", mode=mode,
                                   code=mixed, text=text)
                samples += 1
                if samples >= count:
                    break


def unseen_cases(cases, documents):
    targets = defaultdict(set)
    for case in cases:
        text = case["text"]
        targets[len(text)].add(text)
    seen = set()
    for document in documents:
        if document.split != "train":
            continue
        for text in document.spans:
            for length, choices in targets.items():
                for start in range(len(text) - length + 1):
                    substring = text[start:start + length]
                    if substring in choices:
                        seen.add(substring)
    return [case for case in cases if case["text"] not in seen]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpora", type=Path, help="訓練工具整理的 corpus.jsonl 或早期語料目錄")
    parser.add_argument("output", type=Path, help="輸出 JSON 案例")
    parser.add_argument("--count", type=int, default=180, help="每組最多樣本")
    parser.add_argument("--split", choices=("dev", "test"))
    parser.add_argument("--unseen-only", action="store_true", help="排除全文曾出現在訓練片段內的目標")
    args = parser.parse_args()
    if args.unseen_only and not args.corpora.is_file():
        parser.error("--unseen-only 需要 corpus.jsonl 的訓練片段")
    templates = Path(__file__).resolve().parents[1] / "assets" / "templates"
    codes = load_codes(templates)
    cases = []
    for split in (args.split,) if args.split else ("dev", "test"):
        if args.corpora.is_file():
            cases.extend(source_cases(args.corpora, split, codes, args.count))
            continue
        for domain in ("oral", "written"):
            documents = json.loads(
                (args.corpora / f"{domain}-{split}.json").read_text(encoding="utf-8")
            )
            texts = list(dict.fromkeys(sentences(documents)))
            random.Random(1212).shuffle(texts)
            for mode, lookup in codes.items():
                available = [text for text in texts if all(ch in lookup for ch in text)]
                for text in available[:args.count]:
                    code = "".join(lookup[ch] for ch in text)
                    if len(code) <= 72:
                        cases.append(dict(split=split, domain=domain, mode=mode, code=code, text=text))
    if args.unseen_only:
        cases = unseen_cases(cases, load_corpus(args.corpora))
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", encoding="utf-8", newline="\n") as file:
        json.dump(cases, file, ensure_ascii=False, separators=(",", ":"))
        file.write("\n")
    print(f"已產生 {len(cases)} 個固定案例")


if __name__ == "__main__":
    main()
