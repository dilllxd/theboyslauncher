# Importer coverage

See the [format matrix](support.csv) for supported metadata and known gaps. Run the fixtures with `cargo test --locked -p launcher-core --lib imports:: -- --test-threads=1`.

Discovery supports HOME, USERPROFILE, APPDATA, LOCALAPPDATA, XDG_DATA_HOME, XDG_CONFIG_HOME and THESEUS_CONFIG_DIR, common Windows/macOS/Linux roots and selected Flatpak roots. Carbon runtime_path_override and Technic installedPacks custom locations are covered by fixtures. Portable locations can be manually selected. Arbitrary unknown custom launcher roots are not promised to autodetect.

All formats copy game data recursively, including mods, resources, shaders, configs, saves, options, servers and screenshots when present. Modrinth can link files to its own content store. The importer copies [verified objects](../docs/IMPORT_RESEARCH.md) as regular files. Other links in mods and all links in saves block preview. Skipping those files could leave a world incomplete. Other in-scope symbolic links are skipped with warnings. Special files block import. Launcher accounts, executable launch hooks, environment variables, caches and runtime downloads are not imported. Relative Java paths, unavailable global settings and external icons are not normalized or migrated. Existing global/shared Prism icons outside the instance are deliberately not copied. Sources are never intentionally written or moved. Move and link modes are explicitly rejected.

Imported loader pins feed the shared normal Play loader-plan path. Explicit caller loader overrides take precedence. A corrupt matching import pin fails rather than silently choosing latest. Playtime is retained in import-metadata.json rather than a native profile field. Modrinth exact SHA1 identity lookup is best effort with an eight-second overall timeout and unresolved local inventory fallback. Installed CurseForge packs with a unique local SHA-1 match in installedAddons retain advisory project and file IDs. Missing and conflicting matches stay unresolved. Neither lookup enables automatic mod updates.

Archive preview records the container hash and shows the number and total size of unpacked files, including metadata. Allow additional space for downloads and temporary copies. Execution reports actual copied game-file counts and bytes. CurseForge/mrpack execution reuses existing download pipelines and may require network access, API keys or manual files. Failures do not publish a partial destination.

Prism and official launcher imports can carry over supported window dimensions. The importer removes Java heap flags from extra options. A valid maximum in M or G supplies the imported memory value when the source has no explicit limit. The desktop still selects launch memory automatically by default.

Unsupported patches or unknown loader versions can block import. Test results apply to the fixtures in the matrix.
