"""3.0 候選模型實驗。以固定驗證及保留清單隔離訓練資料。"""
import argparse
import bz2
from collections import defaultdict
from hashlib import sha256
import json
from pathlib import Path
import runpy

from smart_corpora import Document, ROOT, clean_text, load_corpus, news_converter, write_corpus

BENCH = runpy.run_path(str(Path(__file__).with_name("benchmark-smart-input.py")))
CMN_SHA = "1cd5a2b08087461ca741ebc99241356d48991a667c73f67333e988426245ed7a"


def forms(units):
    initial = BENCH["initial"]
    yield "full", "".join(units)
    yield "mixed", "".join(initial(u) if i % 3 == 1 else u for i, u in enumerate(units))
    yield "short", "".join(map(initial, units))


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def cases(base, external):
    table = BENCH["load_codes"](ROOT / "assets/templates")["jyutping"]
    seen = set()
    for split in ("test6", "test7", "test", "dev"):
        extra = split in ("test6", "test7")
        rows = read(external / f"{split}-inputs.json" if extra else base / f"{split}.json")
        for row in rows:
            if row["mode"] != "jyutping" or row["domain"].endswith("/mixed"):
                continue
            text = row["text"]
            if not extra and text in seen:
                continue
            seen.add(text)
            domain = split if extra else row["domain"].split("/")[0]
            units = row["jyutping"].split() if extra else [table[c] for c in text]
            if not units or "".join(units) != row["code"]:
                raise ValueError(f"{split} 嘅音節同原碼唔一致")
            for form, code in forms(units):
                yield dict(split=split, domain=f"{domain}/{form}", mode="jyutping",
                           code=code, text=text)


def cmn(path):
    if sha256(path.read_bytes()).hexdigest() != CMN_SHA:
        raise ValueError("Tatoeba 中文快照不符")
    convert = news_converter(examples=True)
    with bz2.open(path, "rt", encoding="utf-8") as file:
        for line in file:
            _, lang, sentence = line.rstrip("\n").split("\t", 2)
            if lang != "cmn":
                raise ValueError(lang)
            if len(sentence) <= 64:
                yield from (s for s in clean_text(convert(sentence)) if len(s) >= 4)


def training_pool(docs, targets, exclusions=()):
    # 四字起封鎖整段子串。較短嘅目標只比對段尾，評測另標出所有重疊。
    blocked = defaultdict(set)
    for text in targets:
        blocked[text[:4]].add(text)
    seen = {s for d in docs if d.split != "train" for s in d.spans if len(s) >= 4}
    excluded = set(exclusions)
    train = []
    for d in docs:
        if d.split != "train":
            continue
        keep = []
        for s in d.spans:
            if s in seen:
                continue
            seen.add(s)
            digest = sha256(s.encode()).hexdigest()
            if blocked and any(s.startswith(t, i) for i in range(len(s))
                               for t in blocked.get(s[i:i+4], ())):
                excluded.add(digest)
            if digest not in excluded:
                keep.append(s)
        if keep:
            train.append(Document(d.source, "train", d.name, tuple(keep)))
    return train, excluded


def release_pool(docs, path):
    hashes = Path(__file__).with_name("exclude.sha256").read_text().splitlines()
    extra = Document("cmn", "train", "cmn", tuple(cmn(path)))
    return training_pool([*docs, extra], set(), hashes)[0]


def prepare(base, external, output):
    docs = list(load_corpus(base / "corpus.jsonl"))
    docs.append(Document("cmn", "train", "cmn", tuple(cmn(output / "cmn.bz2"))))
    rows = list(cases(base, external))
    for name in ("dev", "final"):
        group = [r for r in rows if (r["split"] == "dev") == (name == "dev")]
        (output / f"{name}.json").write_text(json.dumps(group, ensure_ascii=False), encoding="utf8")
    train, excluded = training_pool(docs, {row["text"] for row in rows})
    (output / "exclude.sha256").write_bytes("".join(k + "\n" for k in sorted(excluded)).encode())
    print(write_corpus(output / "train.jsonl", train))
    write_corpus(output / "control.jsonl", (d for d in train if d.source != "cmn"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("external", type=Path)
    parser.add_argument("--base", type=Path, default=ROOT / "work/candidate-model/expanded/final")
    parser.add_argument("--output", type=Path, default=ROOT / "work/corpus30")
    args = parser.parse_args()
    prepare(args.base, args.external, args.output)
