import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("native_tests", Path(__file__).with_name("ci-native-tests.py"))
native = importlib.util.module_from_spec(spec)
spec.loader.exec_module(native)


class NativeTestPlan(unittest.TestCase):
    def test_release_unix_keeps_updater(self):
        command, filters = native.plan(False, False)
        self.assertEqual(filters, {"launcher_update": []})
        self.assertIn("gpui-release", command)
        self.assertEqual(command.count("-p"), 1)

    def test_release_windows_keeps_job_tests(self):
        command, filters = native.plan(False, True)
        self.assertEqual(filters["launcher_core"], ["windows_job"])
        self.assertEqual(command.count("-p"), 2)

    def test_full_windows_unifies_three_targets(self):
        command, filters = native.plan(True, True)
        self.assertEqual(command.count("-p"), 3)
        self.assertEqual(filters["launcher_core"], ["windows_job", "imports::", "year_versions"])
        self.assertEqual(filters["tbl-desktop"], [])

    def test_full_unix_keeps_all_existing_filters(self):
        command, filters = native.plan(True, False)
        self.assertEqual(filters["launcher_core"], ["imports::", "year_versions"])
        self.assertEqual(command.count("--no-run"), 1)


if __name__ == "__main__":
    unittest.main()
