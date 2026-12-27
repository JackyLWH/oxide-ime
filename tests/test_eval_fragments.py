"""驗證評測片段唔會跨越原文或人工分段嘅邊界。"""

import hashlib
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts/eval"))
from fragments import original_boundaries, unique_spans


class FragmentTests(unittest.TestCase):
    def extract(self, raw, texts):
        boundaries = original_boundaries(raw, [{"text": text} for text in texts])
        seen = set()
        found = {}
        offset = 0
        for text in texts:
            for a, b in unique_spans(text, offset, boundaries, seen):
                self.assertNotIn(text[a:b], found)
                found[text[a:b]] = offset + a
            offset += len(text)
        return found

    def test_all_overlapping_windows(self):
        text = "甲乙丙丁戊"
        self.assertEqual(
            self.extract(text, [text]),
            {"甲乙": 0, "甲乙丙": 0, "甲乙丙丁": 0, "乙丙": 1, "乙丙丁": 1,
             "乙丙丁戊": 1, "丙丁": 2, "丙丁戊": 2, "丁戊": 3},
        )

    def test_boundaries_and_first_occurrence_per_corpus(self):
        self.assertEqual(
            self.extract("甲乙「丙丁」戊己庚辛，甲乙·壬 癸", ["甲乙丙丁戊己", "庚辛", "甲乙壬癸"]),
            {"甲乙": 0, "丙丁": 2, "戊己": 4, "庚辛": 6},
        )
        self.assertEqual(self.extract("〇甲乙甲乙", ["〇甲乙", "甲乙"]),
                         {"〇甲": 0, "〇甲乙": 0, "甲乙": 1})

    def test_misaligned_readings_stop_extraction(self):
        with self.assertRaises(ValueError):
            self.extract("甲乙，丙丁", ["甲乙", "丙"])

    def test_repository_corpora_match_original_text_and_codes(self):
        folder = Path(__file__).parent / "corpus"
        for name in ("cantonese", "chinese"):
            with self.subTest(name=name):
                text = (folder / f"{name}.txt").read_bytes()
                meta = json.loads((folder / f"{name}-input-metadata.json").read_bytes())
                rows = json.loads((folder / f"{name}-inputs.json").read_bytes())
                self.assertEqual(hashlib.sha256(text).hexdigest(), meta["sha256"])
                self.assertEqual(len(rows), meta["segments"])
                original_boundaries(text.decode("utf-8-sig"), rows)
                for row in rows:
                    self.assertEqual(row["split"], name)
                    syllables = row["jyutping"].split()
                    self.assertEqual(len(syllables), len(row["text"]))
                    self.assertEqual("".join(syllables), row["code"])
