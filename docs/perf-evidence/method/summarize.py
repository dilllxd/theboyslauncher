#!/usr/bin/env python3
import csv,json,statistics,sys
from pathlib import Path
root=Path(sys.argv[1]);out=Path(sys.argv[2]);out.mkdir(exist_ok=True,parents=True)
b=json.loads((root/'baseline-stone/metrics.json').read_text());a=json.loads((root/'final/metrics.json').read_text())
bp=json.loads((root/'baseline-stone/particles.json').read_text());ap=json.loads((root/'final/particles.json').read_text())
assert len(b['runs'])==len(a['runs'])==10
assert len(bp['runs'])==len(ap['runs'])==5
rows=[]
def add(metric,before,after,unit,notes=''):
 rows.append([metric,before,after,unit,notes])
def startup(d,mode):return statistics.median(x['first_frame_ms'] for x in d['runs'] if x['mode']==mode)
def measure(d,phase,key,mode='warm'):
 rr=[x for x in d['runs'] if 'mode' not in x or x['mode']==mode]
 return statistics.median(x[phase][key] for x in rr)
add('Executable bytes',b['binary_bytes'],a['binary_bytes'],'bytes','Final Stone baseline; same features and assets')
for mode in ['shader-cache-cold','warm']:add(mode+' first frame',startup(b,mode),startup(a,mode),'ms','Median5; GPUI callback, not external presentation')
for phase in ['idle','scroll','recovered_idle']:
 add(phase+' process RAM',round(measure(b,phase,'rss_kib')/1024,2),round(measure(a,phase,'rss_kib')/1024,2),'MiB','Median5 warm runs; includes lavapipe software Vulkan')
 add(phase+' process CPU',round(measure(b,phase,'cpu_percent'),2),round(measure(a,phase,'cpu_percent'),2),'% of one core','Median5 warm runs; can exceed100 with software rendering')
for phase in ['idle','hover','burst','recovered_idle']:
 add('Play '+phase+' process RAM',round(measure(bp,phase,'rss_kib')/1024,2),round(measure(ap,phase,'rss_kib')/1024,2),'MiB','Median5 fresh Home processes; season off, snow Play effect')
 add('Play '+phase+' process CPU',round(measure(bp,phase,'cpu_percent'),2),round(measure(ap,phase,'cpu_percent'),2),'% of one core','Hover5s; burst10 clicks over5s; preview never launches game')
add('Normal Linux dependency packages',540,540,'unique package/version','cargo tree -e normal --no-dedupe --prefix none --format {p}, sort -u; includes root')
add('Full clean build median','not measured','not measured','seconds','Initial transfer failures, interrupted attempts and shared caches are not clean builds')
with (out/'GPUI_PERFORMANCE.csv').open('w') as f:
 w=csv.writer(f);w.writerow(['Metric','Before','After','Unit','Method or limitation']);w.writerows(rows)
print('Executable reduction',b['binary_bytes']-a['binary_bytes'],'bytes',round((b['binary_bytes']-a['binary_bytes'])/b['binary_bytes']*100,2),'percent')
for row in rows:print(' | '.join(map(str,row)))
