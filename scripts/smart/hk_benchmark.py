"""以固定分組匯出香港粵語實驗案例，從逐筆解碼紀錄統計整段命中率。"""
import argparse
import json
import math
import random
from collections import defaultdict

from evaluate_corpus import BENCH, forms, read
from hk_experiment import OLD, SOURCES, W
from smart_corpora import ROOT, WRITTEN_SOURCES, load_corpus


def new_written():
    # 從原有測試分割另抽未量度段落，排除所有實驗語料出現過嘅原句。
    used = {r["text"] for path in (OLD / "dev.json", OLD / "final.json",
                                    W / "test.json", W / "validation.json")
            for r in read(path)}
    table = BENCH["load_codes"](ROOT / "assets/templates")["jyutping"]
    documents = load_corpus(ROOT / "work/candidate-model/expanded/final/corpus.jsonl")
    pool = list(dict.fromkeys(
        s for d in documents if d.split == "test" and d.source in WRITTEN_SOURCES
        for s in d.spans if 5 <= len(s) <= 14 and all(c in table for c in s) and s not in used))
    random.Random(4321).shuffle(pool)
    index = defaultdict(list)
    for text in pool[:900]:
        index[text[:4]].append(text)
    for path in [OLD / "train.jsonl", *(W / f"{s}.jsonl" for s in SOURCES)]:
        for doc in load_corpus(path):
            for s in doc.spans:
                for i in range(len(s)-3):
                    for text in index.get(s[i:i+4], ()):
                        if s.startswith(text, i):
                            used.add(text)
    for text in [x for x in pool[:900] if x not in used][:400]:
        for style, code in forms([table[c] for c in text]):
            yield dict(split="test", domain="writtenNew/"+style, mode="jyutping", text=text, code=code)


def prepare_cases():
    rows = read(W / "test.json") + list(new_written()) + read(OLD / "final.json")
    dev = read(W / "validation.json") + read(OLD / "dev.json")
    if {r["text"] for r in rows}.intersection(r["text"] for r in dev):
        raise ValueError("驗證及測試目標有重疊")
    for name, cases in (("validation-all", dev), ("final", rows)):
        (W / f"{name}.json").write_bytes(json.dumps(cases).encode())


def parse(path, cases):
    data = []
    for line in path.read_text(encoding="utf8").splitlines():
        if line.startswith("row\t"):
            _, index, _, rank, us, timeout = line.split()
            if int(index) != len(data):
                raise ValueError(f"{path} 案例次序有誤")
            data.append((int(rank), float(us)/1000, timeout == "true"))
    if len(data) != len(cases):
        raise ValueError(f"{path} 缺少案例")
    return data


def summary(rows):
    n = len(rows)
    one = sum(rank == 1 for rank, _, _ in rows)
    nine = sum(0 < rank <= 9 for rank, _, _ in rows)
    p95 = sorted(t for _, t, _ in rows)[math.ceil(.95*n)-1]
    limit = sum(timeout for _, _, timeout in rows)
    return f"{one}/{n} ({one/n:.2%}) · {nine}/{n} ({nine/n:.2%}) · {p95:.2f} · {limit}"


def report():
    cases = read(W / "final.json")
    models = [parse(W / f"final-{tag}.log", cases) for tag in "ABC"]
    groups = {"hk": "新增粵語", "writtenNew": "新增書面語", "oral": "原粵語",
              "written": "原書面語", "test6": "test6", "test7": "test7"}
    print("|組別|拼法|A 原模型|B 新語料|C 新語料加調權|\n|---|---|---|---|---|")
    for group, label in groups.items():
        for suffix, name in (("full", "全拼"), ("mixed", "混拼"), ("short", "簡拼"), ("", "合計")):
            indexes = [i for i, r in enumerate(cases) if r["domain"].startswith(group + "/")
                       and r["domain"].endswith(suffix)]
            values = [summary([m[i] for i in indexes]) for m in models]
            print("|" + "|".join([label, name, *values]) + "|")


    for group, label in [(("hk", "oral", "test6"), "粵語"), (("written", "writtenNew", "test7"), "書面語")]:
        indexes = [i for i, r in enumerate(cases) if r["domain"].split("/")[0] in group]
        for suffix, name in (("full", "全拼"), ("mixed", "混拼"), ("short", "簡拼"), ("", "合計")):
            ids = [i for i in indexes if cases[i]["domain"].endswith(suffix)]
            values = [summary([m[i] for i in ids]) for m in models]
            print("|" + "|".join([label+"三組", name, *values]) + "|")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("action", choices=("prepare", "report"))
    if cli.parse_args().action == "prepare":
        prepare_cases()
    else:
        report()
