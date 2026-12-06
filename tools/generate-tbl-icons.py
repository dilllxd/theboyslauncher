#!/usr/bin/env python3
"""Render the hand-designed SVG grids. Needs Python 3 + librsvg + ImageMagick, no tracing."""
import pathlib, subprocess, struct, shutil, tempfile
ROOT = pathlib.Path(__file__).resolve().parents[1]
ART = ROOT / "crates/gpui-app/assets/logo"

def run(*args):
    subprocess.run(args, check=True)

def validate_b(rows):
    # Enclosed empty components are the two counters, not the right-side notch.
    width, height = len(rows[0]), len(rows)
    assert all(len(row) == width and row.startswith("11") for row in rows)
    unseen = {(x,y) for y,row in enumerate(rows) for x,bit in enumerate(row) if bit == "0"}
    holes = []
    while unseen:
        pending = [unseen.pop()]
        component = set(pending)
        while pending:
            x,y = pending.pop()
            for point in [(x-1,y),(x+1,y),(x,y-1),(x,y+1)]:
                if point in unseen:
                    unseen.remove(point)
                    component.add(point)
                    pending.append(point)
        if any(x in (0,width-1) or y in (0,height-1) for x,y in component):
            continue
        holes.append(component)
    assert len(holes) == 2
    for hole in holes:
        xs,ys = zip(*hole)
        assert max(xs)-min(xs) == max(ys)-min(ys) == 1
        assert len(hole) == 4
    assert rows[3][-1] == "0"  # The waist remains notched on the right.
    assert sum(row.count("1") for row in rows[:4]) < sum(row.count("1") for row in rows[4:])

