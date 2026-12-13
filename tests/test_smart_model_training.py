"""驗證語料隔離、字級打分及可重建的模型產物。"""

import bz2
from pathlib import Path
import runpy
from struct import Struct
import sys
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts" / "smart"
sys.path.insert(0, str(SCRIPTS))

from smart_corpora import Document, clean_text, deduplicate, is_published_news, moztw, tatoeba, write_corpus

TRAINER = runpy.run_path(str(SCRIPTS / "train-smart-model.py"))
compile_model = TRAINER["compile_model"]
BENCHMARK = runpy.run_path(str(SCRIPTS / "benchmark-smart-input.py"))
HEADER = Struct("<8s4I")
ROW = Struct("<QIHh")
EDGE = Struct("<Hh")


class ModelTraining(unittest.TestCase):
    def test_audit_keeps_priority_groups_and_left_context(self):
        from audit_jyutping import reorder, tokens
        self.assertEqual(list(tokens("屋企人返工", {"屋企", "屋企人", "返工"})), ["屋企人", "返工"])
        items = [("甲", True, False), ("乙", False, False),
                 ("丙", False, False), ("丁", False, True)]
        def scorer(text, context):
            self.assertEqual(context, "前文")
            return {"甲": -30, "乙": -10, "丙": -1, "丁": 0}[text]
        self.assertEqual(reorder(items, "前文", scorer), ["甲", "丙", "乙", "丁"])

    def test_audit_counts_longest_text_prefix_without_guessing_cause(self):
        from audit_jyutping import classify
        for steps, expected in [([3, 2, 2], "詞條排序"), ([3, 3, 2], "句路徑"),
                                ([2, 2, 2], "未見下一段"), ([3, 3, 3], "完整文字前綴曾保留")]:
            self.assertEqual(classify("香港人", steps, []), expected)
        self.assertEqual(classify("香港人", [3, 3, 3], ["香港人"]), "首位")


    def test_yue_report_treats_timeouts_and_tenth_as_misses(self):
        from hk_benchmark import summary
        rows = [(1, 2, False), (9, 3, False), (10, 4, False), (0, 41, True)]
        self.assertEqual(summary(rows), "1/4 (25.00%) · 2/4 (50.00%) · 41.00 · 1")

    def test_hong_kong_pool_weighting_and_selection(self):
        from hk_experiment import filtered, weighted_scales
        self.assertEqual(list(filtered(["我哋今日出街。", "今天出門。", "佢@a", "冇"])), ["我哋今日出街"])
        sizes = {"hkcancor": 10, "parallel": 25, "cmn": 200}
        weights = weighted_scales(sizes, 0.60, {"parallel": 60}, TRAINER["source_scales"])
        self.assertEqual([round(weights[k] * sizes[k]) for k in sizes], [360000, 540000, 600000])

    def test_rebuild_verifies_frozen_conversion_table(self):
        from hashlib import sha256
        from unittest.mock import patch
        import smart_corpora

        with TemporaryDirectory() as root, patch.object(smart_corpora, "ROOT", Path(root)), \
                patch("subprocess.check_output") as fetch:
            path = Path(root) / "assets/templates/s2t/table.json"
            path.parent.mkdir(parents=True)
            path.write_bytes(b"{}")
            digest = sha256(b"{}").hexdigest()
            self.assertEqual(smart_corpora.conversion_table("table.json", "rev", digest), {})
            fetch.assert_not_called()
            path.write_bytes(b"[]")
            fetch.return_value = b"{}"
            self.assertEqual(smart_corpora.conversion_table("table.json", "rev", digest), {})
            self.assertEqual(path.read_bytes(), b"[]")
            fetch.return_value = b"[]"
            with self.assertRaises(ValueError):
                smart_corpora.conversion_table("table.json", "rev", digest)

    def test_training_filter_blocks_held_out_substrings_and_duplicates(self):
        experiment = runpy.run_path(str(SCRIPTS / "evaluate_corpus.py"))
        docs = [
            Document("hkcancor", "dev", "dev", ("原有資料",)),
            Document("hkcancor", "train", "one", ("原有資料", "保留句", "我今日去街啦")),
            Document("cmn", "train", "two", ("保留句", "其他句")),
        ]
        cleaned, excluded = experiment["training_pool"](docs, {"今日去街"})
        self.assertEqual([d.spans for d in cleaned], [("保留句",), ("其他句",)])
        self.assertEqual(len(excluded), 1)
        self.assertEqual(experiment["training_pool"](docs, set(), excluded)[0], cleaned)

    def test_corpus_experiment_spellings(self):
        experiment = runpy.run_path(str(SCRIPTS / "evaluate_corpus.py"))
        self.assertEqual(dict(experiment["forms"](["ngo", "gwok", "jan"])),
                         {"full": "ngogwokjan", "mixed": "ngogwjan", "short": "nggwj"})

    def test_oral_weight_can_be_less_than_half(self):
        scales = TRAINER["source_scales"]
        sizes = {"hkcancor": 50, "cmn": 100}
        weights = scales(sizes, 0.2)
        self.assertAlmostEqual(weights["cmn"], 2)
        for rate in (0, 1, -0.1, 1.1):
            with self.assertRaises(ValueError):
                scales(sizes, rate)

    def test_written_sources_share_one_scale(self):
        sizes = {"hkcancor": 100, "legicost": 100, "wikinews": 1000, "moztw": 10}
        scales = TRAINER["source_scales"](sizes, 0.68)
        self.assertEqual(scales["legicost"], scales["wikinews"])
        self.assertEqual(scales["legicost"], scales["moztw"])
        total = sum(size * scales[source] for source, size in sizes.items())
        self.assertAlmostEqual(sizes["hkcancor"] * scales["hkcancor"] / total, 0.68)

    def test_moztw_uses_selected_sentence_files_and_stable_group_splits(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "moztw.zip"
            with ZipFile(path, "w") as archive:
                archive.writestr("cc0-sentences-test/zh-TW/setences.txt", "原本順序。\n再確認一次！")
                archive.writestr("cc0-sentences-test/zh-TW/places_and_address.txt", "地址資料")
            documents = list(moztw(path))
        self.assertEqual(len(documents), 1)
        self.assertEqual(documents[0].source, "moztw")
        self.assertEqual(documents[0].spans, ("原本順序", "再確認一次"))
        self.assertIn(documents[0].split, ("train", "dev", "test"))

    def test_wikinews_admits_published_articles_and_excludes_reprints(self):
        self.assertTrue(is_published_news("報道正文\n{{Publish|date=2020-01-01}}"))
        self.assertFalse(is_published_news("未發表的稿件{{Review}}"))
        self.assertFalse(is_published_news("轉載文章{{Publish}}{{VOA}}"))
        self.assertFalse(is_published_news("受爭議的稿件{{publish}}{{copyvio}}"))
        self.assertFalse(is_published_news("有獨立來源授權的文章{{publish}}{{CC|1=CC BY-SA}}"))
        self.assertFalse(is_published_news("草稿<!-- 草稿備註 {{Publish}} -->"))
        self.assertFalse(is_published_news("說明頁 <nowiki>{{Publish}}</nowiki>"))

    def test_benchmark_labels_new_written_sources_and_limits_passage_length(self):
        text = "查詢結果會按原本順序顯示"
        with TemporaryDirectory() as directory:
            path = Path(directory) / "corpus.jsonl"
            write_corpus(path, [Document("wikinews", "test", "article", (text, "短句"))])
            lookup = {"quick": dict.fromkeys(text, "aa")}
            cases = list(BENCHMARK["source_cases"](path, "test", lookup, 10, 8, 10))
        self.assertEqual(len(cases), 1)
        self.assertEqual(cases[0]["domain"], "written/wikinews")
        self.assertEqual(cases[0]["text"], text[:10])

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
