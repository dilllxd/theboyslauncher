#!/usr/bin/env python3
"""Scale the exact approved source pixels. No tracing, recoloring or redraws."""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont
import struct, shutil, json
ROOT=Path(__file__).resolve().parents[1]
ART=ROOT/'crates/gpui-app/assets/logo'; BASE=ART; PRE=ART
SIZES=[16,20,24,32,40,48,64,96,128,256,512,1024]
def generate():
    ART.mkdir(exist_ok=True); PRE.mkdir(exist_ok=True)
    source=Image.open(BASE/'source.png').convert('RGBA')
    small=Image.open(BASE/'small-source.png').convert('RGBA')
    small=small.crop(small.getchannel('A').getbbox())
    side=max(small.size)
    square=Image.new('RGBA',(side,side))
    square.paste(small,((side-small.width)//2,(side-small.height)//2))
    for n in SIZES:
        master=square if n<=48 else source
        im=master if master.size==(n,n) else master.resize((n,n),Image.Resampling.LANCZOS)
        im.save(ART/f'tbl-{n}.png')
        folder=ART/f'linux/hicolor/{n}x{n}/apps';folder.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(ART/f'tbl-{n}.png',folder/'dev.dylan.TheBoysLauncher.png')
    entries=[(n,(ART/f'tbl-{n}.png').read_bytes()) for n in SIZES if n<=256]
    offset=6+16*len(entries);directory=b'';payload=b''
    for n,data in entries:
        directory+=struct.pack('<BBBBHHII',n if n<256 else 0,n if n<256 else 0,0,0,1,32,len(data),offset);payload+=data;offset+=len(data)
    (ART/'tbl.ico').write_bytes(struct.pack('<HHH',0,1,len(entries))+directory+payload)
    payload=b''
    for tag,n in [(b'icp4',16),(b'icp5',32),(b'icp6',64),(b'ic07',128),(b'ic08',256),(b'ic09',512),(b'ic10',1024),(b'ic11',32),(b'ic12',64),(b'ic13',256),(b'ic14',512)]:
        data=(ART/f'tbl-{n}.png').read_bytes();payload+=tag+struct.pack('>I',len(data)+8)+data
    (ART/'tbl.icns').write_bytes(b'icns'+struct.pack('>I',len(payload)+8)+payload)
    font=ImageFont.truetype('/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf',20)
    out=Image.new('RGB',(2400,3160));d=ImageDraw.Draw(out)
    for row,bg in enumerate(['#171717','#f4f4f4']):
        y=row*1580;fg='#ededed' if row==0 else '#171717';d.rectangle((0,y,2400,y+1580),fill=bg)
        d.text((35,y+20),'Artist sources, scaled only. Small artwork through 48px.',font=font,fill=fg)
        x=35
        for n in SIZES[:-2]:
            im=Image.open(ART/f'tbl-{n}.png');out.paste(im,(x,y+95),im);d.text((x,y+365),str(n)+'px',font=font,fill=fg);x+=n+40
        for n,x in [(512,35),(1024,700)]:
            im=Image.open(ART/f'tbl-{n}.png');out.paste(im,(x,y+470),im);d.text((x,y+1510),str(n)+'px',font=font,fill=fg)
    out.save(PRE/'contact-sheet.png')
    out=Image.new('RGB',(960,360));d=ImageDraw.Draw(out)
    for row,bg in enumerate(['#171717','#f4f4f4']):
        y=row*180;fg='#ededed' if row==0 else '#171717';d.rectangle((0,y,960,y+180),fill=bg)
        d.text((24,y+12),'Artist small source through 48px, actual sizes',font=font,fill=fg)
        for i,n in enumerate([16,20,24,32,40,48,64]):
            x=30+i*130;im=Image.open(ART/f'tbl-{n}.png');out.paste(im,(x,y+60),im);d.text((x,y+140),str(n)+'px',font=font,fill=fg)
    out.save(PRE/'taskbar-preview.png');out.resize((1920,720),Image.Resampling.NEAREST).save(PRE/'taskbar-preview-2x.png')
    # Validate pixel identity against a direct source resize at every size.
    import numpy as np
    for n in SIZES:
        actual=np.array(Image.open(ART/f'tbl-{n}.png'))
        master=square if n<=48 else source
        expected=np.array(master if master.size==(n,n) else master.resize((n,n),Image.Resampling.LANCZOS))
        assert np.array_equal(actual,expected)
    (PRE/'validation.json').write_text(json.dumps({'source':'source.png','small_source':'small-source.png, alpha bbox cropped and square padded through 48px','method':'Pillow LANCZOS, no shape or color edits','exact_resize_match':SIZES},indent=2))
if __name__=='__main__':generate()
