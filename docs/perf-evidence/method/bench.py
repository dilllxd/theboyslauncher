#!/usr/bin/env python3
"""Isolated process benchmarks, no global cache dropping or unrelated process control."""
import argparse, json, os, re, selectors, signal, statistics, subprocess, time
from pathlib import Path
p = argparse.ArgumentParser()
p.add_argument("binary", type=Path)
p.add_argument("output", type=Path)
p.add_argument("--runs", type=int, default=5)
args = p.parse_args()
env = os.environ.copy()
env.update(DISPLAY=os.environ.get("TBL_PERF_DISPLAY", ":94"), XDG_RUNTIME_DIR="/tmp/tbl-perf-runtime", VK_ICD_FILENAMES="/usr/share/vulkan/icd.d/lvp_icd.json")
env.pop("WAYLAND_DISPLAY", None)
hz = os.sysconf("SC_CLK_TCK")
def sample(pid):
    stat = Path(f"/proc/{pid}/stat").read_text().split()
    status = Path(f"/proc/{pid}/status").read_text().splitlines()
    rss = int(next(s.split()[1] for s in status if s.startswith("VmRSS:")))
    return int(stat[13]) + int(stat[14]), rss
def wait_interval(seconds):
    # A fixed measurement interval, not a background job/status poll.
    selectors.DefaultSelector().select(seconds)
def interval(pid, seconds=5, scrolling=False):
    a = sample(pid); started = time.monotonic(); rss = [a[1]]
    if scrolling:
        for n in range(50):
            subprocess.run(["xdotool", "mousemove", "1050", "540", "click", "--repeat", "2", "--delay", "0", "5" if n % 20 < 10 else "4"], env=env, stdout=subprocess.DEVNULL, check=True)
            rss.append(sample(pid)[1])
            wait_interval(max(0, started+(n+1)*seconds/50-time.monotonic()))
    else:
        wait_interval(seconds)
    b = sample(pid); rss.append(b[1]); elapsed = time.monotonic() - started
    return dict(cpu_percent=(b[0]-a[0])/hz/elapsed*100, rss_kib=statistics.median(rss), peak_rss_kib=max(rss))
runs = []
for mode in ("shader-cache-cold", "warm"):
    for i in range(args.runs):
        cache = args.output.parent / ("cache-warm" if mode == "warm" else f"cache-cold-{i}")
        cache.mkdir(parents=True, exist_ok=True)
        runenv = env | {"MESA_SHADER_CACHE_DIR": str(cache)}
        if mode != "warm":
            fd = os.open(args.binary, os.O_RDONLY)
            os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED); os.close(fd)
        app = subprocess.Popen([str(args.binary), "--preview", "--preview-no-season", "--page", "pack-detail", "--startup-report"], env=runenv, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, start_new_session=True)
        sel = selectors.DefaultSelector(); sel.register(app.stderr, selectors.EVENT_READ)
        marker = None; deadline = time.monotonic()+30; lines = []
        while time.monotonic() < deadline:
            if not sel.select(max(0, deadline-time.monotonic())): break
            line = app.stderr.readline()
            if not line: break
            lines.append(line.rstrip())
            match = re.search(r"(?:TBL_)?FIRST_FRAME_MS=(\d+(?:\.\d+)?)", line)
            if match:
                marker = float(match.group(1)); break
        sel.close()
        try:
            if marker is None: raise RuntimeError(f"No frame marker, {lines}")
            wait_interval(2)
            idle = interval(app.pid)
            scroll = interval(app.pid, scrolling=True)
            wait_interval(2)
            recovered = interval(app.pid, 2)
            row = dict(mode=mode, run=i+1, first_frame_ms=marker, idle=idle, scroll=scroll, recovered_idle=recovered)
            runs.append(row); print(json.dumps(row), flush=True)
        finally:
            os.killpg(app.pid, signal.SIGTERM); app.wait(timeout=5)
        result = dict(binary=str(args.binary), binary_bytes=args.binary.stat().st_size, runs=runs,
            method="Fresh processes, five shader-cache-cold and five warm launches. Executable DONTNEED is advisory, no OS/global cache drop. 1280x800 native GPUI, isolated Xvfb selected by TBL_PERF_DISPLAY, Openbox, lavapipe software Vulkan; preview pack-detail, seasonal snowfall off, no network. First-frame marker is GPUI next-frame callback, not external presentation latency. Idle measured 5s after 2s settling. Scrolling 5s scripted wheel events, CPU excludes Xvfb/compositor/xdotool. Recovered idle after 2s settling. Cold shader dirs separate per run, warm directory reused. Other agents may build concurrently.")
        args.output.write_text(json.dumps(result, indent=2)+"\n")
for mode in ("shader-cache-cold", "warm"):
    rr = [r for r in runs if r["mode"] == mode]
    print(mode, "median frame", statistics.median(r["first_frame_ms"] for r in rr), "median idle", statistics.median(r["idle"]["rss_kib"] for r in rr), "median CPU", statistics.median(r["idle"]["cpu_percent"] for r in rr), "scroll CPU", statistics.median(r["scroll"]["cpu_percent"] for r in rr), flush=True)
