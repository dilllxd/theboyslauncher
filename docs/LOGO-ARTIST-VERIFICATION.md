# Artist logo integration

Approved mapping: the exact original `assets/logo/source.png` at 64px and
larger; the artist's `small-source.png` at 16/20/24/32/40/48px. Only the small
source is cropped to its alpha bbox and centered on a transparent square.
Both sources use Lanczos downsampling. No inversion, tracing, redraw or
programmatic simplification is used.

Replaced all embedded exports, Windows ICO, macOS ICNS and Linux hicolor PNGs.
Removed the old pixel-logo SVGs to prevent fallback to stale branding.
Existing native window/titlebar and Windows resource-1/Setup icon references
now consume these exports. Linux packaging also includes the desktop entry
and hicolor tree. The macOS bundle icon and runtime Dock icon use the same
approved exports.

## Verification

- Linux GPUI build passed (`cargo build --locked --offline -p theboyslauncher-gpui --bin tbl-desktop`).
- GPUI tests: 98 passed, 3 explicitly ignored, 0 failed.
- Python offline/source/container/packaging tests: 17 passed.
- Exact source-resize byte comparisons passed for every PNG, Linux copy,
  all 10 ICO entries and all 11 ICNS entries.
- Runtime X11 `_NET_WM_ICON` exactly matched exported ARGB pixels at
  16, 32, 64 and 128px.
- Real Xvfb/Openbox app capture at 1920x1080 and titlebar crop captured.
- `git diff --check` passed.

Screenshots on the default sandbox:
`/home/kit/tbl-logo-v2/previews/titlebar-1920.png`
`/home/kit/tbl-logo-v2/previews/titlebar-crop-1920.png`
`/home/kit/tbl-logo-v2/previews/contact-sheet.png`
`/home/kit/tbl-logo-v2/previews/taskbar-preview.png`

Build host is `fireboy-build`. Full logs, executable SHA256 and runtime
property proof are in `/home/kit/tbl-release/logo-v2/`. Copies of build/test
logs are in `/home/kit/tbl-logo-v2/verification/` on the default sandbox.
Built binary SHA256:
`82518e2d5992fbf883ff0d32e5c1c8d665a14bd645feee8e84e33e4013f315fd`.

Existing unused-code warnings and a dependency future-incompatibility warning
remain. Windows/macOS native builds and actual installer execution were not
performed; their icon paths and packaging commands were checked offline.
No installer generated, no pushes, no publication.
