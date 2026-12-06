# Integrated Stone desktop

Branch integrate starts at gpui-v2 7d853b2. Performance commits a697deb, b84075d, 7ac08df and b0a6d94 were cherry-picked; 0c02dd5 and 0411e05 were not. Import c5e691d and update 7308ab5 were merged. The Stone titlebar, block TBL logo, motion, editor autosave, RAM recommendations, removed-mod recovery note, pack copy and seasonal description are preserved.

Importer entry is absent from Library. A persisted importerChecked desktop preference permits one automatic discovery on the first non-preview launch. Discovery runs after the initial refresh finishes, not concurrently with the single-flight service. The wizard opens only when sources are found, with nothing selected by default. Not now dismisses it. Settings has Run importer for subsequent scans. Existing preferences without the flag receive this one-time discovery too. A preferences write failure suppresses automatic discovery rather than repeatedly interrupting the user. Copy-only boundaries, immutable source handling and exact loader metadata remain intact.

The updater uses the shared Stone button/panel system. Stable/dev controls, status and notes appear in Settings, with a restart pill in the new sidebar beneath navigation. Settings scrolls; settings-updates.png shows the lower controls and Run importer together. Uninstall stays behind confirmation. Preview update pills are fixtures, not downloaded updates.

## Validation

Linux build in fireboy-build passed using CARGO_PROFILE_DEV_DEBUG=0, CARGO_TARGET_DIR=/home/kit/theboyslauncher-gpui/target, cargo build -p theboyslauncher-gpui.

cargo test -p theboyslauncher-gpui -p launcher-update passed 36 desktop tests (2 ignored) and 8 updater tests.
cargo test -p launcher-core imports passed 15 import tests.
cargo clippy -p theboyslauncher-gpui -p launcher-update --all-targets --no-deps -- -D warnings passed.
python3 -m unittest discover -s tools -p test_release_launcher.py passed 4 packaging-command tests.
Full core suite reproduces the baseline 16 failures: 343 passed, 16 failed, 23 ignored. Core strict Clippy reproduces 24 existing errors. Logs are in ~/tbl-integrate on fireboy-build.

Actual native non-preview first launches used disposable HOME, XDG folders and THEBOYS_LAUNCHER_ROOT_DIR. A Prism fixture was discovered and the wizard opened, unselected. A second launch with the same root did not reopen it. A fresh root with no source showed Home without a wizard. Both preference files persisted importerChecked=true. This test caught and fixed a refresh/discovery dispatch race before final validation. These native screenshots are first-launch-{detected,repeated,absent}.png.

Fresh native 1920x1080 shots cover home, library, library-edit, discover, pack-detail, settings, settings-updates, importer choose/preview/done and update pill. Sample screen data is explicitly preview-only. Importer preview/done shots are fixtures, not proof of real-world migration.

Fresh GIFs show snow, boo, seasonal background and titlebar hover. Snow/boo detail crops make small particles easier to see. Native titlebar checks passed maximize, double-click restore, drag (41,29), minimize, remap and close. No Minecraft launch, live Microsoft login, actual migration of a real user's launcher, real update-feed package installation, failure rollback or cross-platform install has been validated here. Updater recovery has unit coverage only. Windows/macOS are unbuilt.

Nothing was pushed or released.

Lily's follow-up update copy uses “Updates download in the background and install next time you open the launcher.” The downgrade warning is no longer permanent copy. Clicking the dev toggle while on dev opens a small inline confirmation, without changing channel until “Switch to stable” is clicked. “Keep dev” dismisses it without switching. Native preview interaction verified stable-to-dev has no prompt, cancelling preserves dev, and confirming switches to stable and removes the prompt. Settings and settings-switch-notice screenshots were refreshed. The 36 desktop and 8 updater tests and strict no-deps Clippy passed again; no real update feed was exercised.

Settings card rows now explicitly stretch both columns to the tallest card, so Game defaults and the Discover/updates card keep matching heights before and during the inline dev-to-stable notice. Native screenshots verified matching bottom edges in both states and the dev control remains visible. Added a row-alignment regression test; 37 desktop tests, 8 updater tests, build and strict no-deps Clippy pass.

Dev.3 follow-up validation supersedes the initial integration snapshot above. See DEV3-VALIDATION.txt for the current 23-item batch, passing targeted suites and remaining human acceptance tests. The Settings uninstall button and editable global game/catalog fields are now removed. Default installation is a foreground progress dialog with an explicit background option. Multiple Microsoft accounts, the Create pack redesign and the top-layer Library More menu are included.
