"""用最小案例核對正式評測清單同兩輪逐例結果。"""

import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

PROJECT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(PROJECT / "scripts/eval"))
import results


class ResultTests(unittest.TestCase):
    def setUp(self):
        work = PROJECT / "work"
        work.mkdir(exist_ok=True)
        folder = TemporaryDirectory(dir=work)
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.manifest = self.root / "measurements.json"
        self.enterContext(patch.multiple(results, ROOT=self.root, MANIFEST=self.manifest))

    def test_manifest_checks_cases_and_six_results(self):
        self.assertEqual(len(results.INPUTS), 7)
        files = {}
        for name in results.INPUTS:
            path = self.root / name
            path.write_bytes(b"[]")
            files[name] = results.fingerprint(path)
        self.manifest.write_text(json.dumps({"inputs": files}))
        results.load_metrics()
        (self.root / "oxide.jsonl").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "oxide.jsonl"):
            results.load_metrics()
        results.load_metrics(replacing={"oxide.jsonl"})
        files["extra.json"] = ""
        self.manifest.write_text(json.dumps({"inputs": files}))
        with self.assertRaisesRegex(ValueError, "清單"):
            results.load_metrics()

    def test_order_rounds_and_context(self):
        cases = [{"kind": "句"}, {"kind": "前文"}]
        for scheme, widths in (("oxide", (3, 2)), ("jyut6ping3", (3,))):
            path = self.root / (scheme + ".jsonl")
            rows = [[r, i, j, "ok", 100, ["字"]]
                    for r in range(2) for i, n in enumerate(widths) for j in range(n)]
            for data in (rows, rows[:-1], rows[::-1], rows + rows[:1]):
                path.write_text("".join(json.dumps(row) + "\n" for row in data))
                if data == rows:
                    self.assertEqual(list(results.iter_results(scheme, cases)), rows)
                else:
                    with self.assertRaises(ValueError):
                        list(results.iter_results(scheme, cases))
