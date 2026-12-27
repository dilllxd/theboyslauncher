# Native desktop launcher

Local GPUI desktop sibling of the lean TUI. No webview, Tauri runtime, social backend, friends page or bundled browser. GPUI is pinned to crates.io 0.2.2. The original TUI is untouched.

## Run

```sh
cargo run -p theboyslauncher-gpui --profile gpui-release
```

`--preview` uses visibly labelled fictional library/search data and blocks every core operation. It never creates profiles, signs in, installs or launches anything. Screenshots use this flag. Motion capture helpers also accept `--preview-effect snow|boo|none`, `--preview-no-season` and `--preview-reduced-motion`. `--page home|library|library-edit|discover|pack-detail|settings` selects the initial page. `--startup-report` prints milliseconds from main entry until GPUI's first subsequent frame callback.

The launcher uses the same data root, Microsoft app configuration and launcher-core as the TUI. To test without touching an existing installation, set `THEBOYS_LAUNCHER_ROOT_DIR` to a disposable directory. `THEBOYS_MICROSOFT_CLIENT_ID` can override the shared public OAuth client ID. No credentials or API keys are embedded here.

## Linux startup benchmark

After building with `cargo build --locked --profile gpui-release -p theboyslauncher-gpui`, run `python3 crates/gpui-app/measure.py` from the repository root on a graphical desktop. It opens five preview processes in sequence and prints JSON. Use `--binary PATH` for a different build and `--idle-seconds 0` to skip CPU and memory sampling.

Compare `process_to_frame_ms` across builds. It includes process creation through receipt of the first GPUI frame marker. The internal `first_frame_ms` starts inside the application. Preview skips updates and account loading.

Run `python3 crates/gpui-app/measure.py --library-profiles 128 --idle-seconds 0` for a non-preview launch into Library. The script creates a temporary launcher root with 64 synthetic download entries per profile, no accounts, importer discovery already checked and seasonal effects off. Use 0 profiles for the empty Library. Normal catalog and update requests can run, so isolate networking for an offline comparison. Leave the benchmark windows untouched.

`process_to_library_ms` ends at the next GPUI frame callback after a successful snapshot is rendered on the Library page with the foreground worker idle and no modal open. The script checks the loaded profile count and fails if a marker is missing. This measures when Library actions become available. It excludes the time to process a click and does not wait for every image or network request. `library_ready_ms` uses the same endpoint with the internal start time.

## Real functionality

Microsoft browser sign-in with loopback callback, sign-in link retry/copy, saved account loading, local library, Modrinth and CurseForge search, pack install confirmation, profile creation, settings validation/save, file preparation, Java discovery/download, game launching and stopping are wired to the same service and launcher-core used by the TUI. Pack downloads and game code execute outside a sandbox; only install trusted packs. CurseForge availability depends on the existing launcher's provider configuration and upstream distribution permissions.

New worlds are regular vanilla Minecraft. Search installs preserve pack loaders via core. The library includes debounced autosave editing, local pack art, named packwiz optional-mod toggles, bounded archive icon parsing off the UI thread, smart memory, and native packwiz updates. Pack versions and loaders are read-only; Java overrides and destructive actions are collapsed. See [the catalog documentation](../../docs/STORE_CATALOG.md). Account removal, remote catalog art and launcher auto-updates are not implemented. Errors and download progress appear in the persistent footer. The close dialog explicitly warns before cancelling work or stopping an active game.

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

```sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_INCREMENTAL=false cargo check -p theboyslauncher-gpui
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_INCREMENTAL=false cargo clippy -p theboyslauncher-gpui --all-targets --no-deps -- -D warnings
cargo test -p theboyslauncher-gpui --profile gpui-release -- --test-threads=1
cargo build -p theboyslauncher-gpui --profile gpui-release
```

The shared service includes an opt-in real Minecraft acceptance test, ignored by default because it downloads and executes Minecraft and requires a disposable root/display. It is not run automatically. See `VERIFICATION.md` for measured results and actual visual checks.
