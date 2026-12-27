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

def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def previous_feeds(feeds, remote, repo, tag):
    # One release lookup for all platforms. gh may succeed when only some
    # patterns match, so require every index seen in the release snapshot.
    names = sorted({feed.name for feed in feeds if feed.name in remote})
    if not names:
        return {}
    patterns = [arg for name in names for arg in ("--pattern", name)]
    with tempfile.TemporaryDirectory() as tmp:
        gh("release", "download", tag, "--repo", repo, *patterns, "--dir", tmp)
        return {name: json.loads((Path(tmp) / name).read_bytes()) for name in names}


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
    staged = set()
    pending = []
    indexes = {}
    history = previous_feeds(feeds, remote, repo, tag)
    for feed in feeds:
        current = json.loads(feed.read_text())
        combined = merged_feed(history.get(feed.name, {"Assets": []}), current)
        files = [f for f in feed.parent.iterdir() if f.is_file() and
                 (f.suffix.lower() in {".nupkg", ".exe", ".zip", ".pkg", ".appimage", ".ps1"})]
        if not files:
            raise ValueError(f"No package assets for {feed.name}")
        # Historical packages may exist only on GitHub. A staged file takes
        # precedence because --clobber would replace a published copy.
        sizes = {name: asset.get("size") for name, asset in remote.items()}
        hashes = {}
        for path in files:
            if path.name in staged:
                raise ValueError(f"Duplicate release asset {path.name}")
            staged.add(path.name)
            sizes[path.name] = path.stat().st_size
            hashes[path.name] = sha256(path)
            existing = remote.get(path.name, {})
            if (existing.get("size") != sizes[path.name] or
                    existing.get("digest") != "sha256:" + hashes[path.name]):
                pending.append(path)
        for asset in combined["Assets"]:
            name = asset["FileName"]
            if not name.endswith(".nupkg") or name not in sizes:
                raise ValueError(f"Missing package {name} referenced by {feed.name}")
            if "Size" in asset and sizes[name] != asset["Size"]:
                raise ValueError(f"Package size mismatch for {name} in {feed.name}")
            if name in hashes and "SHA256" in asset and hashes[name] != asset["SHA256"].lower():
                raise ValueError(f"Package hash mismatch for {name} in {feed.name}")
        if feed.name in indexes:
            raise ValueError(f"Duplicate platform feed {feed.name}")
        indexes[feed.name] = (feed, combined)

    # gh uploads a batch concurrently. Only advance feeds once all platforms succeed.
    if pending:
        gh("release", "upload", tag, *pending, "--repo", repo, "--clobber")
    # --clobber deletes before replacing. Keep feed replacements sequential so
    # one failed transfer cannot leave several platforms without an index.
    for feed, combined in indexes.values():
        feed.write_text(json.dumps(combined, indent=2) + "\n")
        if remote.get(feed.name, {}).get("digest") == "sha256:" + sha256(feed):
            print("Unchanged", feed.name)
            continue
        gh("release", "upload", tag, feed, "--repo", repo, "--clobber")
        print("Published", feed.name, "with", len(combined["Assets"]), "entries")

if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--root", type=Path, default=Path("dist/velopack"))
    p.add_argument("--repo", default="dilllxd/theboyslauncher")
    p.add_argument("--channel", choices=["dev", "stable"], required=True)
    a = p.parse_args()
    publish(a.root, a.repo, a.channel)
