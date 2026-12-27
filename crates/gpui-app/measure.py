#!/usr/bin/env python3
"""Measure Linux GPUI launches on the current display."""
import argparse
import json
import os
from pathlib import Path
import re
import selectors
import statistics
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parent.parent.parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))


def seed_library(root, count):
    config = root / "config"
    config.mkdir()
    (config / "desktop.json").write_text(json.dumps({"importerChecked": True, "season": "off"}))
    profiles = [
        dict(id=f"pack-{i}", name=f"Fixture {i}", loader="vanilla",
             gameVersion="1.21.8", memoryMb=4096, jvmArgs=[])
        for i in range(count)
    ]
    (config / "profiles.json").write_text(json.dumps(profiles))
    recipes = root / "data" / "preparations"
    recipes.mkdir(parents=True)
    items = [
        dict(id=f"mod-{i}", kind="pack_file", url=f"https://example.invalid/{i}.jar",
             sha1="a" * 40, destination=f"mods/{i}.jar")
        for i in range(64)
    ]
    recipe = json.dumps(dict(files=dict(versionId="1.21.8", items=items), pending=False))
    for profile in profiles:
        (recipes / (profile["id"] + ".json")).write_text(recipe)


def startup_times(app, started, profiles):
    deadline = started + 15
    data = bytearray()
    row = {}
    with selectors.DefaultSelector() as events:
        events.register(app.stderr, selectors.EVENT_READ)
        while time.monotonic() < deadline:
            if not events.select(max(0, deadline - time.monotonic())):
                break
            chunk = os.read(app.stderr.fileno(), 4096)
            if not chunk:
                break
            data.extend(chunk)
            match = re.search(rb"(?m)^(?:TBL_)?FIRST_FRAME_MS=(\d+(?:\.\d+)?)\r?\n", data)
            if match and not row:
                row["first_frame_ms"] = float(match[1])
                row["process_to_frame_ms"] = round(1000 * (time.monotonic() - started), 2)
                if profiles is None:
                    return row
            ready = re.search(rb"(?m)^LIBRARY_READY_MS=(\d+) PROFILES=(\d+)\r?\n", data)
            if ready and row:
                if int(ready[2]) != profiles:
                    raise RuntimeError("The launcher did not load the requested Library fixture.")
                row["library_ready_ms"] = int(ready[1])
                row["process_to_library_ms"] = round(1000 * (time.monotonic() - started), 2)
                return row
            del data[:-256]
    raise RuntimeError("Missing startup marker. Check the display and the launcher build.")


def sample(app):
    if app.poll() is not None:
        raise RuntimeError("The launcher exited during the idle sample.")
    # Everything up to the last ')' is pid and comm. CPU time is in fields 14 and 15.
    proc = Path("/proc") / str(app.pid)
    fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    status = (proc / "status").read_text().splitlines()
    rss = next(int(line.split()[1]) for line in status if line.startswith("VmRSS:"))
    return int(fields[11]) + int(fields[12]), rss


def measure(binary, env, idle_seconds, profiles):
    options = ["--preview", "--preview-no-season"] if profiles is None else ["--page", "library"]
    started = time.monotonic()
    with subprocess.Popen(
        [binary, *options, "--startup-report"],
        env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    ) as app:
        try:
            row = startup_times(app, started, profiles)
            if idle_seconds:
                time.sleep(2)
                before, _ = sample(app)
                start = time.monotonic()
                time.sleep(idle_seconds)
                after, rss = sample(app)
                cpu = (after - before) / os.sysconf("SC_CLK_TCK") / (time.monotonic() - start)
                row.update(idle_rss_kib=rss, idle_cpu_percent=round(cpu * 100, 3))
            return row
        finally:
            app.terminate()
            try:
                app.wait(timeout=5)
            except subprocess.TimeoutExpired:
                app.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=TARGET / "gpui-release/tbl-desktop")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--idle-seconds", type=int, default=5, help="Use 0 to measure startup only")
    parser.add_argument("--library-profiles", type=int, metavar="COUNT",
                        help="Open a disposable Library instead of preview. Allows network checks.")
    args = parser.parse_args()
    if args.library_profiles is not None and args.library_profiles < 0:
        parser.error("Choose a nonnegative profile count.")
    if args.runs < 1 or args.idle_seconds < 0:
        parser.error("Choose at least one run and a nonnegative idle interval.")
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory() as root:
        env = {k: v for k, v in os.environ.items() if not k.startswith("THEBOYS_LAUNCHER_")}
        env["THEBOYS_LAUNCHER_ROOT_DIR"] = root
        if args.library_profiles is not None:
            seed_library(Path(root), args.library_profiles)
        runs = [measure(binary, env, args.idle_seconds, args.library_profiles) for _ in range(args.runs)]
    result = {"binary_bytes": binary.stat().st_size, "runs": runs, "idle_seconds": args.idle_seconds}
    if args.library_profiles is not None:
        result["library_profiles"] = args.library_profiles
    for metric in runs[0]:
        result["median_" + metric] = statistics.median(row[metric] for row in runs)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
