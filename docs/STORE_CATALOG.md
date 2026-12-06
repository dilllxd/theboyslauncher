# TheBoys Store catalog

The desktop app reads https://modpacks.dylan.lol/modpacks.json by default. Host the existing JSON and the packwiz files on any HTTPS static host. Set the catalog URL in Settings to switch hosts. The app uses the last successful catalog for that URL when offline, then falls back to the bundled WinterPack listing. Offline browsing does not bundle Minecraft or mod files.

The catalog is an array (or an object wrapping it in `modpacks` or `packs`). Each item needs a unique `id` (ASCII letters, digits, hyphens and underscores), `instanceName`, and an HTTPS `packUrl` pointing to packwiz's pack.toml. Optional existing fields include `displayName`, `description`, `author`, `tags`, `category`, `default`, `lastUpdated`, `changelog`, `minRam` and `recommendedRam` (MiB).

Optional additions include `featured` (boolean), `versions` (an array of objects with `id` and `packUrl`), and HTTPS `art` and `banner` fields (accepted but not yet rendered). Minecraft, loader and exact loader version come from pack.toml. For example:

```json
[
  {
    "id": "winterpack",
    "instanceName": "WinterPack",
    "packUrl": "https://modpacks.dylan.lol/winterpack-modpack/pack.toml",
    "category": "themed",
    "tags": ["winter", "performance"],
    "featured": true,
    "minRam": 4096,
    "recommendedRam": 6144
  }
]
```

Publish the index and all pack files before the manifest, and preserve exact hashes. The launcher uses a native Rust installer and an ownership ledger for incremental updates. It leaves modified or unmanaged files alone. Only install packs you trust. External Modrinth and CurseForge tabs are opt-in. CurseForge needs CURSEFORGE_API_KEY.
