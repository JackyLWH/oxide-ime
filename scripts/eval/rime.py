"""用獨立資料目錄編譯兩套 Rime 方案並驗證繁體詞級八股文，整碼輸入並讀取首九個候選。"""

import ctypes as c
import hashlib
import json
import os
import pathlib as P
import shutil
import sys
import time
from urllib.request import urlopen

if not __debug__ or c.sizeof(c.c_void_p) != 8:
    raise RuntimeError("需要 64 位元 Python，唔可用 -O")
work = P.Path("work/current").resolve()
install = P.Path(sys.argv[1]).resolve()
source = P.Path(sys.argv[2]).resolve()
scratch = work.parent / "rebuild"
nine = "--nine" in sys.argv
isolated = scratch / ("stock-nine" if nine else "stock")
isolated.mkdir(parents=True, exist_ok=True)
shared = isolated / "shared"
model = "zh-hant-t-essay-bgw.gram"
pins = {
    model: "6dedb7c7a3d223a397a100ddecacebe073ba8ba655145b747b63a18d1e215cc9",
    "grammar.yaml": "a58ce9ef1dc8106634ed305565a832c06ddec9c01796501b1a4adaeb77264129",
}

# 只取原裝方案所需嘅檔案。保留評測用嘅換行格式，唔讀個人補丁或用戶詞庫。
CANTONESE = "rime/rime-cantonese/259f0e48bba840c3a2e0d117539e96937f3d89bc"
LOENGFAN = "CanCLID/rime-loengfan/987ac95b02f957e8764a2f45222a4006c188ed50"
SCHEMA_FILES = {
    "essay-cantonese.txt": "a73fe3ea1004531d4872165cbcc753cea172d865277ad9996a4fe6415582f9cb",
    "jyut6ping3.chars.dict.yaml": "9b053a594c80eae76545bcdd83239884a49b1ba48b89ca0ab9e8daac79f33013",
    "jyut6ping3.dict.yaml": "4301001fb7bb52d5d1a9c032c519ac18ba50677e926e01006e34a48788385efa",
    "jyut6ping3.lettered.dict.yaml": "9f02d0bffadc5b25d52417095bbc045daa97997c95abd725b3a8d4489077004a",
    "jyut6ping3.maps.dict.yaml": "c4fb7606917a2ba0bc94b2451c35c799b5ff1f90c2f89dfed70c98ef1ec53d7f",
    "jyut6ping3.phrase.dict.yaml": "a36980c91075b64f207b8e3d868525be0da7f27b254976b48fe0e72383097102",
    "jyut6ping3.schema.yaml": "18f4dcf2ffec2786f49f407688396242e5e9bdb14395619cee9309ea1b8a5f5e",
    "jyut6ping3.words.dict.yaml": "d8f97fa7579e023b6f22994c29b5068a3a19bbe7fab5d10514151fb6f4b279c1",
    "loengfan.dict.yaml": "bd922144a3f5ebd8c9850df3a3894b1a896d8639777b5374e4eb4624c7cf386c",
    "loengfan.schema.yaml": "9f5b82cb31eda523e13a00e23008f75f4fc109d78b8d0ab8a0542644bcf15b60",
    "opencc/HKVariantsFull.txt": "052476196b29f0f6f8c13c843812a99d525e125cab76e8b70c5829aa1c4d0d3b",
    "opencc/t2hkf.json": "c3b15d7b534765281682a3fa27163d75016f9d8833ef631d75fa1c25785425ef",
    "symbols_cantonese.yaml": "a3169434a822b5a80ba00942ddc6028fd52ea82e5374f29f0c0452829580be0d"
}


def deploy_sources():
    for name, expected in SCHEMA_FILES.items():
        if sys.argv[2] == "upstream":
            revision = LOENGFAN if name.startswith("loengfan.") else CANTONESE
            url = f"https://raw.githubusercontent.com/{revision}/{name}"
            with urlopen(url, timeout=60) as response:
                data = response.read()
        else:
            data = (source / name).read_bytes()
        data = data.replace(b"\r\n", b"\n")
        if name != "jyut6ping3.chars.dict.yaml":
            data = data.replace(b"\n", b"\r\n")
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"方案來源同評測快照不符：{name}")
        (shared / name).write_bytes(data)


if sys.argv[3] == "deploy":
    if any(isolated.iterdir()):
        raise RuntimeError("請先移走 work/rebuild/stock，避免重用舊部署。")
    if nine:
        for name in ("jyut6ping3", "luna_pinyin"):
            (isolated / f"{name}.custom.yaml").write_bytes(b'patch:\n  "translator/max_sentences": 9\n')
    (scratch / ("rime-nine-sha256.log" if nine else "rime-sha256.log")).write_text(
        hashlib.sha256((install / "rime.dll").read_bytes()).hexdigest(), encoding="ascii"
    )
    shutil.copytree(install / "data", shared)
    deploy_sources()
    print(
        {
            p.name: hashlib.sha256(p.read_bytes()).hexdigest()
            for p in shared.iterdir()
            if p.is_file()
        }
    )
for name, expected in pins.items():
    if sys.argv[3] == "deploy":
        shutil.copy2(work.parent / "sources/rime" / name, shared / name)
    with (shared / name).open("rb") as stream:
        digest = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
        if digest.hexdigest() != expected:
            raise ValueError(name)
dll_dir = os.add_dll_directory(str(install))
dll = c.CDLL(str(install / "rime.dll"))
I, S, PTR, U = c.c_int, c.c_char_p, c.c_void_p, c.c_size_t


class Traits(c.Structure):
    _fields_ = (
        [("size", I)]
        + [(n, S) for n in ["shared", "user", "dist", "dist_code", "dist_ver", "app"]]
        + [
            ("modules", PTR),
            ("loglevel", I),
            ("logdir", S),
            ("prebuilt", S),
            ("staging", S),
        ]
    )


