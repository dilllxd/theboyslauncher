# Desktop verification

GPUI desktop was built on Linux x86_64 using the isolated fireboy-build sandbox because the original sandbox had only about 31 MB free. No source was pushed.

## Measured release build

The stripped binary is 13,944,648 bytes (13.30 MiB). Five sequential warm launches reported median first-frame callback 111.913 ms, ranging from 102.067 to 150.125 ms. This is main-entry to the first subsequent GPUI frame callback, not a cold-boot or externally measured first-pixel guarantee.

Settled idle median RSS was 158,768 KiB (155.05 MiB), with median CPU 0.4% of one logical CPU. Each idle sample starts two seconds after first frame and lasts five seconds, excluding GPUI's one-second post-input presentation window. Measurements use preview mode and include no sign-in or downloads.

The environment was Xvfb with Openbox, 1280 x 800 client, Mesa 25.2.8 lavapipe software Vulkan, and no physical GPU. RSS includes the software renderer. Hardware-GPU and Windows performance have not been measured. X11 GPUI itself maintains a frame-check timer; the application has no polling or idle animations.

Linux normal dependency graph has 537 unique packages including the app, versus 176 for the TUI using the same cargo-tree method. GPUI is clearly larger than the 2.78 MB terminal build. No component toolkit, webview or browser runtime was added.

Raw results and the repeatable measurement script are in the tbl-gpui artifact directory as metrics.json and measure.py.

## Checks performed

Release build, all-target desktop clippy with warnings denied, and desktop tests pass. Desktop results are 10 passed, one explicitly ignored real-Minecraft test. Shared model crate results are six passed. A transitive proc-macro-error2 dependency emits Cargo's future-incompatibility notice, not an app clippy warning.

Additional full launcher-core testing is NOT green on Linux. Its unchanged baseline has hard-coded Windows native-library and classpath expectations. The unfiltered run produced 327 passed, 16 failed, 23 ignored, including cascading poisoned test mutexes. For example, an old fixture splits a C:/cache path using Linux's colon classpath separator; another expects a Windows native artifact on Linux. Core source SHA256 is identical to imported tui baseline c75f08a. These unrelated fixtures were not modified, and the full workspace is not claimed to pass. Logs are included in core-tests.log and core-tests-linux.log.

## Native mouse and keyboard smoke checks

Four 1280 x 800 screenshots were captured and checked for clipping or overlap. Home, Library, Find packs and Settings are in home.png, library.png, discover.png and settings.png. Those four use clearly labelled sample preview data; preview blocks all core operations.

Separately, the actual desktop was run against a fresh disposable data root, without preview. Mouse-opened Create world, autofocus, Ctrl+A, typed text, Tab through all three fields and Enter created the real persisted Native smoke profile, Minecraft 1.21.8, 3072 MB. Native settings editing, keyboard traversal and mouse Save persisted DesktopPlayer, 2048 MB, and no Java override. An actual Modrinth search for Fabulously Optimized returned 24 results through the core HTTP implementation. Evidence images are native-created.png, native-settings-saved.png and native-search-done.png.

Confirmation overlays occlude underlying controls and block unrelated actions. New-world dialogs autofocus their first field, support Tab/Shift+Tab and Enter, and Escape cancels. Microsoft sign-in link can be reopened or copied without restarting the operation.

## Real versus unverified

All production actions are wired to the shared core service, not fake timers. Only explicit --preview data is mocked. Shared integration tests exercise real profile/settings persistence and process launch/stop with a controlled fake-Java executable.

Microsoft account sign-in, live CurseForge search, a full pack installation and an actual Minecraft launch from this new desktop have not been end-to-end verified. The previous TUI smoke test is not relabelled as desktop verification. Native Windows/macOS and hardware Vulkan testing remain outstanding.
