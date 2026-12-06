import os, subprocess, selectors, time, json, statistics, signal
from pathlib import Path
binary=Path.home()/'theboyslauncher-gpui/target/gpui-release/tbl-desktop'
env=dict(os.environ,DISPLAY=':88',XDG_RUNTIME_DIR='/tmp/tbl-gpui-runtime',VK_ICD_FILENAMES='/usr/share/vulkan/icd.d/lvp_icd.json')
if subprocess.run(['pgrep','-x','tbl-desktop'],stdout=subprocess.DEVNULL).returncode == 0:
    raise RuntimeError('Close any existing desktop launcher before measuring')
runs=[]
for i in range(5):
    started=time.perf_counter()
    p=subprocess.Popen(['dbus-run-session','--',str(binary),'--preview','--startup-report'],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,start_new_session=True)
    sel=selectors.DefaultSelector();sel.register(p.stderr,selectors.EVENT_READ)
    marker=None;deadline=time.monotonic()+15
    while time.monotonic()<deadline:
        if not sel.select(max(0,deadline-time.monotonic())):break
        line=p.stderr.readline()
        if not line:break
        if 'TBL_FIRST_FRAME_MS=' in line:
            marker=float(line.split('=')[1]);break
    if marker is None:
        os.killpg(p.pid,signal.SIGTERM)
        raise RuntimeError('No first-frame marker')
    pid=int(subprocess.check_output(['pgrep','-n','-x','tbl-desktop'],text=True))
    def sample():
        fields=Path(f'/proc/{pid}/stat').read_text().split()
        status=Path(f'/proc/{pid}/status').read_text().splitlines()
        rss=int(next(s.split()[1] for s in status if s.startswith('VmRSS:')))
        return int(fields[13])+int(fields[14]),rss
    # A fixed five-second idle sampling interval, not a process completion poll.
    selectors.DefaultSelector().select(2)
    a=sample();t0=time.monotonic()
    selectors.DefaultSelector().select(5)
    b=sample();dt=time.monotonic()-t0
    cpu=(b[0]-a[0])/os.sysconf('SC_CLK_TCK')/dt*100
    runs.append(dict(run=i+1,first_frame_ms=marker,idle_rss_kib=b[1],idle_cpu_percent=round(cpu,3)))
    os.killpg(p.pid,signal.SIGTERM);p.wait(timeout=5)
def dependencies(package):
    tree=subprocess.check_output(['cargo','tree','-p',package,'--target','x86_64-unknown-linux-gnu','--edges','normal','--prefix','none'],cwd=Path.home()/'theboyslauncher-gpui',text=True)
    return len(set(tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()))
result=dict(binary_bytes=binary.stat().st_size,runs=runs,median_first_frame_ms=statistics.median(x['first_frame_ms'] for x in runs),median_idle_rss_kib=statistics.median(x['idle_rss_kib'] for x in runs),median_idle_cpu_percent=statistics.median(x['idle_cpu_percent'] for x in runs),gpui_linux_normal_dependencies=dependencies('theboyslauncher-gpui'),tui_linux_normal_dependencies=dependencies('theboyslauncher-tui'),environment='Xvfb 1600x1000 + Openbox, 1280x800 window, Mesa 25.2.8 lavapipe software Vulkan. Startup includes first subsequent GPUI frame callback; five sequential warm launches, caches retained. Idle sampling starts two seconds after first-frame callback, after the GPUI one-second post-input presentation window. CPU excludes compositor/Xvfb. No sign-in or network work in preview.')
Path.home().joinpath('tbl-gpui/metrics.json').write_text(json.dumps(result,indent=2)+'\n')
print(json.dumps(result,indent=2))