class Composition(c.Structure):
    _fields_ = [(n, I) for n in ["length", "cursor", "start", "end"]] + [("preedit", S)]


class Candidate(c.Structure):
    _fields_ = [("text", S), ("comment", S), ("reserved", PTR)]


class Menu(c.Structure):
    _fields_ = [
        (n, I) for n in ["page_size", "page_no", "last", "highlight", "count"]
    ] + [("candidates", c.POINTER(Candidate)), ("keys", S)]


class Context(c.Structure):
    _fields_ = [
        ("size", I),
        ("composition", Composition),
        ("menu", Menu),
        ("preview", S),
        ("labels", PTR),
    ]


def sized(t):
    x = t()
    x.size = c.sizeof(t) - c.sizeof(I)
    return x


def bind(n, out, *types):
    f = getattr(dll, "Rime" + n, None)
    if f is None:
        raise RuntimeError(n)
    f.restype = out
    f.argtypes = types
    return f


setup = bind("Setup", None, c.POINTER(Traits))
init = bind("Initialize", None, c.POINTER(Traits))
finalize = bind("Finalize", None)
create = bind("CreateSession", U)
destroy = bind("DestroySession", I, U)
schema = bind("SelectSchema", I, U, S)
clear = bind("ClearComposition", None, U)
key = bind("ProcessKey", I, U, I, I)
ctx = bind("GetContext", I, U, c.POINTER(Context))
freectx = bind("FreeContext", I, c.POINTER(Context))
opt = bind("SetOption", None, U, S, I)
t = sized(Traits)
t.shared = str(shared).encode()
t.user = str(isolated).encode()
t.app = b"rime.oxide-benchmark"
t.loglevel = 0 if "probe" in sys.argv else 2
t.logdir = b""
setup(c.byref(t))

if sys.argv[3] == "deploy":
    bind("DeployerInitialize", None, c.POINTER(Traits))(c.byref(t))
    assert bind("DeployConfigFile", I, S, S)(b"default.yaml", b"config_version")
    for name in ("loengfan", "cangjie5", "stroke", "luna_pinyin", "jyut6ping3"):
        ok = bind("DeploySchema", I, S)(str(shared / (name + ".schema.yaml")).encode())
        print(name, ok, flush=True)
        if not ok:
            sys.exit(1)
    finalize()
    sys.exit()

init(c.byref(t))
s = create()
mode = sys.argv[3]
result_name = mode + ("_nine" if nine else "")
assert s and schema(s, mode.encode())
for o in ["ascii_mode", "simplification", "trad_tw"]:
    opt(s, o.encode(), 0)
if mode == "jyut6ping3":
    opt(s, b"variants_hk", 1)
# librime 1.18.0 rime_api.h，data_size 後第 90 個函式為 set_input。
dll.rime_get_api.restype = c.POINTER(PTR)
api = dll.rime_get_api()
assert c.cast(api, c.POINTER(I))[0] >= 90 * c.sizeof(PTR)
assert api[1] == c.cast(setup, PTR).value and api[19] == c.cast(key, PTR).value
assert c.CFUNCTYPE(S)(api[73])() == b"1.18.0"
set_input = c.CFUNCTYPE(I, U, S)(api[90])


def decode(code):
    clear(s)
    start = time.perf_counter_ns()
    if not set_input(s, code.encode()):
        return [], "reject", 0
    values = []
    while True:
        x = sized(Context)
        if not ctx(s, c.byref(x)):
            break
        try:
            values.extend(
                x.menu.candidates[j].text.decode() for j in range(x.menu.count)
            )
            if x.menu.last or not x.menu.count or len(values) >= 9:
                break
        finally:
            freectx(c.byref(x))
        if not key(s, 0xFF56, 0):
            break
    return (
        values[:9],
        "ok" if values else "empty",
        (time.perf_counter_ns() - start) / 1000,
    )


sys.path.insert(0, str(scratch / "lib"))
import psutil

config = (isolated / "build" / (mode + ".schema.yaml")).read_text(encoding="utf8")
for field in ('language: "zh-hant-t-essay-bgw"', "contextual_suggestions: true",
              "max_homophones: 7", "max_homographs: 7"):
    assert field in config, field
import re
translator = re.search(r"(?m)^translator:\s*\n((?:[ \t]+.*\n)+)", config)
assert translator, "缺少 translator"
limit = re.search(r"(?m)^  max_sentences: (\d+)$", translator[1])
actual = int(limit[1]) if limit else 1
assert actual == (9 if nine else 1), actual
print(result_name, "max_sentences", actual, flush=True)
probe = "neihou" if mode == "jyut6ping3" else "nihao"
assert decode(probe)[0]
clear(s)
mapped = [m for m in psutil.Process().memory_maps(grouped=False)
          if m.path.lower().endswith(model)]
print(result_name, mapped, flush=True)
assert any(P.Path(m.path).samefile(shared / model) for m in mapped)
if "probe" in sys.argv:
    destroy(s)
    finalize()
    sys.exit()
cases = json.loads((work / "cases.json").read_text(encoding="utf8"))
try:
    with (work / (result_name + ".jsonl")).open("w", encoding="utf8") as out:
        for rnd in range(int(sys.argv[4])):
            for i, row in enumerate(cases):
                if row["kind"] == "前文":
                    continue
                for j, code in enumerate(row["y" if mode == "jyut6ping3" else "m"]):
                    result, status, us = decode(code)
                    print(
                        json.dumps([rnd, i, j, status, us, result], ensure_ascii=False),
                        file=out,
                    )
                if i % 250 == 0:
                    out.flush()
finally:
    destroy(s)
    finalize()
