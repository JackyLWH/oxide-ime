"""把有固定版本及授權的公開語料整理成獨立訓練及評測資料。"""

import bz2
from collections import Counter, defaultdict
import csv
from dataclasses import dataclass
from hashlib import sha256
import io
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
from tempfile import NamedTemporaryFile
from unicodedata import normalize
from urllib.request import Request, urlopen
from xml.etree import ElementTree
from zipfile import ZipFile


ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "work" / "candidate-model"
LEGICOST = "https://huggingface.co/datasets/Borrison/hk-legicost/resolve/340bd1917399d31286108bd8b8182686b9e8fa79/data/"
WIKINEWS_DUMP = "zhwikinews-20261101-pages-articles.xml.bz2"
WIKIPARSER_REV = "d922022ab6f4a41ed80ce8a4b480fc6b0d8fe902"
MOZTW_REV = "b473f2a3ee52920dce26d86cc02117479e257c18"
SOURCES = {
    "hkcancor-utf8.zip": (
        "https://raw.githubusercontent.com/fcbond/hkcancor/39aeadf920e0b5ca93d0ad7792c59e740e7bdd65/data/hkcancor-utf8.zip",
        961_514, "09223963b8756254e15353cad843f8a4b0cbc4b9223dc8a8fa27fb1cf846057e",
    ),
    "hbl-stories.zip": (
        "https://codeload.github.com/hblhk/stories/zip/6556d819a5fb1a914eb9dc1bb1e976ddb5ff3e99",
        3_214_023, "de883bccb811d76e0c31e06f74c8af93d5b81232d0dc0ceb3b021f7b0d07a020",
    ),
    "yue_sentences.tsv.bz2": (
        "https://downloads.tatoeba.org/exports/per_language/yue/yue_sentences.tsv.bz2",
        1_572_603, "9a53ba89025a390f4e54e5ebc4bb5508b0f6ee443869c1fac6c7cab262ec88c4",
    ),
    "legicost-train.csv": (
        LEGICOST + "train.csv?download=true",
        61_643_487, "9610572c04285577003636de56b101f1a79b30e9f135a1a1bf42f59180338c7d",
    ),
    "legicost-dev.csv": (
        LEGICOST + "dev-asr-0.csv?download=true",
        1_492_472, "1e0d4fa9aab725c14a4fabffe1d165ca2039cffd6b8b4c855c29457a81d6ead6",
    ),
    "legicost-test.csv": (
        LEGICOST + "test.csv?download=true",
        1_103_745, "774c55b13a8f09a5b02bea137e31db496b1280ed22fe6e3e33fb7970c3016e9c",
    ),
    WIKINEWS_DUMP: (
        f"https://dumps.wikimedia.org/zhwikinews/20261101/{WIKINEWS_DUMP}",
        33_815_460, "fbe8b706c9859f42b434400e3aa8a34a748fea64639b4636609399ddf97b969b",
    ),
    "mwparserfromhell.zip": (
        f"https://codeload.github.com/earwig/mwparserfromhell/zip/{WIKIPARSER_REV}",
        281_859, "2ff0a2875a51eb1e7a29f6579577ad6e36917bbb79270a31f8ca76527cfcfaa9",
    ),
    "moztw-cc0-sentences.zip": (
        f"https://codeload.github.com/moztw/cc0-sentences/zip/{MOZTW_REV}",
        1_143_413, "ecef88421dd8eff6f3ffbd9fab69e66b8965837bd863cc2b16d44df9544e6f0c",
    ),
}
HAN = re.compile(
    r"[\u3007\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff"
    r"\U00020000-\U0002a6df\U0002a700-\U0002ebef\U0002ebf0-\U0002ee5f"
    r"\U0002f800-\U0002fa1f\U00030000-\U0003347f]+"
)
SPLITS = ("test", "dev", "train")
ORAL_SOURCE_WEIGHTS = {"hkcancor": 0.5, "tatoeba": 0.4, "hbl": 0.1}
WRITTEN_SOURCES = ("legicost", "wikinews", "moztw", "cmn")
MOZTW_SENTENCES = {"setences.txt", "cvsprint_201902.txt", "tg_common_voice.txt", "lms.txt", "gov_press_release.txt"}
NON_RENDERED_MARKUP = re.compile(r"<!--.*?(?:-->|$)|<nowiki\b[^>]*>.*?</nowiki\s*>", re.I | re.S)
PUBLISHED = re.compile(r"\{\{\s*publish\s*(?:\||\}\})", re.I)
EXCLUDED_NEWS = re.compile(
    r"\{\{\s*(?:(?:template|模板)\s*:\s*)?"
    r"(?:cc|copyvio|copyright[ _-]+violation|voa|ktnews[ _-]+hatnote|未發布|未发布)"
    r"\s*(?:\||\}\})", re.I,
)
REFERENCE_HEADING = re.compile(
    r"(?:來源|来源|(?:新聞|新闻|消息|資料|资料)(?:來源|来源)|外部(?:連結|链接)|"
    r"(?:參考|参考)(?:資料|资料|文獻|文献)?|(?:相關|相关)(?:新聞|新闻|報道|报道)|"
    r"(?:延伸|拓展)(?:閱讀|阅读)|註釋|注釋|注释)"
)
MEDIA_LINK = re.compile(r"^\s*:?\s*(?:file|image|media|category|檔案|文件|圖像|图像|分類|分类)\s*:", re.I)


