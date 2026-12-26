# Importer coverage

See the [format matrix](support.csv) for supported metadata and known gaps. Run the fixtures with `cargo test --locked -p launcher-core --lib imports:: -- --test-threads=1`.

Discovery supports HOME, USERPROFILE, APPDATA, LOCALAPPDATA, XDG_DATA_HOME, XDG_CONFIG_HOME and THESEUS_CONFIG_DIR, common Windows/macOS/Linux roots and selected Flatpak roots. Carbon runtime_path_override and Technic installedPacks custom locations are covered by fixtures. Portable locations can be manually selected. Arbitrary unknown custom launcher roots are not promised to autodetect.

All formats copy game data recursively, including mods, resources, shaders, configs, saves, options, servers and screenshots when present. Symlinks and special files are skipped with warnings. Launcher accounts, executable launch hooks, environment variables, caches and runtime downloads are not imported. Relative Java paths, unavailable global settings and external icons are not normalized or migrated. Existing global/shared Prism icons outside the instance are deliberately not copied. Sources are never intentionally written or moved. Move and link modes are explicitly rejected.

Imported loader pins feed the shared normal Play loader-plan path. Explicit caller loader overrides take precedence. A corrupt matching import pin fails rather than silently choosing latest. Playtime is retained in import-metadata.json rather than a native profile field. Modrinth exact SHA1 identity lookup is best effort with an eight-second overall timeout and unresolved local inventory fallback. This does not implement an updater and does not resolve CurseForge identities.

Archive preview currently inventories the archive container and its SHA256, not individual expanded files or future network downloads. This is stated in preview warnings. Execution reports actual copied game-file counts and bytes. CurseForge/mrpack execution reuses existing download pipelines and may require network access, API keys or manual files. Failures do not publish a partial destination.

Current Modrinth content-store symlinks are skipped, not materialized. Consequently an installation using those links may be incomplete despite current database metadata support. Launcher-patch or unsupported legacy variants fail when exact Minecraft or loader metadata cannot be resolved. No claim of universal FULL launcher compatibility is justified.
