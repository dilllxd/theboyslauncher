# TheBoysLauncher

TheBoysLauncher is a Minecraft launcher for friends. Sign in with Microsoft, install a pack from TheBoysStore or import an existing instance, then select Play when installation finishes.

## Install

The [development release](https://github.com/dilllxd/theboyslauncher/releases/tag/launcher-dev) has builds for Windows x64, Linux x64 and Apple silicon. These builds are unsigned. See [installation and updates](docs/UPDATES.md) for platform instructions and recovery.

The launcher looks for a compatible Java installation first. If needed, it downloads Java 8, 17, 21 or 25 on Windows and Linux x64, and Java 17, 21 or 25 on Apple silicon. For packs that need Java 8 on Apple silicon, choose an existing compatible Java executable under Edit pack → Advanced options → Java location.

Open **Library → Recovery** to bring back removed packs, mods or copies of worlds from before a Store update. Recovery keeps items for 30 days. [How recovery works](docs/STORE_CATALOG.md#recovery)

## Develop

The native desktop app lives on `integrate`. The older Tauri frontend remains on `main`. Start with the [project map](docs/README.md), [contributor guide](CONTRIBUTING.md) and [shared instructions for AI agents](AGENTS.md).

```sh
cargo run --locked -p theboyslauncher-gpui --bin tbl-desktop
```

The desktop reads the [fixed catalog](docs/STORE_CATALOG.md). Release builds get the CurseForge key from the GitHub Actions secret `THEBOYS_CURSEFORGE_API_KEY`. Keep credentials out of the repository.

## Check changes

The [verification guide](CONTRIBUTING.md#choose-the-smallest-useful-check-first) lists focused checks and the full native suite. For UI changes, use [preview mode](crates/gpui-app/README.md#run) with sample data.

The manual installer workflow publishes by default. Select **verify_only** to test without publishing. Leave the rehearsal base blank to skip packaging. See [installer rehearsals](docs/UPDATES.md#rehearse-an-update-without-publishing).
