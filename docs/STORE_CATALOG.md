# TheBoysStore

The desktop app reads https://modpacks.dylan.lol/modpacks.json. Older preferences with a custom catalog URL are ignored. If the network request fails, the app tries the saved catalog and then the bundled WinterPack listing. Browsing offline still requires a download before a new pack can be installed.

The catalog is an array, or an object wrapping the array in `modpacks` or `packs`. Each item needs a unique `id` (ASCII letters, digits, hyphens and underscores), `instanceName`, and HTTPS `packUrl` pointing at packwiz's pack.toml. Existing optional fields remain compatible. These include `displayName`, `description`, `author`, `tags`, `category`, `default`, `lastUpdated`, `changelog`, `minRam` and `recommendedRam`. RAM values are MiB. If a catalog value is absent, an installed pack.toml may provide minRam and recommendedRam either at top level or under [options.theboys]. Catalog values take priority; invalid hints are ignored and manifest reads are capped at 64 KiB. Minecraft, loader and exact loader version come from pack.toml, not editable profile fields.

```json
[
  {
    "id": "winterpack",
    "instanceName": "WinterPack",
    "displayName": "WinterPack",
    "description": "Official WinterPack release.",
    "author": "Dylan",
    "packUrl": "https://modpacks.dylan.lol/winterpack-modpack/pack.toml",
    "category": "themed",
    "tags": ["winter", "performance"],
    "featured": true,
    "minRam": 4096,
    "recommendedRam": 6144,
    "accent": "#a6a6bb",
    "effect": "snow"
  }
]
```

Optional desktop additions

`accent` accepts a six-digit hex color beginning with #. It colors the pack's Play button, a restrained art tint, and detail action. It does not recolor the Stone navigation. The launcher normalizes overly dark accents so its dark button labels retain at least 7:1 contrast. Without an explicit accent it uses a cached art-derived color. The two bundled real artworks have precomputed colors to avoid decoding images at startup. Locally imported pack art derives its accent from the image.

`effect` accepts `snow`, `boo`, or `none`. Unknown values behave as none. Without a field WinterPack defaults to snow, while other packs default to none. Five small particles animate on Play hover, and pressing Play produces a short ten-particle burst. Explicit none disables a pack's effect.

`featured` is a boolean. `versions` is an array of objects with `id` and HTTPS `packUrl`. When a pack lists versions, its detail page offers Current release and a button for each listed version. The choice sets the URL for installation. HTTPS `art` and `banner` are accepted extension fields, but the desktop does not download remote catalog images. WinterPack and Dylans-Modpack use genuine bundled artwork from their existing pack sources; other packs can use local Change art. Dylans-Modpack is only sample-library data, not a fictional entry in the hosted store.

Motion preferences

Desktop preferences in the launcher config's desktop.json include `reduceMotion` and `season`. Reduce motion defaults to false and disables both pack effects and seasonal motion. Season accepts `auto` or `off`; auto defaults on, shows light snowfall during December, and remains still in other months. Snowfall also pauses when the window loses focus. The season enum/policy is separate from pack effects so future seasons can be added without changing catalog entries. No animation element is mounted when all effects are disabled and Play is not being hovered.

Native packwiz behavior

Check for updates reads the remote pack.toml before asking you to install. The confirmation shows the installed and offered pack versions, plus any changes to Minecraft or the loader family.

Publish index and pack files before publishing the manifest, and preserve exact hashes. The Rust installer verifies manifests, index entries and mod downloads. It uses an ownership ledger for incremental updates, keeps modified or unmanaged files, respects server-only filtering, and preserves optional choices between updates, including changes to mod JAR filenames. No Java packwiz bootstrap is required.

A fresh pack can include default worlds and settings. Later updates leave saves, screenshots, server lists, hotbar presets and personal options alone, even when an earlier launcher recorded those files as pack-owned. Changes to the contents of a world, including new region files, need to be distributed separately.

If an update fails or you cancel it before the new files are committed, the launcher restores the previous files, pack settings, loader metadata and installation record. Play becomes available once recovery succeeds. If the launcher can't restore a file safely, the pack stays incomplete so you can retry without launching a mixture of versions.

If the launcher closes during a Store update, choose Retry installation. The launcher checks the previous update record, undoes unfinished changes and starts the update again. If a changed file prevents safe recovery, the launcher keeps the backup in the pack folder under `.packwiz-stage-<id>/.rollback`. Back up both copies before resolving a conflict. The update record covers launcher file changes during installation. Keep separate backups of worlds before opening them with a new Minecraft version.

Edit pack highlights duplicate active mods, explicit conflicts, simple Minecraft version mismatches and missing client requirements. The local scan checks [Fabric](https://docs.fabricmc.net/develop/loader/fabric-mod-json), [Forge](https://docs.minecraftforge.net/en/latest/gettingstarted/modfiles/) and [NeoForge](https://docs.neoforged.net/docs/gettingstarted/modfiles/) metadata. It does not run mods or block Play. Bundled libraries, unreadable files and mixed loaders can hide dependencies, so the launcher skips missing-mod warnings when it cannot see the full set. It leaves complex version expressions, snapshots and Quilt dependency rules to the game loader.

After installation or a pack update, optional mods from client packwiz metadata appear as named toggles, including initially disabled optional mods. Initially disabled mods are fetched and hash-verified only when enabled. Disabling retains the JAR for re-enabling. Required pack mods are visible but locked. Existing installations without the metadata sidecar receive that inventory on their next pack update. Unmanaged local JARs can still be toggled. Where available, names and icons are read from Fabric, Quilt, Forge or NeoForge archive metadata off the UI thread, with bounded icon decoding. Missing metadata falls back to a readable name.

Pack settings autosave valid changes after a short debounce. Done waits for saving. Invalid drafts stay visible with an error. Minecraft and the loader follow pack metadata. **Advanced options** contains Java location and Extra Java options. **Repair or remove pack** lets you repair game files or confirm removal.

## Recovery

Open **Library → Recovery** to restore a removed pack or mod. Removing a pack keeps its files, worlds, settings and preparation records on this computer. A restore stops if another pack or mod already uses the same location. Restore the pack first if you removed both a pack and a mod. A disabled mod stays disabled. Earlier builds kept removed mods inside the pack in `.removed-mods`. That folder can also come from imported packs, so those older files remain available only through the file manager.

Before a Store update changes the Minecraft version, loader family or pack version, the launcher makes a local copy of the pack’s worlds. A failed backup stops the update. Choose **Restore copies** to add worlds alongside your current saves. The new folders end in `(restored 1)`, `(restored 2)` and so on. Minecraft may show the same in-game name for both copies. Check the folder name before opening a world.

The launcher permanently deletes removed packs, mods and world backups after 30 days. It checks for expired items when the library refreshes at startup and when you open Recovery. Removing a pack does not free space immediately. Restoring world copies leaves the original backup on its existing schedule. Keep separate backups on another drive in case the computer or disk fails.

Only install packs you trust. Mods execute code outside a sandbox. External Modrinth and CurseForge tabs are opt-in and off by default; CurseForge uses `THEBOYS_CURSEFORGE_API_KEY`. Catalog URLs and download URLs must use HTTPS. The catalog is bounded to 2 MiB and 1,000 entries, rejects duplicate or unsafe IDs, and uses a limited HTTPS-only redirect policy.
