# Approved artist artwork

`source.png` is the original full artwork. `small-source.png` is the artist's
separate small artwork, not a programmatic redraw. Neither is recolored,
inverted, traced or simplified. Full artwork keeps its original canvas.
The small artwork is cropped to its alpha bounding box and centered in a
transparent square, then scaled. PNGs through 48px use the small artwork;
64px and larger use the full artwork. All resizing uses Pillow Lanczos.

Regenerate from the repository root with `python3 tools/generate-tbl-icons.py`.
Requires Python 3, Pillow and NumPy. The generator validates every PNG against
a direct resize of the correct artist source. It also creates contact sheets,
a multi-resolution Windows ICO, PNG-based macOS ICNS and Linux hicolor PNGs.
No scalable SVG is shipped because the approved artwork must not be retraced.

The titlebar embeds `tbl-32.png`. X11 embeds 16/32/64/128px icons; Wayland uses
`dev.dylan.TheBoysLauncher` and its desktop entry. The Windows build script
embeds `tbl.ico` as resource 1. macOS embeds the 512px Dock icon and bundles
`tbl.icns`. `tools/release-launcher.py` passes the platform icon to Velopack,
including the Windows Setup icon, and includes Linux desktop/hicolor assets.

Windows and macOS builds require their native toolchains; Linux validation
alone does not prove native installer rendering on those platforms.
