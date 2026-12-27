import hashlib
import importlib.util
import json
from pathlib import Path
import unittest
from tempfile import TemporaryDirectory
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("publisher", Path(__file__).with_name("publish-launcher.py"))
publisher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publisher)

class FeedTests(unittest.TestCase):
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

    def test_missing_or_corrupt_package_blocks_every_platform_before_upload(self):
        with TemporaryDirectory() as root, patch.object(publisher, "gh") as gh:
            gh.return_value = '{"prerelease":true,"assets":[]}'
            for target in ("dev-linux-x64", "dev-win-x64"):
                platform = Path(root) / target
                platform.mkdir()
                package = platform / f"TheBoysLauncher-5.0.0-dev.10-{target}-full.nupkg"
                package.write_bytes(b"full")
                feed = platform / f"releases.{target}.json"
                feed.write_text(json.dumps({"Assets": [{"FileName": package.name, "Size": 4,
                    "SHA256": hashlib.sha256(b"full").hexdigest().upper()}]}))

            # The last platform still has an installer, but lacks a valid package.
            (platform / "Setup.exe").touch()
            package.unlink()
            for contents in (None, b"cut", b"fake"):
                if contents:
                    package.write_bytes(contents)
                with self.assertRaisesRegex(ValueError, package.name):
                    publisher.publish(Path(root), "owner/repo", "dev")
                gh.assert_called_once_with("api", "repos/owner/repo/releases/tags/launcher-dev")
                gh.reset_mock()

    def test_historical_packages_need_not_be_staged_locally(self):
        with TemporaryDirectory() as root, patch.object(publisher, "gh") as gh:
            platform = Path(root) / "dev-linux-x64"
            platform.mkdir()
            feed = platform / "releases.dev-linux-x64.json"
            old = "TheBoysLauncher-5.0.0-dev.9-dev-linux-x64-full.nupkg"
            new = platform / "TheBoysLauncher-5.0.0-dev.10-dev-linux-x64-full.nupkg"
            new.write_bytes(b"new")
            feed.write_text(json.dumps({"Assets": [{"FileName": new.name, "Size": 3}]}))

            def github(*args):
                if args[0] == "api":
                    return json.dumps({"prerelease": True, "assets": [
                        {"name": feed.name}, {"name": old, "size": 42, "state": "uploaded"}
                    ]})
                if args[1] == "download":
                    (Path(args[-1]) / feed.name).write_text(json.dumps(
                        {"Assets": [{"FileName": old, "Size": 42}]}))

            gh.side_effect = github
            publisher.publish(Path(root), "owner/repo", "dev")
            self.assertEqual([a["FileName"] for a in json.loads(feed.read_text())["Assets"]],
                             [old, new.name])

    def test_cross_platform_upload_skips_only_confirmed_copies_then_publishes_feeds(self):
        with TemporaryDirectory() as root, patch.object(publisher, "gh") as gh:
            feeds = set()
            packages = {}
            assets = []
            for name in ("linux", "windows", "mac"):
                folder = Path(root) / name
                folder.mkdir()
                package = folder / f"{name}.nupkg"
                package.write_bytes(b"new")
                packages[name] = package
                feed = folder / f"releases.{name}.json"
                feed.write_text(json.dumps({"Assets": [{"FileName": package.name, "Size": 3}]}))
                feeds.add(feed)
                asset = {"name": package.name, "size": 3, "state": "uploaded"}
                if name != "mac":
                    data = b"new" if name == "linux" else b"old"
                    asset["digest"] = "sha256:" + hashlib.sha256(data).hexdigest()
                assets.append(asset)

            release = json.dumps({"prerelease": True, "assets": assets})
            gh.side_effect = [release, "", RuntimeError("feed upload failed")]
            with self.assertRaisesRegex(RuntimeError, "feed upload failed"):
                publisher.publish(Path(root), "owner/repo", "dev")
            self.assertEqual(gh.call_count, 3)
            self.assertEqual(gh.call_args.args[3:-3], (sorted(feeds)[0],))

            gh.reset_mock()
            gh.side_effect = [release, "", "", "", ""]
            publisher.publish(Path(root), "owner/repo", "dev")
            _, uploads, *indexes = gh.call_args_list
            self.assertEqual(set(uploads.args[3:-3]), {packages["windows"], packages["mac"]})
            self.assertEqual([call.args[3:-3] for call in indexes], [(p,) for p in sorted(feeds)])

    def test_batched_history_requires_every_feed_and_skips_unchanged_retries(self):
        with TemporaryDirectory() as root, patch.object(publisher, "gh") as gh:
            names = ["releases.dev-linux-x64.json", "releases.dev-win-x64.json"]
            package = b"existing"
            digest = "sha256:" + hashlib.sha256(package).hexdigest()
            assets = []
            feeds = {}
            for name in names:
                folder = Path(root) / name
                folder.mkdir()
                file = folder / (name + ".nupkg")
                file.write_bytes(package)
                data = json.dumps({"Assets": [{"FileName": file.name}]}, indent=2) + "\n"
                (folder / name).write_text(data)
                feeds[name] = data
                assets.extend([{"name": file.name, "size": len(package), "digest": digest},
                               {"name": name, "digest": "sha256:" + publisher.sha256(folder / name)}])

            def github(*args):
                if args[0] == "api":
                    return json.dumps({"prerelease": True, "assets": assets})
                self.assertEqual(args[1], "download")
                self.assertEqual(args[5:-2], ("--pattern", names[0], "--pattern", names[1]))
                for name in returned:
                    (Path(args[-1]) / name).write_text(feeds[name])

            gh.side_effect = github
            returned = names[:1]
            with self.assertRaises(FileNotFoundError):
                publisher.publish(Path(root), "owner/repo", "dev")
            returned = names
            gh.reset_mock()
            publisher.publish(Path(root), "owner/repo", "dev")
            self.assertEqual(gh.call_count, 2)

    def test_package_batch_must_succeed_before_feed_upload(self):
        with TemporaryDirectory() as root, patch.object(publisher, "gh") as gh:
            platform = Path(root) / "dev-linux-x64"
            platform.mkdir()
            feed = platform / "releases.dev-linux-x64.json"
            feed.write_text('{"Assets": [{"FileName":"full.nupkg"}, {"FileName":"delta.nupkg"}]}')
            packages = {platform / "full.nupkg", platform / "delta.nupkg"}
            for package in packages:
                package.touch()
            release = '{"prerelease":true,"assets":[]}'
            gh.side_effect = [release, RuntimeError("upload failed")]
            with self.assertRaisesRegex(RuntimeError, "upload failed"):
                publisher.publish(Path(root), "owner/repo", "dev")
            self.assertEqual(gh.call_count, 2)
            batch = gh.call_args.args
            self.assertEqual(batch[:3], ("release", "upload", "launcher-dev"))
            self.assertEqual(set(batch[3:-3]), packages)

            gh.reset_mock()
            gh.side_effect = [release, "", ""]
            publisher.publish(Path(root), "owner/repo", "dev")
            self.assertEqual(gh.call_count, 3)
            self.assertEqual(gh.call_args.args[3], feed)

if __name__ == "__main__":
    unittest.main()
