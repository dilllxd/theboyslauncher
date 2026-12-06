#!/usr/bin/env python3
"""Render tbl --snapshot JSON frames, not hand-drawn mockups. Requires Pillow."""
import json
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

root = Path(sys.argv[1] if len(sys.argv) > 1 else Path.home() / "tbl-tui")
font_dir = Path("/usr/share/fonts/truetype/dejavu")
normal = ImageFont.truetype(str(font_dir / "DejaVuSansMono.ttf"), 16)
bold = ImageFont.truetype(str(font_dir / "DejaVuSansMono-Bold.ttf"), 16)
for source in sorted(root.glob("*.json")):
    frame = json.loads(source.read_text())
    if not isinstance(frame, dict) or not {"width", "height", "cells"}.issubset(frame):
        continue
    width, height = frame["width"], frame["height"]
    image = Image.new("RGB", (width * 10 + 32, height * 22 + 32), (14, 18, 20))
    draw = ImageDraw.Draw(image)
    for i, cell in enumerate(frame["cells"]):
        x, y = 16 + (i % width) * 10, 16 + (i // width) * 22
        draw.rectangle((x, y, x + 9, y + 21), fill=tuple(cell["bg"]))
        draw.text((x, y + 1), cell["text"], font=bold if cell["bold"] else normal, fill=tuple(cell["fg"]))
    target = source.with_suffix(".png")
    image.save(target)
    print(target)
