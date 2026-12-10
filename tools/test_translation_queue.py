"""Regression tests for the standalone queue builder."""
from pathlib import Path
import tempfile
import unittest

from build_translation_queue import build_records


class QueueTests(unittest.TestCase):
    def test_nested_script_and_pack_scoped_python_lists(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            nested = root / "story"
            nested.mkdir()
            (nested / "chapter.rpy").write_text(
                'define a = Character(_("Alice"))\n'
                'default tips = ["Press # now!"] # "Not a tip"\n'
                'ignored = "Do not collect me."\n'
                'label start:\n    a "Good morning!"\n', encoding="utf-8")
            (root / "tl").mkdir()
            (root / "tl/skip.rpy").write_text('"Existing translation"', encoding="utf-8")
            basic, _ = build_records(root, set())
            specialized, speakers = build_records(root, set(), {"text_lists": ["tips"]})
            self.assertNotIn("Press # now!", [r["source"] for r in basic])
            self.assertEqual(speakers["a"], "Alice")
            rows = {r["source"]: r for r in specialized}
            self.assertIn("Press # now!", rows)
            self.assertEqual(rows["Good morning!"]["file"], "story/chapter.rpy")
            for excluded in ["Not a tip", "Do not collect me.", "Existing translation"]:
                self.assertNotIn(excluded, rows)
