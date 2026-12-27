# Pack installation

Creating, importing or installing a pack adds it to the Library and starts preparation. The progress panel opens automatically. **Hide progress** closes the panel while the launcher continues working. The Library shows progress and keeps Play unavailable until Minecraft, Java, the loader, libraries, assets and pack files are ready.

Failed or cancelled installations keep the pack and verified downloads. **Retry installation** resumes setup. A preparation record outside the pack preserves loader pins and missing downloads across restarts. Imported files cannot supply that record. Removing a pack moves the record into [Recovery](STORE_CATALOG.md#recovery) with the pack.

## Worker behavior

[Preparation jobs](../crates/gpui-app/src/preparation.rs) belong to one profile. Requests for the same work share the job. Closing a view does not cancel the job. Explicit cancellation stops that profile's asynchronous downloads. A synchronous loader processor may finish its current operation before cancellation takes effect. Shared Java and cache writes remain serialized.

The [desktop service](../crates/gpui-app/src/service.rs) rejects edits, updates and removal during preparation. Preparing a pack works before sign-in. Play requires Microsoft authentication. Stop remains available for a running game.
