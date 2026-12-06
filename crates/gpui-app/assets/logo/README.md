# TBL temporary mark

The corrected reference is the pixel/block TBL, not a pickaxe. These marks are
hand-designed glyph grids with transparent backgrounds, off-white/stone shading
and dark outlines. No raster tracing, fonts, filters or embedded bitmaps.

Sources are `tbl.svg` (48-unit grid, two-unit letter cells) and
`tbl-small.svg` (optically simplified 16-unit grid). Both contain only vector
rectangles and use crisp edges. PNG sizes through 32 use the simplified mark;
larger sizes use the full mark. The short vertical stroke of the small L is
thickened for legibility. The wide letter composition follows the reference.

Regenerate from the hand-authored grids with
`python3 tools/generate-tbl-icons.py` from the repo root. Requires Python 3,
librsvg's `rsvg-convert` and ImageMagick. No image tracing is involved.
This regenerates SVGs, 16/20/24/32/40/48/64/96/128/256/512/1024 PNGs,
the multi-size Windows ICO, modern PNG-based ICNS, Linux hicolor tree and preview.

The GPUI titlebar embeds the small 32px PNG. Linux X11 gets a native
`_NET_WM_ICON` property; Wayland uses the app ID and desktop entry.
The Windows build script embeds ICO resource 1, which GPUI loads into its
window class. macOS sets the running application's Dock icon as well as
providing the bundle icon. Linux was runtime-tested; Windows/macOS need native
build verification.

For Linux packaging, put the hicolor directory under `share/icons` and the
desktop file under `share/applications`. Ensure `tbl-desktop` is on PATH or
replace Exec with the installed executable's absolute path. The desktop file
name, Icon, StartupWMClass and GPUI app_id intentionally agree.

For a manual macOS bundle, use Info.plist as a template (set release versions),
put tbl-desktop in Contents/MacOS and tbl.icns in Contents/Resources.

## Velopack icon configuration

These are packaging notes, not an implemented updater or published installer.
From the repository root, use the appropriate icon when packaging:

Windows, after staging tbl-desktop.exe and its runtime dependencies in publish:
```sh
vpk pack --packId dev.dylan.TheBoysLauncher --packVersion 0.1.0 --packTitle TheBoysLauncher --packDir publish --mainExe tbl-desktop.exe --icon crates/gpui-app/assets/logo/tbl.ico
```

macOS, stage the compiled binary and dependencies in publish, then either bundle
or pack with the ICNS icon (not ICO). The app identifier stays stable:
```sh
vpk bundle --packId dev.dylan.TheBoysLauncher --packVersion 0.1.0 --packTitle TheBoysLauncher --packDir publish --mainExe tbl-desktop --bundleId dev.dylan.TheBoysLauncher --icon crates/gpui-app/assets/logo/tbl.icns
```

The Windows application executable embeds its own icon separately from
Velopack's installer/Update.exe icon. A Windows build requires Windows SDK
rc.exe or a configured MinGW windres toolchain. Do not reuse an already shipped
packId with a different identity, or change an existing release's packId just
for this mark.

Sources checked 2026-12-06:
https://docs.velopack.io/packaging/overview
https://docs.velopack.io/packaging/operating-systems/macos
https://docs.velopack.io/packaging/installer
