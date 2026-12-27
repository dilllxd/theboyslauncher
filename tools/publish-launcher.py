#!/usr/bin/env python3
"""Replace rolling GitHub assets safely: packages first, merged feeds last."""
import argparse
import hashlib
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

def already_uploaded(path, asset):
    # A matching filename or size alone cannot establish that a rolling asset is current.
    if not asset or asset.get("size") != path.stat().st_size or not asset.get("digest"):
        return False
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return asset["digest"] == "sha256:" + digest.hexdigest()


def publish(root, repo, channel):
    tag = "launcher-" + channel
    # The workflows already target an existing channel release. Fail closed if
    # unavailable rather than accidentally creating/publishing a stable release.
    release = json.loads(gh("api", f"repos/{repo}/releases/tags/{tag}"))
    if channel == "dev" and not release["prerelease"]:
        raise ValueError("Dev channel must be a GitHub prerelease")
    remote = {a["name"]: a for a in release["assets"]
              if a.get("state", "uploaded") == "uploaded"}
    feeds = sorted(root.glob("*/releases.*.json"))
    if not feeds:
        raise ValueError("No platform feeds found")
    # Preflight every platform before changing any rolling release assets.
    uploads = {}
    indexes = {}
    for feed in feeds:
        current = json.loads(feed.read_text())
        previous = {"Assets": []}
        if feed.name in remote:
            with tempfile.TemporaryDirectory() as tmp:
                gh("release", "download", tag, "--repo", repo, "--pattern", feed.name, "--dir", tmp)
                previous = json.loads((Path(tmp) / feed.name).read_text())
        combined = merged_feed(previous, current)
        files = [f for f in feed.parent.iterdir() if f.is_file() and
                 (f.suffix.lower() in {".nupkg", ".exe", ".zip", ".pkg", ".appimage", ".ps1"})]
        if not files:
            raise ValueError(f"No package assets for {feed.name}")
        # Historical packages may exist only on GitHub. A staged file takes
        # precedence because --clobber would replace a published copy.
        sizes = {name: asset.get("size") for name, asset in remote.items()}
        for path in files:
            if path.name in uploads:
                raise ValueError(f"Duplicate release asset {path.name}")
            uploads[path.name] = path
            sizes[path.name] = path.stat().st_size
        for asset in combined["Assets"]:
            name = asset["FileName"]
            if not name.endswith(".nupkg") or name not in sizes:
                raise ValueError(f"Missing package {name} referenced by {feed.name}")
            if "Size" in asset and sizes[name] != asset["Size"]:
                raise ValueError(f"Package size mismatch for {name} in {feed.name}")
        if feed.name in indexes:
            raise ValueError(f"Duplicate platform feed {feed.name}")
        indexes[feed.name] = (feed, combined)

    # gh uploads a batch concurrently. Only advance feeds once all platforms succeed.
    pending = [path for name, path in uploads.items() if not already_uploaded(path, remote.get(name))]
    if pending:
        gh("release", "upload", tag, *pending, "--repo", repo, "--clobber")
    # --clobber deletes before replacing. Keep feed replacements sequential so
    # one failed transfer cannot leave several platforms without an index.
    for feed, combined in indexes.values():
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
