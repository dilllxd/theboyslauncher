Launcher import research, December 6, 2026.

Prism stores instance metadata in instance.cfg and mmc-pack.json. New instances can use minecraft/ while old instances use .minecraft/. Shared icons are outside the instance directory. Portable installations have no universal location. Default data paths and Flatpak paths are documented at https://prismlauncher.org/wiki/getting-started/data-location/ .

MultiMC archive detection requires locating instance.cfg at an arbitrary containing directory, not assuming the archive root is the instance. Source https://github.com/MultiMC/Launcher/blob/develop/launcher/InstanceImportTask.cpp . Installed instances use instance.cfg, mmc-pack.json and .minecraft/.

GDLauncher Carbon uses instance.json and an instance/ game subdirectory. game_configuration.version.release is the Minecraft version and modloaders contains type and version. Memory uses min_mb and max_mb. seconds_played stores time. Source https://raw.githubusercontent.com/gorilla-devs/GDLauncher-Carbon/develop/crates/carbon_platforms/src/gdlauncher/schema/v1.rs and documentation https://gdlauncher.com/docs/instance-folder-anatomy/ .
Carbon app data defaults to gdlauncher_carbon in the normal OS data directory. The runtime defaults to its data/ subdirectory, but runtime_path_override in the app data directory points at moved runtimes. The runtime contains instances/ and gdl_conf.db. The database is not necessary to read individual instance.json metadata. Documentation https://gdlauncher.com/docs/runtime-path-vs-app-data .

Legacy GDLauncher differs from Carbon. Its loader object contains loaderType, mcVersion, loaderVersion, projectID, fileID. timePlayed is in minutes. Research lead https://deepwiki.com/gorilla-devs/GDLauncher/3.1-instance-management references src/app/desktop/utils/getInstances.js .

Modrinth formerly used JSON profile files, then app.db profiles rows, and now uses instances plus instance_content_sets. Never assume profiles remains the current schema. Current applied game version and loader are in instance_content_sets, selected by instances.applied_content_set_id. Launch overrides live as SQLite JSONB in instance_launch_overrides.overrides, so SQL json(overrides) is needed to decode. Schema source https://github.com/modrinth/code/blob/main/packages/app-lib/migrations/20260611120000_instances-content-foundation.sql .
Older profile schema https://github.com/modrinth/code/blob/main/packages/app-lib/migrations/20240711194701_init.sql .
Current model https://raw.githubusercontent.com/modrinth/code/main/packages/app-lib/src/state/instances/model/instance.rs .
The DB is app.db and THESEUS_CONFIG_DIR can relocate app data. Documentation https://docs.modrinth.com/contributing/theseus .
Modrinth can link mods, resource packs, shader packs and data packs to shared objects. For the standard `profiles/<instance>` layout, TBL accepts only a direct link to the matching `store/content/objects/<first two hash digits>/<SHA-512>` file under the same app directory. Preview verifies the object hash. Copy checks the link again and verifies the staged bytes against the preview. Linked worlds and arbitrary linked mods still block import. See Modrinth’s [directory layout](https://github.com/modrinth/code/blob/main/packages/app-lib/src/state/dirs.rs) and [managed paths](https://github.com/modrinth/code/blob/main/packages/app-lib/src/state/content_store/domain/paths.rs).

FTB instance.json fields include mcVersion, modLoader, memory, jvmArgs, jrePath, and totalPlayTime. For older instances loader targets come from .ftbapp/version.json or version.json. Source https://raw.githubusercontent.com/FTBTeam/FTB-App/main/subprocess/src/main/java/dev/ftb/app/data/InstanceJson.java and https://github.com/PrismLauncher/PrismLauncher/blob/develop/launcher/modplatform/import_ftb/PackHelpers.cpp .

ATLauncher instances directly contain game files, not .minecraft/. Instance metadata has launcher submetadata and vanilla version fields. Disabled mods are in disabledmods/ and must stay disabled on import. Source https://github.com/ATLauncher/ATLauncher/blob/master/src/main/java/com/atlauncher/data/Instance.java .

Official Launcher installations are separate launcher_profiles.json entries even when they share a gameDir. A gameDir override is legitimate and may lie outside .minecraft/. lastVersionId may identify a modloader version definition, not a Minecraft version. Read its version JSON and inheritsFrom rather than labeling every official installation vanilla.

Safety and scope decisions.

Copy is the only mode compatible with the requirement never to modify source files. Moving removes source files. Writable links allow later game launches to mutate worlds and options in the original launcher. Both must be explicitly rejected, not silently translated into copy. No account/session/token files or executable pre/post hooks should be imported. Imports should stage privately and publish only after all writes pass, with exclusive destination creation and collision checks. User worlds should not be overwritten just because a display name produces the same slug. Archive paths, symlinks, device files, oversized/unbounded archives and source/destination overlap need rejection. A dry run must not create files in either source or destination.

Verification terminology.

A fixture test proves a parser against the checked-in shape, not against a real installed launcher. A screenshot using preview fixtures proves rendering, not a successful live import. Live network mod identity resolution is separate from copying jars. Do not claim automatic updates merely because a hash sidecar exists.

When a pack references a Java executable that is missing on this computer, import leaves the pack on automatic Java selection. Previously imported packs also fall back during preparation and Play without rewriting their saved settings. An explicit global Java choice still applies.
