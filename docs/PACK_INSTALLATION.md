# Pack installation

Creating, importing or installing a pack adds it to the Library and starts preparation. The progress panel opens automatically. **Hide progress** closes the panel while the launcher continues working. The Library shows progress and keeps Play unavailable until Minecraft, Java, the loader, libraries, assets and pack files are ready.

Failed or cancelled installations keep the pack and verified downloads. **Retry installation** resumes setup. A preparation record outside the pack preserves loader pins and missing downloads across restarts. Imported files cannot supply that record. Removing a pack moves the record into [Recovery](STORE_CATALOG.md#recovery) with the pack.

## Worker behavior

[Preparation jobs](../crates/gpui-app/src/preparation.rs) belong to one profile. Requests for the same work share the job. Closing a view does not cancel the job. Explicit cancellation stops that profile's asynchronous downloads. A synchronous loader processor may finish its current operation before cancellation takes effect. Shared Java and cache writes remain serialized.

The [desktop service](../crates/gpui-app/src/service.rs) rejects edits, updates and removal during preparation. Preparing a pack works before sign-in. Play requires Microsoft authentication. Stop remains available for a running game.

## Diagnosing slow downloads

The percentage covers the whole installation. Within each download step the launcher weights files by size once it knows the total. It uses the manifest size first and the HTTP response length when available. The panel shows the largest active file's category, transferred bytes and recent speed. The time estimate applies to that file and disappears if its size or rate is unknown.

Desktop download plans append to `installation.log` in the launcher log directory. The default Linux path is `~/.local/share/theboyslauncher/logs/installation.log`. Each finished transfer records Unix time in seconds, position in the plan, category, outcome, bytes, elapsed milliseconds including retries, retry count and last issue. Elapsed times overlap for parallel downloads. Cache hits and cancelled in-flight files have no entry.

The log omits file paths, URLs, account data and raw error messages. It stays local. At the start of a plan, a log of at least 2 MiB moves to `installation.previous.log`, replacing the previous copy. Logging failures do not stop an installation.
