#!/usr/bin/env python3
import argparse,json,os,re,selectors,signal,statistics,subprocess,time
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('binary',type=Path);p.add_argument('output',type=Path);p.add_argument('--runs',type=int,default=5);a=p.parse_args()
env=os.environ.copy();env.update(DISPLAY=os.environ.get('TBL_PERF_DISPLAY', ':94'),XDG_RUNTIME_DIR='/tmp/tbl-perf-runtime',VK_ICD_FILENAMES='/usr/share/vulkan/icd.d/lvp_icd.json');env.pop('WAYLAND_DISPLAY',None)
hz=os.sysconf('SC_CLK_TCK')
def interval(seconds):
    selectors.DefaultSelector().select(seconds)
def sample(pid):
    s=Path(f'/proc/{pid}/stat').read_text().split();status=Path(f'/proc/{pid}/status').read_text().splitlines()
    return int(s[13])+int(s[14]),int(next(l.split()[1] for l in status if l.startswith('VmRSS:')))
def measure(pid,seconds=5,burst=None):
    before=sample(pid);start=time.monotonic();rss=[before[1]]
    if burst:
        for n in range(10):
            subprocess.run(['xdotool','mousemove',str(burst[0]),str(burst[1]),'click','1'],env=env,check=True)
            rss.append(sample(pid)[1]);interval(max(0,start+(n+1)*seconds/10-time.monotonic()))
    else:interval(seconds)
    after=sample(pid);rss.append(after[1]);return dict(cpu_percent=(after[0]-before[0])/hz/(time.monotonic()-start)*100,rss_kib=statistics.median(rss),peak_rss_kib=max(rss))
def command(*xs):subprocess.run(['xdotool',*map(str,xs)],env=env,check=True,stdout=subprocess.DEVNULL)
def locate_play(png):
    w,h=map(int,subprocess.check_output(['identify','-format','%w %h',str(png)]).split());raw=subprocess.check_output(['convert',str(png),'-depth','8','rgb:-']);rows=[]
    for y in range(100,h-80):
        runs=[];start=None
        for x in range(250,w-15):
            offset=(y*w+x)*3;match=tuple(raw[offset:offset+3]) in [(166,166,187),(177,177,195),(181,181,198)]
            if match and start is None:start=x
            elif not match and start is not None:
                if x-start>=45:runs.append((start,x-1))
                start=None
        rows.extend((y,x0,x1) for x0,x1 in runs)
    # A Play background is an uninterrupted compact rectangle, unlike the art.
    for y,x0,x1 in rows:
        adjacent=[r for r in rows if abs(r[1]-x0)<=1 and abs(r[2]-x1)<=1 and y<=r[0]<=y+40]
        if len(adjacent)>=10 and 45<=x1-x0<=130:
            return ((x0+x1)//2,y+20)
    raise RuntimeError('Could not identify compact WinterPack Play rectangle in '+str(png))
results=[]
for i in range(a.runs):
    command('mousemove',15,15)
    app=subprocess.Popen([str(a.binary),'--preview','--preview-no-season','--preview-effect','snow','--page','home','--startup-report'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
    try:
        sel=selectors.DefaultSelector();sel.register(app.stderr,selectors.EVENT_READ);deadline=time.monotonic()+30;frame=None
        while time.monotonic()<deadline:
            if not sel.select(max(0,deadline-time.monotonic())):break
            line=app.stderr.readline()
            if not line:break
            match=re.search(r'FIRST_FRAME_MS=(\d+)',line)
            if match:frame=int(match.group(1));break
        sel.close()
        if frame is None:raise RuntimeError('Missing first-frame marker')
        interval(2);png=a.output.parent/f'particle-locate-{i}.png';subprocess.run(['import','-window','root',str(png)],env=env,check=True)
        xy=locate_play(png);idle=measure(app.pid);command('mousemove',*xy);interval(.3);hover=measure(app.pid)
        command('mousemove',15,15);interval(1);burst=measure(app.pid,burst=xy);command('mousemove',15,15);interval(2);recovered=measure(app.pid,2)
        row=dict(run=i+1,button_xy=xy,first_frame_ms=frame,idle=idle,hover=hover,burst=burst,recovered_idle=recovered);results.append(row);print(json.dumps(row),flush=True)
        a.output.write_text(json.dumps(dict(binary=str(a.binary),runs=results,method='5 fresh preview Home processes, no season, forced snow effect on Play. Locate button by screenshot background rectangle. Idle5s, hover5s, ten press bursts at500ms intervals over5s, recovered idle2s after2s settling. /proc process CPU and RSS, Xvfb1280x800/lavapipe. Preview fixture intercepts Play without launching Minecraft or downloads.'),indent=2)+'\n')
    finally:
        os.killpg(app.pid,signal.SIGTERM);app.wait(timeout=5)
for k in ['idle','hover','burst','recovered_idle']:
    print(k,{m:statistics.median(x[k][m] for x in results) for m in results[0][k]},flush=True)
