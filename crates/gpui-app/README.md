# Native desktop launcher

The native desktop runs on GPUI. Start with [the project map](../../docs/README.md) for module boundaries.

## Run

```sh
cargo run --locked -p theboyslauncher-gpui --bin tbl-desktop -- --preview --page library
```

`--preview` uses visibly labelled fictional library/search data and blocks every core operation. It never creates profiles, signs in, installs or launches anything. Screenshots use this flag. Motion capture helpers also accept `--preview-effect snow|boo|none`, `--preview-no-season` and `--preview-reduced-motion`. `--page home|library|library-edit|discover|pack-detail|import-results|install-progress|settings` selects the initial page. `--startup-report` prints milliseconds from main entry until GPUI's first subsequent frame callback.

The launcher uses the same data root, Microsoft app configuration and launcher-core as the TUI. To test without touching an existing installation, set `THEBOYS_LAUNCHER_ROOT_DIR` to a disposable directory. `THEBOYS_MICROSOFT_CLIENT_ID` can override the shared public OAuth client ID. Release builds embed the CurseForge key at compile time. Use an unkeyed local build for routine testing.

### First launch

**Settings → Show welcome screen again** reopens setup for this session and scans for packs again. If you’re signed in, you go straight to pack choices. **Back to Settings** leaves setup without changing your account, packs or first-launch preferences.

Use `--preview --page welcome` to try sign-in and copy sample packs into an in-memory Library. Sign-in is simulated. Use `welcome-found` or `welcome-empty` to start after sign-in with or without detected packs.

`onboarding.rs` checks for a saved desktop or Library before the first read creates the default Latest Release profile. A successful first read with no saved account starts read-only discovery outside the sign-in worker. The pending flag survives restarting through pack selection. Opening the store, choosing Create a pack or queuing the first import completes setup. Existing users can always choose **Settings → Import packs**.

## Linux startup benchmark

After building with `cargo build --locked --profile gpui-release -p theboyslauncher-gpui`, run `python3 crates/gpui-app/measure.py` from the repository root on a graphical desktop. It opens five preview processes in sequence and prints JSON. Use `--binary PATH` for a different build and `--idle-seconds 0` to skip CPU and memory sampling.

Compare `process_to_frame_ms` across builds. It includes process creation through receipt of the first GPUI frame marker. The internal `first_frame_ms` starts inside the application. Preview skips updates and account loading.

Run `python3 crates/gpui-app/measure.py --library-profiles 128 --idle-seconds 0` for a non-preview launch into Library. The script creates a temporary launcher root with 64 synthetic download entries per profile, no accounts, importer discovery already checked and seasonal effects off. Use 0 profiles for the empty Library. Normal catalog and update requests can run, so isolate networking for an offline comparison. Leave the benchmark windows untouched.

`process_to_library_ms` ends at the next GPUI frame callback after a successful snapshot is rendered on the Library page with the foreground worker idle and no modal open. The script checks the loaded profile count and fails if a marker is missing. This measures when Library actions become available. It excludes the time to process a click and does not wait for every image or network request. `library_ready_ms` uses the same endpoint with the internal start time.

## Desktop behavior

The [store guide](../../docs/STORE_CATALOG.md) covers pack updates, optional mods, editing and local Recovery. See [installation](../../docs/PACK_INSTALLATION.md) for preparation and cancellation. Microsoft authentication is required to play. The account switcher, game console and [launcher updater](../../docs/UPDATES.md) have separate state from the selected pack.

## Implementation

`model.rs` contains small pure desktop state/validation helpers. `service.rs` hosts desktop-specific operations and uses launcher-core for all launcher operations. No terminal renderer is pulled into the GPUI dependency graph. Native text input is adapted from GPUI's Apache-2.0 example, with selection, clipboard, UTF-16 conversion, IME, pointer focus and grapheme-aware editing. The bridge uses bounded channels and event-driven UI updates, with no idle polling. Optional pack hover/burst and December snowfall animations are mounted only while enabled and needed. Reduce motion disables them all. Tokio uses two workers. A one-shot extra frame is requested only for startup instrumentation.

