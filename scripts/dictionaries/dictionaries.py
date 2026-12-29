"""以固定來源下載字庫輸入，核對生成結果和處理通知。"""
import argparse
import csv
import io
from email.message import EmailMessage
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shutil
import smtplib
import ssl
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
GENERATED = (
    "cangjie3.dict.yaml", "common-rank.txt", "stroke.dict.yaml",
    "jyut6ping3.chars.dict.csv.json", "jyut6ping3.words.dict.csv.json",
    "s2t/s2t-phrase.min.json", "t2s/TSCharacters.txt", "t2s/TSPhrases.txt",
)
TEMPLATES = GENERATED + (
    "custom.dict.yaml", "homophone.fuzzy.yaml", "s2t/custom.json", "s2t/s2t-char.min.json",
)
CANGJIE_OVERRIDES = "cangjie3-overrides.json"
RULES = (
    CANGJIE_OVERRIDES,
    "naer-112-charcount.csv", "s2t-rules/STPhrasesMultiOverrideHK.json",
    "s2t-rules/uncommon-fonts.json", "s2t-rules/exclusions.json",
)
SOURCES = (
    ("BYVoid/OpenCC", "master", (
        "data/dictionary/TSCharacters.txt", "data/dictionary/TSPhrases.txt",
        "data/dictionary/STPhrases.txt",
    )),
    ("rime/rime-cantonese", "main", ("jyut6ping3.words.dict.yaml", "essay-cantonese.txt")),
    ("CanCLID/rime-cantonese-upstream", "main", ("char.csv",)),
    ("Arthurmcarthur/Cangjie3-Plus", "master", ("cj3.txt",)),
    ("rime/rime-stroke", "master", ("stroke.dict.yaml",)),
)
WORDS_HK = "https://words.hk/faiman/analysis/charcount.json"
INPUTS = [Path(name).name for _, _, files in SOURCES for name in files] + [
    "cj3.sha", "charcount.json",
]
STATE = Path("scripts/dictionaries/state.json")
CHOICES = Path("scripts/dictionaries/choices.json")
MANIFEST = Path("assets/dictionary-build/manifest.json")
MAX_BYTES = 16 * 1024 * 1024


def download(url):
    data = subprocess.check_output([
        "curl.exe", "--disable", "--silent", "--show-error", "--location", "--max-redirs", "3",
        "--proto", "=https", "--proto-redir", "=https", "--fail", "--connect-timeout", "10",
        "--max-time", "45", "--retry", "2", "--max-filesize", str(MAX_BYTES),
        "--user-agent", "OxideIme-PublicData/1", "--", url,
    ])
    if not 0 < len(data) <= MAX_BYTES:
        raise ValueError(f"來源檔案大小異常：{url}")
    return data


def read(path):
    return json.loads(path.read_bytes())


def write(path, obj):
    data = json.dumps(obj, ensure_ascii=False, sort_keys=True, indent=2) + "\n"
    path.write_bytes(data.encode())


def hashes(folder, names):
    result = {}
    for name in names:
        path = folder / name
        if not path.is_file() or path.is_symlink() or not 0 < path.stat().st_size <= MAX_BYTES:
            raise ValueError(f"缺少檔案或檔案異常：{name}")
        result[name] = sha256(path.read_bytes()).hexdigest()
    return result


def input_hashes(repo, work):
    return hashes(work / "inputs", INPUTS) | hashes(repo / "assets/dictionary-build", RULES)


def record(path):
    """以生成器實際讀到嘅位元組計算，詞條數按各來源格式統計。"""
    raw = path.read_bytes()
    text = raw.decode("utf-8-sig")
    extra = {}
    if path.suffix == ".json":
        value = json.loads(text)
        count = len(value)
        if path.name.endswith(".dict.csv.json"):
            extra["readings"] = sum(len(options) for options in value.values())
        if path.name == CANGJIE_OVERRIDES:
            count = sum(len(changes) for changes in value.values())
    elif path.suffix == ".csv":
        rows = csv.reader(io.StringIO(text, newline=""))
        next(rows, None)
        count = sum(1 for row in rows if row and row[0].strip())
    elif path.name == "homophone.fuzzy.yaml":
        count = sum(line.lstrip().startswith("- ") for line in text.splitlines())
    else:
        if path.name == "cj3.txt":
            text = text.split("[DATA]\n", 1)[-1]
        elif path.name.endswith(".dict.yaml"):
            text = text.split("\n...\n", 1)[-1]
        count = sum(bool(line.strip()) and not line.lstrip().startswith("#") for line in text.splitlines())
    return {"bytes": len(raw), "entries": count, "sha256": sha256(raw).hexdigest(), **extra}


