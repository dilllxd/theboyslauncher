#!/usr/bin/env python3
"""Build/package locally by default. Publication requires --publish and GH_TOKEN."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
import platform
import plistlib
import re
import shutil
import subprocess
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPO = "dilllxd/theboyslauncher"
VPK = "1.2.161"

def run(*args):
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True)

def prepare_packages(channel, url, out, install_vpk):
    if install_vpk:
        # CI runners are disposable. Keep credentials out of the tool installer.
        env = os.environ.copy()
        for key in ("THEBOYS_CURSEFORGE_API_KEY", "GH_TOKEN", "GITHUB_TOKEN"):
            env.pop(key, None)
        subprocess.run(["dotnet", "tool", "install", "--global", "vpk", "--version", VPK],
                       check=True, env=env)
    # Only this channel/platform's previous full package is fetched, for delta generation.
    # A missing feed is the first release. Other errors fail rather than silently disabling deltas.
    request = urllib.request.Request(f"{url}/releases.{channel}.json", headers={"User-Agent": "TheBoysLauncher-release"})
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            json.load(response)
    except urllib.error.HTTPError as error:
        error.close()
        if error.code != 404:
            raise
        print("No previous feed yet. This platform's first release will be full-only.")
    else:
        run("vpk", "download", "http", "--url", url, "--channel", channel, "--outputDir", out)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", help="SemVer, e.g. 0.2.0 or 0.3.0-dev.1")
    parser.add_argument("--channel", choices=["stable", "dev"], default="stable")
    parser.add_argument("--install-vpk", action="store_true",
                        help="Install the pinned Velopack CLI globally on a fresh CI runner")
    parser.add_argument("--publish", action="store_true", help="Upload to the public GitHub channel")
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", args.version):
        parser.error("Use a three-part SemVer with an optional prerelease suffix.")
    if args.channel == "stable" and "-" in args.version:
        parser.error("Stable releases must not have a prerelease suffix.")
    os_name = {"Windows": "win", "Darwin": "osx", "Linux": "linux"}[platform.system()]
    arch = "arm64" if platform.machine().lower() in ("arm64", "aarch64") else "x64"
    channel = f"{args.channel}-{os_name}-{arch}"
    tag = f"launcher-{args.channel}"
    url = f"https://github.com/{REPO}/releases/download/{tag}"
    out = ROOT / "dist" / "velopack" / channel
    stage = ROOT / "dist" / "stage" / channel
    out.mkdir(parents=True, exist_ok=True)
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    os.environ["TBL_RELEASE_VERSION"] = args.version
    # Compilation and retrieval of the previous package are independent.
    with ThreadPoolExecutor(max_workers=1) as worker:
        previous = worker.submit(prepare_packages, channel, url, out, args.install_vpk)
        # Parallelize only our slowest crates on Dev. Preserve dependency
        # fingerprints, ThinLTO, panic behavior and the stable build command.
        overrides = []
        if args.channel == "dev":
            for crate in ("theboyslauncher-gpui", "launcher-update", "launcher-core"):
                overrides.extend(["--config", f"profile.gpui-release.package.{crate}.codegen-units=8"])
            # Cargo package overrides otherwise reset the binary to strip=debuginfo.
            overrides.extend(["--config", 'profile.gpui-release.package.theboyslauncher-gpui.strip="symbols"'])
        run("cargo", "build", "--locked", "--profile", "gpui-release", "-p", "theboyslauncher-gpui",
            *overrides)
        previous.result()
    exe = "tbl-desktop.exe" if os_name == "win" else "tbl-desktop"
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    binary = target / "gpui-release" / exe
    if os_name == "win":
        run("python", ROOT / "tools/verify-windows-resources.py", binary)
    if os_name == "osx":
        app = stage / "TheBoysLauncher.app"
        (app / "Contents/MacOS").mkdir(parents=True)
        (app / "Contents/Resources").mkdir()
        shutil.copy2(ROOT / "crates/gpui-app/assets/logo/tbl.icns", app / "Contents/Resources/tbl.icns")
        shutil.copy2(binary, app / "Contents/MacOS" / exe)
        with (app / "Contents/Info.plist").open("wb") as f:
            plistlib.dump({"CFBundleExecutable": exe, "CFBundleIdentifier": "dev.dylanh.theboyslauncher",
                          "CFBundleIconFile": "tbl.icns",
                          "CFBundleName": "TheBoysLauncher", "CFBundlePackageType": "APPL",
                          "CFBundleShortVersionString": args.version.split("-")[0],
                          "CFBundleVersion": args.version, "NSHighResolutionCapable": True}, f)
        stage = app
    else:
        shutil.copy2(binary, stage / exe)
        if os_name == "linux":
            branding = ROOT / "crates/gpui-app/assets/logo/linux"
            shutil.copytree(branding / "hicolor", stage / "share/icons/hicolor", dirs_exist_ok=True)
            applications = stage / "share/applications"
            applications.mkdir(parents=True, exist_ok=True)
            shutil.copy2(branding / "dev.dylan.TheBoysLauncher.desktop", applications)
    icon = ROOT / "crates/gpui-app/assets/logo" / {"win": "tbl.ico", "linux": "tbl-256.png", "osx": "tbl.icns"}[os_name]
    run("vpk", "pack", "--packId", "TheBoysLauncher", "--packTitle", "TheBoysLauncher",
        "--packVersion", args.version, "--packDir", stage, "--mainExe", exe,
        "--runtime", f"{os_name}-{arch}", "--channel", channel, "--outputDir", out,
        "--delta", "BestSpeed", "--icon", icon)
    if os_name == "win":
        shutil.copy2(ROOT / "tools/Upgrade-Legacy.ps1", out / "Upgrade-Legacy.ps1")
    # A macOS user installs this zip into ~/Applications instead of a system-wide pkg.
    # Velopack's update package still contains the .app and UpdateMac.
    if os_name == "osx":
        apps = list(out.rglob("*.app"))
        if apps:
            run("ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", apps[0],
                out / f"TheBoysLauncher-{channel}.zip")
    if args.publish:
        if not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN"):
            parser.error("--publish needs GH_TOKEN or GITHUB_TOKEN; never put tokens in the script.")
        env_token = os.environ.get("GH_TOKEN") or os.environ["GITHUB_TOKEN"]
        # vpk consumes this environment variable, keeping tokens out of process arguments.
        os.environ["VPK_TOKEN"] = env_token
        command = ["vpk", "upload", "github", "--repoUrl", f"https://github.com/{REPO}",
                   "--channel", channel, "--outputDir", str(out), "--tag", tag,
                   "--releaseName", f"Launcher {args.channel}", "--publish", "--merge"]
        if args.channel == "dev":
            command.append("--pre")
        run(*command)
    print(f"Packages are in {out}. Nothing uploaded." if not args.publish else f"Uploaded {channel} to {tag}.")

if __name__ == "__main__":
    main()
