"""定位專案中的固定來源及隔離輸出目錄。"""
import hashlib
import json
from pathlib import Path


TOOLS = Path(__file__).resolve().parent
PROJECT = TOOLS.parents[1]
HOMOPHONE = PROJECT / "data" / "homophone"
SOURCES = PROJECT / "third_party" / "rime-data"


def verified_source(group):
    source = SOURCES / group
    manifest = json.loads((source / "manifest.json").read_text(encoding="utf-8"))
    for name, record in manifest["files"].items():
        if Path(name).name != name:
            raise ValueError(f"來源清單包含無效檔名：{name}")
        data = (source / name).read_bytes()
        if len(data) != record["bytes"] or hashlib.sha256(data).hexdigest() != record["sha256"]:
            raise ValueError(f"來源與清單不符：{group}/{name}")
    return source


def workspace():
    path = (PROJECT / "work" / "rime").resolve()
    if not path.is_relative_to(PROJECT / "work"):
        raise ValueError("RIME 工具的輸出位置必須在專案 work 內。")
    path.mkdir(parents=True, exist_ok=True)
    return path


def write_result(name, contents, check=False):
    destination = (workspace() / name).resolve()
    if destination.parent != workspace():
        raise ValueError("輸出檔必須在隔離目錄內。")
    destination.write_text(contents, encoding="utf-8", newline="\n")
    if check and (HOMOPHONE / name).read_text(encoding="utf-8") != contents:
        raise ValueError(f"{name} 與現有資料不同，請比對 {destination}。")
    return destination