@dataclass(frozen=True)
class Document:
    source: str
    split: str
    name: str
    spans: tuple[str, ...]


def verify(path, size, expected):
    with path.open("rb") as stream:
        actual = sha256()
        remaining = size + 1
        while remaining and (chunk := stream.read(min(remaining, 1 << 20))):
            actual.update(chunk)
            remaining -= len(chunk)
    if remaining != 1 or actual.hexdigest() != expected:
        raise ValueError(f"{path.name} 並非指定的語料快照，請使用原始快取")


def verified_sources(directory, offline):
    for name, (url, size, digest) in SOURCES.items():
        path = directory / name
        if not path.is_file() and not offline:
            directory.mkdir(parents=True, exist_ok=True)
            temporary = None
            request = Request(url, headers={"User-Agent": "OxideIME-corpus-builder/1"})
            try:
                with urlopen(request, timeout=90) as stream, NamedTemporaryFile(
                    dir=directory, prefix=f".{name}.", delete=False
                ) as output:
                    temporary = Path(output.name)
                    remaining = size + 1
                    while remaining and (chunk := stream.read(min(remaining, 1 << 20))):
                        output.write(chunk)
                        remaining -= len(chunk)
                verify(temporary, size, digest)
                temporary.replace(path)
            finally:
                if temporary is not None:
                    temporary.unlink(missing_ok=True)
        verify(path, size, digest)


def clean_text(text):
    return tuple(HAN.findall(normalize("NFC", text)))


def split_for(name):
    bucket = int.from_bytes(sha256(name.encode()).digest()[:4], "little") % 10
    return SPLITS[min(bucket, 2)]


def hkcancor(path):
    recordings = defaultdict(list)
    with ZipFile(path) as archive:
        for filename in sorted(archive.namelist()):
            match = re.match(r"utf8/(FC-(?:R)?\d+)", filename)
            if not match:
                continue
            data = archive.read(filename).decode("utf-8-sig")
            for turn in re.findall(r"<sent_tag>(.*?)</sent_tag>", data, flags=re.S):
                words = [line.strip().partition("/")[0] for line in turn.splitlines() if "/" in line]
                recordings[match[1]].extend(clean_text("".join(words)))
    for name, spans in recordings.items():
        yield Document("hkcancor", split_for(name), name, tuple(spans))


