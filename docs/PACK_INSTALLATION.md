# Pack installation

Creating, importing or installing a pack adds it to the Library and starts preparation. The progress panel opens automatically. **Hide progress** closes the panel while the launcher continues working. The Library shows progress and keeps Play unavailable until Minecraft, Java, the loader, libraries, assets and pack files are ready.

## When installation stops

Open **Details** on an incomplete Library card or **Installation details** on Home. **Retry installation** keeps verified downloads. **Remove pack** moves an installed pack and its worlds into [Recovery](STORE_CATALOG.md#recovery) for 30 days. If a download failed before a pack was added, **Dismiss** clears just that attempt. Start the download again from its source if you already closed the launcher.

Once the launcher saves a pack and its preparation record, it can resume interrupted setup automatically at the next start. It tries once. Failed, explicitly cancelled and older incomplete installations wait for you to retry. The record lives outside the pack, keeps the loader version and download plan, and moves into Recovery with the pack. Imported files cannot supply that record.

For an installed pack, choose **Manage → More → Repair game files** to check Java, Minecraft and the mod loader. Repair keeps worlds, settings and mods in place. It does not reinstall the pack or reset changes to its mods.

## Worker behavior

[Preparation jobs](../crates/gpui-app/src/preparation.rs) belong to one profile. Requests for the same work share the job. Closing a view does not cancel the job. Explicit cancellation stops that profile's asynchronous downloads. A synchronous loader processor may finish its current operation before cancellation takes effect. Shared Java and cache writes remain serialized.

The [desktop service](../crates/gpui-app/src/service.rs) rejects edits, updates and removal during preparation. Preparing a pack works before sign-in. Play requires Microsoft authentication. Stop remains available for a running game.

## Diagnosing slow downloads

The percentage covers the whole installation. Within each download step the launcher weights files by size once it knows the total. It uses the manifest size first and the HTTP response length when available. The panel shows the largest active file's category, transferred bytes and recent speed. The time estimate applies to that file and disappears if its size or rate is unknown.

Desktop download plans append to `installation.log` in the launcher log directory. The default Linux path is `~/.local/share/theboyslauncher/logs/installation.log`. Each finished transfer records Unix time in seconds, position in the plan, category, outcome, bytes, elapsed milliseconds including retries, retry count and last issue. Elapsed times overlap for parallel downloads. Cache hits and cancelled in-flight files have no entry.

The log omits file paths, URLs, account data and raw error messages. It stays local. At the start of a plan, a log of at least 2 MiB moves to `installation.previous.log`, replacing the previous copy. Logging failures do not stop an installation.

## Loader versions after a bulk import

Each pack has its own loader metadata under `modloaders/<loader>/<minecraft>/profiles/<profile>/metadata.json` in the cache. Libraries and installer downloads remain shared. The desktop prepares a modded pack again on first Play if only the old shared metadata is present. This may need a network connection. A shared file cannot identify which pack wrote it.

For a loader version mismatch, compare the preparation record with the loader version in the game's crash report before removing mods. NeoForge on Minecraft 1.21.1 also accepts mods targeting 1.21. The desktop accounts for this when checking Minecraft version ranges.

Legacy Forge installers can supply a library inside the installer itself. The launcher verifies the bundled Forge runtime against its declared path, size and SHA-1. Older LaunchWrapper packs use their client libraries and the installer’s tweak class.

Minecraft version list, version details and asset index requests retry transient errors up to two times. Failed attempts appear in `installation.log` with the step, attempt number, elapsed milliseconds and error category.
