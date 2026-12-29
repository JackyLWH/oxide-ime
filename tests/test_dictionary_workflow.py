"""在隔離目錄驗證字庫更新、提交前檢查和電郵去重。"""
import hashlib
import json
import os
from pathlib import Path
import smtplib
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/dictionaries"))
import dictionaries as ci

OLD = {"candidates": ["昇平", "升平"], "output": "昇平"}
NEW = {"candidates": ["紮着", "扎着"], "output": "紮着"}
CANGJIE = (
    "# source\n\n---\n...\n\n"
    "令\tomsl\n令\toii\n産\tyhhqm\n彦\tyhhhh\n𢒱\tyhhhh\n"
)



class UpdateTests(unittest.TestCase):
    def setUp(self):
        folder = ROOT / "work/ci-generation"
        folder.mkdir(parents=True, exist_ok=True)
        scratch = TemporaryDirectory(dir=folder)
        self.addCleanup(scratch.cleanup)
        self.repo = Path(scratch.name)
        self.work = self.repo / "work"
        self.templates = self.repo / "assets/templates"
        self.rules = self.repo / "assets/dictionary-build"
        self.state = self.repo / "scripts/dictionaries/state.json"
        self.state.parent.mkdir(parents=True)
        for base, paths in [(self.templates, ci.TEMPLATES), (self.rules, ci.RULES)]:
            for name in paths:
                path = base / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"{}" if path.suffix == ".json" else b"before")
        cangjie = self.rules / "cangjie3-overrides.json"
        cangjie.write_bytes((ROOT / "assets/dictionary-build" / cangjie.name).read_bytes())
        (self.templates / "s2t/s2t-phrase.min.json").write_bytes(
            json.dumps({"升平": "昇平"}).encode()
        )
        self.choices = {}
        self.frequency = b'{"a":1}'
        self.sha = "a" * 40
        self.head = self.sha

        def source(url):
            if "api.github.com" in url:
                if "path=cj3.txt" in url:
                    return json.dumps([{"sha": self.sha}]).encode()
                return json.dumps({"sha": self.head}).encode()
            if "words.hk" in url:
                return self.frequency
            return b"data\r\n"

        self.enterContext(patch.object(ci, "download", side_effect=source))

    def build(self, extra=None, *, verify=False):
        def generator(command, check):
            _, flag, inputs, staged, rules, choices = command
            self.assertEqual(flag, "--build-dictionaries")
            self.assertEqual(Path(rules), self.rules)
            self.assertEqual((Path(inputs) / "char.csv").read_bytes(), b"data\n")
            self.assertEqual((Path(inputs) / "cj3.sha").read_text(), self.sha)
            (Path(staged) / "common-rank.txt").write_bytes(b"rank")
            (Path(staged) / "cangjie3.dict.yaml").write_bytes(CANGJIE.encode())
            Path(choices).write_bytes(json.dumps(self.choices).encode())
            if extra:
                extra(Path(staged))

        with patch.object(subprocess, "run", side_effect=generator):
            action = ci.verify if verify else ci.generate
            action(self.repo, self.work, Path("generator"))

    def test_verify_uses_fixed_sources_without_publishing(self):
        ci.check(self.repo, self.work)
        self.build()
        state = self.state.read_bytes()
        self.head = "b" * 40
        with patch.object(ci, "download", side_effect=AssertionError("unexpected download")):
            self.build(verify=True)
        (self.work / "inputs/char.csv").unlink()
        self.build(verify=True)
        with self.assertRaisesRegex(ValueError, "common-rank"):
            self.build(lambda staged: (staged / "common-rank.txt").write_bytes(b"bad"), verify=True)
        self.assertEqual((self.templates / "common-rank.txt").read_bytes(), b"rank")
        (self.work / "inputs/char.csv").write_bytes(b"bad")
        with self.assertRaisesRegex(ValueError, "char.csv"):
            self.build(verify=True)
        self.assertEqual(self.state.read_bytes(), state)

    def test_checkpoint_skips_identical_inputs_and_detects_remote_and_fixed_changes(self):
        self.assertTrue(ci.check(self.repo, self.work))
        self.build()
        first = self.state.read_bytes()
        self.assertFalse(ci.check(self.repo, self.work))
        self.assertEqual(self.state.read_bytes(), first)
        self.frequency = b'{"a":2}'
        self.assertTrue(ci.check(self.repo, self.work))
        self.build()
        self.assertFalse(ci.check(self.repo, self.work))
        self.sha = "b" * 40
        self.assertTrue(ci.check(self.repo, self.work))
        self.build()
        (self.rules / "naer-112-charcount.csv").write_bytes(b"changed")
        self.assertTrue(ci.check(self.repo, self.work))

    def test_development_mirror_and_private_changes(self):
        ci.check(self.repo, self.work)
        self.build()
        manifest = ci.read(self.repo / ci.MANIFEST)
        self.assertTrue(ci.development_synced(self.repo, manifest))
        custom = self.repo / "data/dictionaries/custom.dict.yaml"
        custom.write_bytes(b"private")
        self.assertTrue(ci.check(self.repo, self.work))
        with self.assertRaisesRegex(ValueError, "custom"):
            self.build()
        self.assertEqual(custom.read_bytes(), b"private")

    def test_source_and_template_inventory(self):
        ci.check(self.repo, self.work)
        self.build()
        state = ci.read(self.state)
        self.assertEqual(set(state["sources"]), set(ci.INPUTS) - {"cj3.sha"})
        self.assertEqual(state["sources"]["charcount.json"]["entries"], 1)
        self.assertEqual(state["sources"]["cj3.txt"]["revision"], self.sha)
        self.assertEqual(state["sources"]["char.csv"]["bytes"], 5)
        for name, info in state["sources"].items():
            self.assertEqual(info["sha256"], state["inputs"][name])
        state["sources"]["char.csv"]["entries"] += 1
        ci.write(self.state, state)
        self.assertTrue(ci.check(self.repo, self.work))

    def test_packaged_data(self):
        state = ci.read(ROOT / ci.STATE)
        for name in ci.TEMPLATES:
            self.assertEqual(state["templates"][name], ci.record(ROOT / "assets/templates" / name))
        for name in ci.RULES:
            self.assertEqual(state["materials"][name]["sha256"], ci.record(ROOT / "assets/dictionary-build" / name)["sha256"])
        for name, info in state["sources"].items():
            self.assertEqual(info["sha256"], state["inputs"][name])

        manifest = ci.read(ROOT / ci.MANIFEST)
        self.assertEqual(ci.hashes(ROOT / "assets/templates", ci.TEMPLATES), manifest)
        self.assertTrue(ci.development_synced(ROOT, manifest))
        for name in ("stroke", "custom", "cangjie3"):
            text = (ROOT / f"assets/templates/{name}.dict.yaml").read_text(encoding="utf8")
            header, body = text.split("\n---\n...\n\n", 1)
            self.assertTrue(all(not l or l.startswith("#") for l in header.splitlines()))
            self.assertIn("\t", body.splitlines()[0])

    def test_cangjie_overrides_survive_regeneration_and_keep_candidate_order(self):
        self.assertTrue(ci.check(self.repo, self.work))
        self.build(lambda staged: (staged / "cangjie3.dict.yaml").write_bytes(
            (CANGJIE + "產\tyhhqm\n彥\tyhhhh\n").encode()
        ))
        path = self.templates / "cangjie3.dict.yaml"
        expected = (
            "令\toii\n產\tyhhqm\n産\tyhhqm\n彥\tyhhhh\n彦\tyhhhh\n𢒱\tyhhhh\n"
        )
        self.assertEqual(path.read_bytes().decode().partition("...\n\n")[2], expected)
        manifest = json.loads((self.rules / "manifest.json").read_bytes())
        self.assertEqual(manifest[path.name], hashlib.sha256(path.read_bytes()).hexdigest())
        self.assertFalse(ci.check(self.repo, self.work))
        self.build()
        self.assertEqual(path.read_bytes().decode().partition("...\n\n")[2], expected)
        rules = self.rules / "cangjie3-overrides.json"
        rules.write_bytes(rules.read_bytes() + b"\n")
        self.assertTrue(ci.check(self.repo, self.work))

    def test_cangjie_missing_anchor_does_not_publish(self):
        self.assertTrue(ci.check(self.repo, self.work))
        output = self.templates / "cangjie3.dict.yaml"
        before = output.read_bytes()
        with self.assertRaisesRegex(ValueError, "彦"):
            self.build(lambda staged: (staged / output.name).write_bytes(
                CANGJIE.replace("彦\tyhhhh\n", "").encode()
            ))
        self.assertEqual(output.read_bytes(), before)
        self.assertFalse(self.state.exists())

    def test_unrelated_repository_commits_do_not_change_cangjie_revision(self):
        ci.check(self.repo, self.work)
        self.build()
        self.head = "c" * 40
        self.assertFalse(ci.check(self.repo, self.work))
        self.assertEqual((self.work / "inputs/cj3.sha").read_text(), "a" * 40)

    def test_manifest_includes_untouched_custom_files_and_generated_bytes(self):
        ci.check(self.repo, self.work)
        self.build()
        hashes = json.loads((self.rules / "manifest.json").read_bytes())
        self.assertEqual(len(hashes), 12)
        self.assertEqual(hashes["custom.dict.yaml"], hashlib.sha256(b"before").hexdigest())
        self.assertEqual(hashes["common-rank.txt"], hashlib.sha256(b"rank").hexdigest())
        (self.templates / "common-rank.txt").write_bytes(b"corrupted")
        self.assertTrue(ci.check(self.repo, self.work))

    def test_failed_or_unexpected_build_never_updates_repository(self):
        ci.check(self.repo, self.work)

        def fail(_):
            raise subprocess.CalledProcessError(1, "generator")

        for invalid in (fail, lambda p: (p / "custom.dict.yaml").write_bytes(b"changed"),
                        lambda p: (p / "new.txt").write_bytes(b"extra"),
                        lambda p: (p / "stroke.dict.yaml").write_bytes(b"")):
            with self.assertRaises((ValueError, subprocess.CalledProcessError)):
                self.build(invalid)
            self.assertFalse(self.state.exists())
            self.assertFalse((self.rules / "manifest.json").exists())
            self.assertEqual((self.templates / "common-rank.txt").read_bytes(), b"before")
            self.assertEqual((self.templates / "custom.dict.yaml").read_bytes(), b"before")

    def test_one_summary_retry_then_no_repeats_even_if_word_returns(self):
        ci.check(self.repo, self.work)
        self.choices = {"升平": OLD, "扎着": NEW, "新词": NEW}
        self.build()
        before = self.state.read_bytes()
        with patch.object(ci, "send", side_effect=RuntimeError("無法寄出")):
            with self.assertRaises(RuntimeError):
                ci.notify(self.repo)
        self.assertEqual(before, self.state.read_bytes())
        self.assertFalse(ci.check(self.repo, self.work))
        messages = []
        with patch.object(ci, "send", side_effect=lambda title, body: messages.append(body)):
            ci.notify(self.repo)
            ci.notify(self.repo)
            self.choices = {}
            self.build()
            ci.notify(self.repo)
            self.choices = {"扎着": NEW}
            self.build()
            ci.notify(self.repo)
            self.assertEqual(len(messages), 1)
            self.assertNotIn("升平", messages[0])
            for word in ("扎着", "新词", "紮着"):
                self.assertIn(word, messages[0])
            self.choices = {"扎着": {**NEW, "candidates": ["紮着", "紮著", "扎著"]}}
            self.build()
            ci.notify(self.repo)
            self.assertEqual(len(messages), 2)
            self.assertIn("扎着（紮着、紮著、扎著）→ 紮着", messages[1])


