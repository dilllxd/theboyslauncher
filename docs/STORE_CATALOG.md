TheBoys Store catalog

The desktop app reads https://modpacks.dylan.lol/modpacks.json by default. Host the existing JSON and packwiz files on any HTTPS static host. Settings can change the catalog URL. A validated, URL-specific cache is used offline, then the bundled WinterPack listing. Offline browsing does not bundle Minecraft or mod files. The actual hosted catalog currently contains one pack; the app does not invent additional store listings.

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

`featured` is a boolean. `versions` is an array of objects with `id` and HTTPS `packUrl`; the schema accepts these, but there is not yet a version-picker UI. HTTPS `art` and `banner` are accepted extension fields, but remote catalog images are not downloaded by this prototype. WinterPack and Dylans-Modpack use genuine bundled artwork from their existing pack sources; other packs can use local Change art. Dylans-Modpack is only sample-library data, not a fictional entry in the hosted store.

Motion preferences

Desktop preferences in the launcher config's desktop.json include `reduceMotion` and `season`. Reduce motion defaults to false and disables both pack effects and seasonal motion. Season accepts `auto` or `off`; auto defaults on, shows light snowfall during December, and remains still in other months. Snowfall also pauses when the window loses focus. The season enum/policy is separate from pack effects so future seasons can be added without changing catalog entries. No animation element is mounted when all effects are disabled and Play is not being hovered.

Native packwiz behavior

Publish index and pack files before publishing the manifest, and preserve exact hashes. The Rust installer verifies manifests, index entries and mod downloads. It uses an ownership ledger for incremental updates, keeps modified or unmanaged files, respects server-only filtering, and preserves optional choices between updates, including changes to mod JAR filenames. No Java packwiz bootstrap is required.

After installation or a pack update, optional mods from client packwiz metadata appear as named toggles, including initially disabled optional mods. Initially disabled mods are fetched and hash-verified only when enabled. Disabling retains the JAR for re-enabling. Required pack mods are visible but locked. Existing installations without the metadata sidecar receive that inventory on their next pack update. Unmanaged local JARs can still be toggled. Where available, names and icons are read from Fabric, Quilt, Forge or NeoForge archive metadata off the UI thread, with bounded icon decoding. Missing metadata falls back to a readable name.

Pack settings autosave valid changes after a short debounce. Done waits for saving; invalid drafts remain visible with an error. Minecraft and loader are locked to pack metadata. Advanced contains Java overrides and launch arguments. Danger zone contains base-game repair and confirmed deletion. Removed unmanaged mods are kept in .removed-mods, recoverable.

Only install packs you trust. Mods execute code outside a sandbox. External Modrinth and CurseForge tabs are opt-in and off by default; CurseForge requires CURSEFORGE_API_KEY. Catalog URLs and download URLs must use HTTPS. The catalog is bounded to 2 MiB and 1,000 entries, rejects duplicate or unsafe IDs, and uses a limited HTTPS-only redirect policy.
