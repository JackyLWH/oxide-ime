"""由指定的 JSON 規則重建剪貼簿簡轉繁字典。"""

import argparse
import json
from pathlib import Path
import tempfile


ROOT = Path(__file__).resolve().parent.parent
DATA = ROOT / "data" / "clipboard_s2t"


def load_rules(path):
    rules = json.loads(path.read_text(encoding="utf-8-sig"))
    if not isinstance(rules, dict):
        raise ValueError(f"{path.name} 必須是 JSON 物件")
    for key, value in rules.items():
        if not isinstance(key, str) or not key or not isinstance(value, str) or not value:
            raise ValueError(f"{path.name} 的鍵與值必須是非空文字")
        if any(ch in "\0\t\r\n " for ch in key + value):
            raise ValueError(f"{path.name} 的鍵或值含不支援的分隔字元")
    return rules


def save_rules(path, rules):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", newline="\n", dir=path.parent,
                                     prefix=".clipboard-s2t-", delete=False) as temporary:
        temporary_path = Path(temporary.name)
        try:
            for key, value in sorted(rules.items()):
                temporary.write(f"{key}\t{value}\n")
        except BaseException:
            temporary_path.unlink(missing_ok=True)
            raise
    try:
        temporary_path.replace(path)
    finally:
        temporary_path.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-dir", type=Path, required=True, help="三份 JSON 規則的來源目錄")
    parser.add_argument("--output-dir", type=Path, default=DATA)
    args = parser.parse_args()
    custom = load_rules(args.source_dir / "custom.json")
    standard = load_rules(args.source_dir / "s2t-char.min.json")
    standard.update(load_rules(args.source_dir / "s2t-phrase.min.json"))
    save_rules(args.output_dir / "custom.txt", custom)
    save_rules(args.output_dir / "standard.txt", standard)
    print(f"已更新簡轉繁字典：自訂 {len(custom)} 條，標準 {len(standard)} 條。")


if __name__ == "__main__":
    main()