def tatoeba(path):
    groups = defaultdict(list)
    with bz2.open(path, "rt", encoding="utf-8", newline="") as file:
        for line in file:
            number, language, sentence = line.split("\t", 2)
            if language != "yue":
                raise ValueError("Tatoeba 語料包含其他語言")
            # 限於短例句，降低長段翻譯或百科文章在口語語域的比例。
            if len(sentence.strip()) <= 64:
                groups[int(number) // 50].extend(clean_text(sentence))
    for block, spans in sorted(groups.items()):
        name = f"yue-{block}"
        yield Document("tatoeba", split_for(name), name, tuple(spans))


def hbl(path):
    with ZipFile(path) as archive:
        sheets = {
            PurePosixPath(name).name: name
            for name in archive.namelist()
            if "/legacy/sheets/" in name and name.endswith(".csv")
        }
        catalog = next(name for name in archive.namelist() if name.endswith("/legacy/utils/storylist.csv"))
        with archive.open(catalog) as stream:
            records = list(csv.DictReader(io.TextIOWrapper(stream, encoding="utf-8-sig")))
        seen = set()
        for record in records:
            sheet = record["legacysheet"]
            name = f"hbl-{record['storyid']}"
            # 只採用本地原創作者的讀本，沿用收錄原作的 CC BY 4.0 授權。
            if name in seen or sheet not in sheets or not record["author"] or record["originalAuthor"]:
                continue
            attribution = record["attribution"] or ""
            if re.search(r"\b(?:NC|ND|SA|copyright)\b", attribution, re.I):
                continue
            with archive.open(sheets[sheet]) as stream:
                panels = list(csv.reader(io.TextIOWrapper(stream, encoding="utf-8-sig", newline="")))
            spans = tuple(
                span for head, words in zip(panels[0::4], panels[1::4])
                if head and re.fullmatch(r"\[\d+\]", head[0].strip())
                for span in clean_text("".join(words))
            )
            if spans:
                seen.add(name)
                yield Document("hbl", split_for(name), name, spans)


def legicost(directory):
    seen_meetings = set()
    for split in SPLITS:
        meetings = defaultdict(list)
        with (directory / f"legicost-{split}.csv").open(encoding="utf-8-sig", newline="") as file:
            for row in csv.DictReader(file, delimiter="\t"):
                meeting = re.search(r"_(M\d+)_[0-9]+_", row["audio"])
                if meeting is None:
                    raise ValueError("HK-LegiCoST 錄音缺少會議編號")
                if meeting[1] not in seen_meetings:
                    meetings[meeting[1]].extend(clean_text(row["transcript"]))
        for name, spans in sorted(meetings.items()):
            yield Document("legicost", split, name, tuple(spans))
        seen_meetings.update(meetings)


def moztw(path):
    with ZipFile(path) as archive:
        for filename in sorted(archive.namelist()):
            parts = PurePosixPath(filename).parts
            if len(parts) != 3 or parts[1] != "zh-TW" or parts[2] not in MOZTW_SENTENCES:
                continue
            lines = archive.read(filename).decode("utf-8-sig").splitlines()
            for start in range(0, len(lines), 64):
                name = f"moztw-{parts[2]}-{start // 64}"
                spans = tuple(
                    span for line in lines[start:start + 64]
                    if 0 < len(line.strip()) <= 64
                    for span in clean_text(line)
                )
                if spans:
                    yield Document("moztw", split_for(name), name, spans)


def is_published_news(text):
    visible = NON_RENDERED_MARKUP.sub("", text)
    return bool(PUBLISHED.search(visible)) and not EXCLUDED_NEWS.search(visible)


def news_body(wiki, text):
    # 剔除在繁簡切換時隱藏的規則，保留正文及維基連結的顯示文字。
    text = re.sub(r"-\{[^{}]*\}-", " ", text)
    pieces = []
    for node in wiki.parse(text).nodes:
        if isinstance(node, wiki.nodes.Heading):
            if REFERENCE_HEADING.fullmatch(node.title.strip_code().strip(" \t:：")):
                break
        elif isinstance(node, wiki.nodes.Wikilink):
            if not MEDIA_LINK.match(str(node.title)):
                pieces.append(node.__strip__())
                continue
        elif isinstance(node, (wiki.nodes.Text, wiki.nodes.HTMLEntity)):
            pieces.append(node.__strip__())
            continue
        elif isinstance(node, wiki.nodes.Tag) and str(node.tag).lower() in {"b", "i", "em", "strong", "span", "p"}:
            pieces.append(node.__strip__())
            continue
        pieces.append(" ")
    return "".join(piece or " " for piece in pieces)


def conversion_table(name, revision, digest):
    # 字庫自動更新唔應改動已鎖定嘅訓練／保留切分。
    path = "assets/templates/s2t/" + name
    data = (ROOT / path).read_bytes()
    if sha256(data).hexdigest() != digest:
        data = subprocess.check_output(["git", "show", f"{revision}:{path}"], cwd=ROOT)
        if sha256(data).hexdigest() != digest:
            raise ValueError(f"{name} 唔符合訓練快照")
    return json.loads(data)


def news_converter(*, examples=False):
    current = "483954f8ba4bb655244ac6f0c26ea2d0dbc81482"
    characters = str.maketrans(conversion_table(
        "s2t-char.min.json", current,
        "413d6cce12aee19c6007763841aaaf9afc1ac81c2746dad5b3426ca050a3b3ae"))
    phrases = conversion_table(
        "s2t-phrase.min.json", current if examples else "e31bd94cfc9db6fd9e0d44528323e80a48fd85f8",
        "9442e205acd45361e38e9a9b74f141a4175b82b8aeaf710bad1035fb8d61f4be" if examples else
        "9b4658bd07a117f16fe2f5dfdc5fc7e7a401da3c7bfe1b680a0a57aeea85ad3d")
    by_first = defaultdict(list)
    for phrase, target in sorted(phrases.items(), key=lambda item: -len(item[0])):
        by_first[phrase[0]].append((phrase, target))

    def convert(text):
        parts = []
        index = 0
        while index < len(text):
            char = text[index]
            for phrase, target in by_first.get(char, ()):
                if text.startswith(phrase, index):
                    parts.append(target)
                    index += len(phrase)
                    break
            else:
                parts.append(char.translate(characters))
                index += 1
        return "".join(parts)

    return convert


def wikinews(directory):
    sys.path.insert(0, f"{directory / 'mwparserfromhell.zip'}/mwparserfromhell-{WIKIPARSER_REV}/src")
    try:
        import mwparserfromhell as wiki
    finally:
        sys.path.pop(0)
    convert = news_converter()
    with bz2.open(directory / WIKINEWS_DUMP, "rb") as source:
        pages = ElementTree.iterparse(source, ("start", "end"))
        _, root = next(pages)
        ns = root.tag.partition("}")[0] + "}"
        for event, page in pages:
            if event != "end" or page.tag != ns + "page":
                continue
            if page.findtext(ns + "ns") == "0" and page.find(ns + "redirect") is None:
                raw = page.findtext(f"{ns}revision/{ns}text") or ""
                if is_published_news(raw):
                    name = "wikinews-" + page.findtext(ns + "id")
                    spans = tuple(
                        span for span in clean_text(convert(news_body(wiki, raw))) if len(span) >= 4
                    )
                    if spans:
                        yield Document("wikinews", split_for(name), name, spans)
            root.clear()


def deduplicate(documents):
    previous = set()
    long_runs = set()
    for split in SPLITS:
        in_split = set()
        for document in documents:
            if document.split != split:
                continue
            spans = []
            for text in document.spans:
                if text in previous or (len(text) >= 16 and text in long_runs):
                    continue
                spans.append(text)
                if split != "train" and len(text) >= 4:
                    in_split.add(text)
                if len(text) >= 16:
                    long_runs.add(text)
            if spans:
                yield Document(document.source, split, document.name, tuple(spans))
        previous.update(in_split)


def prepare(directory):
    return list(deduplicate([
        *hkcancor(directory / "hkcancor-utf8.zip"),
        *tatoeba(directory / "yue_sentences.tsv.bz2"),
        *hbl(directory / "hbl-stories.zip"),
        *legicost(directory),
        *wikinews(directory),
        *moztw(directory / "moztw-cc0-sentences.zip"),
    ]))


def write_corpus(path, documents):
    path.parent.mkdir(parents=True, exist_ok=True)
    summary = defaultdict(Counter)
    with path.open("w", encoding="utf-8", newline="\n") as file:
        for item in documents:
            row = (item.source, item.split, item.name, item.spans)
            print(json.dumps(row, ensure_ascii=False, separators=(",", ":")), file=file)
            counters = summary[item.source, item.split]
            counters["documents"] += 1
            counters["segments"] += len(item.spans)
            counters["characters"] += sum(map(len, item.spans))
    return {"/".join(name): dict(counts) for name, counts in sorted(summary.items())}


def load_corpus(path):
    with path.open(encoding="utf-8") as file:
        for line in file:
            source, split, name, spans = json.loads(line)
            yield Document(source, split, name, tuple(spans))