The opt-in `gpui-release` profile uses size optimization, thin LTO, one codegen unit and symbol stripping. It does not alter the existing Tauri release defaults. GPUI itself has a substantially larger dependency graph and renderer footprint than ratatui; this is a native GPU app, not a claim of terminal-sized resource use.

## Linux prerequisites

A Vulkan driver and system fonts are required. Build prerequisites include clang, pkg-config, OpenSSL, fontconfig/freetype, X11/XCB, xkbcommon and Wayland development packages. Both X11 and Wayland are enabled; Windows/macOS builds have not been verified.

For headless visual checks, use Xvfb with a lightweight window manager (Openbox) and Mesa lavapipe. A bare Xvfb without a window manager can leave the initial window unconfigured and black.

```sh
Xvfb :88 -screen 0 1600x1000x24 -nolisten tcp &
DISPLAY=:88 openbox &
DISPLAY=:88 VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json \
  dbus-run-session -- target/gpui-release/tbl-desktop --preview
```

## Validation

Use the [native checks](../../CONTRIBUTING.md#verify-the-combined-change). The ignored real Minecraft acceptance test downloads and runs game code. Only run it with a disposable root and a display when the task requires live verification. [Earlier visual checks](../../docs/history/GPUI_VERIFICATION.md) record one historical environment.

## Library

Click a cover for pack details or use the round Play button to launch directly. Star a pack to save it in Favorites. Recent shows up to 12 played packs. Select the sort button to switch between last played and name. Search matches words across pack names, Minecraft versions and loaders. Press Ctrl+F or Command+F to focus search.

Open a card to review an incomplete installation and retry it. Back to packs returns to the current search, filter and scroll position. Use `--preview --page library-grid` to try a 31-pack sample library.

## Playing on a server

Open **Library → Edit pack** and enter the Quick Join server, for example `play.example.com` or `play.example.com:25570`. Clear the field to remove it. **Play** opens the usual Minecraft menu. On Home, open the arrow beside **Play** and select **Quick Join** to launch the pack and connect to the saved server. Press Escape to close the menu. Home keeps the last pack first and favors another recently played server pack for the second shortcut.

Select **Manage → Check server** to ask the saved address for its current player count. The launcher only checks when you select it. The server sees your network address. Private counts and older servers can make a count unavailable. For a domain using the default Minecraft port, the launcher checks its Minecraft DNS SRV record first. A custom port or IP address connects directly. The lookup never changes your saved Quick Join address.

Use `--preview --page multiplayer` for a simulated server and count. This view makes no server connection.

### VoiceVanish Hub trial

Normal builds keep Join Hub disabled. To inspect the confirmation with fictional data and no connection, run the preview from the repository root.

```sh
cargo run --locked -p theboyslauncher-gpui --bin tbl-desktop -- --preview --page hub
```

The optional `hub-staging` Cargo feature enables a real Join Hub action for an installed Store copy of VoiceVanish 0.2.0. **This reaches the public Hub.** Keep this feature out of release builds. The trial uses Microsoft sign-in and checks the account, game and loader versions, 64-bit Java 25 release metadata, Store recipe, reviewed manifest and index hashes, installed files and extra mods. It requires a network connection to recheck the published release. A changed pack stops the trial. Do not replace the pinned hashes without reviewing a new release with the proxy owner.

Only run a connection test with a consenting player. A running game can start local microphone listening automatically. Recognized block IDs can be sent to the server. Cancel before launch to skip the test. Use `/vlocal stop` in game to stop listening. The launcher sends no microphone commands. It passes only `hub.dylan.lol` to Minecraft for SRV resolution. Choose VoiceVanish in the Hub. No destination is selected automatically. Ordinary Play and saved private Quick Join are unchanged.

To rehearse installation without launching Java, joining the Hub or accessing the microphone, use the opt-in test below. It downloads roughly 650 MB into a disposable folder.

```sh
cargo test --locked -p theboyslauncher-gpui --features hub-staging live_hub_installation -- --ignored
```
