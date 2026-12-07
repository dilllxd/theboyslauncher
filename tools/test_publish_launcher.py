import importlib.util
from pathlib import Path
import unittest
import json
import tempfile
import threading
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("publisher", Path(__file__).with_name("publish-launcher.py"))
publisher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publisher)

class FeedTests(unittest.TestCase):
    def test_publish_job_checks_out_tools_before_using_them(self):
        root = Path(__file__).resolve().parents[1]
        for name in ("launcher-velopack.yml", "v4-release-channels.yml"):
            text = (root / ".github" / "workflows" / name).read_text()
            publish_job = text.split("  publish:", 1)[1]
            self.assertLess(publish_job.index("uses: actions/checkout@v4"), publish_job.index("uses: actions/download-artifact@v4"))
            self.assertIn("tools/publish-launcher.py", publish_job)

    def exercise_uploads(self, fail=False):
        events = []
        barrier = threading.Barrier(3, timeout=3)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            platform = root / "dev-win-x64"
            platform.mkdir()
            feed = platform / "releases.dev-win-x64.json"
            feed.write_text(json.dumps({"Assets": [{"FileName": "new.nupkg"}]}))
            for name in ("new.nupkg", "Setup.exe", "Upgrade-Legacy.ps1"):
                (platform / name).write_text("fixture")
            def fake_gh(*args):
                if args[0] == "api":
                    return json.dumps({"prerelease": True, "assets": []})
                self.assertEqual(args[:2], ("release", "upload"))
                name = Path(args[3]).name
                if name.endswith(".json"):
                    self.assertEqual(len(events), 3)
                    events.append("feed")
                    return ""
                barrier.wait()
                if fail and name == "Setup.exe":
                    raise RuntimeError("upload failed")
                events.append(name)
                return ""
            with patch.object(publisher, "gh", side_effect=fake_gh):
                if fail:
                    with self.assertRaisesRegex(RuntimeError, "upload failed"):
                        publisher.publish(root, "owner/repo", "dev")
                    self.assertNotIn("feed", events)
                else:
                    publisher.publish(root, "owner/repo", "dev")
                    self.assertEqual(events[-1], "feed")

    def test_uploads_parallel_but_feed_last(self):
        self.exercise_uploads()

    def test_failed_parallel_upload_never_publishes_feed(self):
        self.exercise_uploads(fail=True)

    def test_preserves_history_and_is_idempotent(self):
        a = {"Assets": [{"FileName": "old.nupkg", "Version": "5.0.0-dev.1"}]}
        b = {"Assets": [{"FileName": "new.nupkg", "Version": "5.0.0-dev.2"}]}
        merged = publisher.merged_feed(a, b)
        self.assertEqual(len(merged["Assets"]), 2)
        self.assertEqual(publisher.merged_feed(merged, b), merged)
    def test_conflicting_package_is_rejected(self):
        with self.assertRaises(ValueError):
            publisher.merged_feed({"Assets": [{"FileName": "a.nupkg", "Version": "1"}]}, {"Assets": [{"FileName": "a.nupkg", "Version": "2"}]})
    def test_invalid_feed_is_rejected(self):
        for feed in ({}, {"Assets": [{"FileName": "../evil"}]}):
            with self.assertRaises(ValueError):
                publisher.merged_feed({"Assets": []}, feed)

if __name__ == "__main__":
    unittest.main()