def provenance(repo, work, templates):
    inputs = work / "inputs"
    revisions = read(work / "revisions.json")
    sources = {}
    for project, _, files in SOURCES:
        revision = revisions[project]
        if not re.fullmatch("[0-9a-f]{40}", revision):
            raise ValueError(f"無效修訂：{project}")
        for remote in files:
            name = Path(remote).name
            sources[name] = dict(record(inputs / name), revision=revision,
                                 url=f"https://raw.githubusercontent.com/{project}/{revision}/{remote}")
    frequency = record(inputs / "charcount.json")
    sources["charcount.json"] = dict(frequency, url=WORDS_HK, revision="sha256:" + frequency["sha256"])
    rules = repo / "assets/dictionary-build"
    materials = {name: record(rules / name) for name in RULES}
    # 本機固定快照以內容識別，無需每次下載試算表。
    naer = materials["naer-112-charcount.csv"]
    naer["revision"] = "sha256:" + naer["sha256"]
    naer["source"] = "licenses/common-ranking-manifest.json#/sources/naer_112/workbook"
    naer["path"] = "assets/dictionary-build/naer-112-charcount.csv"
    return {"sources": sources, "materials": materials,
            "templates": {name: record(templates / name) for name in TEMPLATES}}


def check(repo, work):
    inputs = work / "inputs"
    inputs.mkdir(parents=True, exist_ok=True)
    revisions = {}
    for project, branch, files in SOURCES:
        # 同一個專案只取一次修訂，避免混用同一批來源的不同版本。
        commits = f"https://api.github.com/repos/{project}/commits"
        if "cj3.txt" in files:
            # 來源清單只記錄倉頡碼表本身最後一次更新。
            sha = json.loads(download(f"{commits}?sha={branch}&path=cj3.txt&per_page=1"))[0]["sha"]
        else:
            sha = json.loads(download(f"{commits}/{branch}"))["sha"]
        if not re.fullmatch("[0-9a-f]{40}", sha):
            raise ValueError(f"無效的 GitHub 修訂：{project}")
        revisions[project] = sha
        for name in files:
            data = download(f"https://raw.githubusercontent.com/{project}/{sha}/{name}")
            (inputs / Path(name).name).write_bytes(data.replace(b"\r\n", b"\n"))
            if name == "cj3.txt":
                (inputs / "cj3.sha").write_bytes(sha.encode())
    write(work / "revisions.json", revisions)
    (inputs / "charcount.json").write_bytes(download(WORDS_HK).replace(b"\r\n", b"\n"))
    if not (repo / STATE).exists() or not (repo / MANIFEST).exists():
        return True
    state = read(repo / STATE)
    manifest = read(repo / MANIFEST)
    if (state["inputs"] != input_hashes(repo, work)
            or manifest != hashes(repo / "assets/templates", TEMPLATES)
            or not development_synced(repo, manifest)):
        return True
    # 同內容唔追逐無關嘅上游提交，保留觀察到該版本時嘅來源。
    current = provenance(repo, work, repo / "assets/templates")
    for name, item in current["sources"].items():
        previous = state.get("sources", {}).get(name)
        if not isinstance(previous, dict):
            return True
        if item["url"].startswith("https://raw.githubusercontent.com/"):
            revision = previous.get("revision", "")
            if not re.fullmatch("[0-9a-f]{40}", revision):
                return True
            item["url"] = item["url"].replace(item["revision"], revision)
            item["revision"] = revision
    return any(state.get(key) != value for key, value in current.items())


def development_synced(repo, manifest):
    data = repo / "data"
    try:
        return (read(data / ".initialized") == {"format": 1, "sha256": manifest}
                and hashes(data / "dictionaries", TEMPLATES) == manifest)
    except (OSError, ValueError):
        return False


