Desktop verification, Stone round

Source is on the local gpui-v2 branch. Builds and headless checks ran on Linux x86_64 in fireboy-build because the original sandbox is disk constrained. Nothing was pushed.

Current checks

The current desktop debug build passes. All-target desktop clippy passes with --no-deps and warnings denied. Desktop tests report 26 passed and 2 ignored. One ignored test downloads and executes a real Minecraft client and remains unrun. The other is the opt-in live packwiz metadata test, which was explicitly run separately and passed against https://modpacks.dylan.lol/winterpack-modpack/pack.toml. It resolved Minecraft 1.20.1, Forge 47.4.0, and a 581-file native download plan. This verifies live metadata/provider resolution, not a full game install or launch.

The new launcher-core optional-inventory fixture test passes. It verifies that the new inventory API includes initially disabled optional client mods, excludes server-only mods, and preserves the older API's default filtering. Desktop tests cover archive mod names/icons, optional choices, required locks, path safety, incremental file ownership, memory choices, bounded manifest RAM hints and theme contrast.

Full workspace tests are not claimed green. Existing launcher-core platform-specific fixtures have Windows-native/classpath assumptions that fail on Linux; those unrelated fixtures were not rewritten. Cargo also reports a transitive proc-macro-error2 future-incompatibility notice.

Visual verification

Six native screens were captured at both 1280x800 and 1920x1080, reviewed at full size/contact-sheet size, and iterated for layout and clipping. The final set is in ~/tbl-gpui-v2/final2/1280 and /1920. The screens are home, library, library-edit, discover, pack-detail and settings. They use explicit preview mode with a labelled sample library and block production operations. The bundled store still contains only the real catalog's one WinterPack listing.

Four 4-second 15 fps GIFs are in final2/gifs. Snow and boo show Play hover particles followed by the press burst. Seasonal-background shows December snowfall. Reduce-motion shows the settings toggle stopping motion. Each GIF is 960x600 and less than 600 KB. The matching MP4s are retained. Preview effect flags are test-only and never modify an installed pack.

Stone text and muted text are tested at >=4.5:1 against all used neutral surfaces. Pack button accents normalize to >=7:1 with dark labels. Control borders meet >=3:1 against panels. This checks the palette, not a claim of a complete native accessibility audit. Keyboard traversal/focus outlines are implemented, including modal field Tab/Shift+Tab, Enter confirmation, Escape cancellation and arrow-key memory changes.

Native non-preview smoke

A separate launch used the disposable root ~/tbl-stone-native-2. Mouse-opened Create, typed name, Tab through version and memory, and Enter produced a real profile with Minecraft 1.20.1. Editing its name and waiting for the debounce persisted Stone auto saved; Done showed the saved library. Pack version/loader were read-only. The busy test machine triggered the real low-memory warning rather than silently claiming the recommendation fit. No Microsoft sign-in or Minecraft code was executed in this smoke.

The live native debug process used about 199824 KiB RSS and 0.67% of one logical CPU in a three-second settled idle sample with Reduce motion enabled. This is Xvfb/Openbox/Mesa lavapipe software Vulkan, not hardware-GPU production performance, and other workers were active. The app does not run an idle animation or polling loop with motion disabled, but GPUI's platform renderer still incurs a small baseline. Zero total idle CPU is not claimed. The previous GPUI-v1 13.30 MiB release and timing figures do not describe this newer debug build; this round did not remeasure an optimized release binary.

Real versus not yet verified

Native packwiz resolution, default/optional filtering, SHA1/SHA256/SHA512/MD5/Murmur2 verification, loader selection, ownership-ledger updates, optional persistence, archive names/icons, smart-memory selection, autosave, profile creation, settings, search adapters and launch preparation use real code. No fake installation timers are substituted.

The visible pack details/mod-name summary are an explicitly dated WinterPack manifest/index snapshot bundled for immediate display. Install/update resolves the live manifest again. Preview optional rows and library profiles are sample data, not a claim that these are all optional in the current pack. Real optional rows come from the installed metadata inventory.

Microsoft browser sign-in, a full live modpack install, optional toggle through the real graphical app after such an install, live CurseForge, native Windows/macOS, and an actual Minecraft launch from this desktop remain unverified end to end. Remote catalog art downloads, a store version picker, account removal and launcher auto-updating are not implemented. The UI's update note says so.


The integrated title bar uses a sidebar-aligned placeholder TBL mark and
TheBoysLauncher wordmark, the current page breadcrumb, and small app-drawn line
controls with rounded Stone hover surfaces. Close hover is muted red. The old
workspace header strip is removed. Linux minimize, maximize, double-click restore
and close were exercised under Xvfb/Openbox; the same editor-save/running-game
close guard is shared with native window close. macOS keeps inset native traffic
lights; native macOS and Windows behavior remains unverified.

## Temporary TBL pixel mark (2026-12-06)

The approved artist cat art replaces the old pixel grids. The original canvas
is used at 64px and larger. The artist's separate small source is alpha-bbox
cropped and square-padded, then used at 16/20/24/32/40/48px. No inversion,
redraw, tracing or simplification is used. Source pixels and generated PNGs,
ICO, ICNS and Linux hicolor assets are in assets/logo. Regeneration uses
`python3 tools/generate-tbl-icons.py`; exact direct-resize comparisons are
recorded in assets/logo/validation.json.

Linux X11 smoke verified the exact app WM_CLASS and real _NET_WM_ICON entries
at 16, 32, 64 and 128px. Home shots refreshed at 1280x800 and 1920x1080.
Build and strict desktop all-target clippy pass; desktop tests are now
28 passing with 2 explicit live-network/game tests ignored. Native Windows and
macOS embedding/bundling are implemented but have not been built or tested on
those platforms. No installer or release was published.
