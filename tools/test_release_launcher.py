"""Offline release-command tests. Never build or publish."""
import importlib.util
import os
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("release", Path(__file__).with_name("release-launcher.py"))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)

class ReleaseTests(unittest.TestCase):
    def simulate(self, system, machine, channel, version):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            build = root / "target/gpui-release"
            build.mkdir(parents=True)
            exe = "tbl-desktop.exe" if system == "Windows" else "tbl-desktop"
            (build / exe).write_bytes(b"test executable")
            icons = root / "crates/gpui-app/assets/logo"
            icons.mkdir(parents=True)
            (icons / "tbl.icns").write_bytes(b"test icon")
            linux = icons / "linux"
            (linux / "hicolor/32x32/apps").mkdir(parents=True)
            (linux / "hicolor/32x32/apps/dev.dylan.TheBoysLauncher.png").write_bytes(b"test png")
            (linux / "dev.dylan.TheBoysLauncher.desktop").write_text("[Desktop Entry]\nIcon=dev.dylan.TheBoysLauncher\n")
            (root / "tools").mkdir()
            (root / "tools/Upgrade-Legacy.ps1").write_text("# fixture")
            commands = []
            with patch.object(release, "ROOT", root), patch.object(release.platform, "system", return_value=system), patch.object(release.platform, "machine", return_value=machine), patch.object(release, "run", side_effect=lambda *a: commands.append(list(map(str, a)))), patch.object(release.urllib.request, "urlopen", side_effect=urllib.error.HTTPError("url", 404, "first release", {}, None)), patch.dict(os.environ, {"CARGO_TARGET_DIR": str(root / "target")}), patch("sys.argv", ["release", version, "--channel", channel]):
                release.main()
            if system == "Linux":
                stage = root / "dist/stage" / f"{channel}-linux-x64"
                self.assertTrue((stage / "share/icons/hicolor/32x32/apps/dev.dylan.TheBoysLauncher.png").exists())
                self.assertTrue((stage / "share/applications/dev.dylan.TheBoysLauncher.desktop").exists())
            return commands
    def test_local_windows_never_publishes(self):
        commands = self.simulate("Windows", "AMD64", "stable", "0.2.0")
        self.assertEqual(commands[0][:2], ["cargo", "build"])
        pack = next(c for c in commands if c[:2] == ["vpk", "pack"])
        self.assertIn("stable-win-x64", pack)
        self.assertIn("BestSpeed", pack)
        self.assertEqual(Path(pack[pack.index("--icon") + 1]).name, "tbl.ico")
        self.assertFalse(any("upload" in c for c in commands))
    def test_dev_linux_feed_is_separate(self):
        commands = self.simulate("Linux", "x86_64", "dev", "0.3.0-dev.1")
        self.assertIn("dev-linux-x64", commands[1])
    def test_mac_uses_prebuilt_app_bundle(self):
        commands = self.simulate("Darwin", "arm64", "stable", "0.2.0")
        pack = next(c for c in commands if c[:2] == ["vpk", "pack"])
        self.assertIn("stable-osx-arm64", pack)
        self.assertEqual(Path(pack[pack.index("--icon") + 1]).name, "tbl.icns")
        self.assertTrue(pack[pack.index("--packDir") + 1].endswith(".app"))
    def test_rejects_prerelease_in_stable(self):
        with patch("sys.argv", ["release", "0.3.0-dev.1"]):
            with self.assertRaises(SystemExit):
                release.main()

if __name__ == "__main__":
    unittest.main()
