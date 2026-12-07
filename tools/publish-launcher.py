#!/usr/bin/env python3
"""Replace rolling GitHub assets safely: packages first, merged feeds last."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import subprocess
import tempfile

def merged_feed(previous, current):
    """Keep historical full/delta entries so published packages remain discoverable."""
    assets = {}
    for feed in (previous, current):
        if not isinstance(feed, dict) or not isinstance(feed.get("Assets"), list):
            raise ValueError("Invalid Velopack Assets feed")
        for entry in feed["Assets"]:
            name = entry.get("FileName")
            if not name or Path(name).name != name:
                raise ValueError("Invalid feed filename")
            old = assets.get(name)
            if old and old != entry:
                raise ValueError("Refusing changed metadata for existing package " + name)
            assets[name] = entry
    return {"Assets": list(assets.values())}

def gh(*args):
    return subprocess.check_output(["gh", *map(str, args)], text=True)

def publish(root, repo, channel):
    tag = "launcher-" + channel
    # The workflows already target an existing channel release. Fail closed if
    # unavailable rather than accidentally creating/publishing a stable release.
    release = json.loads(gh("api", f"repos/{repo}/releases/tags/{tag}"))
    if channel == "dev" and not release["prerelease"]:
        raise ValueError("Dev channel must be a GitHub prerelease")
    names = {a["name"] for a in release["assets"]}
    feeds = sorted(root.glob("*/releases.*.json"))
    if not feeds:
        raise ValueError("No platform feeds found")
    for feed in feeds:
        current = json.loads(feed.read_text())
        previous = {"Assets": []}
        if feed.name in names:
            with tempfile.TemporaryDirectory() as tmp:
                gh("release", "download", tag, "--repo", repo, "--pattern", feed.name, "--dir", tmp)
                previous = json.loads((Path(tmp) / feed.name).read_text())
        combined = merged_feed(previous, current)
        # Never publish an index before every newly referenced package exists.
        files = [f for f in feed.parent.iterdir() if f.is_file() and
                 (f.suffix.lower() in {".nupkg", ".exe", ".zip", ".pkg", ".appimage", ".ps1"})]
        # Bounded uploads overlap network waits. Every future must succeed before
        # this platform's feed is made visible; failed uploads leave it untouched.
        with ThreadPoolExecutor(max_workers=4) as uploads:
            pending = [uploads.submit(gh, "release", "upload", tag, f,
                                      "--repo", repo, "--clobber") for f in files]
            for result in pending:
                result.result()
        feed.write_text(json.dumps(combined, indent=2) + "\n")
        gh("release", "upload", tag, feed, "--repo", repo, "--clobber")
        print("Published", feed.name, "with", len(combined["Assets"]), "entries")

if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--root", type=Path, default=Path("dist/velopack"))
    p.add_argument("--repo", default="dilllxd/theboyslauncher")
    p.add_argument("--channel", choices=["dev", "stable"], required=True)
    a = p.parse_args()
    publish(a.root, a.repo, a.channel)
