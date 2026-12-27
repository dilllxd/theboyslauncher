# Project map

For a fresh checkout, read the [product guide](../README.md), [agent instructions](../AGENTS.md) and [local checks](../CONTRIBUTING.md). Follow the row for your change. Paths below start at the repository root unless a source directory is named.

## Where a change belongs

| Task | Start here | Follow through |
| --- | --- | --- |
| Desktop action | [GPUI source](../crates/gpui-app/src) in `views.rs` or a page-specific view | `main.rs` handles actions and messages. `service.rs` runs work off the UI thread. See [desktop previews and measurements](../crates/gpui-app/README.md). |
| Sign-in and switching | `account_switcher.rs` and the service | [Accounts](../crates/launcher-core/src/accounts.rs) and [authentication](../crates/launcher-core/src/auth.rs). Check restart and token refresh separately. |
| Store install or update | [Catalog and safety rules](STORE_CATALOG.md), `store.rs`, `store_update.rs` and `packwiz.rs` | [Pack installation](PACK_INSTALLATION.md), `preparation.rs` and core downloads. The bundled fallback lives in `crates/gpui-app/assets/catalog.json`. |
| Edit a pack | `editor.rs`, `library.rs`, `mod_metadata.rs` and `ram.rs` | [Profiles](../crates/launcher-core/src/profiles.rs), Java selection and the [recovery journal](../crates/launcher-core/src/profiles/recovery.rs). |
| Import | [Desktop startup](INTEGRATION.md), `import_ui.rs` and `import_view.rs` | [Core importers](../crates/launcher-core/src/imports), [format coverage](../verification/README.md) and [format notes](IMPORT_RESEARCH.md). |
| Play, stop or share a log | `service.rs` and `console.rs` | [Core launch planning](../crates/launcher-core/src/launch.rs), [processes](../crates/launcher-core/src/processes.rs) and [redaction](../crates/tbl-log-redact). |
| Desktop update | [Installation and recovery](UPDATES.md) and [release runbook](RELEASE_RUNBOOK.md) | [Updater](../crates/launcher-update/src), [packaging tools](../tools) and [installer workflow](../.github/workflows/launcher-velopack.yml). Pack updates have their own records. |
| Branding and windows | [Logo sources](../crates/gpui-app/assets/logo/README.md) and [Windows titlebar](WINDOWS_TITLEBAR.md) | `branding.rs`, `icons.rs`, `theme.rs`, `titlebar.rs` and the icon and manifest checks in `tools`. |

## Shared and older code

[Shared types](../crates/shared) cross client boundaries. Check callers before changing a serialized field. [Cargo.toml](../Cargo.toml) lists all workspace members. The [terminal client](../crates/tui/README.md) has a separate entry point.

The v4 frontend, Tauri shell, social backend, deployment scripts and Playwright tests remain in this tree. Their checks can run on native PRs. Keep their paths intact when reorganizing desktop code. See [v4 development notes](REWRITE_HANDOFF.md) and [older Windows installations](LEGACY-UPGRADE.md).

## Historical evidence

These reports describe particular builds and environments. Use the current [checks](../CONTRIBUTING.md) to establish today's results.

- [Stone visual checks](history/GPUI_VERIFICATION.md) and [spacing study](history/GPUI_SPACING.md)
- [Performance comparison](history/GPUI_PERFORMANCE.md) with [raw samples and scripts](history/perf-evidence)
- [Logo integration checks](history/LOGO-ARTIST-VERIFICATION.md) and [Windows process checks](history/WINDOWS-PROCESS-VALIDATION.md)