class MailTests(unittest.TestCase):
    env = dict(SMTP_HOST="smtp.example.org", SMTP_PORT="587", SMTP_USERNAME="sender",
               SMTP_PASSWORD="sensitive", SMTP_FROM="sender@example.org",
               SMTP_TO="owner@example.org")

    def test_starttls_or_ssl_required_before_authentication(self):
        for port in ("587", "465"):
            events = []
            messages = []

            class Server:
                def __init__(self, host, number, timeout, context=None):
                    events.append("SSL" if context else "connect")

                def starttls(self, *, context):
                    events.append("STARTTLS" if context else "unsafe")

                def login(self, username, password):
                    events.append("login")

                def send_message(self, message):
                    messages.append(message)

                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    pass

            with patch.dict(os.environ, {**self.env, "SMTP_PORT": port}), \
                    patch.object(smtplib, "SMTP", Server), patch.object(smtplib, "SMTP_SSL", Server):
                ci.send("測試", "新詞")
            self.assertEqual(events, ["SSL", "login"] if port == "465"
                             else ["connect", "STARTTLS", "login"])
            self.assertEqual(len(messages), 1)
            self.assertEqual(messages[0]["To"], "owner@example.org")
            self.assertIn("新詞", messages[0].get_content())

    def test_no_secret_in_errors_and_no_plaintext_fallback(self):
        with patch.dict(os.environ, self.env), \
                patch.object(smtplib, "SMTP", side_effect=OSError("sensitive")):
            with self.assertRaises(RuntimeError) as failure:
                ci.send("測試", "新詞")
            self.assertNotIn("sensitive", str(failure.exception))
            os.environ["SMTP_PORT"] = "25"
            with self.assertRaisesRegex(RuntimeError, "465"):
                ci.send("測試", "新詞")


if __name__ == "__main__":
    unittest.main()