def sync_development(repo, templates, manifest):
    data = repo / "data"
    folder = data / "dictionaries"
    baseline = data / ".initialized"
    previous = read(baseline)["sha256"] if baseline.exists() else {}
    # 先檢查成組檔案，唔覆蓋開發機自行改過嘅字庫。
    for name in TEMPLATES:
        target = folder / name
        if target.is_symlink() or (target.exists() and
                sha256(target.read_bytes()).hexdigest() not in (previous.get(name), manifest[name])):
            raise ValueError(f"開發字庫已修改：{name}")
    for name in TEMPLATES:
        target = folder / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(templates / name, target)
    if hashes(folder, TEMPLATES) != manifest:
        raise ValueError("開發字庫核對失敗")
    write(baseline, {"format": 1, "sha256": manifest})


def identity(word, choice):
    data = json.dumps([word, choice["candidates"], choice["output"]], ensure_ascii=False)
    return sha256(data.encode()).hexdigest()


def apply_cangjie_overrides(path, rules):
    header, separator, body = path.read_bytes().decode().partition("\n...\n")
    if not separator:
        raise ValueError("倉頡字庫缺少正文")
    rows = body.split("\n")
    before = rules["insert_before"]
    skip = set(rules["remove"]) | set(before.values())
    for anchor in before:
        if rows.count(anchor) != 1:
            raise ValueError(f"倉頡字庫找不到唯一插入位置：{anchor}")

    output = []
    for row in rows:
        if row not in skip:
            if row in before:
                output.append(before[row])
            output.append(row)
    path.write_bytes((header + separator + "\n".join(output)).encode())


def verify(repo, work, generator):
    """按 state.json 固定修訂重建，唔修改公開範本、開發副本或通知紀錄。"""
    state = read(repo / STATE)
    sources = state["sources"]
    work.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=work) as directory:
        scratch = Path(directory)
        inputs = scratch / "inputs"
        inputs.mkdir()
        revisions = {}
        for project, _, files in SOURCES:
            revision = sources[Path(files[0]).name]["revision"]
            if not re.fullmatch("[0-9a-f]{40}", revision):
                raise ValueError(f"無效修訂：{project}")
            revisions[project] = revision
        write(scratch / "revisions.json", revisions)
        (inputs / "cj3.sha").write_bytes(sources["cj3.txt"]["revision"].encode())
        for name in INPUTS:
            if name == "cj3.sha":
                continue
            cached = work / "inputs" / name
            info = sources[name]
            if cached.is_file() and cached.stat().st_size <= MAX_BYTES:
                data = cached.read_bytes().replace(b"\r\n", b"\n")
            else:
                data = download(info["url"]).replace(b"\r\n", b"\n")
            if sha256(data).hexdigest() != info["sha256"]:
                raise ValueError(f"請提供符合來源紀錄嘅快照：{cached}")
            (inputs / name).write_bytes(data)
        if input_hashes(repo, scratch) != state["inputs"]:
            raise ValueError("重建材料同來源紀錄不符")
        generate(repo, scratch, generator, verify_only=True)


def generate(repo, work, generator, failure_test=False, *, verify_only=False):
    templates = repo / "assets/templates"
    rules = repo / "assets/dictionary-build"
    inputs = work / "inputs"
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        staged = Path(tmp) / "templates"
        report = Path(tmp) / "choices.json"
        shutil.copytree(templates, staged)
        if failure_test:
            inputs = shutil.copytree(inputs, Path(tmp) / "invalid")
            (inputs / "cj3.txt").write_bytes(b"invalid")
        subprocess.run([generator, "--build-dictionaries", inputs, staged, rules, report], check=True)
        if failure_test:
            raise RuntimeError("生成器未能拒絕無效的倉頡資料")
        if {p.relative_to(staged).as_posix() for p in staged.rglob("*") if p.is_file()} != set(TEMPLATES):
            raise ValueError("暫存目錄的字庫清單異常")
        apply_cangjie_overrides(staged / "cangjie3.dict.yaml", read(rules / CANGJIE_OVERRIDES))
        manifest = hashes(staged, TEMPLATES)
        before = hashes(templates, TEMPLATES)
        changed = {name for name in TEMPLATES if before[name] != manifest[name]}
        if changed.difference(GENERATED):
            raise ValueError("生成器修改了不應更新的範本")

        choices = read(report)
        if (repo / STATE).exists():
            known = read(repo / STATE)["notified"]
        else:
            # 首次建立紀錄時，只略過本來已有的選詞。
            previous = read(templates / "s2t/s2t-phrase.min.json")
            known = sorted(identity(k, v) for k, v in choices.items() if previous.get(k) == v["output"])
        state = {"inputs": input_hashes(repo, work), "notified": known,
                 **provenance(repo, work, staged)}
        if verify_only:
            if changed or manifest != read(repo / MANIFEST):
                raise ValueError(f"重建結果同範本或清單不符：{sorted(changed)}")
            if state != read(repo / STATE) or choices != read(repo / CHOICES):
                raise ValueError("字庫來源或選詞紀錄不符")
            return
        sync_development(repo, staged, manifest)
        for name in sorted(changed):
            shutil.copyfile(staged / name, templates / name)
            print(f"更新 {name}")
        write(repo / MANIFEST, manifest)
        write(repo / CHOICES, choices)
        write(repo / STATE, state)


