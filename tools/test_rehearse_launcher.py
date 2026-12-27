"""Exercise the package checks without a network, vpk or a release token."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

spec = importlib.util.spec_from_file_location("rehearsal", Path(__file__).with_name("rehearse-launcher.py"))
rehearsal = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rehearsal)


def package(path, content, compression=zipfile.ZIP_STORED):
    with zipfile.ZipFile(path, "w", compression) as archive:
        archive.writestr("lib/app/Launcher.AppImage", content)


class RehearsalTests(unittest.TestCase):
    def test_only_matching_rebuilt_payloads_pass(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            out = root / "dev-linux-x64"
            out.mkdir()
            (out / "TheBoysLauncher-dev-linux-x64.AppImage").write_bytes(b"candidate")
            package(out / "TheBoysLauncher-1.0.0-dev-linux-x64-full.nupkg", b"prior")
            full = out / "full.nupkg"
            package(full, b"candidate")
            delta = out / "delta.nupkg"
            delta.write_bytes(b"patch")
            assets = [
                {"Version": "1.0.1", "Type": kind, "FileName": path.name,
                 "Size": path.stat().st_size, "SHA256": hashlib.sha256(path.read_bytes()).hexdigest()}
                for kind, path in [("Full", full), ("Delta", delta)]
            ]
            feed = out / "releases.dev-linux-x64.json"
            feed.write_text(json.dumps({"Assets": assets}))

            def rebuild(command, check):
                self.assertTrue(check)
                self.assertEqual(command[:3], ["vpk", "delta", "patch"])
                package(command[-1], result, zipfile.ZIP_DEFLATED)

            with patch.object(rehearsal.subprocess, "run", side_effect=rebuild) as apply:
                result = b"candidate"
                rehearsal.rehearse(root, "1.0.1", "1.0.0")
                result = b"wrong"
                with self.assertRaisesRegex(ValueError, "differs"):
                    rehearsal.rehearse(root, "1.0.1", "1.0.0")
                apply.reset_mock()
                for entries, reason in [
                    (assets[:1], "both full and delta"),
                    (assets + assets[:1], "Duplicate Full"),
                    ([dict(assets[0], FileName="../other.nupkg")], "local package"),
                    ([dict(assets[0], FileName=r"..\other.nupkg")], "local package"),
                ]:
                    with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                        feed.write_text(json.dumps({"Assets": entries}))
                        rehearsal.rehearse(root, "1.0.1", "1.0.0")
                feed.write_text(json.dumps({"Assets": assets}))
                delta.write_bytes(b"other")
                with self.assertRaisesRegex(ValueError, "verification"):
                    rehearsal.rehearse(root, "1.0.1", "1.0.0")
                apply.assert_not_called()
