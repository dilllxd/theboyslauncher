# TheBoysLauncher

TheBoysLauncher is a Minecraft launcher for friends. Sign in with Microsoft, install a pack from TheBoysStore or import an existing instance, then select Play when installation finishes.

## Install

The [development release](https://github.com/dilllxd/theboyslauncher/releases/tag/launcher-dev) has builds for Windows x64, Linux x64 and Apple silicon. These builds are unsigned. See [installation and updates](docs/UPDATES.md) for platform instructions and recovery.

The launcher looks for a compatible Java installation first. If needed, it downloads Java 8, 17, 21 or 25 on Windows and Linux x64, and Java 17, 21 or 25 on Apple silicon. For packs that need Java 8 on Apple silicon, choose an existing compatible Java executable under Edit pack → Advanced → Java location.

Open **Library → Recovery** to bring back removed packs, mods or copies of worlds from before a Store update. [How recovery works](docs/STORE_CATALOG.md#recovery)

## Develop

The native desktop app lives on `integrate`. The older Tauri frontend remains on `main`. Use stable Rust and the platform dependencies listed in the [desktop workflow](.github/workflows/launcher-velopack.yml).

```sh
cargo run --locked -p theboyslauncher-gpui --bin tbl-desktop
```

The desktop reads the [fixed catalog](docs/STORE_CATALOG.md). Release builds get the CurseForge key from the GitHub Actions secret `THEBOYS_CURSEFORGE_API_KEY`. Keep credentials out of the repository.

| Location | Responsibility |
| --- | --- |
| crates/gpui-app | Desktop windows, settings and background service |
| crates/launcher-core | Microsoft sign-in, installation, imports and game processes |
| crates/launcher-update | Velopack updates and recovery |
| crates/tbl-log-redact | Redaction before sharing logs |
| tools | Platform packaging, installer checks and feed publication |

## Check changes

Run the suites relevant to your change. These commands do not publish releases.

```sh
cargo test --locked -p theboyslauncher-gpui --bin tbl-desktop -- --test-threads=1
cargo test --locked -p launcher-core --lib imports:: -- --test-threads=1
cargo test --locked -p launcher-update --lib -- --test-threads=1
python3 -m unittest discover -s tools -p 'test_*launcher.py'
python3 -m unittest discover -s tools -p test_windows_manifest.py
```

For cross-platform checks, the manual desktop workflow has a verification-only option. Select it explicitly and leave the rehearsal base blank to skip packaging and publication. See [the rehearsal instructions](docs/UPDATES.md#rehearse-an-update-without-publishing) to test installers and deltas.
