import importlib.util
from pathlib import Path
import unittest
import struct

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("resources", ROOT / "tools/verify-windows-resources.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

class ManifestTests(unittest.TestCase):
    def test_gui_subsystem(self):
        data = bytearray(512)
        data[:2] = b"MZ"
        struct.pack_into("<I", data, 0x3c, 128)
        data[128:132] = b"PE\0\0"
        struct.pack_into("<H", data, 128 + 24 + 68, 2)
        module.validate_gui_subsystem(data)
        struct.pack_into("<H", data, 128 + 24 + 68, 3)
        with self.assertRaises(AssertionError):
            module.validate_gui_subsystem(data)

    def test_release_disables_console(self):
        self.assertIn('#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]',
                      (ROOT / "crates/gpui-app/src/main.rs").read_text())

    def test_release_runs_updater_recovery_tests_before_packaging(self):
        for name in ("launcher-velopack.yml", "v4-release-channels.yml"):
            workflow = (ROOT / ".github/workflows" / name).read_text()
            recovery = workflow.index("python tools/ci-native-tests.py")
            self.assertLess(recovery, workflow.index("- name: Build and package unsigned installers"))

    def test_unified_runner_always_tests_updater(self):
        runner = (ROOT / "tools/ci-native-tests.py").read_text()
        self.assertIn('packages = ["launcher-update"]', runner)
        self.assertIn('filters["launcher_update"] = []', runner)

    def test_manifest_contract(self):
        module.validate((ROOT / "crates/gpui-app/app.manifest").read_bytes())
    def test_common_controls_regression_rejected(self):
        data = (ROOT / "crates/gpui-app/app.manifest").read_bytes()
        with self.assertRaises(AssertionError):
            module.validate(data.replace(b'6.0.0.0', b'5.0.0.0'))
    def test_build_embeds_manifest(self):
        self.assertIn('.set_manifest_file("app.manifest")', (ROOT / "crates/gpui-app/build.rs").read_text())

if __name__ == "__main__":
    unittest.main()
