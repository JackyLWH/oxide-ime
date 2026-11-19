"""用隔離 librime 會話重建 Oxide IME 的粵拼排序參考。"""
import argparse
import ctypes as c
import os
from pathlib import Path
import re
import shutil
from tempfile import TemporaryDirectory

from project import HOMOPHONE, PROJECT, workspace, write_result


SCHEMA = """schema:
  schema_id: rust_ime_native_dump
  name: Oxide IME reference
  version: "1"
engine:
  processors: [speller]
  segmentors: [abc_segmentor]
  translators: [lua_translator@*native_dump]
speller:
  alphabet: abcdefghijklmnopqrstuvwxyz
"""
EXPORTER = r"""
return {
 init = function(env)
  local memory = Memory(env.engine, Schema('sorted_jyutping_no_tone'))
  local root = rime_api.get_user_data_dir()
  local out = assert(io.open(root .. '/native-order.tsv', 'wb'))
  for query in io.lines(root .. '/queries.txt') do
   for entry in memory:dictiter_lookup(query, false, 20000):iter() do
    out:write(query, '\t', entry.text, '\t', table.concat(memory:decode(entry.code), ' '), '\n')
   end
  end
  out:close()
  memory:disconnect()
 end,
 func = function() end
}
"""


class Traits(c.Structure):
    _fields_ = [("data_size", c.c_int)] + [(name, c.c_char_p) for name in (
        "shared_data_dir", "user_data_dir", "distribution_name", "distribution_code_name",
        "distribution_version", "app_name"
    )] + [
        ("modules", c.POINTER(c.c_char_p)), ("min_log_level", c.c_int),
        ("log_dir", c.c_char_p), ("prebuilt_data_dir", c.c_char_p), ("staging_dir", c.c_char_p),
    ]


def queries(schema):
    rules = []
    for line in schema.splitlines():
        match = re.match(r"\s*-\s*derive/([^/]*)/([^/]*)/\s*(?:#.*)?$", line)
        if match:
            pattern, replacement = match.groups()
            replacement = re.sub(r"\$(\d+)", r"\\g<\1>", replacement)
            rules.append((re.compile(pattern), replacement))
    codes = set()
    readings = {line.split("\t")[1] for line in (HOMOPHONE / "pronunciation.tsv").read_text(encoding="utf-8").splitlines()}
    for reading in readings:
        if " " in reading:
            continue
        values = {reading}
        for pattern, replacement in rules:
            values.update({pattern.sub(replacement, value) for value in values})
        codes.update(re.sub(r"[1-6]$", "", value) for value in values if value)
    return sorted(codes)


def export(dll_dir, profile, schemas):
    header = (PROJECT / "third_party" / "librime" / "rime_api.h").read_text(encoding="utf-8")
    block = header.split("typedef struct RIME_FLAVORED(rime_api_t) {", 1)[1].split("} RIME_FLAVORED(RimeApi)", 1)[0]
    names = re.findall(r"\(\*(\w+)\)\s*\(", block)
    api_type = type("RimeApi", (c.Structure,), {
        "_fields_": [("data_size", c.c_int)] + [(name, c.c_void_p) for name in names]
    })
    for name in ("shared", "build", "logs"):
        (profile / name).mkdir()
    traits = Traits(
        data_size=c.sizeof(Traits) - c.sizeof(c.c_int),
        shared_data_dir=str(profile / "shared").encode(),
        user_data_dir=str(profile).encode(),
        app_name=b"rime.oxide_ime_reference",
        modules=(c.c_char_p * 4)(b"default", b"deployer", b"lua", None),
        min_log_level=2,
        log_dir=str(profile / "logs").encode(),
        staging_dir=str(profile / "build").encode(),
    )
    with os.add_dll_directory(str(dll_dir)):
        dll = c.CDLL(str(dll_dir / "rime.dll"))
        dll.rime_get_api.restype = c.POINTER(api_type)
        api = dll.rime_get_api().contents

        def call(name, result, args=(), values=()):
            if getattr(api_type, name).offset + c.sizeof(c.c_void_p) > api.data_size + c.sizeof(c.c_int):
                raise RuntimeError(f"librime API 不支援 {name}。")
            address = getattr(api, name)
            if not address:
                raise RuntimeError(f"librime API 未提供 {name}。")
            return c.CFUNCTYPE(result, *args)(address)(*values)

        data = (c.POINTER(Traits),)
        for name in ("setup", "initialize"):
            call(name, None, data, (c.byref(traits),))
        try:
            call("deployer_initialize", None, data, (c.byref(traits),))
            for schema in schemas:
                if not call("deploy_schema", c.c_int, (c.c_char_p,), (str(schema).encode(),)):
                    raise RuntimeError(f"隔離方案編譯失敗：{schema.name}")
            session = call("create_session", c.c_size_t)
            if not session or not call(
                "select_schema", c.c_int, (c.c_size_t, c.c_char_p), (session, b"rust_ime_native_dump")
            ):
                raise RuntimeError("無法啟用隔離方案。")
        finally:
            call("cleanup_all_sessions", None)
            call("finalize", None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dll-dir", type=Path, required=True, help="含有 rime.dll 的小狼毫安裝目錄。")
    parser.add_argument("--check", action="store_true", help="同 data/homophone/native-order.tsv 比對。")
    args = parser.parse_args()
    dll_dir = args.dll_dir.resolve(strict=True)
    with TemporaryDirectory(prefix="native-", dir=workspace()) as directory:
        profile = Path(directory)
        memory_schema = PROJECT / "tests" / "fixtures" / "rime" / "sorted_jyutping_no_tone.schema.yaml"
        codes = queries(memory_schema.read_text(encoding="utf-8"))
        for source in (memory_schema, HOMOPHONE / "jyut6ping3.chars.dict.yaml"):
            shutil.copyfile(source, profile / source.name)
        (profile / "default.yaml").write_text("config_version: '1'\nschema_list:\n  - schema: rust_ime_native_dump\n", encoding="utf-8")
        (profile / "queries.txt").write_text("\n".join(codes) + "\n", encoding="utf-8", newline="\n")
        (profile / "lua").mkdir()
        (profile / "lua" / "native_dump.lua").write_text(EXPORTER, encoding="utf-8")
        schema = profile / "rust_ime_native_dump.schema.yaml"
        schema.write_text(SCHEMA, encoding="utf-8")
        export(dll_dir, profile, (profile / memory_schema.name, schema))
        result = (profile / "native-order.tsv").read_text(encoding="utf-8")
        rows = len(result.splitlines())
        if not rows:
            raise RuntimeError("隔離工具未導出候選。")
        output = write_result("native-order.tsv", result, args.check)
        print(f"{len(codes):,} 組查詢、{rows:,} 筆原生排序。\n{output}")


if __name__ == "__main__":
    main()
