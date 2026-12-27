"""正式模型用嘅粵語平行語料及權重。"""

import bz2
import json
from collections import defaultdict
from hashlib import sha256
from pathlib import Path

from smart_corpora import (
    ORAL_SOURCE_WEIGHTS,
    ROOT,
    Document,
    clean_text,
    news_converter,
)

W = ROOT / "work/sources/training"
MARKERS = set("佢咗嘅喺係唔冇哋畀咁嗰呢啲攞乜嚟睇噉搵嘢嘞喎啦仲咩撳")


def parallel(split):
    for line in (W / f"21-{split}.json").read_text(encoding="utf8").splitlines():
        yield json.loads(line)["translation"]["yue"]


def filtered(lines):
    for line in lines:
        if MARKERS.intersection(line) and "http" not in line and "@" not in line:
            yield from (t for t in clean_text(line) if 3 <= len(t) <= 48)


def production_docs(old):
    # 只讀 train，排除索引由已凍結嘅開發／保留清單產生。
    path = W / "21-train.json"
    if (
        sha256(path.read_bytes()).hexdigest()
        != "38e6e62d3b73380d6222e8f458d4ca2d9ca72c31c8ba6c6faedc0001f7a90db6"
    ):
        raise ValueError("粵語平行語料快照不符")
    skip = set(
        map(int, Path(__file__).with_name("parallel-exclude.txt").read_text().split())
    )
    seen = {t for d in old for t in d.spans}
    spans = tuple(
        dict.fromkeys(
            t
            for i, t in enumerate(filtered(parallel("train")))
            if i not in skip and t not in seen
        )
    )
    if len(spans) != 113492 or sum(map(len, spans)) != 990023:
        raise ValueError("粵語訓練片段數目不符")
    return [*old, Document("parallel", "train", "parallel", spans)]


def weighted_scales(sizes, oral, weights, original):
    base = original({k: v for k, v in sizes.items() if k not in weights}, oral)
    total = sum(v for k, v in sizes.items() if k in ORAL_SOURCE_WEIGHTS)
    mass = 1_500_000 * oral
    for key in base:
        fraction = (
            (100 - sum(weights.values())) / 100 if key in ORAL_SOURCE_WEIGHTS else 1
        )
        base[key] *= mass / total * fraction
    for key, share in weights.items():
        if share:
            base[key] = mass * share / 100 / sizes[key]
    return base


CMN_SHA = "1cd5a2b08087461ca741ebc99241356d48991a667c73f67333e988426245ed7a"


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
            if blocked and any(
                s.startswith(t, i)
                for i in range(len(s))
                for t in blocked.get(s[i : i + 4], ())
            ):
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
