#!/usr/bin/env python3
"""Compile the selected native test targets together, then run each target once."""
import argparse
import json
import os
import subprocess
import sys


def plan(full, windows):
    packages = ["launcher-update"]
    if windows or full:
        packages.append("launcher-core")
    if full:
        packages.append("theboyslauncher-gpui")
    command = ["cargo", "test", "--locked", "--profile", "gpui-release",
               "--no-run", "--message-format=json", "--lib", "--bins"]
    for package in packages:
        command.extend(["-p", package])
    filters = {}
    if "launcher-core" in packages:
        filters["launcher_core"] = (["windows_job"] if windows else []) + (
            ["imports::", "year_versions"] if full else [])
    filters["launcher_update"] = []
    if full:
        filters["tbl-desktop"] = []
    return command, filters


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--full", action="store_true")
    args = parser.parse_args()
    command, filters = plan(args.full, sys.platform == "win32")
    # One Cargo graph prevents per-package feature unification from rebuilding
    # shared dependencies between the core, updater and desktop test targets.
    result = subprocess.run(command, stdout=subprocess.PIPE, text=True, check=True)
    executables = {}
    for line in result.stdout.splitlines():
        try:
            message = json.loads(line)
        except ValueError:
            print(line)
            continue
        if message.get("reason") == "compiler-message":
            rendered = message.get("message", {}).get("rendered")
            if rendered:
                print(rendered, file=sys.stderr, end="")
        if message.get("reason") == "compiler-artifact" and message.get("profile", {}).get("test"):
            name = message["target"]["name"]
            if name in filters and message.get("executable"):
                executables[name] = message["executable"]
    for name, target_filters in filters.items():
        if name not in executables:
            raise RuntimeError(f"Cargo did not produce expected test target {name}")
        subprocess.run([executables[name], *target_filters, "--test-threads=1"], check=True,
                       env=os.environ.copy())


if __name__ == "__main__":
    main()