def generate():
    # Each cell is drawn by hand. No fonts, raster contours, or embedded images.
    glyphs = [
        ["111111", "111111", "001100", "001100", "001100", "001100", "001100", "001100"],
        ["111110", "110011", "110011", "111110", "110011", "110011", "111111", "111110"],
        ["110000", "110000", "110000", "110000", "110000", "110000", "111111", "111111"],
    ]
    # B has two square 2x2 counters, a flat spine and a one-cell waist notch.
    # The lower bowl has an extra solid base row, so it is slightly larger.
    validate_b(glyphs[1])
    palette = ["#f5f5f4", "#e7e5e4", "#d6d3d1", "#c9c6c2", "#b8b5b1", "#a8a5a1", "#96938f"]
    cells = [(4 + (g*7+x)*2, 16+y*2, y, x, g)
             for g, glyph in enumerate(glyphs) for y, row in enumerate(glyph)
             for x, bit in enumerate(row) if bit == "1"]
    svg = ['<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" shape-rendering="crispEdges">',
           '<title>TheBoysLauncher stone block mark</title>',
           '<desc>Hand-designed pixel TBL, dark block outline and off-white stone shading. Transparent background.</desc>',
           '<g fill="#292929">']
    for x,y,*_ in cells:
        svg.append(f'<rect x="{x-1}" y="{y-1}" width="4" height="4"/>')
    svg += ['</g>', '<g>']
    for x,y,row,col,g in cells:
        shade = min(6, row//2 + (1 if (col+g*2+row)%5==0 else 0) + (1 if row>=6 else 0))
        svg.append(f'<rect x="{x}" y="{y}" width="2" height="2" fill="{palette[shade]}"/>')
    svg += ['</g>', '</svg>']
    (ART/"tbl.svg").write_text("\n".join(svg)+"\n")
    # Narrow counters are opened and the surface has fewer shades for tiny icons.
    small = [
        ["1111","0110","0110","0110","0110","0110","0110","0110"],
        ["11110","11001","11001","11110","11001","11001","11111","11110"],
        ["110","110","110","110","110","110","111","111"]
    ]
    validate_b(small[1])
    cells = [([1,6,12][g]+x, 4+y, y) for g,glyph in enumerate(small)
             for y,row in enumerate(glyph) for x,bit in enumerate(row) if bit=="1"]
    svg = ['<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" shape-rendering="crispEdges">',
           '<title>TheBoysLauncher small stone block mark</title>',
           '<desc>Optically simplified hand-designed TBL for 16 to 32 pixel sizes.</desc>',
           '<g fill="#292929">']
    # Half-cell outline leaves the one-cell counters open.
    for x,y,_ in cells:
        svg.append(f'<rect x="{x-.5:g}" y="{y-.5:g}" width="2" height="2"/>')
    svg += ['</g>']
    for x,y,row in cells:
        color = "#f5f5f4" if row<4 else "#b8b5b1"
        svg.append(f'<rect x="{x}" y="{y}" width="1" height="1" fill="{color}"/>')
    svg.append('</svg>')
    (ART/"tbl-small.svg").write_text("\n".join(svg)+"\n")
    sizes = [16,20,24,32,40,48,64,96,128,256,512,1024]
    for n in sizes:
        source = ART/("tbl-small.svg" if n<=32 else "tbl.svg")
        dest = ART/f"tbl-{n}.png"
        run("rsvg-convert","-w",str(n),"-h",str(n),"-o",str(dest),str(source))
        linux = ART/f"linux/hicolor/{n}x{n}/apps"
        linux.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(dest,linux/"dev.dylan.TheBoysLauncher.png")
    scalable = ART/"linux/hicolor/scalable/apps"
    scalable.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(ART/"tbl.svg", scalable/"dev.dylan.TheBoysLauncher.svg")
    run("convert",*[str(ART/f"tbl-{n}.png") for n in [16,24,32,48,64,128,256]],str(ART/"tbl.ico"))
    # Modern ICNS entries embed standard PNGs, no external icon encoder required.
    entries = []
    for tag,n in [(b"icp4",16),(b"icp5",32),(b"icp6",64),(b"ic07",128),
                  (b"ic08",256),(b"ic09",512),(b"ic10",1024),
                  (b"ic11",32),(b"ic12",64),(b"ic13",256),(b"ic14",512)]:
        data = (ART/f"tbl-{n}.png").read_bytes()
        entries.append(tag+struct.pack(">I",len(data)+8)+data)
    payload=b"".join(entries)
    (ART/"tbl.icns").write_bytes(b"icns"+struct.pack(">I",len(payload)+8)+payload)
    # Stable preview on Stone, plus a white swatch to show the transparent outline.
    with tempfile.TemporaryDirectory() as temp:
        temp=pathlib.Path(temp)
        run("convert","-size","1120x600","xc:#171717","-fill","#f5f5f4",
            "-font","DejaVu-Sans","-pointsize","24","-annotate","+40+50","TheBoysLauncher",
            "-fill","#b8b2ad","-pointsize","14","-annotate","+40+78","Stone block mark  /  hand-written vector grids",
            str(ART/"tbl-512.png"),"-geometry","+20+75","-composite",
            "-fill","#f5f5f4","-pointsize","16","-annotate","+580+135","Small mark at actual size",
            str(temp/"preview.png"))
        for i,n in enumerate([16,20,24,32,48,64]):
            x=580+i*78
            run("convert",str(temp/"preview.png"),str(ART/f"tbl-{n}.png"),
                "-geometry",f"+{x}+165","-composite","-fill","#b8b2ad","-font","DejaVu-Sans",
                "-pointsize","12","-annotate",f"+{x}+250",f"{n}px",str(temp/"preview.png"))
        run("convert",str(temp/"preview.png"),"-fill","#f5f5f4","-pointsize","16",
            "-annotate","+580+335","Transparent on a light surface",
            "-fill","#f5f5f4","-draw","roundrectangle 580,360 1060,540 12,12",
            str(ART/"tbl-256.png"),"-geometry","180x180+585+360","-composite",
            str(ART/"tbl-64.png"),"-geometry","+820+415","-composite",
            str(ART/"preview.png"))

if __name__ == "__main__":
    ART.mkdir(parents=True,exist_ok=True)
    generate()
