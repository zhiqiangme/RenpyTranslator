import pickle
import tempfile
import unittest
import zlib
from pathlib import Path

from extract_rpa import extract_archive


class RpaLayoutTests(unittest.TestCase):
    def test_layout_selection_and_standard_multikey_header(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "arbitrary-name.rpa"
            payload = b"label start:\n    \"Hello!\""
            for name, header, actual in [("custom", (17,), 42), ("normal", (17, 8), 17 ^ 8)]:
                keys = " ".join(f"{n:08x}" for n in header)
                # Only the declared header is mapped. A standard split key still works under the same profile.
                prefix = f"RPA-3.0 {0:016x} {keys}\n".encode()
                offset = len(prefix)
                prefix = f"RPA-3.0 {offset + len(payload):016x} {keys}\n".encode()
                index = {"story.rpy": [(offset ^ actual, len(payload) ^ actual)]}
                path.write_bytes(prefix + payload + zlib.compress(pickle.dumps(index, protocol=2)))
                extract_archive(str(path), str(root / name), None, [".rpy"], {17: 42})
                self.assertEqual((root / name / "story.rpy").read_bytes(), payload)
