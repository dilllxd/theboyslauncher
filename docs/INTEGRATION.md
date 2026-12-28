# Desktop startup and imports

A fresh installation asks for Microsoft sign-in. While you sign in, the launcher looks for packs on this computer. If it finds any, **Choose packs to import** opens a list with nothing selected. You can also browse TheBoysStore, create a pack or import later from **Settings → Import packs**.

The [first launch flow](../crates/gpui-app/README.md#first-launch) remembers unfinished setup across restarts. Opening the Store, choosing Create a pack or queuing the first import finishes setup.

## Bringing over several packs

Review the selected packs and any warnings before starting. The launcher copies files and leaves the originals in place. When the previous launcher reports playtime, you can see it in the picker and under **Settings → Show previous playtime**. The value describes play before the switch.

Select **Hide progress** to return to the Library. Open **Settings** to see a summary of the latest group of imports. It stays there until you dismiss it, start another import or close the launcher. **Review** opens the first pack that needs attention. Use **Retry installation** for that pack. You can also select another unfinished pack directly. Dismissing the summary leaves installations running.

See [importer coverage](../verification/README.md) for supported settings and [pack installation](PACK_INSTALLATION.md) for recovery after a restart.
