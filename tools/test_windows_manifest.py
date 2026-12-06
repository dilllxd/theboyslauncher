import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("resources", ROOT / "tools/verify-windows-resources.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

class ManifestTests(unittest.TestCase):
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
