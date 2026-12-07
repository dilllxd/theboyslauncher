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

class NativeExecution(unittest.TestCase):
    def run_mocked(self, messages):
        from unittest.mock import patch
        import subprocess
        result = subprocess.CompletedProcess([], 0, stdout="\n".join(messages))
        calls = []
        def run(command, **kwargs):
            calls.append(command)
            return result
        with patch.object(native.subprocess, "run", side_effect=run), patch.object(native.sys, "argv", ["ci-native-tests"]), patch.object(native.sys, "platform", "linux"):
            native.main()
        return calls

    def test_executes_the_compiled_updater_once(self):
        import json
        calls = self.run_mocked([json.dumps({
            "reason": "compiler-artifact", "profile": {"test": True},
            "target": {"name": "launcher_update"}, "executable": "/target/updater-test"
        })])
        self.assertEqual(len(calls), 2)
        self.assertEqual(calls[1], ["/target/updater-test", "--test-threads=1"])

    def test_missing_test_binary_fails_closed(self):
        with self.assertRaises(RuntimeError):
            self.run_mocked([])

    def test_does_not_execute_non_test_artifacts(self):
        import json
        with self.assertRaises(RuntimeError):
            self.run_mocked([json.dumps({
                "reason": "compiler-artifact", "profile": {"test": False},
                "target": {"name": "launcher_update"}, "executable": "/target/updater"
            })])
