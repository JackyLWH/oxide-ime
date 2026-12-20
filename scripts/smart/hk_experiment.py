"""香港粵語離線實驗，資料卡及授權見 docs/research/hk-corpus.md。"""
from pathlib import Path
import csv
import json
import random
import runpy
import sys
from collections import defaultdict
from hashlib import sha256

from evaluate_corpus import BENCH, forms, read
from smart_corpora import ROOT, ORAL_SOURCE_WEIGHTS, Document, clean_text, load_corpus, write_corpus

W = ROOT / 'work/yue30'
OLD = ROOT / 'work/corpus30'
MARKERS = set("佢咗嘅喺係唔冇哋畀咁嗰呢啲攞乜嚟睇噉搵嘢嘞喎啦仲咩撳")
SOURCES = ('parallel', 'story', 'en', 'ja', 'qa')


def parallel(split):
    for line in (W / f'21-{split}.json').read_text(encoding='utf8').splitlines():
        yield json.loads(line)['translation']['yue']


def sources():
    import duckdb
    yield 'parallel', parallel('train')
    with (W / '14.csv').open(encoding='utf8') as f:
        yield 'story', (r['transcription'] for r in csv.DictReader(f))
    for name, number in [('en', 26), ('ja', 27)]:
        rows = duckdb.read_parquet(str(W / f'{number}-train.parquet')).project('source')
        yield name, (r[0] for r in rows.fetchall())
    with (W / '55-train.jsonl').open(encoding='utf8') as f:
        yield 'qa', (json.loads(line)[k] for line in f for k in ('instruction', 'output'))


def prepare():
    codes = BENCH['load_codes'](ROOT / 'assets/templates')['jyutping']
    old = list(load_corpus(OLD / 'train.jsonl'))
    seen = {t for d in old for t in d.spans}
    blocked = {r['text'] for name in ('dev','final') for r in read(OLD / (name+'.json'))}
    held = {}
    for split in ('test','validation'):
        pool = [s for line in parallel(split) for s in clean_text(line)
                if 5 <= len(s) <= 14 and MARKERS.intersection(s) and all(c in codes for c in s)]
        random.Random(split).shuffle(pool)
        choices = list(dict.fromkeys(s for s in pool if s not in blocked and s not in seen))
        blocked.update(pool)
        held[split] = choices[:1000]
    for split in ('test','validation'):
        matched = BENCH['unseen_cases']([dict(text=t) for t in held[split]], old)
        rows = []
        for r in matched[:400 if split == 'test' else 180]:
            for style, code in forms([codes[c] for c in r['text']]):
                rows.append(dict(split=split, domain='hk/'+style, mode='jyutping',code=code, **r))
        (W / (split+'.json')).write_text(json.dumps(rows,ensure_ascii=False),encoding='utf8')
    index = defaultdict(list)
    for t in blocked:
        if len(t)>=4:
            index[t[:4]].append(t)
    for name, lines in sources():
        spans = []
        for t in filtered(lines):
            if t in seen:
                continue
            seen.add(t)
            if not any(t.startswith(x, i) for i in range(len(t)-3) for x in index.get(t[i:i+4], ())):
                spans.append(t)
        print(write_corpus(W / (name+'.jsonl'),[Document(name,'train',name,spans)]),flush=True)


# 舊口語三來源保留 50/40/10 內部比例。固定有效計數總量，控制剪枝尺度。
CONFIG = {'p': (0.60,[60,0,0,0,0]), 'ps':(0.60,[45,15,0,0,0]),
          'tr':(0.60,[40,10,10,5,0]), 'qa':(0.60,[40,10,10,5,5]),
          'high':(0.80,[40,10,10,5,5]), 'mid':(0.40,[40,10,10,5,5])}


def filtered(lines):
    for line in lines:
        if MARKERS.intersection(line) and 'http' not in line and '@' not in line:
            yield from (t for t in clean_text(line) if 3 <= len(t) <= 48)


def production_docs(old):
    # 只讀 train，排除索引由已凍結嘅開發／保留清單產生。
    path = W / '21-train.json'
    if sha256(path.read_bytes()).hexdigest() != '38e6e62d3b73380d6222e8f458d4ca2d9ca72c31c8ba6c6faedc0001f7a90db6':
        raise ValueError('粵語平行語料快照不符')
    skip = set(map(int, Path(__file__).with_name('parallel-exclude.txt').read_text().split()))
    seen = {t for d in old for t in d.spans}
    spans = tuple(dict.fromkeys(t for i, t in enumerate(filtered(parallel('train')))
                                if i not in skip and t not in seen))
    if len(spans) != 113492 or sum(map(len, spans)) != 990023:
        raise ValueError('粵語訓練片段數目不符')
    return [*old, Document('parallel', 'train', 'parallel', spans)]


def weighted_scales(sizes, oral, weights, original):
    base = original({k: v for k, v in sizes.items() if k not in weights}, oral)
    total = sum(v for k, v in sizes.items() if k in ORAL_SOURCE_WEIGHTS)
    mass = 1_500_000 * oral
    for key in base:
        fraction = (100 - sum(weights.values())) / 100 if key in ORAL_SOURCE_WEIGHTS else 1
        base[key] *= mass / total * fraction
    for key, share in weights.items():
        if share:
            base[key] = mass * share / 100 / sizes[key]
    return base


def train(name):
    trainer = runpy.run_path(str(Path(__file__).with_name('train-smart-model.py')))
    rate, shares = CONFIG[name]
    weights = dict(zip(SOURCES,shares))
    docs = list(load_corpus(OLD / 'train.jsonl'))
    for key, mass in weights.items():
        if mass:
            docs.extend(load_corpus(W / (key+'.jsonl')))
    def scale(sizes, oral):
        return weighted_scales(sizes, oral, weights, trainer['source_scales'])

    data = trainer['compile_model'](docs,3,rate,'witten-bell',scales=scale)
    (W / (name+'.bin')).write_bytes(data)
    print(name,len(data),sha256(data).hexdigest(),flush=True)


if __name__ == '__main__':
    for job in sys.argv[1:]:
        prepare() if job == 'prepare' else train(job)