def pending(repo):
    known = set(read(repo / STATE)["notified"])
    return {k: v for k, v in read(repo / CHOICES).items() if identity(k, v) not in known}


def send(title, body):
    port = os.getenv("SMTP_PORT")
    if port not in ("465", "587"):
        raise RuntimeError("SMTP_PORT 須為 465 或 587")
    try:
        host, user, password, sender, recipient = (
            os.environ["SMTP_" + key] for key in ("HOST", "USERNAME", "PASSWORD", "FROM", "TO")
        )
        if not all([host, user, password, sender, recipient]):
            raise ValueError()
        message = EmailMessage()
        message["From"] = sender
        message["To"] = recipient
        message["Subject"] = title
        message.set_content(body)
        tls = ssl.create_default_context()
        connection = (smtplib.SMTP_SSL(host, 465, context=tls, timeout=30) if port == "465"
                      else smtplib.SMTP(host, 587, timeout=30))
        with connection as server:
            if port == "587":
                server.starttls(context=tls)
            server.login(user, password)
            server.send_message(message)
    except Exception:
        # SMTP 回覆或例外可能包含帳號、地址或其他機密。
        raise RuntimeError("無法寄出通知，請檢查 SMTP secrets、連線和帳戶權限") from None


def notify(repo):
    changes = pending(repo)
    if not changes:
        return False
    rows = [f"{k}（{'、'.join(v['candidates'])}）→ {v['output']}" for k, v in changes.items()]
    send(f"Oxide IME 簡轉繁新增 {len(rows)} 個多候選詞組",
         "原文（上游候選）→ 自動選詞結果\n\n" + "\n".join(rows))
    state = read(repo / STATE)
    state["notified"] = sorted(state["notified"] + [identity(k, v) for k, v in changes.items()])
    write(repo / STATE, state)
    return True


def output(name, value):
    line = f"{name}={str(value).lower()}"
    print(line)
    if "GITHUB_OUTPUT" in os.environ:
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as dest:
            print(line, file=dest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["check", "verify", "generate", "failure-test", "smtp-test", "notify"])
    parser.add_argument("--repo", type=Path, default=ROOT)
    parser.add_argument("--work", type=Path, default=ROOT / "work/ci-generation")
    parser.add_argument("--generator", type=Path,
                        default=ROOT / "work/build/cargo/release/oxide-ime-maintenance.exe")
    args = parser.parse_args()
    if args.command == "check":
        changed = check(args.repo, args.work)
        output("changed", changed)
        output("pending", not changed and bool(pending(args.repo)))
    elif args.command == "verify":
        verify(args.repo, args.work, args.generator)
        print("字庫重建結果同來源紀錄一致")
    elif args.command in ("generate", "failure-test"):
        generate(args.repo, args.work, args.generator, args.command == "failure-test")
        output("pending", bool(pending(args.repo)))
    elif args.command == "notify":
        output("sent", notify(args.repo))
    else:
        send("Oxide IME 電郵測試", "這封測試電郵用於核實字庫通知的 SMTP 設定。")
        print("SMTP 伺服器已接收測試電郵。")


if __name__ == "__main__":
    main()
