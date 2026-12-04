"""把已分好的公開語料轉為智能組句的固定評測案例。"""
import argparse
import json
import random
import re
from pathlib import Path


def load_codes(templates):
    quick, jyutping = {}, {}
    for line in (templates / "cangjie3.dict.yaml").read_text(encoding="utf-8-sig").splitlines():
        fields = line.split("\t")
        if len(fields) >= 2 and len(fields[0]) == 1 and re.fullmatch("[a-z]+", fields[1]):
            text, code = fields[:2]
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
    return {"quick": quick, "jyutping": jyutping}


def sentences(documents):
    for _, entries in documents:
        for _, tokens in entries:
            text = "".join(tokens)
            for start in range(0, len(text), 12):
                part = text[start:start + 12]
                if len(part) >= 3:
                    yield part


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpora", type=Path, help="包含 oral-dev.json 等獨立語料的目錄")
    parser.add_argument("output", type=Path, help="輸出 JSON 案例")
    parser.add_argument("--count", type=int, default=180, help="每組最多樣本")
    args = parser.parse_args()
    templates = Path(__file__).resolve().parents[1] / "assets" / "templates"
    codes = load_codes(templates)
    cases = []
    for split in ("dev", "test"):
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
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", encoding="utf-8", newline="\n") as file:
        json.dump(cases, file, ensure_ascii=False, separators=(",", ":"))
        file.write("\n")
    print(f"已產生 {len(cases)} 個固定案例")


if __name__ == "__main__":
    main()
