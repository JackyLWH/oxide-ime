"""驗證語料隔離、字級打分及可重建的模型產物。"""

import bz2
from pathlib import Path
import runpy
from struct import Struct
import sys
from tempfile import TemporaryDirectory
import unittest

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
sys.path.insert(0, str(SCRIPTS))

from smart_corpora import Document, clean_text, deduplicate, tatoeba

compile_model = runpy.run_path(str(SCRIPTS / "train-smart-model.py"))["compile_model"]
BENCHMARK = runpy.run_path(str(SCRIPTS / "benchmark-smart-input.py"))
HEADER = Struct("<8s4I")
ROW = Struct("<QIHh")
EDGE = Struct("<Hh")


class ModelTraining(unittest.TestCase):
    def test_keeps_hong_kong_characters_and_breaks_at_non_han_text(self):
        self.assertEqual(clean_text("返工。見到佢 ABC 咗𡃉！"), ("返工", "見到佢", "咗𡃉"))

    def test_uses_short_conversational_examples_from_tatoeba(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "yue.tsv.bz2"
            with bz2.open(path, "wt", encoding="utf-8") as file:
                file.write("21\tyue\t有冇人呀？\n")
                file.write(f"22\tyue\t{'很長的文章，' * 20}\n")
            spans = [span for document in tatoeba(path) for span in document.spans]
            self.assertEqual(spans, ["有冇人呀"])

    def test_duplicate_held_out_lines_do_not_enter_training(self):
        documents = [
            Document("hkcancor", "train", "one", ("今日去街", "返工", "返工")),
            Document("tatoeba", "test", "two", ("今日去街",)),
            Document("hbl", "dev", "three", ("今日去街", "有冇朋友")),
        ]
        self.assertEqual(
            list(deduplicate(documents)),
            [
                Document("tatoeba", "test", "two", ("今日去街",)),
                Document("hbl", "dev", "three", ("有冇朋友",)),
                Document("hkcancor", "train", "one", ("返工", "返工")),
            ],
        )

    def test_unseen_benchmark_excludes_targets_found_inside_training_passages(self):
        cases = [{"text": "落去食飯"}, {"text": "今日好凍"}, {"text": "茶餐廳"}]
        documents = [
            Document("hkcancor", "train", "one", ("我哋落去食飯啦", "好凍", "今日")),
            Document("hkcancor", "dev", "two", ("今日好凍",)),
        ]
        self.assertEqual(BENCHMARK["unseen_cases"](cases, documents), cases[1:])

    def test_learns_context_and_never_counts_test_text(self):
        documents = [
            Document("hkcancor", "train", "one", ("返工",) * 10 + ("功課",) * 40),
            Document("legicost", "train", "two", ("返工", "功課")),
            Document("hkcancor", "test", "three", ("返功",) * 500 + ("龘",) * 50),
        ]
        raw = compile_model(documents, 3, 0.8, "absolute")
        self.assertEqual(raw, compile_model(documents, 3, 0.8, "absolute"))
        magic, characters, rows, _, order = HEADER.unpack_from(raw)
        self.assertEqual((magic, order), (b"OXCHLM01", 3))
        alphabet = Struct(f"<{characters}I").unpack_from(raw, HEADER.size)
        self.assertNotIn(ord("龘"), alphabet)
        symbols = {chr(code): index + 3 for index, code in enumerate(alphabet)}
        rows_at = HEADER.size + 4 * characters + 2 * (characters + 3)
        edges_at = rows_at + rows * ROW.size
        for index in range(rows):
            history, start, count, _ = ROW.unpack_from(raw, rows_at + index * ROW.size)
            if history == symbols["返"]:
                edges = dict(
                    EDGE.unpack_from(raw, edges_at + i * EDGE.size)
                    for i in range(start, start + count)
                )
                self.assertIn(symbols["工"], edges)
                self.assertNotIn(symbols["功"], edges)
                break
        else:
            self.fail("模型沒有學到「返」的接續字")


if __name__ == "__main__":
    unittest.main()
