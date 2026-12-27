"""Check installer outputs and rebuild the candidate from a published full package."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile


def sha256(stream):
    digest = hashlib.sha256()
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        digest.update(block)
    return digest.hexdigest()


def payload(path):
    result = {}
    with zipfile.ZipFile(path) as package:
        for entry in package.infolist():
            if entry.is_dir():
                continue
            if entry.filename in result:
                raise ValueError(f"Duplicate package entry: {entry.filename}")
            with package.open(entry) as data:
                result[entry.filename] = sha256(data)
    if not any(name.startswith("lib/") for name in result):
        raise ValueError(f"Missing app payload in {path.name}")
    return result


def package_path(folder, name):
    if not name.endswith(".nupkg") or any(c in name for c in "/\\:"):
        raise ValueError("Expected a local package filename")
    path = folder / name
    if path.is_symlink():
        raise ValueError("Expected a regular package file")
    return path


def rehearse(root, version, previous):
    feed, = root.glob("*/releases.*.json")
    channel = feed.parent.name
    suffixes = {"win": ["-Setup.exe", "-Portable.zip"], "osx": ["-Setup.pkg", "-Portable.zip"],
                "linux": [".AppImage"]}
    for suffix in suffixes[channel.split("-")[1]]:
        installer = feed.parent / f"TheBoysLauncher-{channel}{suffix}"
        if not installer.stat().st_size:
            raise ValueError(f"Empty installer: {installer.name}")
        if suffix.endswith(".zip"):
            with zipfile.ZipFile(installer) as portable:
                if not portable.filelist or portable.testzip():
                    raise ValueError(f"Invalid portable: {installer.name}")

    packages = {}
    for asset in json.loads(feed.read_text(encoding="utf-8-sig"))["Assets"]:
        if asset["Version"] != version:
            continue
        kind = asset["Type"]
        if kind in packages:
            raise ValueError(f"Duplicate {kind} package for {version}")
        path = package_path(feed.parent, asset["FileName"])
        with path.open("rb") as data:
            digest = sha256(data)
        if path.stat().st_size != asset["Size"] or digest != asset["SHA256"].lower():
            raise ValueError(f"Package failed verification: {path.name}")
        packages[kind] = path

    if not {"Full", "Delta"} <= packages.keys():
        raise ValueError(f"Expected both full and delta packages for {version}")
    full, delta = packages["Full"], packages["Delta"]
    base = package_path(feed.parent, f"TheBoysLauncher-{previous}-{channel}-full.nupkg")
    if not base.is_file() or previous == version:
        raise ValueError(f"Expected an earlier full package: {base.name}")
    with tempfile.TemporaryDirectory() as tmp:
        rebuilt = Path(tmp) / "rebuilt.nupkg"
        subprocess.run(["vpk", "delta", "patch", "--base", base, "--patch", delta,
                        "--output", rebuilt], check=True)
        # Velopack repacks the ZIP, so compare the actual files.
        if payload(rebuilt) != payload(full):
            raise ValueError("Reconstructed package differs from full release")
    print(f"Verified {channel} {previous} -> {version}, full {full.stat().st_size} bytes, "
          f"delta {delta.stat().st_size} bytes")


if __name__ == "__main__":
    rehearse(Path(__file__).resolve().parents[1] / "dist/velopack", *sys.argv[1:])
