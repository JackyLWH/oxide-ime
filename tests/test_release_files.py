"""核對隨安裝包發佈嘅 Rust 授權同鎖定版本。"""
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ReleaseFiles(unittest.TestCase):
    def test_dependency_licenses_match_lockfile(self):
        packages = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf8"))["package"]
        expected = {f"{p['name']}-{p['version']}" for p in packages if "source" in p}
        folder = ROOT / "licenses/Rust"
        self.assertEqual({p.name for p in folder.iterdir() if p.is_dir()}, expected)
        for name in sorted(expected):
            with self.subTest(package=name):
                self.assertTrue(any(p.is_file() and p.stat().st_size for p in (folder / name).iterdir()))
