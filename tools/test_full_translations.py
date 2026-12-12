"""用临时模拟包验证 PowerShell 合并流程，不依赖本机私有译文。"""

import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
import zipfile


def record(source, translation):
    return json.dumps({"source": source, "translation": translation}, ensure_ascii=False)


class FullTranslationTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("Build-FullTranslations.ps1", "Test-TranslationNames.ps1"):
            shutil.copy2(Path(__file__).with_name(name), tools)
        self.public = self.root / "translations/demo"
        self.private = self.root / "translations-private/demo"
        self.output = self.root / "translations-full/demo"
        self.public.mkdir(parents=True)
        (self.public.parent / "packs.json").write_text('{"packs":[{"id":"demo"}]}', encoding="utf-8")
        (self.public / "protected-names.json").write_text('["Alex"]', encoding="utf-8")
        self.part = Path("chapter/day.jsonl")
        (self.public / self.part.parent).mkdir()
        (self.public / self.part).write_text(record("Hello", "你好"), encoding="utf-8")

    def build(self, *args, success=True):
        result = subprocess.run(
            ["pwsh", "-NoProfile", "-File", "tools/Build-FullTranslations.ps1", *args],
            cwd=self.root, capture_output=True, timeout=30,
        )
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)

    def test_merge_rebuild_and_backup(self):
        self.build()
        self.assertFalse(self.private.exists())
        (self.private / self.part.parent).mkdir(parents=True)
        increment = self.private / self.part
        increment.write_text(record("hello", "您好"), encoding="utf-8-sig")
        extra = self.private / "extra.jsonl"
        extra.write_text(record("Hi Alex", "嗨 Alex"), encoding="utf-8")
        self.build("-Pack", "demo")
        rows = (self.output / self.part).read_text(encoding="utf-8").splitlines()
        self.assertEqual([json.loads(line)["source"] for line in rows], ["Hello", "hello"])
        self.assertEqual((self.output / "protected-names.json").read_bytes(), b'["Alex"]')
        self.assertTrue((self.output / extra.name).exists())
        backup, = (self.root / "backups/translations-private").glob("*.zip")
        with zipfile.ZipFile(backup) as archive:
            self.assertEqual(archive.read(self.part.as_posix()), increment.read_bytes())
        extra.unlink()
        self.build()
        self.assertFalse((self.output / extra.name).exists())
        increment.unlink()
        self.build(success=False)
        self.assertEqual((self.output / self.part).read_text(encoding="utf-8").splitlines(), rows)

    def test_invalid_input_preserves_output(self):
        self.build()
        previous = (self.output / self.part).read_bytes()
        self.private.mkdir(parents=True)
        for bad in (record("Hello", "重复"), record("Hi Alex", "你好"), record("Hi [name]", "你好"),
                    record("%s", "你好"), record("Wow", " "), record("Oops", 7), "{"):
            with self.subTest(bad=bad):
                (self.private / "extra.jsonl").write_text(bad, encoding="utf-8")
                self.build(success=False)
                self.assertEqual((self.output / self.part).read_bytes(), previous)
                self.assertFalse((self.output / "extra.jsonl").exists())

    def test_foreign_output_is_not_overwritten(self):
        self.output.mkdir(parents=True)
        original = self.output / "existing.jsonl"
        original.write_bytes(b"keep")
        self.build(success=False)
        self.assertEqual(original.read_bytes(), b"keep")


if __name__ == "__main__":
    unittest.main()
