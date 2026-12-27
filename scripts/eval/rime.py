"""用獨立資料目錄編譯兩套 Rime 方案並驗證繁體詞級八股文，整碼輸入並讀取首九個候選。"""

import ctypes as c
import hashlib
import json
import os
import pathlib as P
import shutil
import sys
import time

if not __debug__ or c.sizeof(c.c_void_p) != 8:
    raise RuntimeError("需要 64 位元 Python，唔可用 -O")
work = P.Path("work/current").resolve()
install = P.Path(sys.argv[1]).resolve()
source = P.Path(sys.argv[2]).resolve()
scratch = work.parent / "rebuild"
isolated = scratch / "stock"
isolated.mkdir(parents=True, exist_ok=True)
shared = isolated / "shared"
model = "zh-hant-t-essay-bgw.gram"
pins = {
    model: "6dedb7c7a3d223a397a100ddecacebe073ba8ba655145b747b63a18d1e215cc9",
    "grammar.yaml": "a58ce9ef1dc8106634ed305565a832c06ddec9c01796501b1a4adaeb77264129",
}
if sys.argv[3] == "deploy":
    if any(isolated.iterdir()):
        raise RuntimeError("請先移走 work/rebuild/stock，避免重用舊部署。")
    (scratch / "rime-sha256.log").write_text(
        hashlib.sha256((install / "rime.dll").read_bytes()).hexdigest(), encoding="ascii"
    )
    shutil.copytree(install / "data", shared)
    for pattern in (
        "jyut6ping3*.dict.yaml",
        "jyut6ping3.schema.yaml",
        "symbols_cantonese.yaml",
        "essay-cantonese.txt",
    ):
        for f in source.glob(pattern):
            shutil.copy2(f, shared)
    for f in ("loengfan.schema.yaml", "loengfan.dict.yaml"):
        shutil.copy2(source / f, shared)
    for f in ("t2hkf.json", "HKVariantsFull.txt"):
        shutil.copy2(source / "opencc" / f, shared / "opencc")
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
probe = "neihou" if mode == "jyut6ping3" else "nihao"
assert decode(probe)[0]
clear(s)
mapped = [m for m in psutil.Process().memory_maps(grouped=False)
          if m.path.lower().endswith(model)]
print(mode, mapped, flush=True)
assert any(P.Path(m.path).samefile(shared / model) for m in mapped)
if "probe" in sys.argv:
    destroy(s)
    finalize()
    sys.exit()
cases = json.loads((work / "cases.json").read_text(encoding="utf8"))
try:
    with (work / (mode + ".jsonl")).open("w", encoding="utf8") as out:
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
