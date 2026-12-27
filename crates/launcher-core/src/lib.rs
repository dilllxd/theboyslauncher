mod accounts;
mod auth;
mod downloads;
mod events;
pub mod imports;
mod java;
mod processes;
mod profiles;
mod settings;
mod storage;
use settings::{default_settings, validate_settings};
pub use settings::{load_settings, save_settings};
use storage::{write_file_atomic, write_private_file_atomic};

pub use accounts::{
    clear_minecraft_session, list_minecraft_accounts, load_minecraft_session,
    remove_minecraft_account, save_minecraft_session, select_minecraft_account,
};
pub use auth::{
    authenticate_and_save_minecraft_session, authenticate_minecraft_session,
    authenticate_with_xbox_live, authorize_xsts_for_minecraft,
    exchange_microsoft_authorization_code, fetch_minecraft_entitlements, fetch_minecraft_profile,
    login_minecraft_with_xbox, microsoft_refresh_requires_sign_in, plan_microsoft_token_exchange,
    refresh_microsoft_oauth_tokens, refresh_saved_minecraft_session, start_microsoft_auth_flow,
    start_microsoft_login, MicrosoftSignInCancelled,
};
pub use downloads::{
    download_item, download_item_matches, execute_download_plan, execute_download_plan_with_bytes,
    execute_download_plan_with_event_callback, plan_download_artifacts, write_download_item_bytes,
    DownloadOutcome,
};
pub use events::LauncherEventLog;
pub use java::{
    discover_java_runtimes, fetch_recommended_java_runtime_manifest, inspect_java_runtime,
    java_runtime_from_version_output, java_runtime_request_from_manifest_entry, parse_java_version,
    recommended_java_runtime_manifest, required_java_major_for_minecraft, select_java_runtime,
};
pub use processes::{
    build_process_command_spec, export_process_log, prepare_process_working_dir, spawn_process,
    ProcessRegistry,
};

use auth::{validate_minecraft_session, validate_usable_stored_minecraft_session};
use downloads::{
    download_http_client, sha1_hex, validate_download_bytes, validate_http_download_url,
};
use java::{
    required_java_major_for_profile_version, select_java_executable_for_launch,
    select_java_executable_for_profile_launch,
};
use processes::process_spawn_args;
pub use profiles::{
    archive_profile, create_profile, create_profile_with_loader_version, delete_profile,
    duplicate_profile, load_profiles, mark_profile_launched, persist_installed_pack_profile,
    update_profile, MAX_MEMORY_MB, MIN_MEMORY_MB,
};
use profiles::{
    persist_imported_profile_at_path, profile_data_dir, profiles_path, validate_profiles,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    env, fs,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, bail, ensure, Context, Result};
use directories::ProjectDirs;
use md5::Md5;
use quick_xml::{events::Event as XmlEvent, Reader as XmlReader};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use shared::{
    bundled_modpack_catalog, bundled_pack_summaries, pack_summary_from_catalog_entry,
    parse_modpack_catalog_json, ActionReceipt, ActionStatus, AppSnapshot,
    DiscoverModpackSearchResult, DownloadItem, DownloadKind, DownloadPlan, ImportCandidate,
    ImportConflictResolution, ImportKind, ImportPlan, ImportPlanItem, ImportPlanItemKind,
    ImportPlanRequest, InstallDiscoveredModpackRequest, JavaRuntimeDownloadRequest, LaunchPlan,
    LauncherAction, LauncherDirectories, LauncherEvent, LauncherEventKind, LauncherOperation,
    LauncherSettings, ManagedProcessState, ManagedProcessSummary, MinecraftSession,
    MinecraftVersionSummary, MinecraftVersionType, ModLoader, ModpackCatalogEntry,
    ModrinthModpackArchiveResolution, ModrinthModpackSearchResult, OperationPlan, PackStatus,
    PackSummary, ProcessCommandSpec, ProcessEnvVar, ProfileSummary, ServerLaunchTarget,
    StoredMinecraftSession,
};
use uuid::Uuid;

const VERSION_MANIFEST_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const COMPAT_JNA_COORDINATE: &str = "net.java.dev.jna:jna:5.14.0";
const COMPAT_JNA_PATH: &str = "net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar";
const COMPAT_JNA_URL: &str =
    "https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar";
const COMPAT_JNA_SHA1: &str = "67bf3eaea4f0718cb376a181a629e5f88fa1c9dd";
const COMPAT_JNA_SIZE: u64 = 1_878_533;
const REMOTE_MODPACK_CATALOG_URL: &str = "https://modpacks.dylan.lol/modpacks.json";
const MODRINTH_SEARCH_URL: &str = "https://api.modrinth.com/v2/search";
const MODRINTH_PROJECT_API_URL: &str = "https://api.modrinth.com/v2/project";
const CURSEFORGE_API_BASE_URL: &str = "https://api.curseforge.com/v1";
const CURSEFORGE_API_KEY_ENV: &str = "THEBOYS_CURSEFORGE_API_KEY";
const ATLAUNCHER_PUBLIC_PACKS_URL: &str = "https://api.atlauncher.com/v1/packs/full/public";
const ATLAUNCHER_DOWNLOAD_BASE_URL: &str = "https://download.nodecdn.net/containers/atl";
const FTB_LEGACY_CDN_BASE_URL: &str = "https://dist.creeper.host/FTB2";
const FTB_PUBLIC_PACK_IDS_URL: &str = "https://api.modpacks.ch/public/modpack/all";
const FTB_PUBLIC_PACK_API_URL: &str = "https://api.modpacks.ch/public/modpack";
const FTB_PUBLIC_PACK_SEARCH_API_URL: &str = "https://api.modpacks.ch/public/modpack/search";
const FTB_PACK_DETAIL_CONCURRENCY: usize = 6;
const TECHNIC_API_BASE_URL: &str = "https://api.technicpack.net";
const TECHNIC_API_BUILD: &str = "multimc";
const TECHNIC_EXACT_METADATA_CONCURRENCY: usize = 4;
const CURSEFORGE_KEYLESS_DISCOVER_PACKS: &[CurseForgeKeylessDiscoverPack] = &[
    CurseForgeKeylessDiscoverPack {
        slug: "enigmatica9expert",
        title: "Enigmatica 9 Expert",
        description: "Expert progression, quests, automation, and long-term server goals.",
        author: "EnigmaticaModpacks",
        game_versions: &["1.19.2"],
        loaders: &["forge"],
    },
    CurseForgeKeylessDiscoverPack {
        slug: "all-the-mods-10",
        title: "All the Mods 10",
        description: "A large kitchen-sink pack for modern modded Minecraft.",
        author: "ATMTeam",
        game_versions: &["1.21.1"],
        loaders: &["neoforge"],
    },
    CurseForgeKeylessDiscoverPack {
        slug: "better-mc-forge-bmc4",
        title: "Better MC [FORGE] - BMC4",
        description: "A polished adventure-focused Forge modpack.",
        author: "SHXRKIE",
        game_versions: &["1.20.1"],
        loaders: &["forge"],
    },
];
const DISCOVER_SEARCH_PROVIDERS: &[&str] = &[
    "curseforge",
    "modrinth",
    "atlauncher",
    "ftb",
    "ftb_legacy",
    "technic",
];
const THEBOYS_USER_AGENT: &str = "TheBoysLauncher/4.0.0-alpha.0";
#[cfg(windows)]
const WINDOWS_WINDOWLESS_PROCESS_FLAGS: u32 = 0x08000000 | 0x00000008;
const METADATA_HTTP_TIMEOUT: Duration = Duration::from_secs(30);

static METADATA_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn metadata_http_client() -> &'static reqwest::Client {
    METADATA_HTTP_CLIENT.get_or_init(|| {
        metadata_http_client_with_timeout(METADATA_HTTP_TIMEOUT)
            .expect("metadata HTTP client configuration should be valid")
    })
}

fn metadata_http_client_with_timeout(timeout: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(timeout).build()?)
}

const IMPORTABLE_PROFILE_PATHS: &[(ImportPlanItemKind, &str)] = &[
    (ImportPlanItemKind::Saves, "saves"),
    (ImportPlanItemKind::Options, "options.txt"),
    (ImportPlanItemKind::ResourcePacks, "resourcepacks"),
    (ImportPlanItemKind::ShaderPacks, "shaderpacks"),
    (ImportPlanItemKind::Screenshots, "screenshots"),
    (ImportPlanItemKind::Config, "config"),
    (ImportPlanItemKind::Mods, "mods"),
];
const CURSEFORGE_MANIFEST_FILE: &str = "manifest.json";
const CURSEFORGE_PROFILE_METADATA_DIR: &str = ".theboys/curseforge";
const CURSEFORGE_PROFILE_MANIFEST_PATH: &str = ".theboys/curseforge/manifest.json";
const MODRINTH_INDEX_FILE: &str = "modrinth.index.json";
const MODRINTH_PROFILE_METADATA_DIR: &str = ".theboys/modrinth";
const MODRINTH_PROFILE_INDEX_PATH: &str = ".theboys/modrinth/modrinth.index.json";

pub fn bootstrap_snapshot() -> Result<AppSnapshot> {
    let directories = prepare_launcher_directories()?;
    let settings = load_settings()?;
    let profiles = load_profiles()?;
    let minecraft_session = load_minecraft_session()?;
    snapshot_from_parts(
        settings,
        directories,
        minecraft_session,
        demo_packs(),
        profiles,
        scan_imports()?,
    )
}

pub async fn bootstrap_snapshot_with_remote_catalog() -> Result<AppSnapshot> {
    let catalog = fetch_modpack_catalog_with_fallback().await;
    let packs = pack_summaries_from_catalog_with_packwiz_versions(catalog).await;
    bootstrap_snapshot_with_packs(packs)
}

pub fn bootstrap_snapshot_with_catalog(catalog: Vec<ModpackCatalogEntry>) -> Result<AppSnapshot> {
    bootstrap_snapshot_with_packs(pack_summaries_from_catalog(catalog))
}

fn bootstrap_snapshot_with_packs(packs: Vec<PackSummary>) -> Result<AppSnapshot> {
    let directories = prepare_launcher_directories()?;
    let settings = load_settings()?;
    let profiles = load_profiles()?;
    let minecraft_session = load_minecraft_session()?;
    snapshot_from_parts(
        settings,
        directories,
        minecraft_session,
        packs,
        profiles,
        scan_imports()?,
    )
}

fn snapshot_from_parts(
    settings: LauncherSettings,
    directories: LauncherDirectories,
    minecraft_session: Option<StoredMinecraftSession>,
    packs: Vec<PackSummary>,
    profiles: Vec<ProfileSummary>,
    imports: Vec<ImportCandidate>,
) -> Result<AppSnapshot> {
    let packs = pack_summaries_with_profile_status(packs, &profiles);
    Ok(AppSnapshot {
        settings,
        directories,
        minecraft_session,
        friends: Vec::new(),
        packs,
        profiles,
        imports,
    })
}

pub fn launch_profile(profile_id: &str) -> Result<ActionReceipt> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    let directories = prepare_launcher_directories()?;
    let settings = load_settings()?;
    let _plan = build_offline_launch_plan(profile_id, &settings, &directories)?;

    Ok(receipt(
        LauncherAction::LaunchProfile,
        Some(profile_id.to_owned()),
        "Offline launch plan prepared and queued.",
    ))
}

pub fn install_pack(pack_id: &str) -> Result<ActionReceipt> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let _plan = plan_install_pack(pack_id)?;
    Ok(receipt(
        LauncherAction::InstallPack,
        Some(pack_id.to_owned()),
        "Pack install planned and queued.",
    ))
}

pub async fn install_pack_with_remote_catalog(pack_id: &str) -> Result<ActionReceipt> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let _plan = plan_install_pack_with_remote_catalog(pack_id).await?;
    Ok(receipt(
        LauncherAction::InstallPack,
        Some(pack_id.to_owned()),
        "Pack install planned and queued.",
    ))
}

pub fn repair_profile(profile_id: &str) -> Result<ActionReceipt> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    let _plan = plan_repair_profile(profile_id)?;
    Ok(receipt(
        LauncherAction::RepairProfile,
        Some(profile_id.to_owned()),
        "Profile setup planned and queued.",
    ))
}

pub fn scan_imports() -> Result<Vec<ImportCandidate>> {
    scan_imports_in_roots(default_import_roots())
}

pub fn scan_imports_in_roots(
    roots: impl IntoIterator<Item = PathBuf>,
) -> Result<Vec<ImportCandidate>> {
    let mut candidates = BTreeMap::new();

    for root in roots {
        scan_prism_like_instances(
            &root.join("PrismLauncher").join("instances"),
            ImportKind::Prism,
            "Prism Launcher",
            &mut candidates,
        )?;
        scan_prism_like_instances(
            &root.join("MultiMC").join("instances"),
            ImportKind::Multimc,
            "MultiMC",
            &mut candidates,
        )?;
        scan_prism_like_instances(
            &root.join("GDLauncher_next").join("instances"),
            ImportKind::Gdlauncher,
            "GDLauncher",
            &mut candidates,
        )?;
        scan_prism_like_instances(
            &root.join("ATLauncher").join("instances"),
            ImportKind::Atlauncher,
            "ATLauncher",
            &mut candidates,
        )?;
        scan_prism_like_instances(
            &root.join(".ftba").join("instances"),
            ImportKind::FtbApp,
            "FTB App",
            &mut candidates,
        )?;
        scan_official_minecraft(&root.join(".minecraft"), &mut candidates)?;
    }

    Ok(candidates.into_values().collect())
}

pub fn plan_profile_import(request: ImportPlanRequest) -> Result<ImportPlan> {
    let directories = prepare_launcher_directories()?;
    build_import_plan(request, &directories)
}

pub fn build_import_plan(
    request: ImportPlanRequest,
    directories: &LauncherDirectories,
) -> Result<ImportPlan> {
    let source_path = PathBuf::from(request.source_path.trim());
    ensure!(!request.name.trim().is_empty(), "import name is required");
    ensure!(
        !request.source_path.trim().is_empty(),
        "import source path is required"
    );
    ensure!(
        source_path.is_dir(),
        "import source path must be a directory"
    );

    let profile_id = profile_id_from_name(&request.name);
    let destination_path = PathBuf::from(&directories.data_dir)
        .join("profiles")
        .join(&profile_id);
    let mut items = Vec::new();

    let source_data_path = import_data_root(&source_path);
    for (kind, relative_path) in IMPORTABLE_PROFILE_PATHS {
        let source = source_data_path.join(relative_path);
        let destination = destination_path.join(relative_path);
        let (mut file_count, mut total_bytes) = (0, 0);
        collect_import_path_metadata(&source, &mut file_count, &mut total_bytes, &mut None);
        items.push(ImportPlanItem {
            kind: kind.clone(),
            source: display_path(&source),
            destination: display_path(&destination),
            exists: source.exists(),
            destination_exists: destination.exists(),
            resolution: None,
            file_count: Some(file_count),
            total_bytes: Some(total_bytes),
        });
    }

    Ok(ImportPlan {
        profile_id,
        profile_name: request.name,
        source_path: display_path(&source_path),
        destination_path: display_path(&destination_path),
        detected_loader: detect_import_loader(&source_path),
        detected_game_version: detect_import_game_version(&source_path),
        items,
    })
}

#[derive(Clone, Debug)]
pub struct CurseForgeModpackArchiveInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub overrides_dir: String,
    pub mod_download_plan: DownloadPlan,
}

#[derive(Clone, Debug)]
pub struct ModrinthModpackArchiveInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub file_download_plan: DownloadPlan,
}

#[derive(Clone, Debug)]
pub struct FtbModpackInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub file_download_plan: DownloadPlan,
}

#[derive(Clone, Debug)]
pub struct AtlauncherModpackInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub file_download_plan: DownloadPlan,
    pub extract_archives: Vec<AtlauncherExtractArchivePlan>,
}

#[derive(Clone, Debug)]
pub struct AtlauncherExtractArchivePlan {
    pub archive_path: PathBuf,
    pub destination_dir: PathBuf,
    pub strip_prefix: Option<String>,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct CurseForgeModpackDownloadPlan {
    pub project_id: u64,
    pub file_id: u64,
    pub name: String,
    pub file_name: String,
    pub archive_download_plan: DownloadPlan,
    pub archive_path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct FtbLegacyModpackDownloadPlan {
    pub name: String,
    pub feed_kind: String,
    pub directory: String,
    pub file_name: String,
    pub minecraft_version: String,
    pub pack_version: String,
    pub archive_download_plan: DownloadPlan,
    pub archive_path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct FtbLegacyModpackArchiveInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TechnicModpackDownloadPlan {
    pub slug: String,
    pub name: String,
    pub minecraft_version: String,
    pub pack_version: Option<String>,
    pub archive_download_plan: DownloadPlan,
    pub archive_path: PathBuf,
    pub module_archive_paths: Vec<PathBuf>,
    pub source_kind: TechnicModpackDownloadKind,
}

#[derive(Clone, Debug)]
pub struct TechnicModpackArchiveInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub archive_path: PathBuf,
    pub module_archive_paths: Vec<PathBuf>,
    pub source_kind: TechnicModpackDownloadKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TechnicModpackDownloadKind {
    DirectZip,
    SolderModules,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CurseForgeModpackManifest {
    name: String,
    version: Option<String>,
    minecraft: CurseForgeMinecraftManifest,
    manifest_type: String,
    manifest_version: u32,
    #[serde(default)]
    files: Vec<CurseForgeManifestFile>,
    #[serde(default = "default_curseforge_overrides_dir")]
    overrides: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CurseForgeMinecraftManifest {
    version: String,
    #[serde(default)]
    mod_loaders: Vec<CurseForgeModLoaderManifest>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CurseForgeModLoaderManifest {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CurseForgeManifestFile {
    #[serde(alias = "projectID")]
    project_id: u64,
    #[serde(alias = "fileID")]
    file_id: u64,
    #[serde(default, alias = "fileName")]
    file_name: Option<String>,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default = "default_true")]
    required: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModrinthModpackIndex {
    format_version: u32,
    game: String,
    name: String,
    version_id: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    files: Vec<ModrinthIndexFile>,
    dependencies: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModrinthIndexFile {
    path: String,
    hashes: ModrinthIndexFileHashes,
    #[serde(default)]
    env: Option<ModrinthIndexFileEnv>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    file_size: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
struct ModrinthIndexFileEnv {
    #[serde(default)]
    client: Option<String>,
    #[serde(default)]
    server: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct ModrinthIndexFileHashes {
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    sha512: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_curseforge_overrides_dir() -> String {
    "overrides".to_owned()
}

pub fn build_curseforge_modpack_archive_install_plan(
    archive_path: &Path,
    requested_name: Option<&str>,
    directories: &LauncherDirectories,
) -> Result<CurseForgeModpackArchiveInstallPlan> {
    let manifest = read_curseforge_modpack_manifest_from_archive(archive_path)?;
    let profile_name = requested_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| manifest.name.trim());
    ensure!(
        !profile_name.is_empty(),
        "CurseForge modpack name is required"
    );
    let profile_id = profile_id_from_name(profile_name);
    ensure_safe_path_segment(&profile_id, "profile id")?;
    let (loader, loader_version) = curseforge_primary_modloader(&manifest)?;
    let profile_root = profile_data_dir(directories, &profile_id)?;
    let mod_download_plan =
        build_curseforge_modpack_mod_download_plan(&manifest, &profile_id, &profile_root)?;
    let installed_pack_version = manifest
        .version
        .as_deref()
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .map(str::to_owned);

    Ok(CurseForgeModpackArchiveInstallPlan {
        profile: ProfileSummary {
            id: profile_id,
            name: profile_name.to_owned(),
            loader,
            game_version: manifest.minecraft.version.trim().to_owned(),
            installed_pack_version,
            last_played: None,
            memory_mb: default_settings().max_memory_mb.max(6144),
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        },
        loader_version,
        overrides_dir: manifest.overrides,
        mod_download_plan,
    })
}

pub async fn resolve_curseforge_modpack_mod_download_plan(
    archive_path: &Path,
    plan: &CurseForgeModpackArchiveInstallPlan,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let manifest = read_curseforge_modpack_manifest_from_archive(archive_path)?;
    let profile_root = profile_data_dir(directories, &plan.profile.id)?;
    let Ok(api_key) = curseforge_api_key() else {
        return Ok(plan.mod_download_plan.clone());
    };
    build_curseforge_modpack_mod_download_plan_with_api(
        &manifest,
        &plan.profile.id,
        &profile_root,
        &api_key,
    )
    .await
}

pub fn extract_curseforge_modpack_archive(
    archive_path: &Path,
    plan: &CurseForgeModpackArchiveInstallPlan,
    directories: &LauncherDirectories,
) -> Result<OperationPlan> {
    validate_profiles(std::slice::from_ref(&plan.profile))?;
    let profile_root = profile_data_dir(directories, &plan.profile.id)?;
    fs::create_dir_all(&profile_root)?;

    let manifest = read_curseforge_modpack_manifest_from_archive(archive_path)?;
    let metadata_dir = profile_root.join(CURSEFORGE_PROFILE_METADATA_DIR);
    fs::create_dir_all(&metadata_dir)?;
    fs::write(
        profile_root.join(CURSEFORGE_PROFILE_MANIFEST_PATH),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    extract_curseforge_overrides_from_archive(archive_path, &profile_root, &plan.overrides_dir)?;

    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::ImportProfile,
        subject_id: plan.profile.id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!("Prepared CurseForge modpack {}", plan.profile.name),
                Some(20),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                "Copied modpack overrides and saved the CurseForge manifest.",
                Some(100),
            ),
        ],
    })
}

fn read_curseforge_modpack_manifest_from_archive(
    archive_path: &Path,
) -> Result<CurseForgeModpackManifest> {
    let file = fs::File::open(archive_path).with_context(|| {
        format!(
            "failed to open CurseForge archive {}",
            display_path(archive_path)
        )
    })?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut manifest_entry = archive
        .by_name(CURSEFORGE_MANIFEST_FILE)
        .map_err(|_| anyhow!("CurseForge archive is missing manifest.json"))?;
    let mut body = String::new();
    manifest_entry.read_to_string(&mut body)?;
    let manifest = serde_json::from_str::<CurseForgeModpackManifest>(&body)?;
    validate_curseforge_manifest(&manifest)?;
    Ok(manifest)
}

fn validate_curseforge_manifest(manifest: &CurseForgeModpackManifest) -> Result<()> {
    ensure!(
        manifest.manifest_type == "minecraftModpack",
        "CurseForge manifestType must be minecraftModpack"
    );
    ensure!(
        manifest.manifest_version == 1,
        "unsupported CurseForge manifestVersion {}",
        manifest.manifest_version
    );
    ensure!(
        !manifest.name.trim().is_empty(),
        "CurseForge pack name is required"
    );
    ensure!(
        looks_like_minecraft_version(&manifest.minecraft.version),
        "CurseForge pack has unsupported Minecraft version '{}'",
        manifest.minecraft.version
    );
    ensure_safe_relative_path(&manifest.overrides, "CurseForge overrides path")?;
    for file in &manifest.files {
        if file.required {
            ensure!(file.project_id > 0, "CurseForge project id is required");
            ensure!(file.file_id > 0, "CurseForge file id is required");
            if let Some(url) = curseforge_manifest_file_direct_download_url(file) {
                validate_http_download_url(url)?;
            }
            if let Some(file_name) = file.file_name.as_deref() {
                ensure_safe_path_segment(file_name.trim(), "CurseForge mod filename")?;
            }
        }
    }
    Ok(())
}

fn curseforge_primary_modloader(
    manifest: &CurseForgeModpackManifest,
) -> Result<(ModLoader, Option<String>)> {
    let loader = manifest
        .minecraft
        .mod_loaders
        .iter()
        .find(|loader| loader.primary)
        .or_else(|| manifest.minecraft.mod_loaders.first());
    let Some(loader) = loader else {
        return Ok((ModLoader::Vanilla, None));
    };
    let (kind, version) = loader
        .id
        .split_once('-')
        .ok_or_else(|| anyhow!("CurseForge modLoader id '{}' is invalid", loader.id))?;
    let mod_loader = match kind.to_ascii_lowercase().as_str() {
        "forge" => ModLoader::Forge,
        "neoforge" | "neoforged" => ModLoader::Neoforge,
        "fabric" => ModLoader::Fabric,
        "quilt" => ModLoader::Quilt,
        other => return Err(anyhow!("unsupported CurseForge modLoader '{other}'")),
    };
    ensure_safe_path_segment(version, "CurseForge modloader version")?;
    Ok((mod_loader, Some(version.to_owned())))
}

fn build_curseforge_modpack_mod_download_plan(
    manifest: &CurseForgeModpackManifest,
    profile_id: &str,
    profile_root: &Path,
) -> Result<DownloadPlan> {
    let mods_dir = profile_root.join("mods");
    let mut items = Vec::new();
    for file in manifest.files.iter().filter(|file| file.required) {
        let url = curseforge_manifest_file_download_url(file)?;
        let filename = curseforge_manifest_file_destination_name(file, &url)?;
        ensure_safe_path_segment(&filename, "CurseForge mod filename")?;
        let destination = mods_dir.join(filename);
        ensure!(
            path_starts_with(&destination, profile_root),
            "CurseForge mod destination is outside the profile directory"
        );
        items.push(DownloadItem {
            id: format!("curseforge-mod-{}-{}", file.project_id, file.file_id),
            kind: DownloadKind::PackFile,
            url: url.to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&destination),
        });
    }

    Ok(DownloadPlan {
        version_id: format!("{profile_id}-curseforge-mods"),
        items,
    })
}

async fn build_curseforge_modpack_mod_download_plan_with_api(
    manifest: &CurseForgeModpackManifest,
    profile_id: &str,
    profile_root: &Path,
    api_key: &str,
) -> Result<DownloadPlan> {
    let required_files = manifest
        .files
        .iter()
        .filter(|file| file.required)
        .collect::<Vec<_>>();
    let file_ids = required_files
        .iter()
        .map(|file| file.file_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let resolved_files = fetch_curseforge_files(api_key, &file_ids).await?;
    let mods_dir = profile_root.join("mods");
    let mut items = Vec::new();
    for file in required_files {
        let item = if let Some(resolved) = resolved_files.get(&file.file_id) {
            curseforge_manifest_download_item_from_resolved_file(
                file,
                resolved,
                profile_root,
                &mods_dir,
            )?
        } else {
            curseforge_manifest_download_item(file, profile_root, &mods_dir)?
        };
        items.push(item);
    }

    Ok(DownloadPlan {
        version_id: format!("{profile_id}-curseforge-mods"),
        items,
    })
}

async fn fetch_curseforge_files(
    api_key: &str,
    file_ids: &[u64],
) -> Result<HashMap<u64, CurseForgeFileResponse>> {
    let mut files = HashMap::new();
    for chunk in file_ids.chunks(50) {
        if chunk.is_empty() {
            continue;
        }
        let response = metadata_http_client()
            .post(format!("{CURSEFORGE_API_BASE_URL}/mods/files"))
            .header("User-Agent", THEBOYS_USER_AGENT)
            .header("x-api-key", api_key)
            .header("Cache-Control", "no-cache")
            .header("Pragma", "no-cache")
            .json(&serde_json::json!({ "fileIds": chunk }))
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.text().await?;
        ensure!(
            status == 200,
            "CurseForge file batch request failed with HTTP {status}"
        );
        let envelope = serde_json::from_str::<CurseForgeFilesEnvelope>(&body)?;
        for file in envelope.data {
            files.insert(file.id, file);
        }
    }
    Ok(files)
}

fn curseforge_manifest_download_item(
    file: &CurseForgeManifestFile,
    profile_root: &Path,
    mods_dir: &Path,
) -> Result<DownloadItem> {
    let url = curseforge_manifest_file_download_url(file)?;
    let filename = curseforge_manifest_file_destination_name(file, &url)?;
    curseforge_manifest_download_item_from_parts(file, &filename, url, None, profile_root, mods_dir)
}

fn curseforge_manifest_download_item_from_resolved_file(
    manifest_file: &CurseForgeManifestFile,
    resolved: &CurseForgeFileResponse,
    profile_root: &Path,
    mods_dir: &Path,
) -> Result<DownloadItem> {
    let file_name = resolved
        .file_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| manifest_file.file_name.as_deref().map(str::trim))
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "CurseForge file {} is missing a resolved file name",
                manifest_file.file_id
            )
        })?;
    let url = resolved
        .download_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
        .unwrap_or(curseforge_public_file_download_url(
            manifest_file.project_id,
            manifest_file.file_id,
        )?);
    validate_http_download_url(&url)?;
    ensure!(
        url.starts_with("https://"),
        "CurseForge mod file URL must use HTTPS"
    );
    curseforge_manifest_download_item_from_parts(
        manifest_file,
        file_name,
        url,
        Some(resolved),
        profile_root,
        mods_dir,
    )
}

fn curseforge_manifest_download_item_from_parts(
    file: &CurseForgeManifestFile,
    file_name: &str,
    url: String,
    resolved: Option<&CurseForgeFileResponse>,
    profile_root: &Path,
    mods_dir: &Path,
) -> Result<DownloadItem> {
    ensure_safe_path_segment(file_name, "CurseForge mod filename")?;
    let destination = mods_dir.join(file_name);
    ensure!(
        path_starts_with(&destination, profile_root),
        "CurseForge mod destination is outside the profile directory"
    );
    Ok(DownloadItem {
        id: format!("curseforge-mod-{}-{}", file.project_id, file.file_id),
        kind: DownloadKind::PackFile,
        url,
        sha1: resolved.and_then(|file| curseforge_file_hash(file, 1)),
        sha256: None,
        sha512: None,
        md5: resolved.and_then(|file| curseforge_file_hash(file, 2)),
        murmur2: None,
        size: resolved.and_then(|file| file.file_length),
        destination: display_path(&destination),
    })
}

fn curseforge_manifest_file_download_url(file: &CurseForgeManifestFile) -> Result<String> {
    if let Some(url) = curseforge_manifest_file_direct_download_url(file) {
        validate_http_download_url(url)?;
        return Ok(url.to_owned());
    }
    curseforge_public_file_download_url(file.project_id, file.file_id)
}

fn curseforge_manifest_file_destination_name(
    file: &CurseForgeManifestFile,
    url: &str,
) -> Result<String> {
    if let Some(file_name) = file
        .file_name
        .as_deref()
        .map(str::trim)
        .filter(|file_name| !file_name.is_empty())
    {
        ensure_safe_path_segment(file_name, "CurseForge mod filename")?;
        return Ok(file_name.to_owned());
    }
    if curseforge_manifest_file_direct_download_url(file).is_some() {
        return filename_from_download_url(url);
    }
    Ok(format!(
        "curseforge-{}-{}.jar",
        file.project_id, file.file_id
    ))
}

fn curseforge_manifest_file_direct_download_url(file: &CurseForgeManifestFile) -> Option<&str> {
    file.download_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
}

fn curseforge_public_file_download_url(project_id: u64, file_id: u64) -> Result<String> {
    ensure!(project_id > 0, "CurseForge project id is required");
    ensure!(file_id > 0, "CurseForge file id is required");
    Ok(format!(
        "https://www.curseforge.com/api/v1/mods/{project_id}/files/{file_id}/download"
    ))
}

fn filename_from_download_url(url: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(url.trim())
        .map_err(|error| anyhow!("download URL '{url}' is invalid: {error}"))?;
    let segment = parsed
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|segment| !segment.trim().is_empty())
        .ok_or_else(|| anyhow!("download URL '{url}' does not include a file name"))?;
    percent_decode_url_path_segment(segment)
}

fn percent_decode_url_path_segment(segment: &str) -> Result<String> {
    let bytes = segment.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            ensure!(
                index + 2 < bytes.len(),
                "URL path segment has incomplete percent escape"
            );
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3])?;
            let value = u8::from_str_radix(hex, 16)
                .map_err(|_| anyhow!("URL path segment has invalid percent escape"))?;
            output.push(value);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output)
        .map_err(|error| anyhow!("URL path segment is not valid UTF-8: {error}"))
}

fn extract_curseforge_overrides_from_archive(
    archive_path: &Path,
    profile_root: &Path,
    overrides_dir: &str,
) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let overrides_prefix = format!("{}/", overrides_dir.trim_end_matches('/'));
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw_name = entry.name().replace('\\', "/");
        if !raw_name.starts_with(&overrides_prefix) || raw_name == overrides_prefix {
            continue;
        }
        let relative = raw_name
            .strip_prefix(&overrides_prefix)
            .ok_or_else(|| anyhow!("override entry prefix mismatch"))?;
        if relative.is_empty() {
            continue;
        }
        ensure_safe_relative_path(relative.trim_end_matches('/'), "CurseForge override path")?;
        let destination = profile_root.join(relative);
        ensure!(
            path_starts_with(&destination, profile_root),
            "CurseForge override destination is outside the profile directory"
        );
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
        } else {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = fs::File::create(&destination)?;
            std::io::copy(&mut entry, &mut output)?;
        }
    }
    Ok(())
}

fn local_curseforge_loader_version_for_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<Option<String>> {
    let manifest_path =
        profile_data_dir(directories, &profile.id)?.join(CURSEFORGE_PROFILE_MANIFEST_PATH);
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let manifest = serde_json::from_slice::<CurseForgeModpackManifest>(&fs::read(manifest_path)?)?;
    let (loader, version) = curseforge_primary_modloader(&manifest)?;
    if loader == profile.loader {
        return Ok(version);
    }
    Ok(None)
}

pub fn modpack_archive_contains_modrinth_index(archive_path: &Path) -> Result<bool> {
    let file = fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let contains_index = archive.by_name(MODRINTH_INDEX_FILE).is_ok();
    Ok(contains_index)
}

pub fn build_modrinth_modpack_archive_install_plan(
    archive_path: &Path,
    requested_name: Option<&str>,
    directories: &LauncherDirectories,
) -> Result<ModrinthModpackArchiveInstallPlan> {
    let index = read_modrinth_modpack_index_from_archive(archive_path)?;
    let profile_name = requested_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| index.name.trim());
    ensure!(
        !profile_name.is_empty(),
        "Modrinth modpack name is required"
    );
    let profile_id = profile_id_from_name(profile_name);
    ensure_safe_path_segment(&profile_id, "profile id")?;
    let minecraft_version = modrinth_minecraft_version(&index)?;
    let (loader, loader_version) = modrinth_primary_modloader(&index)?;
    let profile_root = profile_data_dir(directories, &profile_id)?;
    let file_download_plan =
        build_modrinth_modpack_file_download_plan(&index, &profile_id, &profile_root)?;
    let installed_pack_version = index.version_id.trim();
    let installed_pack_version =
        (!installed_pack_version.is_empty()).then(|| installed_pack_version.to_owned());

    Ok(ModrinthModpackArchiveInstallPlan {
        profile: ProfileSummary {
            id: profile_id,
            name: profile_name.to_owned(),
            loader,
            game_version: minecraft_version,
            installed_pack_version,
            last_played: None,
            memory_mb: default_settings().max_memory_mb.max(6144),
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        },
        loader_version,
        file_download_plan,
    })
}

pub fn extract_modrinth_modpack_archive(
    archive_path: &Path,
    plan: &ModrinthModpackArchiveInstallPlan,
    directories: &LauncherDirectories,
) -> Result<OperationPlan> {
    validate_profiles(std::slice::from_ref(&plan.profile))?;
    let profile_root = profile_data_dir(directories, &plan.profile.id)?;
    fs::create_dir_all(&profile_root)?;

    let index = read_modrinth_modpack_index_from_archive(archive_path)?;
    let metadata_dir = profile_root.join(MODRINTH_PROFILE_METADATA_DIR);
    fs::create_dir_all(&metadata_dir)?;
    fs::write(
        profile_root.join(MODRINTH_PROFILE_INDEX_PATH),
        serde_json::to_vec_pretty(&index)?,
    )?;
    extract_modrinth_overrides_from_archive(archive_path, &profile_root)?;

    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::ImportProfile,
        subject_id: plan.profile.id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!("Prepared Modrinth modpack {}", plan.profile.name),
                Some(20),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                "Copied Modrinth overrides and saved the Modrinth index.",
                Some(100),
            ),
        ],
    })
}

fn read_modrinth_modpack_index_from_archive(archive_path: &Path) -> Result<ModrinthModpackIndex> {
    let file = fs::File::open(archive_path).with_context(|| {
        format!(
            "failed to open Modrinth archive {}",
            display_path(archive_path)
        )
    })?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut index_entry = archive
        .by_name(MODRINTH_INDEX_FILE)
        .map_err(|_| anyhow!("Modrinth archive is missing modrinth.index.json"))?;
    let mut body = String::new();
    index_entry.read_to_string(&mut body)?;
    let index = serde_json::from_str::<ModrinthModpackIndex>(&body)?;
    validate_modrinth_index(&index)?;
    Ok(index)
}

fn validate_modrinth_index(index: &ModrinthModpackIndex) -> Result<()> {
    ensure!(
        index.format_version == 1,
        "unsupported Modrinth formatVersion {}",
        index.format_version
    );
    ensure!(
        index.game.trim().eq_ignore_ascii_case("minecraft"),
        "Modrinth archive game must be minecraft"
    );
    ensure!(
        !index.name.trim().is_empty(),
        "Modrinth pack name is required"
    );
    modrinth_minecraft_version(index)?;
    modrinth_primary_modloader(index)?;
    for file in &index.files {
        ensure_safe_relative_path(file.path.trim(), "Modrinth file path")?;
        if !modrinth_index_file_applies_to_client(file) {
            continue;
        }
        let url = modrinth_index_file_download_url(file)?;
        validate_http_download_url(&url)?;
    }
    Ok(())
}

fn modrinth_minecraft_version(index: &ModrinthModpackIndex) -> Result<String> {
    let version = index
        .dependencies
        .get("minecraft")
        .map(String::as_str)
        .unwrap_or(index.version_id.as_str())
        .trim();
    ensure!(
        looks_like_minecraft_version(version),
        "Modrinth pack has unsupported Minecraft version '{version}'"
    );
    Ok(version.to_owned())
}

fn modrinth_primary_modloader(index: &ModrinthModpackIndex) -> Result<(ModLoader, Option<String>)> {
    for (dependency, loader) in [
        ("forge", ModLoader::Forge),
        ("neoforge", ModLoader::Neoforge),
        ("fabric-loader", ModLoader::Fabric),
        ("quilt-loader", ModLoader::Quilt),
    ] {
        if let Some(version) = index.dependencies.get(dependency) {
            let version = version.trim();
            ensure!(
                !version.is_empty(),
                "Modrinth dependency '{dependency}' version is required"
            );
            ensure_safe_path_segment(version, "Modrinth modloader version")?;
            return Ok((loader, Some(version.to_owned())));
        }
    }
    Ok((ModLoader::Vanilla, None))
}

fn build_modrinth_modpack_file_download_plan(
    index: &ModrinthModpackIndex,
    profile_id: &str,
    profile_root: &Path,
) -> Result<DownloadPlan> {
    let mut items = Vec::new();
    for file in index
        .files
        .iter()
        .filter(|file| modrinth_index_file_applies_to_client(file))
    {
        let relative_path = file.path.trim();
        ensure_safe_relative_path(relative_path, "Modrinth file path")?;
        let destination = profile_root.join(relative_path);
        ensure!(
            path_starts_with(&destination, profile_root),
            "Modrinth file destination is outside the profile directory"
        );
        items.push(DownloadItem {
            id: format!("modrinth-file-{}", download_item_safe_id(relative_path)),
            kind: DownloadKind::PackFile,
            url: modrinth_index_file_download_url(file)?,
            sha1: normalized_optional_hash(file.hashes.sha1.as_deref()),
            sha256: normalized_optional_hash(file.hashes.sha256.as_deref()),
            sha512: normalized_optional_hash(file.hashes.sha512.as_deref()),
            md5: None,
            murmur2: None,
            size: file.file_size,
            destination: display_path(&destination),
        });
    }

    Ok(DownloadPlan {
        version_id: format!("{profile_id}-modrinth-files"),
        items,
    })
}

fn modrinth_index_file_applies_to_client(file: &ModrinthIndexFile) -> bool {
    let Some(env) = file.env.as_ref() else {
        return true;
    };
    !matches!(
        env.client.as_deref().map(str::trim),
        Some("unsupported") | Some("optional")
    )
}

fn modrinth_index_file_download_url(file: &ModrinthIndexFile) -> Result<String> {
    file.downloads
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .find(|url| !url.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("Modrinth file '{}' has no download URL", file.path))
}

fn normalized_optional_hash(hash: Option<&str>) -> Option<String> {
    hash.map(str::trim)
        .filter(|hash| !hash.is_empty())
        .map(|hash| hash.to_ascii_lowercase())
}

fn download_item_safe_id(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_owned()
}

fn extract_modrinth_overrides_from_archive(archive_path: &Path, profile_root: &Path) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw_name = entry.name().replace('\\', "/");
        let Some(relative) = raw_name
            .strip_prefix("overrides/")
            .or_else(|| raw_name.strip_prefix("client-overrides/"))
        else {
            continue;
        };
        if relative.is_empty() {
            continue;
        }
        ensure_safe_relative_path(relative.trim_end_matches('/'), "Modrinth override path")?;
        let destination = profile_root.join(relative);
        ensure!(
            path_starts_with(&destination, profile_root),
            "Modrinth override destination is outside the profile directory"
        );
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
        } else {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = fs::File::create(&destination)?;
            std::io::copy(&mut entry, &mut output)?;
        }
    }
    Ok(())
}

pub fn execute_import_plan(plan: &ImportPlan) -> Result<OperationPlan> {
    ensure!(!plan.profile_id.trim().is_empty(), "profile_id is required");
    ensure!(
        !plan.destination_path.trim().is_empty(),
        "import destination path is required"
    );
    let source_root = PathBuf::from(&plan.source_path);
    let destination_root = PathBuf::from(&plan.destination_path);
    ensure!(
        source_root.is_dir(),
        "import source path must be a directory"
    );

    let source_data = import_data_root(&source_root);
    ensure!(
        fs::symlink_metadata(&source_data)?.is_dir()
            && !fs::symlink_metadata(&destination_root).is_ok_and(|m| m.is_symlink()),
        "Linked instance folders are not supported."
    );
    let from = source_root.canonicalize()?;
    let to = imports::absolute_resolved(&destination_root)?;
    ensure!(
        !to.starts_with(&from) && !from.starts_with(&to),
        "Choose a separate folder for the imported pack."
    );

    let operation_id = Uuid::new_v4();
    let mut events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("Import queued for {}", plan.profile_name),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            "Validated import plan boundaries.",
            Some(20),
        ),
    ];

    let copyable_items = plan
        .items
        .iter()
        .filter(|item| item.exists)
        .collect::<Vec<_>>();
    let total = copyable_items.len().max(1);
    for (index, item) in copyable_items.iter().enumerate() {
        let source = PathBuf::from(&item.source);
        let mut destination = PathBuf::from(&item.destination);
        ensure!(
            IMPORTABLE_PROFILE_PATHS
                .iter()
                .any(|(kind, name)| kind == &item.kind
                    && source == source_data.join(name)
                    && destination == destination_root.join(name)),
            "The import source has changed. Preview the pack again."
        );
        let destination_conflicts = item.destination_exists || destination.try_exists()?;
        let resolution = item.resolution.as_ref().filter(|_| destination_conflicts);
        let skipped = matches!(resolution, Some(ImportConflictResolution::Skip));
        match resolution {
            Some(ImportConflictResolution::Skip) => {}
            Some(ImportConflictResolution::Overwrite) => {
                replace_import_item(&source, &destination)?
            }
            Some(ImportConflictResolution::Rename) => {
                destination = next_available_import_destination(&destination)?;
                copy_path_recursively(&source, &destination)?;
            }
            _ if destination_conflicts => bail!(
                "import item destination already exists: {}",
                item.destination
            ),
            _ => copy_path_recursively(&source, &destination)?,
        }
        let progress = 25 + (((index + 1) * 60) / total) as u8;
        let message = if skipped {
            format!("Skipped existing {}.", import_plan_item_label(&item.kind))
        } else if matches!(resolution, Some(ImportConflictResolution::Rename)) {
            format!(
                "Copied {} to renamed destination.",
                import_plan_item_label(&item.kind)
            )
        } else {
            format!("Copied {}.", import_plan_item_label(&item.kind))
        };
        events.push(operation_event(
            operation_id,
            LauncherEventKind::Downloading,
            message,
            Some(progress.min(85)),
        ));
    }

    events.push(operation_event(
        operation_id,
        LauncherEventKind::Verifying,
        "Verified imported profile files are staged in the new launcher directory.",
        Some(90),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        "Import completed without modifying the source profile.",
        Some(100),
    ));

    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::ImportProfile,
        subject_id: plan.profile_id.clone(),
        events,
    })
}

pub fn execute_import_plan_and_persist_profile(plan: &ImportPlan) -> Result<OperationPlan> {
    let operation = execute_import_plan(plan)?;
    persist_imported_profile_at_path(&profiles_path()?, plan)?;
    Ok(operation)
}

pub fn plan_install_pack(pack_id: &str) -> Result<OperationPlan> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let pack = bundled_pack_summaries()
        .into_iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let pack = pack_summaries_with_profile_status(vec![pack], &demo_profiles())
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    Ok(build_install_operation_plan(&pack))
}

pub fn plan_install_pack_from_catalog(
    pack_id: &str,
    catalog: &[ModpackCatalogEntry],
) -> Result<OperationPlan> {
    plan_install_pack_from_catalog_with_profiles(pack_id, catalog, &[])
}

pub fn plan_install_pack_from_catalog_with_profiles(
    pack_id: &str,
    catalog: &[ModpackCatalogEntry],
    profiles: &[ProfileSummary],
) -> Result<OperationPlan> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let pack = catalog
        .iter()
        .find(|pack| pack.id == pack_id)
        .cloned()
        .map(pack_summary_from_catalog_entry)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let pack = pack_summaries_with_profile_status(vec![pack], profiles)
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    Ok(build_install_operation_plan(&pack))
}

pub async fn plan_install_pack_with_remote_catalog(pack_id: &str) -> Result<OperationPlan> {
    let catalog = fetch_modpack_catalog_with_fallback().await;
    let profiles = load_profiles()?;
    let packs = pack_summaries_from_catalog_with_packwiz_versions(catalog).await;
    let pack = packs
        .into_iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let pack = pack_summaries_with_profile_status(vec![pack], &profiles)
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    Ok(build_install_operation_plan(&pack))
}

pub fn pack_install_game_version(pack_id: &str) -> Result<String> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    pack_install_game_version_from_catalog(pack_id, &demo_packs(), &demo_profiles())
}

pub fn profile_repair_game_version(profile_id: &str) -> Result<String> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    profile_game_version_from_profiles(profile_id, &load_profiles()?)
}

pub fn build_install_auxiliary_download_plan(
    pack_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let packs = demo_packs();
    let profiles = demo_profiles();
    build_install_auxiliary_download_plan_from_catalog(pack_id, &packs, &profiles, directories)
}

pub fn build_install_auxiliary_download_plan_for_pack_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!profile.id.trim().is_empty(), "profile id is required");
    let mut plan = build_curated_pack_file_download_plan(&profile.id, directories)?;
    if profile.loader != ModLoader::Vanilla {
        append_modloader_items_for_profile(&mut plan, profile, directories)?;
    }
    Ok(plan)
}

pub fn build_repair_auxiliary_download_plan(
    profile_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    let profile = load_profiles()?
        .into_iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    build_repair_auxiliary_download_plan_for_profile(&profile, directories)
}

pub fn pack_install_game_version_from_catalog(
    pack_id: &str,
    packs: &[PackSummary],
    profiles: &[ProfileSummary],
) -> Result<String> {
    let pack = packs
        .iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    if let Some(profile) = profiles.iter().find(|profile| profile.id == pack.id) {
        return Ok(profile.game_version.clone());
    }
    ensure!(
        looks_like_minecraft_version(&pack.version),
        "pack '{}' does not declare a Minecraft game version yet",
        pack.id
    );
    Ok(pack.version.clone())
}

pub fn build_install_auxiliary_download_plan_from_catalog(
    pack_id: &str,
    packs: &[PackSummary],
    profiles: &[ProfileSummary],
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let pack = packs
        .iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let profile = profiles.iter().find(|profile| profile.id == pack.id);
    let mut plan = build_curated_pack_file_download_plan(&pack.id, directories)?;
    if let Some(profile) = profile {
        append_modloader_items_for_profile(&mut plan, profile, directories)?;
    }
    Ok(plan)
}

pub async fn fetch_pack_install_profile(pack_id: &str) -> Result<ProfileSummary> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let catalog_entry = modpack_catalog_entry(pack_id)?;
    fetch_pack_install_profile_from_catalog_entry(&catalog_entry).await
}

pub async fn fetch_pack_install_profile_with_remote_catalog(
    pack_id: &str,
) -> Result<ProfileSummary> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let catalog = fetch_modpack_catalog_with_fallback().await;
    let catalog_entry = catalog
        .iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    fetch_pack_install_profile_from_catalog_entry(catalog_entry).await
}

pub async fn fetch_pack_install_profile_from_catalog_entry(
    catalog_entry: &ModpackCatalogEntry,
) -> Result<ProfileSummary> {
    let pack_info = fetch_packwiz_pack_info(&catalog_entry.pack_url).await?;
    pack_profile_from_catalog_entry_and_pack_info(catalog_entry, &pack_info)
}

fn build_repair_auxiliary_download_plan_for_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let mut plan = DownloadPlan {
        version_id: format!("{}-auxiliary", profile.id),
        items: Vec::new(),
    };
    append_modloader_items_for_profile(&mut plan, profile, directories)?;
    Ok(plan)
}

fn append_modloader_items_for_profile(
    plan: &mut DownloadPlan,
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<()> {
    if profile.loader == ModLoader::Vanilla {
        return Ok(());
    }
    let mut modloader_plan = build_modloader_download_plan_for_profile(profile, directories)?;
    plan.items.append(&mut modloader_plan.items);
    Ok(())
}

fn append_modloader_items_for_pack_info(
    plan: &mut DownloadPlan,
    profile: &ProfileSummary,
    pack_info: &PackwizPackInfo,
    directories: &LauncherDirectories,
) -> Result<()> {
    if pack_info.loader == ModLoader::Vanilla {
        return Ok(());
    }
    let mut pack_profile = profile.clone();
    pack_profile.loader = pack_info.loader.clone();
    pack_profile.game_version = pack_info.minecraft_version.clone();
    let mut modloader_plan = build_modloader_download_plan_for_profile_and_version(
        &pack_profile,
        pack_info.loader_version.as_deref(),
        directories,
    )?;
    plan.items.append(&mut modloader_plan.items);
    Ok(())
}

pub fn profile_game_version_from_profiles(
    profile_id: &str,
    profiles: &[ProfileSummary],
) -> Result<String> {
    profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .map(|profile| profile.game_version.clone())
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))
}

pub fn build_install_operation_plan(pack: &PackSummary) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let mut events = Vec::new();
    let action = pack_install_action_label(pack.status.clone());

    events.push(operation_event(
        operation_id,
        LauncherEventKind::Queued,
        format!("{action} queued for {}", pack.name),
        Some(0),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Planning,
        format!(
            "Resolved curated pack metadata for {action_lower} profile defaults.",
            action_lower = pack_install_action_phrase(pack.status.clone())
        ),
        Some(20),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Downloading,
        format!(
            "File downloader is ready for {action_lower} pack files and vanilla dependencies.",
            action_lower = pack_install_action_phrase(pack.status.clone())
        ),
        Some(50),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Verifying,
        format!("{action} will verify files before marking the pack ready."),
        Some(80),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        format!("{action} plan is ready to execute."),
        Some(100),
    ));

    OperationPlan {
        operation_id,
        operation: LauncherOperation::InstallPack,
        subject_id: pack.id.clone(),
        events,
    }
}

fn pack_install_action_label(status: PackStatus) -> &'static str {
    match status {
        PackStatus::UpdateAvailable => "Update",
        PackStatus::Installed => "Prepare",
        PackStatus::RepairNeeded => "Set up",
        PackStatus::NotInstalled => "Install",
    }
}

fn pack_install_action_phrase(status: PackStatus) -> &'static str {
    match status {
        PackStatus::UpdateAvailable => "updating",
        PackStatus::Installed => "preparing",
        PackStatus::RepairNeeded => "setting up",
        PackStatus::NotInstalled => "installing",
    }
}

pub fn plan_repair_profile(profile_id: &str) -> Result<OperationPlan> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    let profile = load_profiles()?
        .into_iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    validate_profiles(std::slice::from_ref(&profile))?;
    Ok(build_repair_operation_plan_for_profile(
        profile_id,
        &profile.name,
    ))
}

pub fn build_repair_operation_plan(profile_id: &str, launch_plan: &LaunchPlan) -> OperationPlan {
    build_repair_operation_plan_for_profile(profile_id, &launch_plan.profile_name)
}

fn build_repair_operation_plan_for_profile(profile_id: &str, profile_name: &str) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let mut events = Vec::new();

    events.push(operation_event(
        operation_id,
        LauncherEventKind::Queued,
        format!("Setup queued for {profile_name}"),
        Some(0),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Planning,
        "Validated profile settings and launch plan.",
        Some(20),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Downloading,
        "Download planner is ready for vanilla artifacts.",
        Some(45),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Verifying,
        "Checksum verification will run before replacing files.",
        Some(75),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        "Setup is ready to start.",
        Some(100),
    ));

    OperationPlan {
        operation_id,
        operation: LauncherOperation::RepairProfile,
        subject_id: profile_id.to_owned(),
        events,
    }
}

pub fn build_launch_operation_plan(launch_plan: &LaunchPlan, process_id: u32) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("Launch queued for {}", launch_plan.profile_name),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            "Validated launch profile, Java runtime, and arguments.",
            Some(35),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Completed,
            format!(
                "Launch process started with pid {process_id} using {}.",
                launch_plan.java_executable
            ),
            Some(100),
        ),
    ];

    OperationPlan {
        operation_id,
        operation: LauncherOperation::LaunchProfile,
        subject_id: launch_plan.profile_id.clone(),
        events,
    }
}

pub fn build_launch_failed_operation_plan(
    launch_plan: &LaunchPlan,
    error: impl Into<String>,
) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let error = error.into();
    let events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("Launch queued for {}", launch_plan.profile_name),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            "Validated launch profile, Java runtime, and arguments.",
            Some(35),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Failed,
            format!(
                "Launch process failed to start using {}: {error}",
                launch_plan.java_executable
            ),
            Some(100),
        ),
    ];

    OperationPlan {
        operation_id,
        operation: LauncherOperation::LaunchProfile,
        subject_id: launch_plan.profile_id.clone(),
        events,
    }
}

pub fn build_launch_planning_failed_operation_plan(
    profile_id: &str,
    profile_name: Option<&str>,
    error: impl Into<String>,
) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let error = error.into();
    let display_name = profile_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(profile_id);
    let events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("Launch queued for {display_name}"),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            "Validating launch profile, Java runtime, and arguments.",
            Some(35),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Failed,
            format!("Launch planning failed: {error}"),
            Some(100),
        ),
    ];

    OperationPlan {
        operation_id,
        operation: LauncherOperation::LaunchProfile,
        subject_id: profile_id.to_owned(),
        events,
    }
}

pub fn managed_process_lifecycle_event(summary: &ManagedProcessSummary) -> Option<LauncherEvent> {
    let (kind, progress_percent, message) = match summary.state {
        ManagedProcessState::Running => return None,
        ManagedProcessState::StopRequested => (
            LauncherEventKind::Verifying,
            Some(75),
            format!(
                "Stop requested for pid {} ({})",
                summary.process_id, summary.command.executable
            ),
        ),
        ManagedProcessState::Exited => {
            if summary.stop_requested {
                return Some(LauncherEvent {
                    id: Uuid::new_v4(),
                    operation_id: summary.id,
                    operation: Some(LauncherOperation::ManagedProcess),
                    subject_id: Some(summary.id.to_string()),
                    kind: LauncherEventKind::Completed,
                    message: format!(
                        "Process pid {} stopped after {}s",
                        summary.process_id, summary.runtime_seconds
                    ),
                    progress_percent: Some(100),
                    occurred_at_unix_seconds: current_unix_seconds(),
                });
            }
            let exit_detail = summary
                .exit_code
                .map(|code| format!(" with exit code {code}"))
                .unwrap_or_default();
            let kind = if summary.exit_code == Some(0) || summary.exit_code.is_none() {
                LauncherEventKind::Completed
            } else {
                LauncherEventKind::Failed
            };
            (
                kind,
                Some(100),
                format!(
                    "Process pid {} exited{} after {}s",
                    summary.process_id, exit_detail, summary.runtime_seconds
                ),
            )
        }
    };

    Some(LauncherEvent {
        id: Uuid::new_v4(),
        operation_id: summary.id,
        operation: Some(LauncherOperation::ManagedProcess),
        subject_id: Some(summary.id.to_string()),
        kind,
        message,
        progress_percent,
        occurred_at_unix_seconds: current_unix_seconds(),
    })
}

pub fn build_offline_launch_plan(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<LaunchPlan> {
    build_offline_launch_plan_with_server(profile_id, settings, directories, None)
}

pub fn build_offline_launch_plan_with_server(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    build_launch_plan(profile_id, settings, directories, None, server)
}

pub fn build_authenticated_launch_plan(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    session: &MinecraftSession,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    validate_minecraft_session(session)?;
    build_launch_plan(profile_id, settings, directories, Some(session), server)
}

pub fn build_stored_authenticated_launch_plan(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    stored_session: &StoredMinecraftSession,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    validate_usable_stored_minecraft_session(stored_session, current_unix_seconds())?;
    build_authenticated_launch_plan(
        profile_id,
        settings,
        directories,
        &stored_session.session,
        server,
    )
}

fn build_launch_plan(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    session: Option<&MinecraftSession>,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    validate_settings(settings)?;
    let profile = load_profiles()?
        .into_iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    build_launch_plan_for_profile(&profile, settings, directories, session, server)
}

fn build_launch_plan_for_profile(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    session: Option<&MinecraftSession>,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    let cached_version_details =
        load_cached_minecraft_version_details(&profile.game_version, directories)?;
    build_launch_plan_for_profile_with_version_details(
        profile,
        settings,
        directories,
        session,
        server,
        cached_version_details.as_ref(),
    )
}

fn build_launch_plan_for_profile_with_version_details(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    session: Option<&MinecraftSession>,
    server: Option<&ServerLaunchTarget>,
    version_details: Option<&MinecraftVersionDetails>,
) -> Result<LaunchPlan> {
    validate_profiles(std::slice::from_ref(profile))?;
    ensure_safe_path_segment(&profile.game_version, "Minecraft version id")?;
    let memory_mb = profile
        .memory_mb
        .min(settings.max_memory_mb)
        .max(settings.min_memory_mb);
    let working_dir = format!("{}/profiles/{}", directories.data_dir, profile.id);
    let assets_dir = format!("{}/assets", directories.cache_dir);
    let libraries_dir = format!("{}/libraries", directories.cache_dir);
    let client_jar = format!(
        "{}/versions/{}/client.jar",
        directories.cache_dir, profile.game_version
    );
    let modloader_metadata = load_cached_modloader_launch_metadata(profile, directories)?;
    let classpath_separator = if cfg!(windows) { ";" } else { ":" };
    let classpath = version_details
        .map(|details| minecraft_classpath(details, directories, modloader_metadata.as_ref()))
        .transpose()?
        .unwrap_or_else(|| format!("{client_jar}{classpath_separator}{libraries_dir}/*"));
    let required_java =
        required_java_major_for_profile_version(&profile.game_version, version_details);
    let java_executable =
        select_java_executable_for_profile_launch(profile, settings, required_java)?;
    let (username, uuid, access_token) = match session {
        Some(session) => (
            session.username.trim().to_owned(),
            session.uuid.simple().to_string(),
            session.access_token.trim().to_owned(),
        ),
        None => (
            settings.offline_username.clone(),
            offline_uuid_seed(&settings.offline_username),
            "0".to_owned(),
        ),
    };
    let mut launch_context = MinecraftLaunchContext {
        profile,
        settings,
        memory_mb,
        working_dir: &working_dir,
        assets_dir: &assets_dir,
        asset_index_id: profile.game_version.clone(),
        version_type: "release".to_owned(),
        cache_dir: &directories.cache_dir,
        classpath: &classpath,
        modloader_metadata: modloader_metadata.as_ref(),
        username: &username,
        uuid: &uuid,
        access_token: &access_token,
    };
    let mut arguments = match version_details {
        Some(details) => minecraft_launch_arguments_from_details(details, &mut launch_context)?,
        None => fallback_minecraft_launch_arguments(&mut launch_context)?,
    };
    if version_details.is_none() {
        if let Some(resolution) = profile.resolution.as_ref() {
            arguments.extend([
                "--width".to_owned(),
                resolution.width.to_string(),
                "--height".to_owned(),
                resolution.height.to_string(),
            ]);
        }
    }
    if let Some(server) = server.or(profile.default_server.as_ref()) {
        arguments.extend(server_launch_arguments(server)?);
    }

    Ok(LaunchPlan {
        profile_id: profile.id.clone(),
        profile_name: profile.name.clone(),
        java_executable,
        working_dir: working_dir.clone(),
        arguments,
        memory_mb,
        offline_username: username,
    })
}

struct MinecraftLaunchContext<'a> {
    profile: &'a ProfileSummary,
    settings: &'a LauncherSettings,
    memory_mb: u32,
    working_dir: &'a str,
    assets_dir: &'a str,
    asset_index_id: String,
    version_type: String,
    cache_dir: &'a str,
    classpath: &'a str,
    modloader_metadata: Option<&'a ModloaderLaunchMetadata>,
    username: &'a str,
    uuid: &'a str,
    access_token: &'a str,
}

fn fallback_minecraft_launch_arguments(
    context: &mut MinecraftLaunchContext<'_>,
) -> Result<Vec<String>> {
    let main_class = context
        .modloader_metadata
        .map(|metadata| metadata.main_class.as_str())
        .unwrap_or("net.minecraft.client.main.Main");
    let mut arguments = base_jvm_arguments(context);
    if let Some(metadata) = context.modloader_metadata {
        arguments.extend(expand_minecraft_arguments(
            &metadata.jvm_arguments,
            context,
        )?);
    }
    arguments.extend([
        "-cp".to_owned(),
        context.classpath.to_owned(),
        main_class.to_owned(),
        "--username".to_owned(),
        context.username.to_owned(),
        "--version".to_owned(),
        context.profile.game_version.clone(),
        "--gameDir".to_owned(),
        context.working_dir.to_owned(),
        "--assetsDir".to_owned(),
        context.assets_dir.to_owned(),
        "--uuid".to_owned(),
        context.uuid.to_owned(),
        "--accessToken".to_owned(),
        context.access_token.to_owned(),
    ]);
    if let Some(metadata) = context.modloader_metadata {
        arguments.extend(expand_minecraft_arguments(
            &metadata.game_arguments,
            context,
        )?);
    }
    Ok(arguments)
}

fn minecraft_launch_arguments_from_details(
    details: &MinecraftVersionDetails,
    context: &mut MinecraftLaunchContext<'_>,
) -> Result<Vec<String>> {
    ensure!(
        details.id == context.profile.game_version,
        "version details '{}' do not match profile game version '{}'",
        details.id,
        context.profile.game_version
    );
    let main_class = context
        .modloader_metadata
        .map(|metadata| metadata.main_class.as_str())
        .or_else(|| {
            details
                .main_class
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("net.minecraft.client.main.Main");
    context.asset_index_id = details.asset_index.id.clone();
    context.version_type =
        trimmed_optional(details.version_type.clone()).unwrap_or_else(|| "release".to_owned());
    let mut arguments = base_jvm_arguments(context);

    if let Some(version_arguments) = details.arguments.as_ref() {
        arguments.extend(expand_minecraft_arguments(&version_arguments.jvm, context)?);
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.jvm_arguments,
                context,
            )?);
        }
        arguments.push(main_class.to_owned());
        arguments.extend(expand_minecraft_arguments(
            &version_arguments.game,
            context,
        )?);
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.game_arguments,
                context,
            )?);
        }
    } else if let Some(minecraft_arguments) = details
        .minecraft_arguments
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        arguments.push(legacy_native_library_path_argument(context));
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.jvm_arguments,
                context,
            )?);
        }
        arguments.extend([
            "-cp".to_owned(),
            context.classpath.to_owned(),
            main_class.to_owned(),
        ]);
        arguments.extend(expand_minecraft_argument_string(
            minecraft_arguments,
            context,
        )?);
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.game_arguments,
                context,
            )?);
        }
    } else {
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.jvm_arguments,
                context,
            )?);
        }
        arguments.extend([
            "-cp".to_owned(),
            context.classpath.to_owned(),
            main_class.to_owned(),
            "--username".to_owned(),
            context.username.to_owned(),
            "--version".to_owned(),
            context.profile.game_version.clone(),
            "--gameDir".to_owned(),
            context.working_dir.to_owned(),
            "--assetsDir".to_owned(),
            context.assets_dir.to_owned(),
            "--uuid".to_owned(),
            context.uuid.to_owned(),
            "--accessToken".to_owned(),
            context.access_token.to_owned(),
        ]);
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.game_arguments,
                context,
            )?);
        }
    }

    Ok(arguments)
}

fn legacy_native_library_path_argument(context: &MinecraftLaunchContext<'_>) -> String {
    format!(
        "-Djava.library.path={}/natives/{}",
        context.cache_dir, context.profile.game_version
    )
}

fn expand_minecraft_argument_string(
    arguments: &str,
    context: &MinecraftLaunchContext<'_>,
) -> Result<Vec<String>> {
    split_minecraft_argument_string(arguments)?
        .into_iter()
        .map(|argument| substitute_minecraft_argument(&argument, context))
        .collect()
}

fn split_minecraft_argument_string(arguments: &str) -> Result<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in arguments.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(active_quote) = quote {
            if ch == active_quote {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }

    ensure!(
        quote.is_none(),
        "Minecraft argument string has an unclosed quote"
    );
    ensure!(!escaped, "Minecraft argument string has a trailing escape");
    if !current.is_empty() {
        parts.push(current);
    }
    Ok(parts)
}

fn base_jvm_arguments(context: &MinecraftLaunchContext<'_>) -> Vec<String> {
    let java_temp_dir = format!("{}/tmp", context.working_dir);
    let mut arguments = vec![
        format!("-Xms{}M", context.settings.min_memory_mb),
        format!("-Xmx{}M", context.memory_mb),
        format!("-Djava.io.tmpdir={java_temp_dir}"),
        format!("-Djna.tmpdir={java_temp_dir}/jna"),
    ];
    arguments.extend(
        context
            .profile
            .jvm_args
            .iter()
            .map(|argument| argument.trim().to_owned()),
    );
    arguments.push(format!("-Dtheboyslauncher.profile={}", context.profile.id));
    arguments
}

fn minecraft_classpath(
    details: &MinecraftVersionDetails,
    directories: &LauncherDirectories,
    modloader_metadata: Option<&ModloaderLaunchMetadata>,
) -> Result<String> {
    ensure_safe_path_segment(&details.id, "Minecraft version id")?;
    let mut entries = Vec::new();
    if let Some(metadata) = modloader_metadata {
        entries.extend(metadata.classpath_entries.clone());
    }
    let use_modern_jna_override = minecraft_version_needs_modern_jna_override(details);
    if use_modern_jna_override {
        entries.push(format!(
            "{}/libraries/{}",
            directories.cache_dir, COMPAT_JNA_PATH
        ));
    }
    for library in &details.libraries {
        if !library_allowed_on_current_os(library) {
            continue;
        }
        if use_modern_jna_override && library.name == "net.java.dev.jna:jna:4.2.2" {
            continue;
        }
        if let Some(artifact) = library.downloads.artifact.as_ref() {
            if native_library_coordinate_classifier_for_current_os(library).is_some() {
                continue;
            }
            ensure_safe_relative_path(&artifact.path, "library artifact path")?;
            entries.push(format!(
                "{}/libraries/{}",
                directories.cache_dir, artifact.path
            ));
        }
    }
    if !modloader_metadata_replaces_client_jar(modloader_metadata) {
        entries.push(format!(
            "{}/versions/{}/client.jar",
            directories.cache_dir, details.id
        ));
    }
    deduplicate_classpath_entries(&mut entries);
    let separator = if cfg!(windows) { ";" } else { ":" };
    Ok(entries.join(separator))
}

fn minecraft_version_needs_modern_jna_override(details: &MinecraftVersionDetails) -> bool {
    details
        .libraries
        .iter()
        .any(|library| library.name == "net.java.dev.jna:jna:4.2.2")
}

fn deduplicate_classpath_entries(entries: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    let mut duplicate_artifacts = BTreeSet::new();
    for entry in entries.iter().rev() {
        if let Some(key) = maven_layout_artifact_key(entry) {
            duplicate_artifacts.insert(key);
        }
    }
    entries.reverse();
    entries.retain(|entry| {
        if let Some(key) = maven_layout_artifact_key(entry) {
            return duplicate_artifacts.remove(&key);
        }
        seen.insert(classpath_entry_key(entry))
    });
    entries.reverse();
}

fn classpath_entry_key(entry: &str) -> String {
    let normalized = entry.replace('\\', "/");
    if cfg!(windows) {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn maven_layout_artifact_key(entry: &str) -> Option<String> {
    let normalized = entry.replace('\\', "/");
    let path = normalized.strip_suffix(".jar")?;
    let path = path
        .split_once("/libraries/")
        .map(|(_, artifact_path)| artifact_path)
        .unwrap_or(path);
    let segments = path.split('/').collect::<Vec<_>>();
    if segments.len() < 4 {
        return None;
    }
    let artifact = segments[segments.len() - 3];
    let version = segments[segments.len() - 2];
    let filename = segments[segments.len() - 1];
    let expected_filename = format!("{artifact}-{version}");
    if filename != expected_filename {
        return None;
    }
    let group_segments = &segments[..segments.len() - 3];
    if group_segments.is_empty()
        || group_segments
            .iter()
            .any(|segment| segment.is_empty() || segment == &".." || segment.contains(':'))
    {
        return None;
    }
    let group = group_segments.join("/");
    let key = format!("{group}/{artifact}");
    if cfg!(windows) {
        Some(key.to_ascii_lowercase())
    } else {
        Some(key)
    }
}

fn modloader_metadata_replaces_client_jar(
    modloader_metadata: Option<&ModloaderLaunchMetadata>,
) -> bool {
    modloader_metadata.is_some_and(|metadata| {
        metadata
            .main_class
            .eq_ignore_ascii_case("cpw.mods.bootstraplauncher.BootstrapLauncher")
    })
}

fn cached_minecraft_version_details_path(
    version_id: &str,
    directories: &LauncherDirectories,
) -> Result<PathBuf> {
    ensure_safe_path_segment(version_id, "Minecraft version id")?;
    Ok(PathBuf::from(&directories.cache_dir)
        .join("versions")
        .join(version_id)
        .join(format!("{version_id}.json")))
}

fn load_cached_minecraft_version_details(
    version_id: &str,
    directories: &LauncherDirectories,
) -> Result<Option<MinecraftVersionDetails>> {
    let path = cached_minecraft_version_details_path(version_id, directories)?;
    if !path.is_file() {
        return Ok(None);
    }
    let details = serde_json::from_slice::<MinecraftVersionDetails>(&fs::read(&path)?)?;
    ensure!(
        details.id == version_id,
        "cached Minecraft version details '{}' do not match requested version '{}'",
        details.id,
        version_id
    );
    Ok(Some(details))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModloaderLaunchMetadata {
    main_class: String,
    classpath_entries: Vec<String>,
    jvm_arguments: Vec<MinecraftArgument>,
    game_arguments: Vec<MinecraftArgument>,
}

fn load_cached_modloader_launch_metadata(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<Option<ModloaderLaunchMetadata>> {
    let Some(loader_id) = modloader_metadata_loader_id(&profile.loader) else {
        return Ok(None);
    };
    let path = modloader_metadata_path(loader_id, &profile.game_version, directories)?;
    if !path.is_file() {
        return Ok(None);
    }
    let metadata = parse_modloader_launch_metadata(
        &profile.loader,
        &fs::read_to_string(&path)?,
        &directories.cache_dir,
    )?;
    Ok(Some(metadata))
}

fn modloader_metadata_loader_id(loader: &ModLoader) -> Option<&'static str> {
    match loader {
        ModLoader::Fabric => Some("fabric-loader"),
        ModLoader::Quilt => Some("quilt-loader"),
        ModLoader::Forge => Some("forge"),
        ModLoader::Neoforge => Some("neoforge"),
        _ => None,
    }
}

fn modloader_metadata_path(
    loader_id: &str,
    game_version: &str,
    directories: &LauncherDirectories,
) -> Result<PathBuf> {
    ensure_safe_path_segment(loader_id, "modloader id")?;
    ensure_safe_path_segment(game_version, "modloader Minecraft version")?;
    Ok(PathBuf::from(&directories.cache_dir)
        .join("modloaders")
        .join(loader_id)
        .join(game_version)
        .join("metadata.json"))
}

fn parse_modloader_launch_metadata(
    loader: &ModLoader,
    json: &str,
    cache_dir: &str,
) -> Result<ModloaderLaunchMetadata> {
    match loader {
        ModLoader::Fabric | ModLoader::Quilt => {
            let entries = parse_modloader_metadata_entries(json)?;
            let entry = entries.into_iter().next().ok_or_else(|| {
                anyhow!("modloader metadata response did not include any loaders")
            })?;
            modloader_launch_metadata_from_entry(loader, entry, cache_dir)
        }
        ModLoader::Forge | ModLoader::Neoforge => {
            parse_generated_modloader_launch_metadata(json, cache_dir)
        }
        ModLoader::Vanilla => Err(anyhow!("vanilla profiles do not have modloader metadata")),
    }
}

fn modloader_launch_metadata_from_entry(
    loader: &ModLoader,
    entry: ModloaderMetadataEntry,
    cache_dir: &str,
) -> Result<ModloaderLaunchMetadata> {
    let main_class = entry.launcher_meta.main_class.client().trim().to_owned();
    ensure!(
        !main_class.is_empty(),
        "modloader client main class is required"
    );
    let mut coordinates = Vec::new();
    if let Some(maven) = trimmed_optional(entry.loader.maven) {
        coordinates.push(maven);
    }
    if let Some(maven) = entry
        .intermediary
        .and_then(|intermediary| trimmed_optional(intermediary.maven))
    {
        coordinates.push(maven);
    }
    if let Some(maven) = entry
        .hashed
        .and_then(|hashed| trimmed_optional(hashed.maven))
    {
        coordinates.push(maven);
    }

    let mut libraries = entry.launcher_meta.libraries.common;
    libraries.extend(entry.launcher_meta.libraries.client);
    for library in libraries {
        coordinates.push(library.name);
    }
    let classpath_entries = coordinates
        .into_iter()
        .map(|coordinate| maven_coordinate_cache_path(cache_dir, &coordinate))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        !classpath_entries.is_empty(),
        "{:?} metadata did not include loader libraries",
        loader
    );
    Ok(ModloaderLaunchMetadata {
        main_class,
        classpath_entries,
        jvm_arguments: Vec::new(),
        game_arguments: Vec::new(),
    })
}

fn parse_generated_modloader_launch_metadata(
    json: &str,
    cache_dir: &str,
) -> Result<ModloaderLaunchMetadata> {
    let version = serde_json::from_str::<GeneratedModloaderVersionJson>(json)?;
    let main_class = version.main_class.trim().to_owned();
    ensure!(
        !main_class.is_empty(),
        "generated modloader version mainClass is required"
    );
    let processor_coordinates = modloader_processor_coordinates(&version.installer_processors)?;
    let mut classpath_entries = Vec::new();
    let mut uses_neoforge_universal = false;
    let mut neoforge_universal_filename = None;
    for library in &version.libraries {
        if processor_coordinates.contains(library.name.trim()) {
            continue;
        }
        if is_neoforge_universal_coordinate(library.name.trim()) {
            uses_neoforge_universal = true;
            if let Some(artifact) = library.downloads.artifact.as_ref() {
                neoforge_universal_filename = Path::new(&artifact.path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned);
            }
            continue;
        }
        if !library_allowed_on_current_os(library) {
            continue;
        }
        if let Some(artifact) = library.downloads.artifact.as_ref() {
            ensure_safe_relative_path(&artifact.path, "generated modloader library path")?;
            classpath_entries.push(format!("{cache_dir}/libraries/{}", artifact.path));
        }
    }
    ensure!(
        !classpath_entries.is_empty(),
        "generated modloader version did not include libraries"
    );
    let mut arguments = version.arguments.unwrap_or_default();
    if uses_neoforge_universal {
        strip_neoforge_universal_from_minecraft_arguments(&mut arguments.jvm);
        if let Some(filename) = neoforge_universal_filename {
            arguments.jvm.push(MinecraftArgument::String(format!(
                "-DignoreList={filename}"
            )));
        }
    }
    Ok(ModloaderLaunchMetadata {
        main_class,
        classpath_entries,
        jvm_arguments: arguments.jvm,
        game_arguments: arguments.game,
    })
}

fn is_neoforge_universal_coordinate(coordinate: &str) -> bool {
    coordinate.starts_with("net.neoforged:neoforge:") && coordinate.ends_with(":universal")
}

fn strip_neoforge_universal_from_minecraft_arguments(arguments: &mut Vec<MinecraftArgument>) {
    for argument in arguments {
        match argument {
            MinecraftArgument::String(value) => {
                *value = strip_neoforge_universal_from_argument_value(value);
            }
            MinecraftArgument::Object(object) => match &mut object.value {
                MinecraftArgumentValue::String(value) => {
                    *value = strip_neoforge_universal_from_argument_value(value);
                }
                MinecraftArgumentValue::List(values) => {
                    for value in values {
                        *value = strip_neoforge_universal_from_argument_value(value);
                    }
                }
            },
        }
    }
}

fn strip_neoforge_universal_from_argument_value(value: &str) -> String {
    value
        .split("${classpath_separator}")
        .filter(|entry| {
            !entry.contains("/net/neoforged/neoforge/") || !entry.contains("-universal.jar")
        })
        .collect::<Vec<_>>()
        .join("${classpath_separator}")
}

fn build_modloader_dependency_download_plan_from_metadata(
    profile: &ProfileSummary,
    json: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    if matches!(profile.loader, ModLoader::Forge | ModLoader::Neoforge) {
        return build_generated_modloader_dependency_download_plan(profile, json, directories);
    }
    ensure!(
        matches!(profile.loader, ModLoader::Fabric | ModLoader::Quilt),
        "only modloader profiles can produce dependency downloads"
    );
    let entries = parse_modloader_metadata_entries(json)?;
    let entry = entries
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("modloader metadata response did not include any loaders"))?;
    let mut items = Vec::new();
    push_modloader_coordinate_download_item(
        &mut items,
        &profile.loader,
        entry.loader,
        None,
        &directories.cache_dir,
    )?;
    if let Some(intermediary) = entry.intermediary {
        push_modloader_coordinate_download_item(
            &mut items,
            &profile.loader,
            intermediary,
            None,
            &directories.cache_dir,
        )?;
    }
    if let Some(hashed) = entry.hashed {
        push_modloader_coordinate_download_item(
            &mut items,
            &profile.loader,
            hashed,
            None,
            &directories.cache_dir,
        )?;
    }
    let mut libraries = entry.launcher_meta.libraries.common;
    libraries.extend(entry.launcher_meta.libraries.client);
    for library in libraries {
        push_modloader_library_download_item(&mut items, library, &directories.cache_dir)?;
    }
    Ok(DownloadPlan {
        version_id: format!(
            "{}-{}-dependencies",
            profile.id,
            modloader_slug(&profile.loader)
        ),
        items,
    })
}

fn parse_modloader_metadata_entries(json: &str) -> Result<Vec<ModloaderMetadataEntry>> {
    match serde_json::from_str::<ModloaderMetadataResponse>(json)? {
        ModloaderMetadataResponse::Entries(entries) => Ok(entries),
        ModloaderMetadataResponse::Entry(entry) => Ok(vec![*entry]),
    }
}

fn build_generated_modloader_dependency_download_plan(
    profile: &ProfileSummary,
    json: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let version = serde_json::from_str::<GeneratedModloaderVersionJson>(json)?;
    let mut items = Vec::new();
    let mut forge_runtime_version = None;
    for library in version.libraries {
        if !library_allowed_on_current_os(&library) {
            continue;
        }
        if let Some(version) = library.name.strip_prefix("net.minecraftforge:fmlloader:") {
            forge_runtime_version = Some(version.to_owned());
        }
        let Some(artifact) = library.downloads.artifact else {
            continue;
        };
        ensure_safe_relative_path(&artifact.path, "generated modloader library path")?;
        validate_http_download_url(&artifact.url)?;
        items.push(DownloadItem {
            id: format!("modloader-library-{}", profile_id_from_name(&library.name)),
            kind: DownloadKind::Library,
            url: artifact.url,
            sha1: Some(artifact.sha1),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(artifact.size),
            destination: format!("{}/libraries/{}", directories.cache_dir, artifact.path),
        });
    }
    if let Some(version) = forge_runtime_version {
        push_maven_download_item(
            &mut items,
            &format!("net.minecraftforge:forge:{version}:universal"),
            "https://maven.minecraftforge.net/",
            None,
            None,
            None,
            &directories.cache_dir,
        )?;
        for artifact in [
            "fmlcore",
            "javafmllanguage",
            "lowcodelanguage",
            "mclanguage",
        ] {
            push_maven_download_item(
                &mut items,
                &format!("net.minecraftforge:{artifact}:{version}"),
                "https://maven.minecraftforge.net/",
                None,
                None,
                None,
                &directories.cache_dir,
            )?;
        }
    }
    let processor_coordinates = modloader_processor_coordinates(&version.installer_processors)?;
    for coordinate in processor_coordinates {
        let base_url = default_modloader_maven_base_url(&profile.loader, &coordinate);
        push_maven_download_item(
            &mut items,
            coordinate.as_str(),
            base_url,
            None,
            None,
            None,
            &directories.cache_dir,
        )?;
    }
    ensure!(
        !items.is_empty(),
        "generated modloader metadata did not include downloadable libraries"
    );
    Ok(DownloadPlan {
        version_id: format!(
            "{}-{}-dependencies",
            profile.id,
            modloader_slug(&profile.loader)
        ),
        items,
    })
}

pub fn extract_modloader_installer_metadata_for_profile(
    profile: &ProfileSummary,
    plan: &DownloadPlan,
    directories: &LauncherDirectories,
) -> Result<Option<OperationPlan>> {
    if !matches!(profile.loader, ModLoader::Forge | ModLoader::Neoforge) {
        return Ok(None);
    }
    let installer = plan
        .items
        .iter()
        .find(|item| item.kind == DownloadKind::ModLoaderInstaller);
    let Some(installer) = installer else {
        return Ok(None);
    };
    let installer_path = PathBuf::from(&installer.destination);
    ensure!(
        installer_path.is_file(),
        "modloader installer '{}' has not been downloaded",
        installer.destination
    );
    let mut archive =
        zip::ZipArchive::new(std::io::BufReader::new(fs::File::open(&installer_path)?))?;
    let mut extracted = extract_modloader_installer_metadata(&mut archive)?;
    extracted.version.installer_path = Some(installer.destination.clone());
    extract_modloader_installer_data_files_for_profile(
        &mut archive,
        profile,
        &extracted.version.installer_data,
        directories,
    )?;
    let client_processors = client_modloader_installer_processors(&extracted.processors)
        .cloned()
        .collect::<Vec<_>>();
    extracted.version.installer_processors = client_processors.clone();
    let generated_json = serde_json::to_string_pretty(&extracted.version)?;
    parse_generated_modloader_launch_metadata(&generated_json, &directories.cache_dir)?;

    let loader_id = modloader_metadata_loader_id(&profile.loader)
        .ok_or_else(|| anyhow!("profile loader does not support installer metadata"))?;
    let metadata_path = modloader_metadata_path(loader_id, &profile.game_version, directories)?;
    if let Some(parent) = metadata_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&metadata_path, generated_json)?;

    let operation_id = Uuid::new_v4();
    let mut events = vec![operation_event(
        operation_id,
        LauncherEventKind::Planning,
        format!(
            "Reading {} installer metadata.",
            modloader_slug(&profile.loader)
        ),
        Some(25),
    )];
    if !client_processors.is_empty() {
        events.push(operation_event(
            operation_id,
            LauncherEventKind::Planning,
            format!(
                "Discovered {} client {} installer processor{}.",
                client_processors.len(),
                modloader_slug(&profile.loader),
                if client_processors.len() == 1 {
                    ""
                } else {
                    "s"
                }
            ),
            Some(65),
        ));
    }
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        format!(
            "Cached {} launch metadata for {}.",
            modloader_slug(&profile.loader),
            profile.game_version
        ),
        Some(100),
    ));
    Ok(Some(OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: profile.id.clone(),
        events,
    }))
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModloaderInstallerProcessorPlan {
    pub executable: String,
    pub executable_jar: String,
    pub classpath: Vec<String>,
    pub args: Vec<String>,
    pub working_dir: String,
    pub expected_outputs: BTreeMap<String, String>,
}

pub fn build_modloader_installer_processor_plan_for_profile(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<Option<Vec<ModloaderInstallerProcessorPlan>>> {
    if !matches!(profile.loader, ModLoader::Forge | ModLoader::Neoforge) {
        return Ok(None);
    }
    validate_profiles(std::slice::from_ref(profile))?;
    validate_settings(settings)?;

    let loader_id = modloader_metadata_loader_id(&profile.loader)
        .ok_or_else(|| anyhow!("profile loader does not support installer processors"))?;
    let metadata_path = modloader_metadata_path(loader_id, &profile.game_version, directories)?;
    if !metadata_path.is_file() {
        return Ok(None);
    }
    let generated = fs::read_to_string(&metadata_path)?;
    let version = serde_json::from_str::<GeneratedModloaderVersionJson>(&generated)?;
    let processors = client_modloader_installer_processors(&version.installer_processors)
        .cloned()
        .collect::<Vec<_>>();
    let required_java = required_java_major_for_minecraft(&profile.game_version);
    let executable = select_java_executable_for_launch(required_java)?;
    let working_dir = format!("{}/profiles/{}", directories.data_dir, profile.id);

    processors
        .iter()
        .map(|processor| {
            build_modloader_installer_processor_plan(
                profile,
                processor,
                &version.installer_data,
                version.installer_path.as_deref(),
                &executable,
                &working_dir,
                directories,
            )
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

pub fn build_modloader_installer_processor_command_specs_for_profile(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<Option<Vec<ProcessCommandSpec>>> {
    let Some(processors) =
        build_modloader_installer_processor_plan_for_profile(profile, settings, directories)?
    else {
        return Ok(None);
    };
    processors
        .iter()
        .map(build_modloader_installer_processor_command_spec)
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

pub fn build_modloader_installer_processor_command_spec(
    processor: &ModloaderInstallerProcessorPlan,
) -> Result<ProcessCommandSpec> {
    ensure!(
        !processor.executable.trim().is_empty(),
        "modloader processor Java executable is required"
    );
    ensure!(
        !processor.working_dir.trim().is_empty(),
        "modloader processor working directory is required"
    );
    ensure!(
        Path::new(&processor.executable_jar).is_file(),
        "modloader processor jar '{}' has not been downloaded",
        processor.executable_jar
    );
    for classpath_entry in &processor.classpath {
        ensure!(
            Path::new(classpath_entry).is_file(),
            "modloader processor classpath entry '{}' has not been downloaded. Set up the profile files before running installer processors.",
            classpath_entry
        );
    }
    let main_class = read_jar_main_class(&processor.executable_jar)?;
    let classpath_separator = if cfg!(windows) { ";" } else { ":" };
    let mut args = vec![
        "-cp".to_owned(),
        processor.classpath.join(classpath_separator),
        main_class,
    ];
    args.extend(processor.args.clone());

    Ok(ProcessCommandSpec {
        executable: processor.executable.clone(),
        args,
        working_dir: processor.working_dir.clone(),
        env: vec![ProcessEnvVar {
            key: "THEBOYSLAUNCHER_MODLOADER_PROCESSOR".to_owned(),
            value: processor.executable_jar.clone(),
        }],
    })
}

pub fn execute_modloader_installer_processors_for_profile(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<Option<OperationPlan>> {
    let Some(processors) =
        build_modloader_installer_processor_plan_for_profile(profile, settings, directories)?
    else {
        return Ok(None);
    };
    if processors.is_empty() {
        return Ok(None);
    }
    execute_modloader_installer_processor_plans(&profile.id, &processors).map(Some)
}

pub fn execute_modloader_installer_processors_for_profile_with_event_callback<F>(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    on_event: F,
) -> Result<Option<OperationPlan>>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    let Some(processors) =
        build_modloader_installer_processor_plan_for_profile(profile, settings, directories)?
    else {
        return Ok(None);
    };
    if processors.is_empty() {
        return Ok(None);
    }
    execute_modloader_installer_processor_plans_with_event_callback(
        &profile.id,
        &processors,
        on_event,
    )
    .map(Some)
}

pub fn execute_modloader_installer_processor_plans(
    profile_id: &str,
    processors: &[ModloaderInstallerProcessorPlan],
) -> Result<OperationPlan> {
    execute_modloader_installer_processor_plans_with_runner_and_events(
        profile_id,
        processors,
        run_process_command_spec_to_completion,
        |_| Ok(()),
    )
}

pub fn execute_modloader_installer_processor_plans_with_event_callback<F>(
    profile_id: &str,
    processors: &[ModloaderInstallerProcessorPlan],
    on_event: F,
) -> Result<OperationPlan>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    execute_modloader_installer_processor_plans_with_runner_and_events(
        profile_id,
        processors,
        run_process_command_spec_to_completion,
        on_event,
    )
}

#[cfg(test)]
fn execute_modloader_installer_processor_plans_with_runner<F>(
    profile_id: &str,
    processors: &[ModloaderInstallerProcessorPlan],
    runner: F,
) -> Result<OperationPlan>
where
    F: FnMut(&ProcessCommandSpec) -> Result<ProcessCompletion>,
{
    execute_modloader_installer_processor_plans_with_runner_and_events(
        profile_id,
        processors,
        runner,
        |_| Ok(()),
    )
}

fn execute_modloader_installer_processor_plans_with_runner_and_events<F, E>(
    profile_id: &str,
    processors: &[ModloaderInstallerProcessorPlan],
    mut runner: F,
    mut on_event: E,
) -> Result<OperationPlan>
where
    F: FnMut(&ProcessCommandSpec) -> Result<ProcessCompletion>,
    E: FnMut(LauncherEvent) -> Result<()>,
{
    ensure!(
        !processors.is_empty(),
        "modloader installer processor plan is empty"
    );
    let operation_id = Uuid::new_v4();
    let mut events = Vec::new();
    push_processor_event(
        &mut events,
        &mut on_event,
        processor_operation_event(
            operation_id,
            profile_id,
            LauncherEventKind::Queued,
            format!(
                "Queued {} modloader installer processor{}.",
                processors.len(),
                if processors.len() == 1 { "" } else { "s" }
            ),
            Some(0),
        ),
    )?;

    for (index, processor) in processors.iter().enumerate() {
        let ordinal = index + 1;
        let progress = processor_progress(ordinal, processors.len());
        let spec = match build_modloader_installer_processor_command_spec(processor) {
            Ok(spec) => spec,
            Err(error) => {
                let detail = format!(
                    "Modloader installer processor {ordinal}/{} could not be prepared: {error}",
                    processors.len()
                );
                push_processor_failure_event(
                    &mut events,
                    &mut on_event,
                    operation_id,
                    profile_id,
                    progress.saturating_sub(10),
                    detail,
                )?;
                return Err(error).with_context(|| {
                    format!(
                        "modloader installer processor {ordinal}/{} could not be prepared",
                        processors.len()
                    )
                });
            }
        };
        push_processor_event(
            &mut events,
            &mut on_event,
            processor_operation_event(
                operation_id,
                profile_id,
                LauncherEventKind::Planning,
                format!(
                    "Prepared modloader installer processor {ordinal}/{}.",
                    processors.len()
                ),
                Some(progress.saturating_sub(10)),
            ),
        )?;
        let completion = match runner(&spec) {
            Ok(completion) => completion,
            Err(error) => {
                let detail = format!(
                    "Modloader installer processor {ordinal}/{} failed: {error}",
                    processors.len()
                );
                push_processor_failure_event(
                    &mut events,
                    &mut on_event,
                    operation_id,
                    profile_id,
                    progress,
                    detail,
                )?;
                return Err(error).with_context(|| {
                    format!(
                        "modloader installer processor {ordinal}/{} failed",
                        processors.len()
                    )
                });
            }
        };
        if completion.exit_code != 0 {
            let detail = processor_completion_error_message(ordinal, processors.len(), &completion);
            push_processor_failure_event(
                &mut events,
                &mut on_event,
                operation_id,
                profile_id,
                progress,
                detail.clone(),
            )?;
            return Err(anyhow!(detail));
        }
        if let Err(error) = verify_modloader_processor_outputs(processor) {
            let detail = format!(
                "Modloader installer processor {ordinal}/{} output verification failed: {error}",
                processors.len()
            );
            push_processor_failure_event(
                &mut events,
                &mut on_event,
                operation_id,
                profile_id,
                progress,
                detail,
            )?;
            return Err(error);
        }
        push_processor_event(
            &mut events,
            &mut on_event,
            processor_operation_event(
                operation_id,
                profile_id,
                LauncherEventKind::Verifying,
                format!(
                    "Verified modloader installer processor {ordinal}/{} outputs.",
                    processors.len()
                ),
                Some(progress),
            ),
        )?;
    }

    push_processor_event(
        &mut events,
        &mut on_event,
        processor_operation_event(
            operation_id,
            profile_id,
            LauncherEventKind::Completed,
            "Modloader installer processors completed.",
            Some(100),
        ),
    )?;

    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: profile_id.to_owned(),
        events,
    })
}

struct ProcessCompletion {
    exit_code: i32,
    stdout_tail: String,
    stderr_tail: String,
}

impl ProcessCompletion {
    #[cfg(test)]
    fn success() -> Self {
        Self {
            exit_code: 0,
            stdout_tail: String::new(),
            stderr_tail: String::new(),
        }
    }

    #[cfg(test)]
    fn failure(
        exit_code: i32,
        stdout_tail: impl Into<String>,
        stderr_tail: impl Into<String>,
    ) -> Self {
        Self {
            exit_code,
            stdout_tail: stdout_tail.into(),
            stderr_tail: stderr_tail.into(),
        }
    }
}

fn run_process_command_spec_to_completion(spec: &ProcessCommandSpec) -> Result<ProcessCompletion> {
    ensure!(!spec.executable.trim().is_empty(), "executable is required");
    prepare_process_working_dir(spec)?;
    let spawn_args = process_spawn_args(spec)?;
    let mut command = Command::new(&spec.executable);
    command
        .args(&spawn_args)
        .current_dir(&spec.working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for env_var in &spec.env {
        command.env(&env_var.key, &env_var.value);
    }
    apply_windowless_child_process(&mut command);
    let output = command.output()?;
    Ok(ProcessCompletion {
        exit_code: output.status.code().unwrap_or(1),
        stdout_tail: process_output_tail(&output.stdout),
        stderr_tail: process_output_tail(&output.stderr),
    })
}

fn process_output_tail(bytes: &[u8]) -> String {
    const MAX_OUTPUT_TAIL_LINES: usize = 20;
    let text = String::from_utf8_lossy(bytes);
    let lines = text.lines().collect::<Vec<_>>();
    let start = lines.len().saturating_sub(MAX_OUTPUT_TAIL_LINES);
    lines[start..].join("\n")
}

#[cfg(windows)]
fn apply_windowless_child_process(command: &mut Command) {
    use std::os::windows::process::CommandExt;

    command.creation_flags(WINDOWS_WINDOWLESS_PROCESS_FLAGS);
}

#[cfg(not(windows))]
fn apply_windowless_child_process(_command: &mut Command) {}

fn processor_completion_error_message(
    ordinal: usize,
    total: usize,
    completion: &ProcessCompletion,
) -> String {
    let mut message = format!(
        "modloader installer processor {ordinal}/{total} exited with code {}",
        completion.exit_code
    );
    if !completion.stderr_tail.trim().is_empty() {
        message.push_str("; stderr tail: ");
        message.push_str(completion.stderr_tail.trim());
    }
    if !completion.stdout_tail.trim().is_empty() {
        message.push_str("; stdout tail: ");
        message.push_str(completion.stdout_tail.trim());
    }
    message
}

fn verify_modloader_processor_outputs(processor: &ModloaderInstallerProcessorPlan) -> Result<()> {
    for (path, expected_sha1) in &processor.expected_outputs {
        let expected_sha1 = expected_sha1.trim().to_ascii_lowercase();
        ensure!(
            expected_sha1.len() == 40
                && expected_sha1
                    .chars()
                    .all(|character| character.is_ascii_hexdigit()),
            "modloader processor output '{}' declares an invalid SHA-1 hash",
            path
        );
        let bytes = fs::read(path)
            .with_context(|| format!("modloader processor output '{}' was not written", path))?;
        ensure!(
            sha1_hex(&bytes) == expected_sha1,
            "modloader processor output '{}' sha1 mismatch",
            path
        );
    }
    Ok(())
}

fn processor_progress(ordinal: usize, total: usize) -> u8 {
    let total = total.max(1);
    let progress = 20 + ((ordinal * 70) / total);
    progress.min(95) as u8
}

fn push_processor_event<F>(
    events: &mut Vec<LauncherEvent>,
    on_event: &mut F,
    event: LauncherEvent,
) -> Result<()>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    on_event(event.clone())?;
    events.push(event);
    Ok(())
}

fn push_processor_failure_event<F>(
    events: &mut Vec<LauncherEvent>,
    on_event: &mut F,
    operation_id: Uuid,
    profile_id: &str,
    progress_percent: u8,
    message: String,
) -> Result<()>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    push_processor_event(
        events,
        on_event,
        processor_operation_event(
            operation_id,
            profile_id,
            LauncherEventKind::Failed,
            message,
            Some(progress_percent.min(99)),
        ),
    )
}

fn processor_operation_event(
    operation_id: Uuid,
    profile_id: &str,
    kind: LauncherEventKind,
    message: impl Into<String>,
    progress_percent: Option<u8>,
) -> LauncherEvent {
    let mut event = operation_event(operation_id, kind, message, progress_percent);
    event.operation = Some(LauncherOperation::DownloadArtifacts);
    event.subject_id = Some(profile_id.to_owned());
    event
}

fn build_modloader_installer_processor_plan(
    profile: &ProfileSummary,
    processor: &ModloaderInstallerProcessor,
    installer_data: &BTreeMap<String, ModloaderInstallerDataValue>,
    installer_path: Option<&str>,
    executable: &str,
    working_dir: &str,
    directories: &LauncherDirectories,
) -> Result<ModloaderInstallerProcessorPlan> {
    let jar = trimmed_optional(processor.jar.clone())
        .ok_or_else(|| anyhow!("modloader installer processor jar is required"))?;
    let executable_jar = maven_coordinate_cache_path(&directories.cache_dir, &jar)?;
    let mut classpath = vec![executable_jar.clone()];
    for coordinate in &processor.classpath {
        let Some(coordinate) = trimmed_optional(Some(coordinate.clone())) else {
            continue;
        };
        let entry = maven_coordinate_cache_path(&directories.cache_dir, &coordinate)?;
        if !classpath.contains(&entry) {
            classpath.push(entry);
        }
    }

    let mut placeholders = modloader_installer_processor_placeholders(
        profile,
        directories,
        installer_data,
        installer_path,
    )?;
    let mut expected_outputs = BTreeMap::new();
    for (placeholder, expected_hash) in &processor.outputs {
        let token = modloader_processor_placeholder_token(placeholder)?;
        let path =
            placeholders
                .get(placeholder)
                .cloned()
                .unwrap_or(modloader_processor_output_path(
                    profile,
                    &token,
                    directories,
                )?);
        placeholders.insert(placeholder.clone(), path.clone());
        if let Some(expected_hash) = expected_hash.as_str().map(str::trim) {
            if !expected_hash.is_empty() {
                expected_outputs.insert(
                    path,
                    substitute_modloader_processor_placeholders(
                        expected_hash,
                        &placeholders,
                        &directories.cache_dir,
                    )?,
                );
            }
        }
    }

    let mut args = Vec::new();
    for arg in &processor.args {
        push_modloader_processor_arg_values(&mut args, arg, &placeholders, &directories.cache_dir)?;
    }

    Ok(ModloaderInstallerProcessorPlan {
        executable: executable.to_owned(),
        executable_jar,
        classpath,
        args,
        working_dir: working_dir.to_owned(),
        expected_outputs,
    })
}

fn modloader_installer_processor_placeholders(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
    installer_data: &BTreeMap<String, ModloaderInstallerDataValue>,
    installer_path: Option<&str>,
) -> Result<BTreeMap<String, String>> {
    let client_jar = format!(
        "{}/versions/{}/client.jar",
        directories.cache_dir, profile.game_version
    );
    let working_dir = format!("{}/profiles/{}", directories.data_dir, profile.id);
    let mut placeholders = BTreeMap::new();
    placeholders.insert("{CACHE_DIR}".to_owned(), directories.cache_dir.clone());
    placeholders.insert(
        "{LIBRARY_DIR}".to_owned(),
        format!("{}/libraries", directories.cache_dir),
    );
    placeholders.insert("{MINECRAFT_JAR}".to_owned(), client_jar);
    placeholders.insert(
        "{MINECRAFT_VERSION}".to_owned(),
        profile.game_version.clone(),
    );
    placeholders.insert("{ROOT}".to_owned(), working_dir.clone());
    placeholders.insert("{SIDE}".to_owned(), "client".to_owned());
    placeholders.insert("{WORKING_DIR}".to_owned(), working_dir);
    if let Some(installer_path) = installer_path {
        placeholders.insert("{INSTALLER}".to_owned(), installer_path.to_owned());
    }
    for (key, value) in installer_data {
        let Some(raw_value) = value.client.as_ref() else {
            continue;
        };
        let value = modloader_installer_data_value(raw_value, profile, directories)?;
        placeholders.insert(format!("{{{key}}}"), value);
    }
    Ok(placeholders)
}

fn modloader_installer_data_value(
    value: &Value,
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<String> {
    let raw = match value {
        Value::String(value) => value.trim(),
        Value::Number(number) => return Ok(number.to_string()),
        Value::Bool(value) => return Ok(value.to_string()),
        Value::Null => return Ok(String::new()),
        Value::Array(_) | Value::Object(_) => {
            bail!("modloader installer data values must be scalars")
        }
    };
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        return Ok(raw[1..raw.len() - 1].to_owned());
    }
    if raw.starts_with('[') && raw.ends_with(']') && raw.len() >= 2 {
        return maven_coordinate_cache_path(&directories.cache_dir, &raw[1..raw.len() - 1]);
    }
    if let Some(relative) = raw.strip_prefix('/') {
        ensure_safe_relative_path(relative, "modloader installer data path")?;
        return Ok(format!(
            "{}/modloaders/{}/{}/installer-data/{}",
            directories.cache_dir,
            modloader_slug(&profile.loader),
            profile.game_version,
            relative
        ));
    }
    Ok(raw.to_owned())
}

fn modloader_processor_placeholder_token(placeholder: &str) -> Result<String> {
    let trimmed = placeholder.trim();
    ensure!(
        trimmed.starts_with('{') && trimmed.ends_with('}') && trimmed.len() > 2,
        "modloader installer output placeholder must use braces: {trimmed}"
    );
    let token = &trimmed[1..trimmed.len() - 1];
    ensure_safe_path_segment(
        &profile_id_from_name(token),
        "modloader processor output token",
    )?;
    Ok(token.to_owned())
}

fn modloader_processor_output_path(
    profile: &ProfileSummary,
    token: &str,
    directories: &LauncherDirectories,
) -> Result<String> {
    let filename = format!("{}.jar", profile_id_from_name(token));
    ensure_safe_path_segment(&filename, "modloader processor output filename")?;
    Ok(format!(
        "{}/modloaders/{}/{}/processor-outputs/{}",
        directories.cache_dir,
        modloader_slug(&profile.loader),
        profile.game_version,
        filename
    ))
}

fn push_modloader_processor_arg_values(
    args: &mut Vec<String>,
    value: &Value,
    placeholders: &BTreeMap<String, String>,
    cache_dir: &str,
) -> Result<()> {
    match value {
        Value::String(raw) => args.push(substitute_modloader_processor_placeholders(
            raw,
            placeholders,
            cache_dir,
        )?),
        Value::Number(number) => args.push(number.to_string()),
        Value::Bool(value) => args.push(value.to_string()),
        Value::Array(values) => {
            for value in values {
                push_modloader_processor_arg_values(args, value, placeholders, cache_dir)?;
            }
        }
        Value::Null => {}
        Value::Object(_) => return Err(anyhow!("modloader processor arguments cannot be objects")),
    }
    Ok(())
}

fn modloader_processor_maven_argument_references(args: &[Value]) -> Result<Vec<String>> {
    let mut references = Vec::new();
    for arg in args {
        collect_modloader_processor_maven_argument_references(arg, &mut references)?;
    }
    Ok(references)
}

fn collect_modloader_processor_maven_argument_references(
    value: &Value,
    references: &mut Vec<String>,
) -> Result<()> {
    match value {
        Value::String(raw) => {
            let trimmed = raw.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
                let coordinate = trimmed[1..trimmed.len() - 1].to_owned();
                maven_coordinate_artifact_path(&coordinate)?;
                references.push(coordinate);
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_modloader_processor_maven_argument_references(value, references)?;
            }
        }
        Value::Number(_) | Value::Bool(_) | Value::Null => {}
        Value::Object(_) => return Err(anyhow!("modloader processor arguments cannot be objects")),
    }
    Ok(())
}

fn substitute_modloader_processor_placeholders(
    value: &str,
    placeholders: &BTreeMap<String, String>,
    cache_dir: &str,
) -> Result<String> {
    let mut substituted = value.to_owned();
    for (placeholder, replacement) in placeholders {
        substituted = substituted.replace(placeholder, replacement);
    }
    ensure!(
        !substituted.contains('{') && !substituted.contains('}'),
        "unsupported modloader processor placeholder in argument '{value}'"
    );
    if substituted.starts_with('[') && substituted.ends_with(']') && substituted.len() >= 2 {
        return maven_coordinate_cache_path(cache_dir, &substituted[1..substituted.len() - 1]);
    }
    Ok(substituted)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExtractedModloaderInstallerMetadata {
    version: GeneratedModloaderVersionJson,
    processors: Vec<ModloaderInstallerProcessor>,
}

fn extract_modloader_installer_metadata<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<ExtractedModloaderInstallerMetadata> {
    let mut version = None;
    if let Ok(mut version_file) = archive.by_name("version.json") {
        let mut json = String::new();
        version_file.read_to_string(&mut json)?;
        version = Some(serde_json::from_str::<GeneratedModloaderVersionJson>(
            &json,
        )?);
    }
    if let Ok(mut profile_file) = archive.by_name("install_profile.json") {
        let mut json = String::new();
        profile_file.read_to_string(&mut json)?;
        let profile = serde_json::from_str::<ModloaderInstallerProfileJson>(&json)?;
        let mut version = match (version, profile.version_info) {
            (Some(mut version), Some(profile_version)) => {
                merge_generated_modloader_libraries(&mut version, profile_version.libraries);
                version
            }
            (Some(version), None) => version,
            (None, Some(profile_version)) => profile_version,
            (None, None) => {
                return Err(anyhow!(
                    "installer did not include version.json or install_profile.json versionInfo"
                ));
            }
        };
        merge_generated_modloader_libraries(&mut version, profile.libraries);
        version.installer_data = profile.data;
        return Ok(ExtractedModloaderInstallerMetadata {
            version,
            processors: profile.processors,
        });
    }
    if let Some(version) = version {
        return Ok(ExtractedModloaderInstallerMetadata {
            version,
            processors: Vec::new(),
        });
    }
    Err(anyhow!(
        "modloader installer did not include version.json or install_profile.json versionInfo"
    ))
}

fn merge_generated_modloader_libraries(
    version: &mut GeneratedModloaderVersionJson,
    libraries: Vec<MinecraftLibrary>,
) {
    for library in libraries {
        if version
            .libraries
            .iter()
            .any(|existing| existing.name == library.name)
        {
            continue;
        }
        version.libraries.push(library);
    }
}

fn extract_modloader_installer_data_files_for_profile<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    profile: &ProfileSummary,
    installer_data: &BTreeMap<String, ModloaderInstallerDataValue>,
    directories: &LauncherDirectories,
) -> Result<usize> {
    let mut required_paths = Vec::new();
    for value in installer_data.values() {
        let Some(Value::String(raw)) = value.client.as_ref() else {
            continue;
        };
        let Some(relative) = raw.trim().strip_prefix('/') else {
            continue;
        };
        ensure_safe_relative_path(relative, "modloader installer data path")?;
        if !required_paths.iter().any(|path| path == relative) {
            required_paths.push(relative.to_owned());
        }
    }
    if required_paths.is_empty() {
        return Ok(0);
    }

    let data_root = PathBuf::from(&directories.cache_dir)
        .join("modloaders")
        .join(modloader_slug(&profile.loader))
        .join(&profile.game_version)
        .join("installer-data");
    let mut extracted = 0usize;
    for relative in required_paths {
        let mut entry = archive.by_name(&relative).with_context(|| {
            format!("modloader installer did not include data file /{relative}")
        })?;
        if entry.is_dir() {
            continue;
        }
        let destination = data_root.join(&relative);
        ensure!(
            path_starts_with(&destination, &data_root),
            "modloader installer data file escapes the data directory"
        );
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination).map_err(|error| {
            anyhow!(
                "failed to create modloader installer data file {}: {error}",
                display_path(&destination)
            )
        })?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            anyhow!("failed to extract modloader installer data file /{relative}: {error}")
        })?;
        extracted += 1;
    }
    Ok(extracted)
}

fn read_jar_main_class(path: impl AsRef<Path>) -> Result<String> {
    let path = path.as_ref();
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(fs::File::open(path)?))?;
    let mut manifest = archive.by_name("META-INF/MANIFEST.MF").with_context(|| {
        format!(
            "jar '{}' does not include META-INF/MANIFEST.MF",
            path.display()
        )
    })?;
    let mut manifest_text = String::new();
    manifest.read_to_string(&mut manifest_text)?;
    manifest_main_class(&manifest_text).ok_or_else(|| {
        anyhow!(
            "jar '{}' manifest does not declare Main-Class",
            path.display()
        )
    })
}

fn manifest_main_class(manifest: &str) -> Option<String> {
    let mut unfolded: Vec<String> = Vec::new();
    for line in manifest.lines() {
        if let Some(continued) = line.strip_prefix(' ') {
            if let Some(last) = unfolded.last_mut() {
                last.push_str(continued);
            }
        } else {
            unfolded.push(line.trim_end_matches('\r').to_owned());
        }
    }

    unfolded.into_iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.eq_ignore_ascii_case("Main-Class") {
            let main_class = value.trim();
            if !main_class.is_empty() {
                return Some(main_class.to_owned());
            }
        }
        None
    })
}

fn client_modloader_installer_processors(
    processors: &[ModloaderInstallerProcessor],
) -> impl Iterator<Item = &ModloaderInstallerProcessor> {
    processors.iter().filter(|processor| {
        processor.sides.is_empty()
            || processor
                .sides
                .iter()
                .any(|side| side.eq_ignore_ascii_case("client"))
    })
}

fn modloader_processor_coordinates(
    processors: &[ModloaderInstallerProcessor],
) -> Result<BTreeSet<String>> {
    let mut coordinates = BTreeSet::new();
    for processor in processors {
        if let Some(jar) = trimmed_optional(processor.jar.clone()) {
            coordinates.insert(jar);
        }
        for coordinate in &processor.classpath {
            if let Some(coordinate) = trimmed_optional(Some(coordinate.clone())) {
                coordinates.insert(coordinate);
            }
        }
        for coordinate in modloader_processor_maven_argument_references(&processor.args)? {
            coordinates.insert(coordinate);
        }
    }
    Ok(coordinates)
}

fn push_modloader_coordinate_download_item(
    items: &mut Vec<DownloadItem>,
    loader: &ModLoader,
    coordinate: ModloaderMavenCoordinate,
    base_url: Option<&str>,
    cache_dir: &str,
) -> Result<()> {
    let maven = trimmed_optional(coordinate.maven)
        .ok_or_else(|| anyhow!("modloader dependency Maven coordinate is required"))?;
    let url_base = base_url
        .map(str::to_owned)
        .unwrap_or_else(|| default_modloader_maven_base_url(loader, &maven).to_owned());
    let mut hashes = coordinate.hashes.unwrap_or_default();
    if matches!(loader, ModLoader::Quilt) && maven.starts_with("org.quiltmc:") {
        // Quilt's metadata API can report stale hashes for coordinate-level artifacts while the
        // Maven artifact and sidecar checksums are current. Keep the official HTTPS Maven download
        // and size check, but avoid rejecting valid jars against stale metadata hashes.
        hashes.sha1 = None;
        hashes.sha256 = None;
    }
    push_maven_download_item(
        items,
        &maven,
        &url_base,
        trimmed_optional(hashes.sha1),
        trimmed_optional(hashes.sha256),
        coordinate.file_size,
        cache_dir,
    )
}

fn push_modloader_library_download_item(
    items: &mut Vec<DownloadItem>,
    library: ModloaderLauncherLibrary,
    cache_dir: &str,
) -> Result<()> {
    let base_url = library
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "modloader library '{}' is missing a Maven URL",
                library.name
            )
        })?;
    push_maven_download_item(
        items,
        &library.name,
        base_url,
        trimmed_optional(library.sha1),
        trimmed_optional(library.sha256),
        library.size,
        cache_dir,
    )
}

fn push_maven_download_item(
    items: &mut Vec<DownloadItem>,
    coordinate: &str,
    base_url: &str,
    sha1: Option<String>,
    sha256: Option<String>,
    size: Option<u64>,
    cache_dir: &str,
) -> Result<()> {
    validate_http_download_url(base_url)?;
    let artifact_path = maven_coordinate_artifact_path(coordinate)?;
    let base = reqwest::Url::parse(base_url.trim())?;
    let url = base.join(&artifact_path)?.to_string();
    validate_http_download_url(&url)?;
    items.push(DownloadItem {
        id: format!("modloader-library-{}", profile_id_from_name(coordinate)),
        kind: DownloadKind::Library,
        url,
        sha1,
        sha256,
        sha512: None,
        md5: None,
        murmur2: None,
        size,
        destination: format!("{cache_dir}/libraries/{artifact_path}"),
    });
    Ok(())
}

fn default_modloader_maven_base_url(loader: &ModLoader, coordinate: &str) -> &'static str {
    if coordinate.starts_with("net.fabricmc:") {
        "https://maven.fabricmc.net/"
    } else if matches!(loader, ModLoader::Quilt) || coordinate.starts_with("org.quiltmc:") {
        "https://maven.quiltmc.org/repository/release/"
    } else if matches!(loader, ModLoader::Neoforge) || coordinate.starts_with("net.neoforged:") {
        "https://maven.neoforged.net/releases/"
    } else if matches!(loader, ModLoader::Forge)
        || coordinate.starts_with("net.minecraftforge:")
        || coordinate.starts_with("de.oceanlabs.mcp:")
    {
        "https://maven.minecraftforge.net/"
    } else {
        "https://maven.fabricmc.net/"
    }
}

fn maven_coordinate_cache_path(cache_dir: &str, coordinate: &str) -> Result<String> {
    let artifact_path = maven_coordinate_artifact_path(coordinate)?;
    Ok(format!("{cache_dir}/libraries/{artifact_path}"))
}

fn maven_coordinate_artifact_path(coordinate: &str) -> Result<String> {
    let coordinate = coordinate.trim();
    let (coordinate_without_extension, extension) = coordinate
        .split_once('@')
        .map(|(coordinate, extension)| (coordinate, extension.trim()))
        .unwrap_or((coordinate, "jar"));
    ensure_safe_path_segment(extension, "Maven artifact extension")?;
    let parts = coordinate_without_extension.split(':').collect::<Vec<_>>();
    ensure!(
        parts.len() == 3 || parts.len() == 4,
        "Maven coordinate '{coordinate}' must include group, artifact, version, and optional classifier"
    );
    let group = parts[0].trim();
    let artifact = parts[1].trim();
    let version = parts[2].trim();
    let classifier = parts.get(3).map(|classifier| classifier.trim());
    ensure_safe_relative_path(&group.replace('.', "/"), "Maven group path")?;
    ensure_safe_path_segment(artifact, "Maven artifact id")?;
    ensure_safe_path_segment(version, "Maven version")?;
    if let Some(classifier) = classifier {
        ensure_safe_path_segment(classifier, "Maven classifier")?;
    }
    let file_name = if let Some(classifier) = classifier {
        format!("{artifact}-{version}-{classifier}.{extension}")
    } else {
        format!("{artifact}-{version}.{extension}")
    };
    Ok(format!(
        "{}/{}/{}/{}",
        group.replace('.', "/"),
        artifact,
        version,
        file_name
    ))
}

fn expand_minecraft_arguments(
    arguments: &[MinecraftArgument],
    context: &MinecraftLaunchContext<'_>,
) -> Result<Vec<String>> {
    let mut expanded = Vec::new();
    for argument in arguments {
        match argument {
            MinecraftArgument::String(value) => {
                expanded.push(substitute_minecraft_argument(value, context)?);
            }
            MinecraftArgument::Object(object)
                if minecraft_argument_rules_allow(object, context) =>
            {
                match &object.value {
                    MinecraftArgumentValue::String(value) => {
                        expanded.push(substitute_minecraft_argument(value, context)?);
                    }
                    MinecraftArgumentValue::List(values) => {
                        for value in values {
                            expanded.push(substitute_minecraft_argument(value, context)?);
                        }
                    }
                }
            }
            MinecraftArgument::Object(_) => {}
        }
    }
    Ok(expanded)
}

fn minecraft_argument_rules_allow(
    argument: &MinecraftArgumentObject,
    context: &MinecraftLaunchContext<'_>,
) -> bool {
    if argument.rules.is_empty() {
        return true;
    }
    let current_os = minecraft_os_name();
    let mut allowed = false;
    for rule in &argument.rules {
        let os_matches = rule
            .os
            .as_ref()
            .and_then(|os| os.name.as_deref())
            .map(|name| name == current_os)
            .unwrap_or(true);
        let features_match = rule
            .features
            .as_ref()
            .map(|features| minecraft_rule_features_match(features, context))
            .unwrap_or(true);
        if os_matches && features_match {
            allowed = matches!(rule.action, MinecraftRuleAction::Allow);
        }
    }
    allowed
}

fn minecraft_rule_features_match(
    features: &MinecraftRuleFeatures,
    context: &MinecraftLaunchContext<'_>,
) -> bool {
    let known_features_match = features
        .has_custom_resolution
        .map(|expected| expected == context.profile.resolution.is_some())
        .unwrap_or(true)
        && features
            .is_demo_user
            .map(|expected| !expected)
            .unwrap_or(true)
        && features
            .has_quick_plays_support
            .map(|expected| !expected)
            .unwrap_or(true)
        && features
            .is_quick_play_singleplayer
            .map(|expected| !expected)
            .unwrap_or(true)
        && features
            .is_quick_play_multiplayer
            .map(|expected| !expected)
            .unwrap_or(true)
        && features
            .is_quick_play_realms
            .map(|expected| !expected)
            .unwrap_or(true);

    known_features_match && features.extra.values().all(|expected| !*expected)
}

fn substitute_minecraft_argument(
    value: &str,
    context: &MinecraftLaunchContext<'_>,
) -> Result<String> {
    let resolution_width = context
        .profile
        .resolution
        .as_ref()
        .map(|resolution| resolution.width)
        .unwrap_or(854)
        .to_string();
    let resolution_height = context
        .profile
        .resolution
        .as_ref()
        .map(|resolution| resolution.height)
        .unwrap_or(480)
        .to_string();
    let natives_dir = format!(
        "{}/natives/{}",
        context.cache_dir, context.profile.game_version
    );
    let game_assets = format!("{}/virtual/legacy", context.assets_dir);
    let library_dir = format!("{}/libraries", context.cache_dir);
    let classpath_separator = if cfg!(windows) { ";" } else { ":" };
    let replacements = [
        ("${auth_player_name}", context.username),
        ("${version_name}", context.profile.game_version.as_str()),
        ("${game_directory}", context.working_dir),
        ("${assets_root}", context.assets_dir),
        ("${game_assets}", game_assets.as_str()),
        ("${assets_index_name}", context.asset_index_id.as_str()),
        ("${auth_uuid}", context.uuid),
        ("${auth_access_token}", context.access_token),
        ("${auth_session}", context.access_token),
        ("${user_properties}", "{}"),
        ("${clientid}", ""),
        ("${auth_xuid}", ""),
        ("${user_type}", "msa"),
        ("${version_type}", context.version_type.as_str()),
        ("${natives_directory}", natives_dir.as_str()),
        ("${library_directory}", library_dir.as_str()),
        ("${classpath_separator}", classpath_separator),
        ("${launcher_name}", "TheBoysLauncher"),
        ("${launcher_version}", env!("CARGO_PKG_VERSION")),
        ("${classpath}", context.classpath),
        ("${resolution_width}", resolution_width.as_str()),
        ("${resolution_height}", resolution_height.as_str()),
    ];
    let mut substituted = value.to_owned();
    for (placeholder, replacement) in replacements {
        substituted = substituted.replace(placeholder, replacement);
    }
    ensure!(
        !substituted.contains("${"),
        "unsupported Minecraft launch argument placeholder in '{value}'"
    );
    Ok(substituted)
}

fn server_launch_arguments(server: &ServerLaunchTarget) -> Result<Vec<String>> {
    let address = server.address.trim();
    ensure!(!address.is_empty(), "server address is required");
    validate_server_address(address)?;
    if let Some(port) = server.port {
        ensure!(port > 0, "server port must be greater than zero");
    }

    let mut arguments = vec!["--server".to_owned(), address.to_owned()];
    if let Some(port) = server.port {
        arguments.push("--port".to_owned());
        arguments.push(port.to_string());
    }
    Ok(arguments)
}

fn validate_server_address(address: &str) -> Result<()> {
    ensure!(
        address.len() <= 253,
        "server address must be 253 characters or fewer"
    );
    ensure!(
        !address.contains("://"),
        "server address must be a host, not a URL"
    );
    ensure!(
        !address.chars().any(char::is_control),
        "server address cannot contain control characters"
    );
    ensure!(
        !address.chars().any(char::is_whitespace),
        "server address cannot contain whitespace"
    );
    ensure!(
        !address
            .chars()
            .any(|character| matches!(character, '/' | '\\' | '?' | '#' | '@' | '%')),
        "server address cannot contain URL path, query, fragment, userinfo, or escape characters"
    );
    ensure!(
        address
            .chars()
            .all(|character| character.is_ascii_alphanumeric()
                || matches!(character, '.' | '-' | '_' | ':' | '[' | ']')),
        "server address contains unsupported characters"
    );
    Ok(())
}

fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub async fn fetch_minecraft_version_manifest() -> Result<MinecraftVersionManifest> {
    Ok(reqwest::get(VERSION_MANIFEST_URL).await?.json().await?)
}

pub async fn fetch_minecraft_version_details(url: &str) -> Result<MinecraftVersionDetails> {
    validate_http_download_url(url)?;
    Ok(reqwest::get(url.trim()).await?.json().await?)
}

pub async fn fetch_minecraft_asset_index(url: &str) -> Result<MinecraftAssetIndexObjects> {
    validate_http_download_url(url)?;
    Ok(reqwest::get(url.trim()).await?.json().await?)
}

pub fn resolve_minecraft_version(
    manifest: &MinecraftVersionManifest,
    requested_version: Option<&str>,
) -> Result<MinecraftVersionSummary> {
    let version_id = requested_version
        .filter(|version| !version.trim().is_empty())
        .unwrap_or(&manifest.latest.release);

    manifest
        .versions
        .iter()
        .find(|version| version.id == version_id)
        .map(MinecraftVersionSummary::from)
        .ok_or_else(|| anyhow!("Minecraft version '{version_id}' was not found"))
}

pub fn minecraft_version_summaries(
    manifest: &MinecraftVersionManifest,
) -> Vec<MinecraftVersionSummary> {
    manifest
        .versions
        .iter()
        .map(MinecraftVersionSummary::from)
        .collect()
}

pub fn build_download_plan(
    details: &MinecraftVersionDetails,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure_safe_path_segment(&details.id, "Minecraft version id")?;
    ensure_safe_path_segment(&details.asset_index.id, "Minecraft asset index id")?;
    validate_http_download_url(&details.downloads.client.url)?;
    validate_http_download_url(&details.asset_index.url)?;
    let mut items = Vec::new();

    items.push(DownloadItem {
        id: format!("client-{}", details.id),
        kind: DownloadKind::ClientJar,
        url: details.downloads.client.url.trim().to_owned(),
        sha1: Some(details.downloads.client.sha1.clone()),
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: Some(details.downloads.client.size),
        destination: format!(
            "{}/versions/{}/client.jar",
            directories.cache_dir, details.id
        ),
    });

    items.push(DownloadItem {
        id: format!("asset-index-{}", details.asset_index.id),
        kind: DownloadKind::AssetIndex,
        url: details.asset_index.url.trim().to_owned(),
        sha1: Some(details.asset_index.sha1.clone()),
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: Some(details.asset_index.size),
        destination: format!(
            "{}/assets/indexes/{}.json",
            directories.cache_dir, details.asset_index.id
        ),
    });

    for library in &details.libraries {
        if !library_allowed_on_current_os(library) {
            continue;
        }
        if let Some(artifact) = library.downloads.artifact.as_ref() {
            validate_http_download_url(&artifact.url)?;
            ensure_safe_relative_path(&artifact.path, "library artifact path")?;
            if native_library_coordinate_classifier_for_current_os(library).is_some() {
                let file_name = Path::new(&artifact.path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| {
                        anyhow!("native library artifact path must include a file name")
                    })?;
                items.push(DownloadItem {
                    id: format!("native-library-{}", library.name),
                    kind: DownloadKind::NativeLibrary,
                    url: artifact.url.trim().to_owned(),
                    sha1: Some(artifact.sha1.clone()),
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(artifact.size),
                    destination: format!(
                        "{}/natives/{}/{}",
                        directories.cache_dir, details.id, file_name
                    ),
                });
                continue;
            }
            items.push(DownloadItem {
                id: format!("library-{}", library.name),
                kind: DownloadKind::Library,
                url: artifact.url.trim().to_owned(),
                sha1: Some(artifact.sha1.clone()),
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(artifact.size),
                destination: format!("{}/libraries/{}", directories.cache_dir, artifact.path),
            });
        }
        if let Some((classifier, artifact)) = native_library_artifact_for_current_os(library) {
            validate_http_download_url(&artifact.url)?;
            ensure_safe_relative_path(&artifact.path, "native library artifact path")?;
            let file_name = Path::new(&artifact.path)
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| anyhow!("native library artifact path must include a file name"))?;
            items.push(DownloadItem {
                id: format!("native-library-{}-{classifier}", library.name),
                kind: DownloadKind::NativeLibrary,
                url: artifact.url.trim().to_owned(),
                sha1: Some(artifact.sha1.clone()),
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(artifact.size),
                destination: format!(
                    "{}/natives/{}/{}",
                    directories.cache_dir, details.id, file_name
                ),
            });
        }
    }
    if minecraft_version_needs_modern_jna_override(details) {
        items.push(DownloadItem {
            id: format!("library-{COMPAT_JNA_COORDINATE}"),
            kind: DownloadKind::Library,
            url: COMPAT_JNA_URL.to_owned(),
            sha1: Some(COMPAT_JNA_SHA1.to_owned()),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(COMPAT_JNA_SIZE),
            destination: format!("{}/libraries/{}", directories.cache_dir, COMPAT_JNA_PATH),
        });
    }

    Ok(DownloadPlan {
        version_id: details.id.clone(),
        items,
    })
}

fn prepend_version_json_download_item(
    plan: &mut DownloadPlan,
    version: &MinecraftVersionSummary,
    directories: &LauncherDirectories,
) -> Result<()> {
    ensure!(
        plan.version_id == version.id,
        "download plan version '{}' does not match metadata version '{}'",
        plan.version_id,
        version.id
    );
    validate_http_download_url(&version.url)?;
    let destination = cached_minecraft_version_details_path(&version.id, directories)?;
    plan.items.insert(
        0,
        DownloadItem {
            id: format!("version-json-{}", version.id),
            kind: DownloadKind::VersionJson,
            url: version.url.trim().to_owned(),
            sha1: version.sha1.clone(),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&destination),
        },
    );
    Ok(())
}

pub fn build_curated_pack_file_download_plan(
    pack_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let entry = modpack_catalog_entry(pack_id)?;
    build_curated_pack_file_download_plan_from_entry(&entry, directories)
}

fn build_curated_pack_file_download_plan_from_entry(
    entry: &ModpackCatalogEntry,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let profile_root = PathBuf::from(&directories.data_dir)
        .join("profiles")
        .join(&entry.id);
    let items = curated_pack_files_for_entry(entry)?
        .into_iter()
        .map(|file| pack_file_download_item(&profile_root, file))
        .collect::<Result<Vec<_>>>()?;

    Ok(DownloadPlan {
        version_id: entry.id.clone(),
        items,
    })
}

pub async fn fetch_packwiz_pack_file_download_plan(
    pack_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let (plan, _) = fetch_packwiz_pack_file_download_plan_with_info(pack_id, directories).await?;
    Ok(plan)
}

pub async fn fetch_packwiz_pack_file_download_plan_with_remote_catalog(
    pack_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let catalog = fetch_modpack_catalog_with_fallback().await;
    let entry = catalog
        .iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let (plan, _) = fetch_packwiz_pack_file_download_plan_for_entry(entry, directories).await?;
    Ok(plan)
}

async fn fetch_packwiz_pack_file_download_plan_with_info(
    pack_id: &str,
    directories: &LauncherDirectories,
) -> Result<(DownloadPlan, PackwizPackInfo)> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let entry = modpack_catalog_entry(pack_id)?;
    fetch_packwiz_pack_file_download_plan_for_entry(&entry, directories).await
}

async fn fetch_packwiz_pack_file_download_plan_for_entry(
    entry: &ModpackCatalogEntry,
    directories: &LauncherDirectories,
) -> Result<(DownloadPlan, PackwizPackInfo)> {
    let pack_info = fetch_packwiz_pack_info(&entry.pack_url).await?;
    let index = fetch_packwiz_index(&entry.pack_url, &pack_info).await?;
    let plan =
        build_packwiz_pack_file_download_plan_from_index(entry, &pack_info, &index, directories)?;
    Ok((plan, pack_info))
}

pub async fn fetch_install_auxiliary_download_plan_for_pack_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let (mut plan, pack_info) =
        fetch_packwiz_pack_file_download_plan_with_info(&profile.id, directories).await?;
    if pack_info.loader != ModLoader::Vanilla {
        append_modloader_items_for_pack_info(&mut plan, profile, &pack_info, directories)?;
    }
    Ok(plan)
}

/// Resolve the profile, file plan and loader pin from one manifest revision.
pub async fn resolve_packwiz_install(
    entry: &ModpackCatalogEntry,
    directories: &LauncherDirectories,
) -> Result<(ProfileSummary, DownloadPlan, Option<String>)> {
    let (mut plan, info) =
        fetch_packwiz_pack_file_download_plan_for_entry(entry, directories).await?;
    let profile = pack_profile_from_catalog_entry_and_pack_info(entry, &info)?;
    append_modloader_items_for_pack_info(&mut plan, &profile, &info, directories)?;
    Ok((profile, plan, info.loader_version))
}

pub async fn fetch_install_auxiliary_download_plan_for_catalog_entry_profile(
    entry: &ModpackCatalogEntry,
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let (mut plan, pack_info) =
        fetch_packwiz_pack_file_download_plan_for_entry(entry, directories).await?;
    if pack_info.loader != ModLoader::Vanilla {
        append_modloader_items_for_pack_info(&mut plan, profile, &pack_info, directories)?;
    }
    Ok(plan)
}

pub async fn fetch_install_auxiliary_download_plan_for_pack_profile_with_remote_catalog(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let catalog = fetch_modpack_catalog_with_fallback().await;
    let entry = catalog
        .iter()
        .find(|pack| pack.id == profile.id)
        .ok_or_else(|| anyhow!("pack '{}' was not found", profile.id))?;
    fetch_install_auxiliary_download_plan_for_catalog_entry_profile(entry, profile, directories)
        .await
}

pub async fn fetch_repair_auxiliary_download_plan_for_profile_with_remote_catalog(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let catalog = fetch_modpack_catalog_with_fallback().await;
    fetch_repair_auxiliary_download_plan_for_profile_with_catalog(profile, &catalog, directories)
        .await
}

pub async fn fetch_repair_auxiliary_download_plan_for_profile_with_catalog(
    profile: &ProfileSummary,
    catalog: &[ModpackCatalogEntry],
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    if let Some(entry) = repair_catalog_entry_for_profile(profile, catalog) {
        return fetch_install_auxiliary_download_plan_for_catalog_entry_profile(
            entry,
            profile,
            directories,
        )
        .await;
    }
    build_repair_auxiliary_download_plan_for_profile(profile, directories)
}

fn repair_catalog_entry_for_profile<'a>(
    profile: &ProfileSummary,
    catalog: &'a [ModpackCatalogEntry],
) -> Option<&'a ModpackCatalogEntry> {
    profile.installed_pack_version.as_ref()?;
    catalog.iter().find(|pack| pack.id == profile.id)
}

fn build_packwiz_pack_file_download_plan_from_index(
    entry: &ModpackCatalogEntry,
    pack_info: &PackwizPackInfo,
    index: &PackwizIndexInfo,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(
        !index.hash_format.trim().is_empty(),
        "packwiz index hash-format is required"
    );
    let profile_root = PathBuf::from(&directories.data_dir)
        .join("profiles")
        .join(&entry.id);
    let mut files = curated_pack_files_for_entry(entry)?;
    if let Some(index_file) = pack_info.index_file.as_deref() {
        let hashes = match (
            pack_info.index_hash_format.as_deref(),
            pack_info.index_hash.as_deref(),
        ) {
            (Some(hash_format), Some(hash)) => packwiz_download_hashes(hash_format, hash)?,
            _ => PackwizHashes::default(),
        };
        files.push(CuratedPackFile {
            id: format!("{}-packwiz-index", entry.id),
            url: resolve_packwiz_relative_url(&entry.pack_url, index_file)?,
            sha1: hashes.sha1,
            sha256: hashes.sha256,
            sha512: hashes.sha512,
            md5: hashes.md5,
            murmur2: hashes.murmur2,
            size: None,
            target_path: index_file.to_owned(),
            preserve: false,
        });
    }

    for file in &index.files {
        let hashes = packwiz_download_hashes(&index.hash_format, &file.hash)?;
        let target_path = file.alias.as_deref().unwrap_or(&file.file);
        let role = if file.metafile {
            "metafile"
        } else if file.preserve {
            "preserved"
        } else {
            "file"
        };
        let hash_prefix = file.hash.chars().take(12).collect::<String>();
        files.push(CuratedPackFile {
            id: profile_id_from_name(&format!(
                "{} {} {} {}",
                entry.id, role, target_path, hash_prefix
            )),
            url: resolve_packwiz_relative_url(&entry.pack_url, &file.file)?,
            sha1: hashes.sha1,
            sha256: hashes.sha256,
            sha512: hashes.sha512,
            md5: hashes.md5,
            murmur2: hashes.murmur2,
            size: None,
            target_path: target_path.to_owned(),
            preserve: file.preserve,
        });
    }

    let items = files
        .into_iter()
        .map(|file| pack_file_download_item(&profile_root, file))
        .collect::<Result<Vec<_>>>()?;

    Ok(DownloadPlan {
        version_id: entry.id.clone(),
        items,
    })
}

pub fn build_modloader_download_plan(
    profile_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    let profile = load_profiles()?
        .into_iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    build_modloader_download_plan_for_profile(&profile, directories)
}

pub fn build_modloader_download_plan_for_profile_with_loader_version(
    profile: &ProfileSummary,
    loader_version_override: Option<&str>,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    build_modloader_download_plan_for_profile_and_version(
        profile,
        loader_version_override,
        directories,
    )
}

pub fn build_modloader_dependency_download_plan(
    profile_id: &str,
    directories: &LauncherDirectories,
) -> Result<Option<DownloadPlan>> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    let profile = load_profiles()?
        .into_iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    build_modloader_dependency_download_plan_for_profile(&profile, directories)
}

pub fn build_modloader_dependency_download_plan_for_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<Option<DownloadPlan>> {
    let Some(loader_id) = modloader_metadata_loader_id(&profile.loader) else {
        return Ok(None);
    };
    let path = modloader_metadata_path(loader_id, &profile.game_version, directories)?;
    if !path.is_file() {
        return Ok(None);
    }
    Ok(Some(
        build_modloader_dependency_download_plan_from_metadata(
            profile,
            &fs::read_to_string(path)?,
            directories,
        )?,
    ))
}

pub fn build_managed_java_runtime_download_plan(
    request: JavaRuntimeDownloadRequest,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let runtime_id = profile_id_from_name(&request.runtime_id);
    ensure!(!runtime_id.is_empty(), "runtime_id is required");
    validate_http_download_url(&request.url)?;

    let archive_file_name = request
        .archive_file_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("runtime.zip");
    ensure!(
        Path::new(archive_file_name)
            .file_name()
            .and_then(|name| name.to_str())
            == Some(archive_file_name),
        "runtime archive file name must not contain path separators"
    );

    let runtime_root = PathBuf::from(&directories.data_dir)
        .join("runtimes")
        .join(&runtime_id);
    let destination = runtime_root.join("downloads").join(archive_file_name);
    ensure!(
        path_starts_with(&destination, &runtime_root),
        "runtime archive destination is outside the runtime directory"
    );

    Ok(DownloadPlan {
        version_id: runtime_id.clone(),
        items: vec![DownloadItem {
            id: format!("java-runtime-archive-{runtime_id}"),
            kind: DownloadKind::JavaRuntimeArchive,
            url: request.url.trim().to_owned(),
            sha1: request.sha1,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: request.size,
            destination: display_path(&destination),
        }],
    })
}

pub fn plan_managed_java_runtime_install(plan: &DownloadPlan) -> Result<OperationPlan> {
    ensure!(
        !plan.version_id.trim().is_empty(),
        "runtime version_id is required"
    );
    ensure!(
        !plan.items.is_empty(),
        "runtime install requires at least one downloaded archive"
    );
    ensure!(
        plan.items
            .iter()
            .all(|item| item.kind == DownloadKind::JavaRuntimeArchive),
        "runtime install plan only accepts Java runtime archive items"
    );

    let runtime_root = managed_runtime_root_from_archive_plan(plan)?;
    let archive_count = plan.items.len();
    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::InstallJavaRuntime,
        subject_id: plan.version_id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Queued,
                format!("Java runtime install queued for {}", plan.version_id),
                Some(0),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Verifying,
                format!("Verified {archive_count} Java runtime archive(s)."),
                Some(35),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!(
                    "Prepared managed runtime directory {}.",
                    display_path(&runtime_root)
                ),
                Some(70),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                format!(
                    "Java runtime {} is ready for archive extraction.",
                    plan.version_id
                ),
                Some(100),
            ),
        ],
    })
}

pub fn execute_managed_java_runtime_install(plan: &DownloadPlan) -> Result<OperationPlan> {
    ensure!(
        !plan.version_id.trim().is_empty(),
        "runtime version_id is required"
    );
    ensure!(
        !plan.items.is_empty(),
        "runtime install requires at least one downloaded archive"
    );
    ensure!(
        plan.items
            .iter()
            .all(|item| item.kind == DownloadKind::JavaRuntimeArchive),
        "runtime install only accepts Java runtime archive items"
    );

    let runtime_root = managed_runtime_root_from_archive_plan(plan)?;
    fs::create_dir_all(&runtime_root)?;
    let mut extracted_files = 0usize;
    for item in &plan.items {
        extracted_files += extract_managed_java_runtime_archive(item, &runtime_root)?;
    }

    let archive_count = plan.items.len();
    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::InstallJavaRuntime,
        subject_id: plan.version_id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Queued,
                format!("Java runtime install queued for {}", plan.version_id),
                Some(0),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Verifying,
                format!("Verified {archive_count} Java runtime archive(s)."),
                Some(30),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!(
                    "Extracted {extracted_files} Java runtime file(s) into {}.",
                    display_path(&runtime_root)
                ),
                Some(85),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                format!("Java runtime {} is installed.", plan.version_id),
                Some(100),
            ),
        ],
    })
}

fn extract_managed_java_runtime_archive(item: &DownloadItem, runtime_root: &Path) -> Result<usize> {
    let archive_path = Path::new(&item.destination);
    let archive_name = archive_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if archive_name.ends_with(".zip") {
        extract_managed_java_runtime_zip(item, runtime_root)
    } else if archive_name.ends_with(".tar.gz") || archive_name.ends_with(".tgz") {
        extract_managed_java_runtime_tar_gz(item, runtime_root)
    } else {
        Err(anyhow!(
            "unsupported Java runtime archive format: {}",
            item.destination
        ))
    }
}

fn extract_managed_java_runtime_zip(item: &DownloadItem, runtime_root: &Path) -> Result<usize> {
    let archive_file = fs::File::open(&item.destination).map_err(|error| {
        anyhow!(
            "failed to open Java runtime archive {}: {error}",
            item.destination
        )
    })?;
    let mut archive = zip::ZipArchive::new(archive_file).map_err(|error| {
        anyhow!(
            "failed to read Java runtime archive {}: {error}",
            item.destination
        )
    })?;
    let mut extracted_files = 0usize;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            anyhow!("failed to read Java runtime archive entry {index}: {error}")
        })?;
        let enclosed_name = entry.enclosed_name().ok_or_else(|| {
            anyhow!(
                "Java runtime archive contains an unsafe path: {}",
                entry.name()
            )
        })?;
        ensure_safe_archive_path(&enclosed_name)?;
        let destination = runtime_root.join(enclosed_name);
        ensure!(
            path_starts_with(&destination, runtime_root),
            "Java runtime archive entry escapes the runtime directory"
        );

        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
            continue;
        }

        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination).map_err(|error| {
            anyhow!(
                "failed to create extracted runtime file {}: {error}",
                display_path(&destination)
            )
        })?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            anyhow!(
                "failed to extract Java runtime archive entry {}: {error}",
                entry.name()
            )
        })?;
        extracted_files += 1;
    }

    Ok(extracted_files)
}

fn extract_managed_java_runtime_tar_gz(item: &DownloadItem, runtime_root: &Path) -> Result<usize> {
    let archive_file = fs::File::open(&item.destination).map_err(|error| {
        anyhow!(
            "failed to open Java runtime archive {}: {error}",
            item.destination
        )
    })?;
    let decoder = flate2::read::GzDecoder::new(archive_file);
    let mut archive = tar::Archive::new(decoder);
    let mut regular_files = BTreeSet::new();
    let mut aliases = Vec::new();
    let mut extracted_files = 0usize;

    for entry in archive.entries().map_err(|error| {
        anyhow!(
            "failed to read Java runtime archive {}: {error}",
            item.destination
        )
    })? {
        let mut entry =
            entry.map_err(|error| anyhow!("failed to read Java runtime archive entry: {error}"))?;
        let entry_path = entry
            .path()
            .map_err(|error| anyhow!("failed to read Java runtime archive entry path: {error}"))?
            .to_path_buf();
        ensure_safe_archive_path(&entry_path)?;
        let destination = runtime_root.join(&entry_path);
        ensure!(
            path_starts_with(&destination, runtime_root),
            "Java runtime archive entry escapes the runtime directory"
        );

        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&destination)?;
            continue;
        }

        if entry.header().entry_type().is_symlink() {
            // Temurin shares license files across modules and libjsig across JVMs.
            // Never create links or follow archive paths on disk.
            let target = entry
                .link_name()?
                .context("Missing Java archive link target")?;
            if entry_path.ends_with("man/ja") && target.as_ref() == Path::new("ja_JP.UTF-8") {
                continue; // Java 8 alias for the Japanese manual directory.
            }
            let mut source = entry_path
                .parent()
                .context("Missing archive parent")?
                .to_owned();
            for part in target.components() {
                match part {
                    Component::Normal(name) => source.push(name),
                    Component::CurDir => (),
                    Component::ParentDir if source.pop() => (),
                    _ => bail!("Invalid Java archive link target"),
                }
            }
            aliases.push((source, entry_path));
            continue;
        }
        regular_files.insert(entry_path.clone());
        ensure!(
            entry.header().entry_type().is_file(),
            "Java runtime archive contains an unsupported entry type: {}",
            display_path(&entry_path)
        );
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination).map_err(|error| {
            anyhow!(
                "failed to create extracted runtime file {}: {error}",
                display_path(&destination)
            )
        })?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            anyhow!(
                "failed to extract Java runtime archive entry {}: {error}",
                display_path(&entry_path)
            )
        })?;
        #[cfg(unix)]
        if entry.header().mode()? & 0o100 != 0 {
            use std::os::unix::fs::PermissionsExt;
            // Restore owner execute without importing special or write bits.
            let mode = output.metadata()?.permissions().mode();
            output.set_permissions(fs::Permissions::from_mode(mode | 0o100))?;
        }
        extracted_files += 1;
    }

    for (source, alias) in aliases {
        ensure!(
            regular_files.contains(&source) && !regular_files.contains(&alias),
            "Java archive link must reference a regular file in this archive"
        );
        let destination = runtime_root.join(alias);
        fs::create_dir_all(destination.parent().context("Missing alias directory")?)?;
        write_file_atomic(&destination, &fs::read(runtime_root.join(source))?)?;
        extracted_files += 1;
    }
    Ok(extracted_files)
}

fn ensure_safe_archive_path(path: &Path) -> Result<()> {
    let safe = !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    ensure!(
        safe,
        "archive contains an unsafe path: {}",
        display_path(path)
    );
    Ok(())
}

pub fn extract_native_libraries_from_download_plan(plan: &DownloadPlan) -> Result<usize> {
    ensure!(
        !plan.version_id.trim().is_empty(),
        "native extraction requires a version id"
    );
    let native_items = plan
        .items
        .iter()
        .filter(|item| item.kind == DownloadKind::NativeLibrary)
        .collect::<Vec<_>>();
    let mut extracted_files = 0usize;
    for item in native_items {
        extracted_files += extract_native_library_archive(item, &plan.version_id)?;
    }
    Ok(extracted_files)
}

fn extract_native_library_archive(item: &DownloadItem, version_id: &str) -> Result<usize> {
    ensure!(
        item.kind == DownloadKind::NativeLibrary,
        "only native library artifacts can be extracted as natives"
    );
    ensure_safe_path_segment(version_id, "Minecraft version id")?;
    let archive_path = Path::new(&item.destination);
    ensure!(
        archive_path.is_file(),
        "native library archive has not been downloaded: {}",
        item.destination
    );
    let natives_root = native_library_root_from_archive_path(archive_path, version_id)?;
    let archive_file = fs::File::open(archive_path).map_err(|error| {
        anyhow!(
            "failed to open native library archive {}: {error}",
            item.destination
        )
    })?;
    let mut archive = zip::ZipArchive::new(archive_file).map_err(|error| {
        anyhow!(
            "failed to read native library archive {}: {error}",
            item.destination
        )
    })?;
    let mut extracted_files = 0usize;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            anyhow!("failed to read native library archive entry {index}: {error}")
        })?;
        let Some(enclosed_name) = entry.enclosed_name() else {
            return Err(anyhow!(
                "native library archive contains an unsafe path: {}",
                entry.name()
            ));
        };
        if entry.is_dir() {
            continue;
        }
        if !native_archive_entry_should_extract(&enclosed_name) {
            continue;
        }
        ensure_safe_archive_path(&enclosed_name)?;
        let destination = natives_root.join(
            enclosed_name
                .file_name()
                .ok_or_else(|| anyhow!("native library archive entry must include a file name"))?,
        );
        ensure!(
            path_starts_with(&destination, &natives_root),
            "native library archive entry escapes the natives directory"
        );

        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination).map_err(|error| {
            anyhow!(
                "failed to create extracted native library file {}: {error}",
                display_path(&destination)
            )
        })?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            anyhow!(
                "failed to extract native library archive entry {}: {error}",
                entry.name()
            )
        })?;
        mirror_native_library_for_java_child_path(&destination, &natives_root)?;
        extracted_files += 1;
    }

    Ok(extracted_files)
}

fn mirror_native_library_for_java_child_path(
    destination: &Path,
    natives_root: &Path,
) -> Result<()> {
    let java_natives_root = natives_root.join("java");
    let file_name = destination
        .file_name()
        .ok_or_else(|| anyhow!("native library destination must include a file name"))?;
    let mirrored_destination = java_natives_root.join(file_name);
    if mirrored_destination == destination {
        return Ok(());
    }
    fs::create_dir_all(&java_natives_root)?;
    fs::copy(destination, &mirrored_destination).map_err(|error| {
        anyhow!(
            "failed to mirror native library file {} to {}: {error}",
            display_path(destination),
            display_path(&mirrored_destination)
        )
    })?;
    Ok(())
}

fn native_library_root_from_archive_path(archive_path: &Path, version_id: &str) -> Result<PathBuf> {
    let native_root = archive_path
        .parent()
        .ok_or_else(|| anyhow!("native library archive destination must have a parent"))?;
    ensure!(
        native_root.file_name().and_then(|name| name.to_str()) == Some(version_id),
        "native library archive must be staged under the matching version natives directory"
    );
    ensure!(
        native_root
            .parent()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            == Some("natives"),
        "native library archive must be staged in a natives directory"
    );
    Ok(native_root.to_path_buf())
}

fn native_archive_entry_should_extract(path: &Path) -> bool {
    if path.components().any(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case("META-INF")
    }) {
        return false;
    }
    path.file_name().is_some()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(native_library_extension_allowed)
            .unwrap_or(false)
}

fn native_library_extension_allowed(extension: &str) -> bool {
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "dll" | "so" | "dylib" | "jnilib"
    )
}

fn managed_runtime_root_from_archive_plan(plan: &DownloadPlan) -> Result<PathBuf> {
    let first = plan
        .items
        .first()
        .ok_or_else(|| anyhow!("runtime install requires at least one downloaded archive"))?;
    let destination = PathBuf::from(&first.destination);
    let downloads_dir = destination
        .parent()
        .ok_or_else(|| anyhow!("runtime archive destination must have a parent directory"))?;
    ensure!(
        downloads_dir.file_name().and_then(|name| name.to_str()) == Some("downloads"),
        "runtime archive must be staged in a downloads directory"
    );
    let runtime_root = downloads_dir
        .parent()
        .ok_or_else(|| anyhow!("runtime archive downloads directory must have a runtime parent"))?;
    ensure!(
        runtime_root.file_name().and_then(|name| name.to_str()) == Some(plan.version_id.as_str()),
        "runtime archive directory must match the runtime version_id"
    );

    for item in &plan.items {
        let item_destination = PathBuf::from(&item.destination);
        ensure!(
            path_starts_with(&item_destination, runtime_root),
            "runtime archive destination is outside the managed runtime directory"
        );
        ensure!(
            item_destination.is_file(),
            "runtime archive has not been downloaded: {}",
            item.destination
        );
    }

    Ok(runtime_root.to_path_buf())
}

pub fn extend_download_plan_with_assets(
    plan: &mut DownloadPlan,
    asset_index: &MinecraftAssetIndexObjects,
    directories: &LauncherDirectories,
) -> Result<()> {
    let mut objects = asset_index.objects.iter().collect::<Vec<_>>();
    objects.sort_by(|left, right| left.0.cmp(right.0));

    for (asset_path, object) in objects {
        ensure!(
            object.hash.len() >= 2,
            "asset '{asset_path}' has an invalid hash"
        );
        let prefix = &object.hash[..2];
        plan.items.push(DownloadItem {
            id: format!("asset-object-{asset_path}"),
            kind: DownloadKind::AssetObject,
            url: format!(
                "https://resources.download.minecraft.net/{prefix}/{}",
                object.hash
            ),
            sha1: Some(object.hash.clone()),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(object.size),
            destination: format!(
                "{}/assets/objects/{prefix}/{}",
                directories.cache_dir, object.hash
            ),
        });
    }

    Ok(())
}

pub async fn build_vanilla_download_plan(
    version_id: Option<&str>,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let manifest = fetch_minecraft_version_manifest().await?;
    let version = resolve_minecraft_version(&manifest, version_id)?;
    let details = fetch_minecraft_version_details(&version.url).await?;
    let mut plan = build_download_plan(&details, directories)?;
    prepend_version_json_download_item(&mut plan, &version, directories)?;
    let asset_index = fetch_minecraft_asset_index(&details.asset_index.url).await?;
    extend_download_plan_with_assets(&mut plan, &asset_index, directories)?;
    Ok(plan)
}

pub fn direct_pack_file_download_plan(plan: &DownloadPlan) -> Result<Option<DownloadPlan>> {
    let items = plan
        .items
        .iter()
        .filter_map(|item| match &item.kind {
            kind if is_pack_file_download_kind(kind) => {
                match is_packwiz_metafile_download_item(item) {
                    Ok(false) => Some(Ok(item.clone())),
                    Ok(true) => None,
                    Err(error) => Some(Err(error)),
                }
            }
            _ => None,
        })
        .collect::<Result<Vec<_>>>()?;
    if items.is_empty() {
        return Ok(None);
    }
    Ok(Some(DownloadPlan {
        version_id: format!("{}-direct-pack-files", plan.version_id),
        items,
    }))
}

fn is_packwiz_metafile_download_item(item: &DownloadItem) -> Result<bool> {
    let parsed = reqwest::Url::parse(item.url.trim())
        .map_err(|error| anyhow!("pack file url '{}' is invalid: {error}", item.url))?;
    let file_name = parsed
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or_default()
        .to_ascii_lowercase();
    Ok(file_name.ends_with(".pw.toml"))
}

fn is_pack_file_download_kind(kind: &DownloadKind) -> bool {
    matches!(
        kind,
        DownloadKind::PackFile | DownloadKind::PreservedPackFile
    )
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PackwizClientMod {
    pub name: String,
    pub optional: bool,
    pub default: bool,
    pub download: DownloadItem,
}
pub async fn fetch_packwiz_client_mods(plan: &DownloadPlan) -> Result<Vec<PackwizClientMod>> {
    fetch_packwiz_client_mods_inner(plan, true).await
}
async fn fetch_packwiz_client_mods_inner(
    plan: &DownloadPlan,
    include_disabled: bool,
) -> Result<Vec<PackwizClientMod>> {
    let metafiles = plan
        .items
        .iter()
        .filter(|item| is_pack_file_download_kind(&item.kind))
        .filter_map(|item| match is_packwiz_metafile_download_item(item) {
            Ok(true) => Some(Ok(item)),
            Ok(false) => None,
            Err(error) => Some(Err(error)),
        })
        .collect::<Result<Vec<_>>>()?;
    if metafiles.is_empty() {
        return Ok(Vec::new());
    }

    let mut items = Vec::new();
    for item in metafiles {
        let response = metadata_http_client()
            .get(item.url.trim())
            .header("Cache-Control", "no-cache")
            .header("Pragma", "no-cache")
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.bytes().await?;
        ensure!(
            status == 200,
            "packwiz metafile request failed with HTTP {status}"
        );
        validate_download_bytes(item, &body)?;
        let body = std::str::from_utf8(&body).map_err(|error| {
            anyhow!(
                "packwiz metafile '{}' response is not valid UTF-8: {error}",
                item.id
            )
        })?;
        let mut metafile = parse_packwiz_metafile_toml(body)?;
        let optional = metafile.option.as_ref().is_some_and(|o| o.optional);
        let default = !optional
            || metafile
                .option
                .as_ref()
                .and_then(|o| o.default)
                .unwrap_or(false);
        if include_disabled {
            metafile.option = None;
        }
        if !packwiz_metafile_applies_to_client(&metafile) {
            continue;
        }
        let download = match packwiz_metafile_local_resolution(item, &metafile)? {
            Some(download) => download,
            None => fetch_modrinth_packwiz_metafile_download_item(item, &metafile)
                .await?
                .ok_or_else(|| {
                    anyhow!(
                        "packwiz metafile '{}' has no supported download provider",
                        metafile.filename
                    )
                })?,
        };
        items.push(PackwizClientMod {
            name: metafile.name.unwrap_or(metafile.filename),
            optional,
            default,
            download,
        });
    }

    Ok(items)
}

pub async fn fetch_packwiz_metafile_download_plan(
    plan: &DownloadPlan,
) -> Result<Option<DownloadPlan>> {
    let mods = fetch_packwiz_client_mods_inner(plan, false).await?;
    if mods.is_empty() {
        return Ok(None);
    }
    Ok(Some(DownloadPlan {
        version_id: format!("{}-metafile-downloads", plan.version_id),
        items: mods.into_iter().map(|m| m.download).collect(),
    }))
}

#[cfg(test)]
fn packwiz_metafile_download_item(
    metafile_item: &DownloadItem,
    toml_text: &str,
) -> Result<Option<DownloadItem>> {
    let metafile = parse_packwiz_metafile_toml(toml_text)?;
    if !packwiz_metafile_applies_to_client(&metafile) {
        return Ok(None);
    }
    if let Some(resolved) = packwiz_metafile_local_resolution(metafile_item, &metafile)? {
        return Ok(Some(resolved));
    }
    bail!(
        "packwiz metafile '{}' requires provider metadata resolution",
        metafile.filename
    )
}

fn packwiz_metafile_local_resolution(
    metafile_item: &DownloadItem,
    metafile: &PackwizMetafileToml,
) -> Result<Option<DownloadItem>> {
    let Some(download) = metafile.download.as_ref() else {
        return Ok(None);
    };
    let url = if let Some(url) = &download.url {
        url.clone()
    } else if let Some(curseforge) = metafile
        .update
        .as_ref()
        .and_then(|update| update.curseforge.as_ref())
    {
        curseforge_download_url(
            curseforge.project_id,
            curseforge.file_id,
            &metafile.filename,
        )?
    } else {
        return Ok(None);
    };
    let hashes = packwiz_download_hashes(&download.hash_format, &download.hash)?;
    Ok(Some(DownloadItem {
        id: packwiz_metafile_resolved_id(metafile_item),
        kind: metafile_item.kind.clone(),
        url,
        sha1: hashes.sha1,
        sha256: hashes.sha256,
        sha512: hashes.sha512,
        md5: hashes.md5,
        murmur2: hashes.murmur2,
        size: None,
        destination: packwiz_metafile_destination(metafile_item, &metafile.filename)?,
    }))
}

pub async fn search_modrinth_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<ModrinthModpackSearchResult>> {
    let query = query.as_ref().trim();
    let limit = limit.clamp(1, 24).to_string();
    let facets = serde_json::to_string(&vec![vec!["project_type:modpack"]])?;
    let mut url = reqwest::Url::parse(MODRINTH_SEARCH_URL)?;
    url.query_pairs_mut()
        .append_pair("query", query)
        .append_pair("limit", &limit)
        .append_pair(
            "index",
            if query.is_empty() {
                "downloads"
            } else {
                "relevance"
            },
        )
        .append_pair("facets", &facets);

    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "Modrinth search request failed with HTTP {status}"
    );
    modrinth_search_results_from_json(&body)
}

pub async fn search_discover_modpacks(
    provider: impl AsRef<str>,
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let provider = provider.as_ref().trim().to_ascii_lowercase();
    let query = query.as_ref().trim().to_owned();
    if let Some(link_result) = discover_provider_result_from_query(&query)? {
        if provider == "all" || provider == link_result.provider {
            return Ok(vec![link_result]);
        }
    }
    if provider == "all" {
        return search_all_discover_modpacks(query, limit).await;
    }
    search_single_discover_provider(&provider, query, limit).await
}

async fn search_single_discover_provider(
    provider: &str,
    query: String,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    if let Some(link_result) = discover_provider_result_from_query(&query)? {
        if link_result.provider == provider {
            return Ok(vec![link_result]);
        }
    }
    match provider {
        "curseforge" => search_curseforge_modpacks(query, limit).await,
        "modrinth" => search_modrinth_modpacks(query, limit)
            .await
            .map(modrinth_results_into_discover_results),
        "atlauncher" => search_atlauncher_modpacks(query, limit).await,
        "ftb" => search_ftb_modpacks(query, limit).await,
        "ftb_legacy" => search_ftb_legacy_modpacks(query, limit).await,
        "ftb_private" => search_ftb_private_modpacks(query, limit).await,
        "technic" => search_technic_modpacks(query, limit).await,
        other => Err(anyhow!("unsupported discover provider '{other}'")),
    }
}

fn discover_provider_result_from_query(query: &str) -> Result<Option<DiscoverModpackSearchResult>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(None);
    }
    let Ok(parsed) = reqwest::Url::parse(query) else {
        return Ok(None);
    };

    if let Some(launcher_result) = discover_launcher_install_result_from_url(&parsed)? {
        return Ok(Some(launcher_result));
    }

    if parsed.scheme() == "curseforge" && parsed.host_str().unwrap_or_default() == "install" {
        let project_id = parsed
            .query_pairs()
            .find(|(key, _)| key == "addonId" || key == "projectId")
            .map(|(_, value)| value.into_owned())
            .unwrap_or_default();
        let file_id = parsed
            .query_pairs()
            .find(|(key, _)| key == "fileId")
            .map(|(_, value)| value.into_owned());
        if !project_id.is_empty() && project_id.chars().all(|ch| ch.is_ascii_digit()) {
            return Ok(Some(discover_provider_link_result(
                "curseforge",
                &project_id,
                &project_id,
                &format!("CurseForge project {project_id}"),
                "CurseForge modpack install link.",
                "CurseForge",
                file_id.as_deref(),
            )?));
        }
        return Ok(None);
    }

    if parsed.scheme() != "https" {
        return Ok(None);
    }
    let host = parsed
        .host_str()
        .unwrap_or_default()
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    let parts = parsed
        .path_segments()
        .map(|segments| {
            segments
                .filter(|part| !part.trim().is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if parts.is_empty() {
        return Ok(None);
    }

    if host == "modrinth.com" && parts.first().map(String::as_str) == Some("modpack") {
        if let Some(project_id) = parts.get(1) {
            let version = value_after_path_segment(&parts, &["version"]);
            return Ok(Some(discover_provider_link_result(
                "modrinth",
                project_id,
                project_id,
                &provider_slug_title(project_id),
                "Modrinth modpack link.",
                "Modrinth",
                version.as_deref(),
            )?));
        }
    }

    if host.ends_with("curseforge.com")
        && parts.first().map(String::as_str) == Some("minecraft")
        && parts.get(1).map(String::as_str) == Some("modpacks")
    {
        if let Some(slug) = parts.get(2) {
            let file_id = value_after_path_segment(&parts, &["files", "download"]);
            let mut result = discover_provider_link_result(
                "curseforge",
                slug,
                slug,
                &provider_slug_title(slug),
                "CurseForge modpack link.",
                "CurseForge",
                file_id.as_deref(),
            )?;
            if file_id.is_none() {
                result.install_note = Some(
                    "The launcher will try CurseForge's latest pack export automatically."
                        .to_owned(),
                );
            }
            return Ok(Some(result));
        }
    }

    if host.ends_with("curseforge.com")
        && parts.first().map(String::as_str) == Some("projects")
        && parts
            .get(1)
            .is_some_and(|part| part.chars().all(|ch| ch.is_ascii_digit()))
    {
        let project_id = &parts[1];
        let file_id = value_after_path_segment(&parts, &["files", "download"]);
        return Ok(Some(discover_provider_link_result(
            "curseforge",
            project_id,
            project_id,
            &format!("CurseForge project {project_id}"),
            "CurseForge modpack link.",
            "CurseForge",
            file_id.as_deref(),
        )?));
    }

    if host == "atlauncher.com"
        && matches!(parts.first().map(String::as_str), Some("pack" | "packs"))
    {
        if let Some(safe_name) = parts.get(1) {
            let version = value_after_path_segment(&parts, &["version", "versions"]);
            return Ok(Some(discover_provider_link_result(
                "atlauncher",
                safe_name,
                safe_name,
                &provider_slug_title(safe_name),
                "ATLauncher pack link.",
                "ATLauncher",
                version.as_deref(),
            )?));
        }
    }

    if (host == "feed-the-beast.com" || host == "ftb.team")
        && matches!(
            parts.first().map(String::as_str),
            Some("modpacks" | "packs")
        )
    {
        if let Some(raw_id) = parts.get(1) {
            if let Some(id) = raw_id.split('-').next().filter(|part| {
                !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
            }) {
                let title_slug = raw_id.trim_start_matches(id).trim_start_matches('-');
                let version = value_after_path_segment(&parts, &["version", "versions"]);
                return Ok(Some(discover_provider_link_result(
                    "ftb",
                    id,
                    id,
                    &provider_slug_title(title_slug),
                    "FTB modpack link.",
                    "FTB Team",
                    version.as_deref(),
                )?));
            }
        }
    }

    if host == "api.modpacks.ch"
        && parts.first().map(String::as_str) == Some("public")
        && parts.get(1).map(String::as_str) == Some("modpack")
        && parts.get(2).is_some()
    {
        let project_id = &parts[2];
        let version = parts.get(3).map(String::as_str);
        return Ok(Some(discover_provider_link_result(
            "ftb",
            project_id,
            project_id,
            &format!("FTB pack {project_id}"),
            "FTB modpack link.",
            "FTB Team",
            version,
        )?));
    }

    if host == "dist.creeper.host"
        && parts.first().map(String::as_str) == Some("FTB2")
        && parts.get(1).map(String::as_str) == Some("modpacks")
    {
        if let (Some(directory), Some(version_path), Some(file_name)) =
            (parts.get(2), parts.get(3), parts.get(4))
        {
            if file_name.to_ascii_lowercase().ends_with(".zip") {
                return Ok(Some(discover_provider_link_result(
                    "ftb_legacy",
                    &format!("public:{directory}:{file_name}"),
                    directory,
                    &provider_slug_title(directory),
                    "FTB Legacy pack link.",
                    "The FTB Team",
                    Some(&version_path.replace('_', ".")),
                )?));
            }
        }
    }

    if (host == "technicpack.net" || host == "api.technicpack.net")
        && parts.first().map(String::as_str) == Some("modpack")
    {
        if let Some(raw_slug) = parts.get(1) {
            let slug = raw_slug.split('.').next().unwrap_or(raw_slug).trim();
            if !slug.is_empty() {
                let version = value_after_path_segment(&parts, &["version", "versions", "build"]);
                return Ok(Some(discover_provider_link_result(
                    "technic",
                    slug,
                    slug,
                    &provider_slug_title(slug),
                    "Technic modpack link.",
                    "Technic",
                    version.as_deref(),
                )?));
            }
        }
    }

    Ok(None)
}

fn discover_launcher_install_result_from_url(
    parsed: &reqwest::Url,
) -> Result<Option<DiscoverModpackSearchResult>> {
    if !matches!(
        parsed.scheme(),
        "prismlauncher" | "multimc" | "theboyslauncher"
    ) || parsed.host_str().unwrap_or_default() != "install"
    {
        return Ok(None);
    }

    let platform = query_param_value(parsed, &["platform", "provider", "source"])
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_default();
    if platform.is_empty() {
        return Ok(None);
    }

    match platform.as_str() {
        "curseforge" | "curse" | "flame" => {
            let project_id = query_param_value(
                parsed,
                &["addonId", "modId", "projectId", "pack", "id", "slug"],
            )
            .unwrap_or_default();
            let file_id = query_param_value(parsed, &["fileId", "versionId", "version"]);
            if !project_id.chars().all(|ch| ch.is_ascii_digit())
                || file_id
                    .as_deref()
                    .is_none_or(|file_id| !file_id.chars().all(|ch| ch.is_ascii_digit()))
            {
                return Ok(None);
            }
            Ok(Some(discover_provider_link_result(
                "curseforge",
                &project_id,
                &project_id,
                &format!("CurseForge project {project_id}"),
                "CurseForge modpack install link.",
                "CurseForge",
                file_id.as_deref(),
            )?))
        }
        "modrinth" => {
            let Some(project_id) = query_param_value(
                parsed,
                &["projectId", "modpackId", "pack", "packId", "id", "slug"],
            ) else {
                return Ok(None);
            };
            Ok(Some(discover_provider_link_result(
                "modrinth",
                &project_id,
                &project_id,
                &provider_slug_title(&project_id),
                "Modrinth modpack install link.",
                "Modrinth",
                query_param_value(parsed, &["versionId", "fileId", "version"]).as_deref(),
            )?))
        }
        "atlauncher" | "atlauncherpack" => {
            let Some(safe_name) =
                query_param_value(parsed, &["pack", "packId", "projectId", "id", "slug"])
            else {
                return Ok(None);
            };
            Ok(Some(discover_provider_link_result(
                "atlauncher",
                &safe_name,
                &safe_name,
                &provider_slug_title(&safe_name),
                "ATLauncher pack install link.",
                "ATLauncher",
                query_param_value(parsed, &["version", "versionId"]).as_deref(),
            )?))
        }
        "ftb" | "feedthebeast" => {
            let Some(pack_id) =
                query_param_value(parsed, &["pack", "packId", "projectId", "id", "slug"])
            else {
                return Ok(None);
            };
            if !pack_id.chars().all(|ch| ch.is_ascii_digit()) {
                return Ok(None);
            }
            Ok(Some(discover_provider_link_result(
                "ftb",
                &pack_id,
                &pack_id,
                &format!("FTB pack {pack_id}"),
                "FTB modpack install link.",
                "FTB Team",
                query_param_value(parsed, &["version", "versionId"]).as_deref(),
            )?))
        }
        "ftb_legacy" | "ftb-legacy" | "ftblegacy" => {
            let Some(directory) =
                query_param_value(parsed, &["pack", "packId", "projectId", "id", "slug"])
            else {
                return Ok(None);
            };
            let file_name = query_param_value(parsed, &["file", "fileName", "archive"]);
            let project_id = file_name
                .as_deref()
                .map(|file_name| format!("public:{directory}:{file_name}"))
                .unwrap_or_else(|| directory.clone());
            Ok(Some(discover_provider_link_result(
                "ftb_legacy",
                &project_id,
                &directory,
                &provider_slug_title(&directory),
                "FTB Legacy pack install link.",
                "The FTB Team",
                query_param_value(parsed, &["version", "versionId"]).as_deref(),
            )?))
        }
        "ftb_private" | "ftb-private" | "ftbprivate" | "private" => {
            let Some(code) = query_param_value(
                parsed,
                &["code", "privateCode", "pack", "packId", "id", "slug"],
            ) else {
                return Ok(None);
            };
            ensure_safe_path_segment(&code, "FTB private pack code")?;
            let directory = query_param_value(parsed, &["dir", "directory"]);
            let file_name = query_param_value(parsed, &["file", "fileName", "archive"]);
            let project_id = match (directory.as_deref(), file_name.as_deref()) {
                (Some(directory), Some(file_name)) => {
                    format!("private:{code}:{directory}:{file_name}")
                }
                _ => code.clone(),
            };
            Ok(Some(discover_provider_link_result(
                "ftb_private",
                &project_id,
                &code,
                &provider_slug_title(&code),
                "Private FTB Legacy pack install link.",
                "Private FTB Legacy",
                query_param_value(parsed, &["version", "versionId"]).as_deref(),
            )?))
        }
        "technic" | "technicpack" => {
            let Some(slug) =
                query_param_value(parsed, &["slug", "pack", "packId", "projectId", "id"])
            else {
                return Ok(None);
            };
            Ok(Some(discover_provider_link_result(
                "technic",
                &slug,
                &slug,
                &provider_slug_title(&slug),
                "Technic modpack install link.",
                "Technic",
                query_param_value(parsed, &["version", "versionId", "build"]).as_deref(),
            )?))
        }
        _ => Ok(None),
    }
}

fn query_param_value(parsed: &reqwest::Url, names: &[&str]) -> Option<String> {
    parsed
        .query_pairs()
        .find(|(key, value)| {
            !value.trim().is_empty()
                && names
                    .iter()
                    .any(|name| key.as_ref().eq_ignore_ascii_case(name))
        })
        .map(|(_, value)| value.trim().to_owned())
}

fn value_after_path_segment(parts: &[String], segment_names: &[&str]) -> Option<String> {
    parts
        .iter()
        .position(|part| segment_names.iter().any(|name| part == name))
        .and_then(|index| parts.get(index + 1))
        .filter(|value| !value.trim().is_empty())
        .cloned()
}

fn discover_provider_link_result(
    provider: &str,
    project_id: &str,
    slug: &str,
    title: &str,
    description: &str,
    author: &str,
    latest_version_id: Option<&str>,
) -> Result<DiscoverModpackSearchResult> {
    ensure_safe_path_segment(provider, "discover provider")?;
    ensure!(
        !project_id.trim().is_empty(),
        "discover project id is required"
    );
    ensure!(!slug.trim().is_empty(), "discover slug is required");
    Ok(DiscoverModpackSearchResult {
        provider: provider.to_owned(),
        project_id: project_id.to_owned(),
        slug: slug.to_owned(),
        title: if title.trim().is_empty() {
            provider_slug_title(slug)
        } else {
            title.to_owned()
        },
        description: description.to_owned(),
        author: author.to_owned(),
        icon_url: None,
        downloads: 0,
        follows: 0,
        game_versions: Vec::new(),
        loaders: Vec::new(),
        latest_version_id: latest_version_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        install_available: true,
        install_note: None,
    })
}

fn provider_slug_title(slug: &str) -> String {
    let title = slug
        .replace(['-', '_'], " ")
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() {
        "Modpack".to_owned()
    } else {
        title
    }
}

pub async fn search_all_discover_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let query = query.as_ref().trim().to_owned();
    if let Some(private_code) = ftb_private_code_from_all_sources_query(&query) {
        return search_ftb_private_modpacks(private_code, limit).await;
    }
    let result_limit = limit.clamp(1, 48);
    let per_provider_limit = result_limit.min(24);
    let mut handles = Vec::new();

    for provider in DISCOVER_SEARCH_PROVIDERS {
        let provider = (*provider).to_owned();
        let query = query.clone();
        handles.push(tokio::spawn(async move {
            let result =
                search_single_discover_provider(&provider, query, per_provider_limit).await;
            (provider, result)
        }));
    }

    let mut provider_result_sets = Vec::new();
    let mut failures = Vec::new();
    for handle in handles {
        let (provider, result) = handle
            .await
            .map_err(|error| anyhow!("discover provider task failed: {error}"))?;
        match result {
            Ok(provider_results) => provider_result_sets.push(provider_results),
            Err(error) => failures.push(format!("{provider}: {error}")),
        }
    }

    if provider_result_sets.iter().all(Vec::is_empty) && !failures.is_empty() {
        return Err(anyhow!(
            "all discover sources are unavailable: {}",
            failures.join("; ")
        ));
    }

    Ok(interleave_discover_provider_results(
        provider_result_sets,
        result_limit,
    ))
}

fn ftb_private_code_from_all_sources_query(query: &str) -> Option<String> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let lower = query.to_ascii_lowercase();
    let prefix_len = ["private:", "ftb private ", "ftb-private ", "ftb_private "]
        .iter()
        .find_map(|prefix| lower.starts_with(prefix).then_some(prefix.len()))?;
    let code = query[prefix_len..].trim();
    if code.is_empty() || code.contains(char::is_whitespace) {
        return None;
    }
    Some(code.to_owned())
}

fn interleave_discover_provider_results(
    provider_result_sets: Vec<Vec<DiscoverModpackSearchResult>>,
    limit: usize,
) -> Vec<DiscoverModpackSearchResult> {
    let limit = limit.clamp(1, 48);
    let mut results = Vec::new();
    let mut indexes = vec![0usize; provider_result_sets.len()];

    while results.len() < limit {
        let mut added_this_round = false;
        for (provider_index, provider_results) in provider_result_sets.iter().enumerate() {
            let Some(result) = provider_results.get(indexes[provider_index]) else {
                continue;
            };
            results.push(result.clone());
            indexes[provider_index] += 1;
            added_this_round = true;
            if results.len() >= limit {
                break;
            }
        }
        if !added_this_round {
            break;
        }
    }

    results
}

pub async fn search_curseforge_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let query = query.as_ref().trim();
    let api_key = match curseforge_api_key() {
        Ok(api_key) => api_key,
        Err(_) => return curseforge_keyless_search_results(query, limit),
    };
    if let Some(project_id) = curseforge_exact_project_id_query(query)? {
        let response = metadata_http_client()
            .get(format!("{CURSEFORGE_API_BASE_URL}/mods/{project_id}"))
            .header("User-Agent", THEBOYS_USER_AGENT)
            .header("x-api-key", api_key)
            .header("Cache-Control", "no-cache")
            .header("Pragma", "no-cache")
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.text().await?;
        ensure!(
            status == 200,
            "CurseForge project request failed with HTTP {status}"
        );
        return Ok(vec![curseforge_search_result_from_project_json(&body)?]);
    }
    let limit = limit.clamp(1, 25).to_string();
    let mut url = reqwest::Url::parse(&format!("{CURSEFORGE_API_BASE_URL}/mods/search"))?;
    url.query_pairs_mut()
        .append_pair("gameId", "432")
        .append_pair("classId", "4471")
        .append_pair("index", "0")
        .append_pair("pageSize", &limit)
        .append_pair("sortField", if query.is_empty() { "2" } else { "6" })
        .append_pair("sortOrder", "desc");
    if !query.is_empty() {
        url.query_pairs_mut().append_pair("searchFilter", query);
    }
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("x-api-key", api_key)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "CurseForge search request failed with HTTP {status}"
    );
    curseforge_search_results_from_json(&body)
}

pub async fn search_atlauncher_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let response = metadata_http_client()
        .get(ATLAUNCHER_PUBLIC_PACKS_URL)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "ATLauncher packs request failed with HTTP {status}"
    );
    atlauncher_search_results_from_json(&body, query.as_ref(), limit)
}

pub async fn search_ftb_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let limit = limit.clamp(1, 24);
    let query = query.as_ref().trim();
    let pack_ids_url = if query.is_empty() {
        reqwest::Url::parse(FTB_PUBLIC_PACK_IDS_URL)?
    } else {
        let mut url = reqwest::Url::parse(&format!("{FTB_PUBLIC_PACK_SEARCH_API_URL}/{limit}"))?;
        url.query_pairs_mut().append_pair("term", query);
        url
    };
    let response = metadata_http_client()
        .get(pack_ids_url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "FTB pack index request failed with HTTP {status}"
    );
    let index = ftb_modpack_ids_from_index_json(&body)?;
    let mut results = Vec::new();
    let pack_ids: Vec<u64> = index.into_iter().take(limit).collect();
    for chunk in pack_ids.chunks(FTB_PACK_DETAIL_CONCURRENCY) {
        if results.len() >= limit {
            break;
        }
        let handles: Vec<_> = chunk
            .iter()
            .copied()
            .map(|pack_id| tokio::spawn(async move { fetch_ftb_search_result(pack_id).await }))
            .collect();
        for handle in handles {
            let Some(result) = handle
                .await
                .map_err(|error| anyhow!("FTB pack detail task failed: {error}"))??
            else {
                continue;
            };
            results.push(result);
            if results.len() >= limit {
                break;
            }
        }
    }
    Ok(results)
}

fn ftb_modpack_ids_from_index_json(json_text: &str) -> Result<Vec<u64>> {
    Ok(serde_json::from_str::<FtbModpackIndexResponse>(json_text)?.packs)
}

async fn fetch_ftb_search_result(pack_id: u64) -> Result<Option<DiscoverModpackSearchResult>> {
    let url = format!("{FTB_PUBLIC_PACK_API_URL}/{pack_id}");
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    if response.status().as_u16() != 200 {
        return Ok(None);
    }
    let body = response.text().await?;
    Ok(Some(ftb_search_result_from_pack_json(&body)?))
}

pub async fn search_ftb_legacy_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let public_url = format!("{FTB_LEGACY_CDN_BASE_URL}/static/modpacks.xml");
    let third_party_url = format!("{FTB_LEGACY_CDN_BASE_URL}/static/thirdparty.xml");
    let public_response = metadata_http_client()
        .get(public_url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let public_status = public_response.status().as_u16();
    let public_body = public_response.text().await?;
    ensure!(
        public_status == 200,
        "FTB Legacy public feed request failed with HTTP {public_status}"
    );
    let third_party_response = metadata_http_client()
        .get(third_party_url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let third_party_status = third_party_response.status().as_u16();
    let third_party_body = third_party_response.text().await?;
    ensure!(
        third_party_status == 200,
        "FTB Legacy third-party feed request failed with HTTP {third_party_status}"
    );
    let mut results = ftb_legacy_search_results_from_xml(&public_body, "public", None)?;
    results.extend(ftb_legacy_search_results_from_xml(
        &third_party_body,
        "third-party",
        None,
    )?);
    let query = query.as_ref().trim().to_lowercase();
    results.retain(|result| query.is_empty() || discover_result_matches_query(result, &query));
    results.sort_by(|a, b| {
        b.game_versions
            .first()
            .cmp(&a.game_versions.first())
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    results.truncate(limit.clamp(1, 24));
    Ok(results)
}

pub async fn search_ftb_private_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let private_code = query.as_ref().trim();
    if private_code.is_empty() {
        return Ok(Vec::new());
    }
    ensure_safe_path_segment(private_code, "FTB private pack code")?;
    let url = format!("{FTB_LEGACY_CDN_BASE_URL}/static/privatepacks/{private_code}.xml");
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "FTB private pack request failed with HTTP {status}"
    );
    let mut results = ftb_legacy_search_results_from_xml(&body, "private", Some(private_code))?;
    results.truncate(limit.clamp(1, 24));
    Ok(results)
}

pub async fn search_technic_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let query = query.as_ref().trim();
    let exact_slug_query = query.strip_prefix('#').map(str::trim);
    let base_url = if query.is_empty() {
        format!("{TECHNIC_API_BASE_URL}/trending")
    } else if let Some(slug) = exact_slug_query {
        ensure_safe_path_segment(slug, "Technic modpack slug")?;
        format!("{TECHNIC_API_BASE_URL}/modpack/{slug}")
    } else {
        format!("{TECHNIC_API_BASE_URL}/search")
    };
    let mut url = reqwest::Url::parse(&base_url)?;
    url.query_pairs_mut()
        .append_pair("build", TECHNIC_API_BUILD);
    if !query.is_empty() && !query.starts_with('#') {
        url.query_pairs_mut().append_pair("q", query);
    }
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "Technic search request failed with HTTP {status}"
    );
    let results = technic_search_results_from_json(&body, limit)?;
    if exact_slug_query.is_some() {
        Ok(results)
    } else {
        enrich_technic_search_results_with_exact_metadata(results).await
    }
}

async fn enrich_technic_search_results_with_exact_metadata(
    results: Vec<DiscoverModpackSearchResult>,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let mut enriched = Vec::with_capacity(results.len());
    for chunk in results.chunks(TECHNIC_EXACT_METADATA_CONCURRENCY) {
        let mut lookups = Vec::new();
        for result in chunk {
            if result.install_available {
                enriched.push(result.clone());
            } else {
                let fallback = result.clone();
                let fallback_for_task = result.clone();
                let handle = tokio::spawn(async move {
                    fetch_exact_technic_search_result(&fallback_for_task.slug)
                        .await
                        .ok()
                        .flatten()
                        .filter(|exact| exact.install_available)
                        .unwrap_or(fallback_for_task)
                });
                lookups.push((fallback, handle));
            }
        }
        for (fallback, handle) in lookups {
            enriched.push(handle.await.unwrap_or(fallback));
        }
    }
    Ok(enriched)
}

async fn fetch_exact_technic_search_result(
    slug: &str,
) -> Result<Option<DiscoverModpackSearchResult>> {
    let slug = slug.trim();
    ensure_safe_path_segment(slug, "Technic modpack slug")?;
    let mut url = reqwest::Url::parse(&format!("{TECHNIC_API_BASE_URL}/modpack/{slug}"))?;
    url.query_pairs_mut()
        .append_pair("build", TECHNIC_API_BUILD);
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    if response.status().as_u16() != 200 {
        return Ok(None);
    }
    let body = response.text().await?;
    Ok(technic_search_results_from_json(&body, 1)?
        .into_iter()
        .next())
}

pub async fn fetch_curseforge_modpack_download_plan(
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<CurseForgeModpackDownloadPlan> {
    ensure!(
        request.provider.trim() == "curseforge",
        "only CurseForge provider installs are supported by this command right now"
    );
    if let Ok(api_key) = curseforge_api_key() {
        if let Some(plan) =
            curseforge_api_download_plan_from_request(&api_key, request, directories).await?
        {
            return Ok(plan);
        }
    }
    if let Some(plan) = curseforge_exact_project_file_download_plan(request, directories)? {
        return Ok(plan);
    }
    if let Some(plan) = curseforge_slug_file_download_plan(request, directories)? {
        return Ok(plan);
    }
    if let Some(plan) = curseforge_slug_latest_download_plan(request, directories)? {
        return Ok(plan);
    }
    let api_key = curseforge_api_key()?;
    curseforge_api_download_plan_from_request(&api_key, request, directories)
        .await?
        .ok_or_else(|| anyhow!("CurseForge modpack has no downloadable client pack files"))
}

async fn curseforge_api_download_plan_from_request(
    api_key: &str,
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<Option<CurseForgeModpackDownloadPlan>> {
    let project_id_or_slug = request.project_id.trim();
    if project_id_or_slug.is_empty() {
        return Ok(None);
    }
    let project_id = resolve_curseforge_project_id(api_key, project_id_or_slug).await?;
    ensure!(project_id > 0, "CurseForge project id is required");
    let file_id = request
        .version_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<u64>()
                .context("CurseForge file id must be numeric")
        })
        .transpose()?
        .unwrap_or(0);
    let file_url = if file_id > 0 {
        reqwest::Url::parse(&format!(
            "{CURSEFORGE_API_BASE_URL}/mods/{project_id}/files/{file_id}"
        ))?
    } else {
        let mut url = reqwest::Url::parse(&format!(
            "{CURSEFORGE_API_BASE_URL}/mods/{project_id}/files"
        ))?;
        url.query_pairs_mut().append_pair("pageSize", "10000");
        url
    };
    let response = metadata_http_client()
        .get(file_url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("x-api-key", api_key.to_owned())
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "CurseForge file request failed with HTTP {status}"
    );
    let selected = if file_id > 0 {
        curseforge_file_from_file_json(&body)?
    } else {
        curseforge_latest_modpack_file_from_files_json(&body)?
    };
    Ok(Some(curseforge_download_plan_from_file(
        project_id,
        request.name.as_deref(),
        &selected,
        directories,
    )?))
}

fn curseforge_exact_project_file_download_plan(
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<Option<CurseForgeModpackDownloadPlan>> {
    let project_id = match request.project_id.trim().parse::<u64>() {
        Ok(project_id) if project_id > 0 => project_id,
        _ => return Ok(None),
    };
    let Some(file_id) = request
        .version_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<u64>()
                .context("CurseForge file id must be numeric")
        })
        .transpose()?
    else {
        return Ok(None);
    };
    if file_id == 0 {
        return Ok(None);
    }
    let file_name = format!("curseforge-{project_id}-{file_id}.zip");
    let file = CurseForgeFileResponse {
        id: file_id,
        display_name: request.name.clone(),
        file_name: Some(file_name),
        file_length: None,
        download_url: Some(curseforge_public_file_download_url(project_id, file_id)?),
        game_versions: Vec::new(),
        hashes: Vec::new(),
    };
    Ok(Some(curseforge_download_plan_from_file(
        project_id,
        request.name.as_deref(),
        &file,
        directories,
    )?))
}

fn curseforge_slug_file_download_plan(
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<Option<CurseForgeModpackDownloadPlan>> {
    let slug = request.project_id.trim();
    if slug.is_empty() || slug.parse::<u64>().is_ok() {
        return Ok(None);
    }
    ensure_safe_path_segment(slug, "CurseForge modpack slug")?;
    let Some(file_id) = request
        .version_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<u64>()
                .context("CurseForge file id must be numeric")
        })
        .transpose()?
    else {
        return Ok(None);
    };
    if file_id == 0 {
        return Ok(None);
    }

    let file_name = format!("curseforge-{slug}-{file_id}.zip");
    ensure_safe_path_segment(&file_name, "CurseForge pack file name")?;
    let archive_id = format!("curseforge-{slug}-{file_id}");
    ensure_safe_path_segment(&archive_id, "CurseForge archive id")?;
    let archive_root = PathBuf::from(&directories.cache_dir)
        .join("modpack-archives")
        .join(&archive_id);
    let archive_path = archive_root.join(&file_name);
    let download_url =
        format!("https://www.curseforge.com/minecraft/modpacks/{slug}/download/{file_id}");
    validate_http_download_url(&download_url)?;

    Ok(Some(CurseForgeModpackDownloadPlan {
        project_id: 0,
        file_id,
        name: request
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| provider_slug_to_search_name(slug)),
        file_name,
        archive_download_plan: DownloadPlan {
            version_id: format!("{archive_id}-archive"),
            items: vec![DownloadItem {
                id: "curseforge-modpack-archive".to_owned(),
                kind: DownloadKind::PackFile,
                url: download_url,
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive_path),
            }],
        },
        archive_path,
    }))
}

fn curseforge_slug_latest_download_plan(
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<Option<CurseForgeModpackDownloadPlan>> {
    let slug = request.project_id.trim();
    if slug.is_empty() || slug.parse::<u64>().is_ok() {
        return Ok(None);
    }
    ensure_safe_path_segment(slug, "CurseForge modpack slug")?;
    if request
        .version_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        return Ok(None);
    }

    let file_name = format!("curseforge-{slug}-latest.zip");
    ensure_safe_path_segment(&file_name, "CurseForge pack file name")?;
    let archive_id = format!("curseforge-{slug}-latest");
    ensure_safe_path_segment(&archive_id, "CurseForge archive id")?;
    let archive_root = PathBuf::from(&directories.cache_dir)
        .join("modpack-archives")
        .join(&archive_id);
    let archive_path = archive_root.join(&file_name);
    let download_url = format!("https://www.curseforge.com/minecraft/modpacks/{slug}/download");
    validate_http_download_url(&download_url)?;

    Ok(Some(CurseForgeModpackDownloadPlan {
        project_id: 0,
        file_id: 0,
        name: request
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| provider_slug_to_search_name(slug)),
        file_name,
        archive_download_plan: DownloadPlan {
            version_id: format!("{archive_id}-archive"),
            items: vec![DownloadItem {
                id: "curseforge-modpack-archive".to_owned(),
                kind: DownloadKind::PackFile,
                url: download_url,
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive_path),
            }],
        },
        archive_path,
    }))
}

async fn resolve_curseforge_project_id(api_key: &str, project_id_or_slug: &str) -> Result<u64> {
    let project_id_or_slug = project_id_or_slug.trim();
    ensure!(
        !project_id_or_slug.is_empty(),
        "CurseForge project id or slug is required"
    );
    if let Ok(project_id) = project_id_or_slug.parse::<u64>() {
        ensure!(project_id > 0, "CurseForge project id is required");
        return Ok(project_id);
    }
    ensure_safe_path_segment(project_id_or_slug, "CurseForge modpack slug")?;
    let mut url = reqwest::Url::parse(&format!("{CURSEFORGE_API_BASE_URL}/mods/search"))?;
    url.query_pairs_mut()
        .append_pair("gameId", "432")
        .append_pair("classId", "4471")
        .append_pair("pageSize", "20")
        .append_pair("sortField", "6")
        .append_pair("sortOrder", "desc")
        .append_pair("searchFilter", project_id_or_slug);
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("x-api-key", api_key)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "CurseForge project lookup failed with HTTP {status}"
    );
    curseforge_project_id_from_search_json(&body, project_id_or_slug)
}

pub async fn fetch_ftb_modpack_install_plan(
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<FtbModpackInstallPlan> {
    ensure!(
        request.provider.trim() == "ftb",
        "only FTB provider installs are supported by this command right now"
    );
    let project_id = request.project_id.trim();
    ensure!(!project_id.is_empty(), "FTB pack id is required");
    ensure!(
        project_id
            .chars()
            .all(|character| character.is_ascii_digit()),
        "FTB pack id must be numeric"
    );
    let mut version_id = request
        .version_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if version_id.is_none() {
        let pack_url = format!("{FTB_PUBLIC_PACK_API_URL}/{project_id}");
        let response = metadata_http_client()
            .get(pack_url)
            .header("User-Agent", THEBOYS_USER_AGENT)
            .header("Cache-Control", "no-cache")
            .header("Pragma", "no-cache")
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.text().await?;
        ensure!(
            status == 200,
            "FTB pack detail request failed with HTTP {status}"
        );
        version_id = Some(latest_ftb_version_id_from_pack_json(&body)?);
    }
    let version_id = version_id.ok_or_else(|| anyhow!("FTB version id is required"))?;
    ensure!(
        version_id
            .chars()
            .all(|character| character.is_ascii_digit()),
        "FTB version id must be numeric"
    );
    let url = format!("{FTB_PUBLIC_PACK_API_URL}/{project_id}/{version_id}");
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "FTB pack version request failed with HTTP {status}"
    );
    ftb_install_plan_from_version_json(
        project_id,
        &version_id,
        request.name.as_deref(),
        directories,
        &body,
    )
}

pub async fn fetch_atlauncher_modpack_install_plan(
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<AtlauncherModpackInstallPlan> {
    ensure!(
        request.provider.trim() == "atlauncher",
        "only ATLauncher provider installs are supported by this command right now"
    );
    let safe_name = request.project_id.trim();
    ensure_safe_path_segment(safe_name, "ATLauncher pack id")?;
    let mut version_id = request
        .version_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if version_id.is_none() {
        let response = metadata_http_client()
            .get(ATLAUNCHER_PUBLIC_PACKS_URL)
            .header("User-Agent", THEBOYS_USER_AGENT)
            .header("Cache-Control", "no-cache")
            .header("Pragma", "no-cache")
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.text().await?;
        ensure!(
            status == 200,
            "ATLauncher packs request failed with HTTP {status}"
        );
        version_id = Some(latest_atlauncher_version_id_from_packs_json(
            &body, safe_name,
        )?);
    }
    let version_id = version_id.ok_or_else(|| anyhow!("ATLauncher version id is required"))?;
    ensure_safe_path_segment(&version_id, "ATLauncher version id")?;
    let url = format!(
        "{ATLAUNCHER_DOWNLOAD_BASE_URL}/packs/{safe_name}/versions/{version_id}/Configs.json"
    );
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "ATLauncher pack manifest request failed with HTTP {status}"
    );
    atlauncher_install_plan_from_config_json(
        safe_name,
        &version_id,
        request.name.as_deref(),
        directories,
        &body,
    )
}

pub async fn fetch_ftb_legacy_modpack_download_plan(
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<FtbLegacyModpackDownloadPlan> {
    ensure!(
        matches!(request.provider.trim(), "ftb_legacy" | "ftb_private"),
        "only FTB Legacy provider installs are supported by this command right now"
    );
    let metadata = fetch_ftb_legacy_modpack_metadata(request).await?;
    let version_path = metadata.pack_version.replace('.', "_");
    ensure_safe_path_segment(&version_path, "FTB Legacy download version")?;
    let base_path = if metadata.feed_kind == "private" {
        "privatepacks"
    } else {
        "modpacks"
    };
    let url = format!(
        "{FTB_LEGACY_CDN_BASE_URL}/{base_path}/{}/{}/{}",
        metadata.directory, version_path, metadata.file_name
    );
    validate_http_download_url(&url)?;
    let archive_id = Uuid::new_v4().to_string();
    let archive_path = PathBuf::from(&directories.cache_dir)
        .join("modpack-archives")
        .join(&archive_id)
        .join(&metadata.file_name);
    Ok(FtbLegacyModpackDownloadPlan {
        name: metadata.name,
        feed_kind: metadata.feed_kind,
        directory: metadata.directory,
        file_name: metadata.file_name,
        minecraft_version: metadata.minecraft_version,
        pack_version: metadata.pack_version,
        archive_download_plan: DownloadPlan {
            version_id: format!("ftb-legacy-archive-{archive_id}"),
            items: vec![DownloadItem {
                id: "ftb-legacy-archive".to_owned(),
                kind: DownloadKind::PackFile,
                url,
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive_path),
            }],
        },
        archive_path,
    })
}

pub fn build_ftb_legacy_modpack_archive_install_plan(
    archive_path: &Path,
    download_plan: &FtbLegacyModpackDownloadPlan,
    requested_name: Option<&str>,
    directories: &LauncherDirectories,
) -> Result<FtbLegacyModpackArchiveInstallPlan> {
    let profile_name = requested_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| download_plan.name.trim());
    ensure!(
        !profile_name.is_empty(),
        "FTB Legacy modpack name is required"
    );
    let (loader, loader_version) = ftb_legacy_modloader_from_archive(archive_path)?;
    let profile = ProfileSummary {
        id: format!("ftb-legacy-{}", profile_id_from_name(profile_name)),
        name: profile_name.to_owned(),
        loader,
        game_version: download_plan.minecraft_version.clone(),
        installed_pack_version: Some(download_plan.pack_version.clone()),
        last_played: None,
        memory_mb: default_settings().max_memory_mb.max(6144),
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    validate_profiles(std::slice::from_ref(&profile))?;
    let profile_root = profile_data_dir(directories, &profile.id)?;
    ensure!(
        path_starts_with(&profile_root, &PathBuf::from(&directories.data_dir)),
        "FTB Legacy profile destination is outside launcher data"
    );
    Ok(FtbLegacyModpackArchiveInstallPlan {
        profile,
        loader_version,
    })
}

pub fn extract_ftb_legacy_modpack_archive(
    archive_path: &Path,
    plan: &FtbLegacyModpackArchiveInstallPlan,
    directories: &LauncherDirectories,
) -> Result<OperationPlan> {
    validate_profiles(std::slice::from_ref(&plan.profile))?;
    let profile_root = profile_data_dir(directories, &plan.profile.id)?;
    fs::create_dir_all(&profile_root)?;
    extract_ftb_legacy_minecraft_dir_from_archive(archive_path, &profile_root)?;

    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::ImportProfile,
        subject_id: plan.profile.id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!("Prepared FTB Legacy modpack {}", plan.profile.name),
                Some(20),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                "Copied legacy FTB Minecraft files from the modpack archive.",
                Some(100),
            ),
        ],
    })
}

pub async fn fetch_technic_modpack_download_plan(
    request: &InstallDiscoveredModpackRequest,
    directories: &LauncherDirectories,
) -> Result<TechnicModpackDownloadPlan> {
    ensure!(
        request.provider.trim() == "technic",
        "only Technic provider installs are supported by this command right now"
    );
    let slug = request.project_id.trim();
    ensure_safe_path_segment(slug, "Technic modpack slug")?;
    let url = format!("{TECHNIC_API_BASE_URL}/modpack/{slug}");
    let mut url = reqwest::Url::parse(&url)?;
    url.query_pairs_mut()
        .append_pair("build", TECHNIC_API_BUILD);
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "Technic modpack metadata request failed with HTTP {status}"
    );
    let metadata = technic_metadata_from_json(&body)?;
    ensure!(
        metadata.slug == slug,
        "Technic metadata slug did not match requested pack"
    );
    ensure!(
        looks_like_minecraft_version(&metadata.minecraft_version),
        "Technic pack has unsupported Minecraft version '{}'",
        metadata.minecraft_version
    );
    let archive_id = Uuid::new_v4().to_string();
    let archive_root = PathBuf::from(&directories.cache_dir)
        .join("modpack-archives")
        .join(&archive_id);
    if let Some(archive_url) = metadata.archive_url {
        ensure!(
            archive_url.starts_with("https://"),
            "Technic archive URL must use HTTPS"
        );
        validate_http_download_url(&archive_url)?;
        let archive_file_name = filename_from_download_url(&archive_url)
            .unwrap_or_else(|_| format!("{}.zip", metadata.slug));
        ensure_safe_path_segment(&archive_file_name, "Technic archive file name")?;
        let archive_path = archive_root.join(&archive_file_name);
        return Ok(TechnicModpackDownloadPlan {
            slug: metadata.slug,
            name: metadata.name,
            minecraft_version: metadata.minecraft_version,
            pack_version: metadata.pack_version,
            archive_download_plan: DownloadPlan {
                version_id: format!("technic-archive-{archive_id}"),
                items: vec![DownloadItem {
                    id: "technic-archive".to_owned(),
                    kind: DownloadKind::PackFile,
                    url: archive_url,
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: display_path(&archive_path),
                }],
            },
            archive_path,
            module_archive_paths: Vec::new(),
            source_kind: TechnicModpackDownloadKind::DirectZip,
        });
    }
    let solder_url = metadata
        .solder_url
        .clone()
        .ok_or_else(|| anyhow!("Technic pack does not expose a direct zip or Solder API URL"))?;
    let solder_plan = fetch_technic_solder_download_plan(
        &metadata,
        &solder_url,
        &archive_root,
        &archive_id,
        request,
    )
    .await?;
    Ok(TechnicModpackDownloadPlan {
        slug: metadata.slug,
        name: solder_plan.name,
        minecraft_version: solder_plan.minecraft_version,
        pack_version: Some(solder_plan.pack_version),
        archive_download_plan: solder_plan.download_plan,
        archive_path: archive_root,
        module_archive_paths: solder_plan.module_archive_paths,
        source_kind: TechnicModpackDownloadKind::SolderModules,
    })
}

pub fn build_technic_modpack_archive_install_plan(
    archive_path: &Path,
    download_plan: &TechnicModpackDownloadPlan,
    requested_name: Option<&str>,
    directories: &LauncherDirectories,
) -> Result<TechnicModpackArchiveInstallPlan> {
    let profile_name = requested_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| download_plan.name.trim());
    ensure!(!profile_name.is_empty(), "Technic modpack name is required");
    let (archive_minecraft_version, loader, loader_version) =
        technic_modloader_from_download_plan(archive_path, download_plan)?;
    let game_version =
        archive_minecraft_version.unwrap_or_else(|| download_plan.minecraft_version.clone());
    ensure!(
        looks_like_minecraft_version(&game_version),
        "Technic pack has unsupported Minecraft version '{}'",
        game_version
    );
    let profile = ProfileSummary {
        id: format!("technic-{}", profile_id_from_name(&download_plan.slug)),
        name: profile_name.to_owned(),
        loader,
        game_version,
        installed_pack_version: download_plan.pack_version.clone(),
        last_played: None,
        memory_mb: default_settings().max_memory_mb.max(6144),
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    validate_profiles(std::slice::from_ref(&profile))?;
    let profile_root = profile_data_dir(directories, &profile.id)?;
    ensure!(
        path_starts_with(&profile_root, &PathBuf::from(&directories.data_dir)),
        "Technic profile destination is outside launcher data"
    );
    Ok(TechnicModpackArchiveInstallPlan {
        profile,
        loader_version,
        archive_path: archive_path.to_path_buf(),
        module_archive_paths: download_plan.module_archive_paths.clone(),
        source_kind: download_plan.source_kind.clone(),
    })
}

pub fn extract_technic_modpack_archive(
    _archive_path: &Path,
    plan: &TechnicModpackArchiveInstallPlan,
    directories: &LauncherDirectories,
) -> Result<OperationPlan> {
    validate_profiles(std::slice::from_ref(&plan.profile))?;
    let profile_root = profile_data_dir(directories, &plan.profile.id)?;
    fs::create_dir_all(&profile_root)?;
    match plan.source_kind {
        TechnicModpackDownloadKind::DirectZip => {
            extract_technic_zip_root_to_profile(&plan.archive_path, &profile_root)?
        }
        TechnicModpackDownloadKind::SolderModules => {
            for path in &plan.module_archive_paths {
                extract_technic_zip_root_to_profile(path, &profile_root)?;
            }
        }
    }
    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::ImportProfile,
        subject_id: plan.profile.id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!("Prepared Technic modpack {}", plan.profile.name),
                Some(20),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                "Copied Technic modpack files from the archive.",
                Some(100),
            ),
        ],
    })
}

pub async fn resolve_modrinth_modpack_archive(
    project_id: impl AsRef<str>,
) -> Result<ModrinthModpackArchiveResolution> {
    let project_id = project_id.as_ref().trim();
    ensure_modrinth_identifier(project_id, "Modrinth project id")?;
    let url = format!("{MODRINTH_PROJECT_API_URL}/{project_id}/version");
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "Modrinth project '{project_id}' versions request failed with HTTP {status}"
    );
    modrinth_archive_resolution_from_versions_json(project_id, &body)
}

pub async fn resolve_modrinth_modpack_archive_version(
    project_id: impl AsRef<str>,
    version_id: impl AsRef<str>,
) -> Result<ModrinthModpackArchiveResolution> {
    let project_id = project_id.as_ref().trim();
    ensure_modrinth_identifier(project_id, "Modrinth project id")?;
    let version_id = version_id.as_ref().trim();
    let url = modrinth_version_api_url(version_id)?;
    let response = metadata_http_client()
        .get(url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "Modrinth version '{version_id}' request failed with HTTP {status}"
    );
    modrinth_archive_resolution_from_version_json(project_id, &body)
}

fn modrinth_search_results_from_json(json_text: &str) -> Result<Vec<ModrinthModpackSearchResult>> {
    let response = serde_json::from_str::<ModrinthSearchResponse>(json_text)?;
    Ok(response
        .hits
        .into_iter()
        .filter(|hit| hit.project_type.as_deref() == Some("modpack"))
        .map(|hit| {
            let mut loaders = hit
                .categories
                .into_iter()
                .filter(|category| {
                    matches!(category.as_str(), "fabric" | "forge" | "quilt" | "neoforge")
                })
                .collect::<Vec<_>>();
            loaders.sort();
            loaders.dedup();
            ModrinthModpackSearchResult {
                project_id: hit.project_id,
                slug: hit.slug,
                title: hit.title,
                description: hit.description,
                author: hit.author,
                icon_url: hit.icon_url,
                downloads: hit.downloads.unwrap_or_default(),
                follows: hit.follows.unwrap_or_default(),
                game_versions: hit.versions,
                loaders,
                latest_version_id: hit.latest_version,
            }
        })
        .collect())
}

fn curseforge_api_key() -> Result<String> {
    std::env::var(CURSEFORGE_API_KEY_ENV)
        .ok()
        .or_else(|| option_env!("THEBOYS_CURSEFORGE_API_KEY").map(str::to_owned))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "CurseForge search needs {} configured in the launcher build or environment",
                CURSEFORGE_API_KEY_ENV
            )
        })
}

fn curseforge_keyless_search_results(
    query: &str,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let limit = limit.clamp(1, 24);
    let query = query.trim();
    let normalized_query = query.to_ascii_lowercase();
    let explicit_slug = curseforge_slug_from_query(query)?;
    let mut results = CURSEFORGE_KEYLESS_DISCOVER_PACKS
        .iter()
        .filter(|pack| {
            if let Some(slug) = explicit_slug.as_deref() {
                pack.slug.eq_ignore_ascii_case(slug)
            } else {
                normalized_query.is_empty()
                    || pack.slug.contains(&normalized_query)
                    || pack.title.to_ascii_lowercase().contains(&normalized_query)
                    || pack
                        .description
                        .to_ascii_lowercase()
                        .contains(&normalized_query)
            }
        })
        .map(curseforge_keyless_pack_to_result)
        .collect::<Vec<_>>();

    if results.is_empty() {
        if let Some(slug) = explicit_slug.as_deref() {
            results.push(curseforge_keyless_slug_result(slug));
        } else if !query.is_empty() {
            let slug = provider_slug_from_search_query(query);
            if !slug.is_empty() {
                results.push(curseforge_keyless_slug_result(&slug));
            }
        }
    }

    results.truncate(limit);
    Ok(results)
}

fn curseforge_slug_from_query(query: &str) -> Result<Option<String>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(None);
    }
    if let Some(exact) = query.strip_prefix('#').map(str::trim) {
        if exact.parse::<u64>().is_ok() {
            return Ok(None);
        }
        ensure_safe_path_segment(exact, "CurseForge modpack slug")?;
        return Ok(Some(exact.to_ascii_lowercase()));
    }
    if let Ok(url) = reqwest::Url::parse(query) {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        if host.ends_with("curseforge.com") {
            let parts = url
                .path_segments()
                .map(|segments| {
                    segments
                        .filter(|part| !part.trim().is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if parts.first() == Some(&"minecraft") && parts.get(1) == Some(&"modpacks") {
                if let Some(slug) = parts.get(2) {
                    ensure_safe_path_segment(slug, "CurseForge modpack slug")?;
                    return Ok(Some(slug.to_ascii_lowercase()));
                }
            }
        }
    }
    Ok(None)
}

fn provider_slug_from_search_query(query: &str) -> String {
    query
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn curseforge_keyless_pack_to_result(
    pack: &CurseForgeKeylessDiscoverPack,
) -> DiscoverModpackSearchResult {
    DiscoverModpackSearchResult {
        provider: "curseforge".to_owned(),
        project_id: pack.slug.to_owned(),
        slug: pack.slug.to_owned(),
        title: pack.title.to_owned(),
        description: pack.description.to_owned(),
        author: pack.author.to_owned(),
        icon_url: None,
        downloads: 0,
        follows: 0,
        game_versions: pack
            .game_versions
            .iter()
            .map(|version| (*version).to_owned())
            .collect(),
        loaders: pack
            .loaders
            .iter()
            .map(|loader| (*loader).to_owned())
            .collect(),
        latest_version_id: None,
        install_available: true,
        install_note: Some(
            "Installs from the public CurseForge pack page; exact file details are detected during install."
                .to_owned(),
        ),
    }
}

fn curseforge_keyless_slug_result(slug: &str) -> DiscoverModpackSearchResult {
    let title = provider_slug_to_search_name(slug);
    DiscoverModpackSearchResult {
        provider: "curseforge".to_owned(),
        project_id: slug.to_owned(),
        slug: slug.to_owned(),
        title: title
            .split_whitespace()
            .map(|word| {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
        description: "CurseForge modpack page.".to_owned(),
        author: "CurseForge".to_owned(),
        icon_url: None,
        downloads: 0,
        follows: 0,
        game_versions: Vec::new(),
        loaders: Vec::new(),
        latest_version_id: None,
        install_available: true,
        install_note: Some(
            "Installs from the public CurseForge pack page; exact file details are detected during install."
                .to_owned(),
        ),
    }
}

fn curseforge_search_results_from_json(
    json_text: &str,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let response = serde_json::from_str::<CurseForgeSearchResponse>(json_text)?;
    Ok(response
        .data
        .into_iter()
        .map(curseforge_mod_response_to_discover_result)
        .collect())
}

fn curseforge_exact_project_id_query(query: &str) -> Result<Option<u64>> {
    let Some(exact) = query.trim().strip_prefix('#').map(str::trim) else {
        return Ok(None);
    };
    if exact.is_empty() {
        return Ok(None);
    }
    let project_id = exact
        .parse::<u64>()
        .context("CurseForge exact project search must be a numeric #id")?;
    ensure!(project_id > 0, "CurseForge project id is required");
    Ok(Some(project_id))
}

fn curseforge_search_result_from_project_json(
    json_text: &str,
) -> Result<DiscoverModpackSearchResult> {
    let response = serde_json::from_str::<CurseForgeModEnvelope>(json_text)?;
    Ok(curseforge_mod_response_to_discover_result(response.data))
}

fn curseforge_mod_response_to_discover_result(
    pack: CurseForgeModResponse,
) -> DiscoverModpackSearchResult {
    let latest_file = curseforge_select_latest_modpack_file(pack.latest_files.as_slice());
    let latest_version_id = latest_file.map(|file| file.id.to_string());
    let game_versions = latest_file
        .map(curseforge_file_game_versions)
        .unwrap_or_else(|| curseforge_latest_indexes_game_versions(&pack.latest_files_indexes));
    let loaders = latest_file.map(curseforge_file_loaders).unwrap_or_default();
    DiscoverModpackSearchResult {
        provider: "curseforge".to_owned(),
        project_id: pack.id.to_string(),
        slug: pack.slug,
        title: pack.name,
        description: pack
            .summary
            .filter(|summary| !summary.trim().is_empty())
            .unwrap_or_else(|| "CurseForge modpack.".to_owned()),
        author: pack
            .authors
            .first()
            .map(|author| author.name.clone())
            .unwrap_or_else(|| "CurseForge".to_owned()),
        icon_url: pack
            .logo
            .as_ref()
            .and_then(|logo| logo.thumbnail_url.clone().or_else(|| logo.url.clone())),
        downloads: pack.download_count.unwrap_or_default(),
        follows: 0,
        game_versions,
        loaders,
        latest_version_id,
        install_available: latest_file.is_some(),
        install_note: Some(
            "Installs CurseForge pack exports through the automatic zip importer.".to_owned(),
        ),
    }
}

fn curseforge_project_id_from_search_json(json_text: &str, slug: &str) -> Result<u64> {
    let response = serde_json::from_str::<CurseForgeSearchResponse>(json_text)?;
    let normalized_slug = slug.trim().to_ascii_lowercase();
    let normalized_name = provider_slug_to_search_name(&normalized_slug);
    let selected = response
        .data
        .iter()
        .find(|pack| pack.slug.eq_ignore_ascii_case(&normalized_slug))
        .or_else(|| {
            response.data.iter().find(|pack| {
                provider_slug_to_search_name(&pack.slug).eq_ignore_ascii_case(&normalized_name)
                    || pack.name.eq_ignore_ascii_case(&normalized_name)
            })
        })
        .ok_or_else(|| anyhow!("CurseForge modpack '{slug}' was not found"))?;
    ensure!(selected.id > 0, "CurseForge project id is required");
    Ok(selected.id)
}

fn provider_slug_to_search_name(slug: &str) -> String {
    slug.replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn curseforge_file_from_file_json(json_text: &str) -> Result<CurseForgeFileResponse> {
    let response = serde_json::from_str::<CurseForgeFileEnvelope>(json_text)?;
    Ok(response.data)
}

fn curseforge_latest_modpack_file_from_files_json(
    json_text: &str,
) -> Result<CurseForgeFileResponse> {
    let response = serde_json::from_str::<CurseForgeFilesEnvelope>(json_text)?;
    curseforge_select_latest_modpack_file(response.data.as_slice())
        .cloned()
        .ok_or_else(|| anyhow!("CurseForge modpack has no downloadable client pack files"))
}

fn curseforge_select_latest_modpack_file(
    files: &[CurseForgeFileResponse],
) -> Option<&CurseForgeFileResponse> {
    files
        .iter()
        .filter(|file| curseforge_file_is_modpack_archive(file))
        .max_by_key(|file| file.id)
}

fn curseforge_file_is_modpack_archive(file: &CurseForgeFileResponse) -> bool {
    file.file_name
        .as_deref()
        .map(|name| name.to_ascii_lowercase().ends_with(".zip"))
        .unwrap_or(false)
}

fn curseforge_file_game_versions(file: &CurseForgeFileResponse) -> Vec<String> {
    file.game_versions
        .iter()
        .filter(|version| looks_like_minecraft_version(version))
        .cloned()
        .collect()
}

fn curseforge_file_loaders(file: &CurseForgeFileResponse) -> Vec<String> {
    let mut loaders = file
        .game_versions
        .iter()
        .filter_map(|version| {
            let lower = version.to_ascii_lowercase();
            match lower.as_str() {
                "forge" | "neoforge" | "fabric" | "quilt" => Some(lower),
                _ => None,
            }
        })
        .collect::<Vec<_>>();
    loaders.sort();
    loaders.dedup();
    loaders
}

fn curseforge_latest_indexes_game_versions(indexes: &[CurseForgeLatestFileIndex]) -> Vec<String> {
    let mut versions = indexes
        .iter()
        .filter_map(|index| index.game_version.clone())
        .filter(|version| looks_like_minecraft_version(version))
        .collect::<Vec<_>>();
    versions.sort();
    versions.dedup();
    versions
}

fn curseforge_download_plan_from_file(
    project_id: u64,
    requested_name: Option<&str>,
    file: &CurseForgeFileResponse,
    directories: &LauncherDirectories,
) -> Result<CurseForgeModpackDownloadPlan> {
    ensure!(file.id > 0, "CurseForge file id is required");
    let file_name = file
        .file_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| anyhow!("CurseForge pack file is missing a file name"))?;
    ensure!(
        file_name.to_ascii_lowercase().ends_with(".zip"),
        "CurseForge pack file must be a zip export"
    );
    ensure_safe_path_segment(file_name, "CurseForge pack file name")?;
    let url = file
        .download_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| anyhow!("CurseForge pack file is not downloadable automatically"))?;
    validate_http_download_url(url)?;
    ensure!(
        url.starts_with("https://"),
        "CurseForge pack file URL must use HTTPS"
    );
    let archive_id = format!("curseforge-{project_id}-{}", file.id);
    ensure_safe_path_segment(&archive_id, "CurseForge archive id")?;
    let archive_root = PathBuf::from(&directories.cache_dir)
        .join("modpack-archives")
        .join(&archive_id);
    let archive_path = archive_root.join(file_name);
    let name = requested_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| file.display_name.clone())
        .unwrap_or_else(|| file_name.trim_end_matches(".zip").to_owned());
    Ok(CurseForgeModpackDownloadPlan {
        project_id,
        file_id: file.id,
        name,
        file_name: file_name.to_owned(),
        archive_path: archive_path.clone(),
        archive_download_plan: DownloadPlan {
            version_id: format!("{archive_id}-archive"),
            items: vec![DownloadItem {
                id: "curseforge-modpack-archive".to_owned(),
                kind: DownloadKind::PackFile,
                url: url.to_owned(),
                sha1: curseforge_file_hash(file, 1),
                sha256: None,
                sha512: None,
                md5: curseforge_file_hash(file, 2),
                murmur2: None,
                size: file.file_length,
                destination: display_path(&archive_path),
            }],
        },
    })
}

fn curseforge_file_hash(file: &CurseForgeFileResponse, algorithm: u32) -> Option<String> {
    file.hashes
        .iter()
        .find(|hash| hash.algo == algorithm)
        .map(|hash| hash.value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
}

fn modrinth_results_into_discover_results(
    results: Vec<ModrinthModpackSearchResult>,
) -> Vec<DiscoverModpackSearchResult> {
    results
        .into_iter()
        .map(|result| DiscoverModpackSearchResult {
            provider: "modrinth".to_owned(),
            project_id: result.project_id,
            slug: result.slug,
            title: result.title,
            description: result.description,
            author: result.author,
            icon_url: result.icon_url,
            downloads: result.downloads,
            follows: result.follows,
            game_versions: result.game_versions,
            loaders: result.loaders,
            latest_version_id: result.latest_version_id,
            install_available: true,
            install_note: None,
        })
        .collect()
}

fn atlauncher_search_results_from_json(
    json_text: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let response = serde_json::from_str::<AtlauncherPacksResponse>(json_text)?;
    let query = query.trim().to_lowercase();
    let limit = limit.clamp(1, 24);
    let mut results = response
        .data
        .into_iter()
        .filter(|pack| pack.pack_type.as_deref() == Some("public"))
        .map(|pack| {
            let latest = pack
                .versions
                .iter()
                .max_by_key(|version| version.published.unwrap_or_default());
            let game_versions = latest
                .and_then(|version| version.minecraft.clone())
                .into_iter()
                .collect::<Vec<_>>();
            DiscoverModpackSearchResult {
                provider: "atlauncher".to_owned(),
                project_id: pack.safe_name.clone(),
                slug: pack.safe_name,
                title: pack.name,
                description: "ATLauncher public modpack.".to_owned(),
                author: "ATLauncher".to_owned(),
                icon_url: None,
                downloads: 0,
                follows: 0,
                game_versions,
                loaders: Vec::new(),
                latest_version_id: latest.map(|version| version.version.clone()),
                install_available: latest.is_some(),
                install_note: None,
            }
        })
        .filter(|result| query.is_empty() || discover_result_matches_query(result, &query))
        .collect::<Vec<_>>();
    results.sort_by_cached_key(|result| result.title.to_lowercase());
    results.truncate(limit);
    Ok(results)
}

fn latest_atlauncher_version_id_from_packs_json(
    json_text: &str,
    safe_name: &str,
) -> Result<String> {
    let response = serde_json::from_str::<AtlauncherPacksResponse>(json_text)?;
    let pack = response
        .data
        .into_iter()
        .find(|pack| pack.safe_name.eq_ignore_ascii_case(safe_name))
        .ok_or_else(|| anyhow!("ATLauncher pack '{safe_name}' was not found"))?;
    pack.versions
        .into_iter()
        .max_by_key(|version| version.published.unwrap_or_default())
        .map(|version| version.version)
        .filter(|version| !version.trim().is_empty())
        .ok_or_else(|| anyhow!("ATLauncher pack '{safe_name}' has no installable versions"))
}

pub fn build_atlauncher_modpack_install_plan_from_config_json(
    safe_name: &str,
    version_id: &str,
    requested_name: Option<&str>,
    directories: &LauncherDirectories,
    json_text: &str,
) -> Result<AtlauncherModpackInstallPlan> {
    atlauncher_install_plan_from_config_json(
        safe_name,
        version_id,
        requested_name,
        directories,
        json_text,
    )
}

fn atlauncher_install_plan_from_config_json(
    safe_name: &str,
    version_id: &str,
    requested_name: Option<&str>,
    directories: &LauncherDirectories,
    json_text: &str,
) -> Result<AtlauncherModpackInstallPlan> {
    let manifest = serde_json::from_str::<AtlauncherConfigManifest>(json_text)?;
    let minecraft_version = manifest.minecraft.trim();
    ensure!(
        looks_like_minecraft_version(minecraft_version),
        "ATLauncher pack has unsupported Minecraft version '{}'",
        minecraft_version
    );
    let (loader, loader_version) = atlauncher_modloader_from_manifest(manifest.loader.as_ref())?;
    let name = requested_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| safe_name.to_owned());
    let profile = ProfileSummary {
        id: format!("atlauncher-{}", profile_id_from_name(safe_name)),
        name,
        loader,
        game_version: minecraft_version.to_owned(),
        installed_pack_version: Some(version_id.to_owned()),
        last_played: None,
        memory_mb: default_settings().max_memory_mb,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    validate_profiles(std::slice::from_ref(&profile))?;
    let profile_root = profile_data_dir(directories, &profile.id)?;
    let (file_download_plan, extract_archives) = build_atlauncher_modpack_file_download_plan(
        safe_name,
        version_id,
        manifest.configs.as_ref(),
        &manifest.mods,
        &profile.id,
        &profile_root,
    )?;
    Ok(AtlauncherModpackInstallPlan {
        profile,
        loader_version,
        file_download_plan,
        extract_archives,
    })
}

fn atlauncher_modloader_from_manifest(
    loader: Option<&AtlauncherLoaderConfig>,
) -> Result<(ModLoader, Option<String>)> {
    let Some(loader) = loader else {
        return Ok((ModLoader::Vanilla, None));
    };
    let loader_type = loader.loader_type.trim().to_ascii_lowercase();
    if loader_type.is_empty() || loader_type == "vanilla" {
        return Ok((ModLoader::Vanilla, None));
    }
    let mapped_loader = match loader_type.as_str() {
        "fabric" => ModLoader::Fabric,
        "forge" => ModLoader::Forge,
        "neoforge" => ModLoader::Neoforge,
        "quilt" => ModLoader::Quilt,
        other => return Err(anyhow!("unsupported ATLauncher modloader '{other}'")),
    };
    let loader_version = loader
        .metadata
        .as_ref()
        .and_then(|metadata| {
            metadata
                .version
                .as_deref()
                .or(metadata.raw_version.as_deref())
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if let Some(version) = loader_version.as_deref() {
        ensure_safe_path_segment(version, "ATLauncher modloader version")?;
    }
    Ok((mapped_loader, loader_version))
}

fn build_atlauncher_modpack_file_download_plan(
    safe_name: &str,
    version_id: &str,
    configs: Option<&AtlauncherConfigsConfig>,
    files: &[AtlauncherModFileConfig],
    profile_id: &str,
    profile_root: &Path,
) -> Result<(DownloadPlan, Vec<AtlauncherExtractArchivePlan>)> {
    let mut items = Vec::new();
    let mut extract_archives = Vec::new();
    if let Some(configs) = configs {
        let archive_id = Uuid::new_v4().to_string();
        let archive_path = profile_root
            .join(".theboys")
            .join("atlauncher")
            .join(format!("configs-{archive_id}.zip"));
        let sha1 = configs
            .sha1
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.to_ascii_lowercase());
        if let Some(sha1) = sha1.as_deref() {
            ensure!(
                sha1.len() == 40 && sha1.chars().all(|character| character.is_ascii_hexdigit()),
                "ATLauncher configs SHA-1 hash must be a 40-character hex value"
            );
        }
        items.push(DownloadItem {
            id: format!("atlauncher-configs-{profile_id}"),
            kind: DownloadKind::PackFile,
            url: format!(
                "{ATLAUNCHER_DOWNLOAD_BASE_URL}/packs/{safe_name}/versions/{version_id}/Configs.zip"
            ),
            sha1,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: configs.filesize,
            destination: display_path(&archive_path),
        });
        extract_archives.push(AtlauncherExtractArchivePlan {
            archive_path,
            destination_dir: PathBuf::new(),
            strip_prefix: None,
            label: "config files".to_owned(),
        });
    }
    for file in files {
        if !file.client || file.optional {
            continue;
        }
        let mod_type = file.mod_type.as_deref().unwrap_or("mods").trim();
        let download_mode = file.download.as_deref().unwrap_or("server").trim();
        ensure!(
            !download_mode.eq_ignore_ascii_case("browser"),
            "ATLauncher file '{}' requires a browser download and cannot be installed automatically",
            file.name
        );
        let file_name = file
            .file
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("ATLauncher file '{}' is missing a file name", file.name))?;
        ensure_safe_path_segment(file_name, "ATLauncher file name")?;
        let md5 = atlauncher_file_md5(file)?;
        let url = atlauncher_download_url(download_mode, file.url.as_deref(), &file.name)?;
        if mod_type.eq_ignore_ascii_case("extract") {
            let archive_id = Uuid::new_v4().to_string();
            let archive_path = profile_root
                .join(".theboys")
                .join("atlauncher")
                .join("extracts")
                .join(format!("{archive_id}-{file_name}"));
            let destination_dir = atlauncher_extract_destination_dir(file.extract_to.as_deref())?;
            let strip_prefix = atlauncher_extract_strip_prefix(file.extract_folder.as_deref())?;
            items.push(DownloadItem {
                id: format!("atlauncher-extract-{profile_id}-{}", items.len() + 1),
                kind: DownloadKind::PackFile,
                url,
                sha1: None,
                sha256: None,
                sha512: None,
                md5,
                murmur2: None,
                size: file.filesize,
                destination: display_path(&archive_path),
            });
            extract_archives.push(AtlauncherExtractArchivePlan {
                archive_path,
                destination_dir,
                strip_prefix,
                label: file.name.trim().to_owned(),
            });
            continue;
        }
        let destination_dir = match atlauncher_mod_type_relative_dir(file.mod_type.as_deref())? {
            Some(path) => path,
            None => continue,
        };
        let destination = if destination_dir.as_os_str().is_empty() {
            profile_root.join(file_name)
        } else {
            profile_root.join(&destination_dir).join(file_name)
        };
        ensure!(
            path_starts_with(&destination, profile_root),
            "ATLauncher file destination is outside the profile directory"
        );
        items.push(DownloadItem {
            id: format!("atlauncher-file-{profile_id}-{}", items.len() + 1),
            kind: DownloadKind::PackFile,
            url,
            sha1: None,
            sha256: None,
            sha512: None,
            md5,
            murmur2: None,
            size: file.filesize,
            destination: display_path(&destination),
        });
    }
    ensure!(
        !items.is_empty(),
        "ATLauncher manifest did not contain any required client files this launcher can install automatically"
    );
    Ok((
        DownloadPlan {
            version_id: format!("{profile_id}-atlauncher-files"),
            items,
        },
        extract_archives,
    ))
}

pub fn extract_atlauncher_archives(
    extract_archives: &[AtlauncherExtractArchivePlan],
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<OperationPlan> {
    validate_profiles(std::slice::from_ref(profile))?;
    let profile_root = profile_data_dir(directories, &profile.id)?;
    ensure!(
        path_starts_with(&profile_root, &PathBuf::from(&directories.data_dir)),
        "ATLauncher profile destination is outside launcher data"
    );
    let mut copied = 0usize;
    for extract_archive in extract_archives {
        copied += extract_atlauncher_archive_to_profile(extract_archive, &profile_root)?;
    }
    ensure!(
        copied > 0,
        "ATLauncher extract archives did not contain any files"
    );
    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::ImportProfile,
        subject_id: profile.id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!("Prepared ATLauncher files for {}", profile.name),
                Some(80),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                "Copied ATLauncher bundled files into the profile.",
                Some(100),
            ),
        ],
    })
}

fn extract_atlauncher_archive_to_profile(
    extract_archive: &AtlauncherExtractArchivePlan,
    profile_root: &Path,
) -> Result<usize> {
    if !extract_archive.destination_dir.as_os_str().is_empty() {
        ensure_safe_relative_path(
            extract_archive.destination_dir.to_string_lossy().as_ref(),
            "ATLauncher extract destination",
        )?;
    }
    let destination_root = profile_root.join(&extract_archive.destination_dir);
    ensure!(
        path_starts_with(&destination_root, profile_root),
        "ATLauncher extract destination is outside the profile directory"
    );
    let file = fs::File::open(&extract_archive.archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut copied = 0usize;
    let strip_prefix = extract_archive
        .strip_prefix
        .as_deref()
        .map(|prefix| format!("{}/", prefix.trim_end_matches('/')));
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw_name = entry.name().replace('\\', "/");
        if raw_name.is_empty() {
            continue;
        }
        let relative = if let Some(strip_prefix) = strip_prefix.as_deref() {
            if raw_name == strip_prefix.trim_end_matches('/') {
                continue;
            }
            match raw_name.strip_prefix(strip_prefix) {
                Some(relative) => relative,
                None => continue,
            }
        } else {
            raw_name.as_str()
        };
        if relative.is_empty() {
            continue;
        }
        ensure_safe_relative_path(relative.trim_end_matches('/'), "ATLauncher extract path")?;
        let destination = destination_root.join(relative);
        ensure!(
            path_starts_with(&destination, &destination_root),
            "ATLauncher extract entry is outside the profile directory"
        );
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
        } else {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = fs::File::create(&destination)?;
            std::io::copy(&mut entry, &mut output)?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn atlauncher_file_md5(file: &AtlauncherModFileConfig) -> Result<Option<String>> {
    let md5 = file
        .md5
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase());
    if let Some(md5) = md5.as_deref() {
        ensure!(
            md5.len() == 32 && md5.chars().all(|character| character.is_ascii_hexdigit()),
            "ATLauncher file '{}' MD5 hash must be a 32-character hex value",
            file.name
        );
    }
    Ok(md5)
}

fn atlauncher_extract_destination_dir(extract_to: Option<&str>) -> Result<PathBuf> {
    let extract_to = extract_to
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("root");
    if matches!(extract_to, "/" | "." | "root" | "minecraft") {
        return Ok(PathBuf::new());
    }
    atlauncher_mod_type_relative_dir(Some(extract_to))?
        .ok_or_else(|| anyhow!("ATLauncher extract target '{extract_to}' is server-only"))
}

fn atlauncher_extract_strip_prefix(extract_folder: Option<&str>) -> Result<Option<String>> {
    let Some(extract_folder) = extract_folder
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "/" && *value != ".")
    else {
        return Ok(None);
    };
    let relative = extract_folder.trim_matches('/');
    ensure_safe_relative_path(relative, "ATLauncher extract folder")?;
    Ok(Some(relative.to_owned()))
}

fn atlauncher_download_url(
    download_mode: &str,
    raw_url: Option<&str>,
    file_name: &str,
) -> Result<String> {
    let raw_url = raw_url
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("ATLauncher file '{file_name}' is missing a download URL"))?;
    let url = if raw_url.starts_with("https://") {
        raw_url.to_owned()
    } else if raw_url.starts_with("http://") {
        return Err(anyhow!("ATLauncher file '{file_name}' URL must use HTTPS"));
    } else if download_mode.eq_ignore_ascii_case("server") {
        let relative = raw_url.trim_start_matches('/');
        ensure_safe_relative_path(relative, "ATLauncher server file URL")?;
        format!("{ATLAUNCHER_DOWNLOAD_BASE_URL}/{relative}")
    } else if download_mode.eq_ignore_ascii_case("direct") {
        return Err(anyhow!(
            "ATLauncher direct file '{file_name}' must provide a full HTTPS URL"
        ));
    } else {
        return Err(anyhow!(
            "ATLauncher file '{file_name}' uses unsupported download mode '{download_mode}'"
        ));
    };
    validate_http_download_url(&url)?;
    ensure!(
        url.starts_with("https://"),
        "ATLauncher file '{file_name}' URL must use HTTPS"
    );
    Ok(url)
}

fn atlauncher_mod_type_relative_dir(mod_type: Option<&str>) -> Result<Option<PathBuf>> {
    let mod_type = mod_type.unwrap_or("mods").trim().to_ascii_lowercase();
    let relative = match mod_type.as_str() {
        "mods" => Some(PathBuf::from("mods")),
        "coremods" => Some(PathBuf::from("coremods")),
        "root" | "minecraft" => Some(PathBuf::new()),
        "config" | "configs" => Some(PathBuf::from("config")),
        "resourcepack" | "resourcepacks" => Some(PathBuf::from("resourcepacks")),
        "texturepack" | "texturepacks" => Some(PathBuf::from("texturepacks")),
        "shaderpack" | "shaderpacks" => Some(PathBuf::from("shaderpacks")),
        "maps" | "saves" => Some(PathBuf::from("saves")),
        "server" | "servermods" => None,
        "extract" | "jar" | "forge" | "mcpc" => {
            return Err(anyhow!(
                "ATLauncher required file type '{mod_type}' cannot be installed automatically"
            ))
        }
        other => {
            return Err(anyhow!(
                "ATLauncher required file type '{other}' is not supported"
            ))
        }
    };
    Ok(relative)
}

fn ftb_search_result_from_pack_json(json_text: &str) -> Result<DiscoverModpackSearchResult> {
    let pack = serde_json::from_str::<FtbModpackResponse>(json_text)?;
    let latest = pack.versions.iter().max_by_key(|version| {
        (
            version.updated.unwrap_or_default(),
            version.id.unwrap_or_default(),
        )
    });
    let game_versions = latest
        .into_iter()
        .flat_map(|version| version.targets.iter())
        .filter(|target| target.target_type.as_deref() == Some("game"))
        .filter_map(|target| target.version.clone())
        .collect::<Vec<_>>();
    let mut loaders = latest
        .into_iter()
        .flat_map(|version| version.targets.iter())
        .filter(|target| target.target_type.as_deref() == Some("modloader"))
        .filter_map(|target| target.name.clone())
        .collect::<Vec<_>>();
    loaders.sort();
    loaders.dedup();
    let icon_url = pack
        .art
        .iter()
        .find(|art| art.art_type.as_deref() == Some("square"))
        .or_else(|| pack.art.first())
        .and_then(|art| art.url.clone());
    Ok(DiscoverModpackSearchResult {
        provider: "ftb".to_owned(),
        project_id: pack.id.to_string(),
        slug: pack.id.to_string(),
        title: pack.name,
        description: pack.synopsis.unwrap_or_else(|| "FTB modpack.".to_owned()),
        author: pack
            .authors
            .first()
            .map(|author| author.name.clone())
            .unwrap_or_else(|| "FTB".to_owned()),
        icon_url,
        downloads: pack.installs.unwrap_or_default(),
        follows: pack.plays.unwrap_or_default(),
        game_versions,
        loaders,
        latest_version_id: latest
            .and_then(|version| version.id)
            .map(|id| id.to_string()),
        install_available: latest.and_then(|version| version.id).is_some(),
        install_note: None,
    })
}

fn latest_ftb_version_id_from_pack_json(json_text: &str) -> Result<String> {
    let pack = serde_json::from_str::<FtbModpackResponse>(json_text)?;
    pack.versions
        .into_iter()
        .max_by_key(|version| {
            (
                version.updated.unwrap_or_default(),
                version.id.unwrap_or_default(),
            )
        })
        .and_then(|version| version.id)
        .map(|id| id.to_string())
        .ok_or_else(|| anyhow!("FTB pack has no installable versions"))
}

fn ftb_legacy_search_results_from_xml(
    xml_text: &str,
    feed_kind: &str,
    private_code: Option<&str>,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    if feed_kind == "private" {
        ensure!(
            private_code
                .map(|code| !code.trim().is_empty())
                .unwrap_or(false),
            "FTB private pack code is required"
        );
    }
    let mut reader = XmlReader::from_str(xml_text);
    reader.config_mut().trim_text(true);
    let mut results = Vec::new();
    loop {
        match reader.read_event()? {
            XmlEvent::Start(event) | XmlEvent::Empty(event)
                if event.name().as_ref() == b"modpack" =>
            {
                let mut name = String::new();
                let mut current_version = String::new();
                let mut minecraft_version = String::new();
                let mut description = String::new();
                let mut author = String::new();
                let mut dir = String::new();
                let mut file = String::new();
                let mut old_versions = String::new();
                for attribute in event.attributes() {
                    let attribute = attribute?;
                    let key = attribute.key.as_ref();
                    let value = attribute
                        .decode_and_unescape_value(reader.decoder())?
                        .into_owned();
                    match key {
                        b"name" => name = value,
                        b"version" => current_version = value,
                        b"mcVersion" => minecraft_version = value,
                        b"description" => description = value,
                        b"author" => author = value,
                        b"dir" => dir = value,
                        b"url" => file = value,
                        b"oldVersions" => old_versions = value,
                        _ => {}
                    }
                }
                if name.trim().is_empty()
                    || current_version.trim().is_empty()
                    || minecraft_version.trim().is_empty()
                    || dir.trim().is_empty()
                    || file.trim().is_empty()
                {
                    continue;
                }
                if !looks_like_minecraft_version(&minecraft_version) {
                    continue;
                }
                ensure_safe_path_segment(&dir, "FTB Legacy pack directory")?;
                ensure_safe_path_segment(&file, "FTB Legacy pack file")?;
                let latest_version = ftb_legacy_latest_version(&current_version, &old_versions);
                ensure_safe_path_segment(&latest_version, "FTB Legacy pack version")?;
                let feed_label = match feed_kind {
                    "private" => "Private FTB Legacy",
                    "third-party" => "Third-party FTB Legacy",
                    _ => "FTB Legacy",
                };
                let provider = if feed_kind == "private" {
                    "ftb_private"
                } else {
                    "ftb_legacy"
                };
                let project_id = if feed_kind == "private" {
                    format!(
                        "private:{}:{dir}:{file}",
                        private_code
                            .map(str::trim)
                            .filter(|code| !code.is_empty())
                            .unwrap_or_default()
                    )
                } else {
                    format!("{feed_kind}:{dir}:{file}")
                };
                results.push(DiscoverModpackSearchResult {
                    provider: provider.to_owned(),
                    project_id,
                    slug: dir,
                    title: name,
                    description: ftb_legacy_description(&description, feed_label),
                    author: if author.trim().is_empty() {
                        feed_label.to_owned()
                    } else {
                        author
                    },
                    icon_url: None,
                    downloads: 0,
                    follows: 0,
                    game_versions: vec![minecraft_version],
                    loaders: Vec::new(),
                    latest_version_id: Some(latest_version),
                    install_available: true,
                    install_note: Some(
                        "Installs common FTB Legacy zips automatically. Older jar-mod-only packs may still need a later compatibility pass.".to_owned(),
                    ),
                });
            }
            XmlEvent::Eof => break,
            _ => {}
        }
    }
    Ok(results)
}

fn ftb_legacy_latest_version(current_version: &str, old_versions: &str) -> String {
    old_versions
        .split(';')
        .map(str::trim)
        .find(|version| !version.is_empty())
        .unwrap_or_else(|| current_version.trim())
        .to_owned()
}

fn ftb_legacy_description(description: &str, feed_label: &str) -> String {
    let cleaned = description
        .replace("<br>", " ")
        .replace("<br/>", " ")
        .replace("<br />", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        format!("{feed_label} modpack.")
    } else {
        cleaned
    }
}

fn technic_search_results_from_json(
    json_text: &str,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let value = serde_json::from_str::<Value>(json_text)?;
    let mut results = Vec::new();
    if let Some(items) = value.get("modpacks").and_then(Value::as_array) {
        for item in items {
            if let Some(result) = technic_search_result_from_value(item)? {
                results.push(result);
            }
        }
    } else if value.get("error").is_none() {
        if let Some(result) = technic_single_pack_result_from_value(&value)? {
            results.push(result);
        }
    }
    results.truncate(limit.clamp(1, 24));
    Ok(results)
}

fn technic_search_result_from_value(value: &Value) -> Result<Option<DiscoverModpackSearchResult>> {
    let Some(slug) = value
        .get("slug")
        .or_else(|| value.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|slug| !slug.is_empty() && *slug != "vanilla")
    else {
        return Ok(None);
    };
    ensure_safe_path_segment(slug, "Technic modpack slug")?;
    let title = value
        .get("name")
        .or_else(|| value.get("displayName"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(slug)
        .to_owned();
    Ok(Some(DiscoverModpackSearchResult {
        provider: "technic".to_owned(),
        project_id: slug.to_owned(),
        slug: slug.to_owned(),
        title,
        description: "Technic modpack.".to_owned(),
        author: "Technic".to_owned(),
        icon_url: value
            .get("iconUrl")
            .or_else(|| value.get("icon").and_then(|icon| icon.get("url")))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned),
        downloads: 0,
        follows: 0,
        game_versions: Vec::new(),
        loaders: Vec::new(),
        latest_version_id: None,
        install_available: false,
        install_note: Some(
            "Technic browsing is live. Installation needs reliable Technic metadata/download resolution first.".to_owned(),
        ),
    }))
}

fn technic_single_pack_result_from_value(
    value: &Value,
) -> Result<Option<DiscoverModpackSearchResult>> {
    let Some(slug) = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|slug| !slug.is_empty() && *slug != "vanilla")
    else {
        return Ok(None);
    };
    ensure_safe_path_segment(slug, "Technic modpack slug")?;
    let title = value
        .get("displayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(slug)
        .to_owned();
    let game_versions = value
        .get("minecraft")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .map(|version| vec![version.to_owned()])
        .unwrap_or_default();
    let archive_url = value
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| url.starts_with("https://"));
    let has_solder = value
        .get("solder")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .is_some();
    let install_available = archive_url.is_some() || has_solder;
    Ok(Some(DiscoverModpackSearchResult {
        provider: "technic".to_owned(),
        project_id: slug.to_owned(),
        slug: slug.to_owned(),
        title,
        description: value
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|description| !description.is_empty())
            .unwrap_or("Technic modpack.")
            .to_owned(),
        author: value
            .get("user")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|author| !author.is_empty())
            .unwrap_or("Technic")
            .to_owned(),
        icon_url: value
            .get("icon")
            .and_then(|icon| icon.get("url"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned),
        downloads: value
            .get("installs")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        follows: value
            .get("runs")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        game_versions,
        loaders: Vec::new(),
        latest_version_id: value
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|version| !version.is_empty())
            .map(str::to_owned),
        install_available,
        install_note: if install_available {
            if has_solder {
                Some(
                    "Installs Technic Solder packs automatically from the selected build."
                        .to_owned(),
                )
            } else {
                Some("Installs direct Technic zip packs automatically.".to_owned())
            }
        } else {
            Some(
                "Technic browsing is live. This pack does not expose a direct zip download URL."
                    .to_owned(),
            )
        },
    }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TechnicModpackMetadata {
    slug: String,
    name: String,
    minecraft_version: String,
    pack_version: Option<String>,
    archive_url: Option<String>,
    solder_url: Option<String>,
}

#[derive(Clone, Debug)]
struct TechnicSolderDownloadPlan {
    name: String,
    minecraft_version: String,
    pack_version: String,
    download_plan: DownloadPlan,
    module_archive_paths: Vec<PathBuf>,
}

fn technic_metadata_from_json(json_text: &str) -> Result<TechnicModpackMetadata> {
    let value = serde_json::from_str::<Value>(json_text)?;
    ensure!(
        value.get("error").is_none(),
        "Technic metadata response reported an error"
    );
    let slug = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .ok_or_else(|| anyhow!("Technic metadata is missing a slug"))?;
    ensure_safe_path_segment(slug, "Technic modpack slug")?;
    let name = value
        .get("displayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(slug)
        .to_owned();
    let minecraft_version = value
        .get("minecraft")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .ok_or_else(|| anyhow!("Technic metadata is missing a Minecraft version"))?
        .to_owned();
    let archive_url = value
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned);
    let solder_url = value
        .get("solder")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned);
    Ok(TechnicModpackMetadata {
        slug: slug.to_owned(),
        name,
        minecraft_version,
        pack_version: value
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|version| !version.is_empty())
            .map(str::to_owned),
        archive_url,
        solder_url,
    })
}

async fn fetch_technic_solder_download_plan(
    metadata: &TechnicModpackMetadata,
    solder_url: &str,
    archive_root: &Path,
    archive_id: &str,
    request: &InstallDiscoveredModpackRequest,
) -> Result<TechnicSolderDownloadPlan> {
    ensure!(
        solder_url.starts_with("https://"),
        "Technic Solder API URL must use HTTPS"
    );
    let base = reqwest::Url::parse(solder_url)?;
    ensure!(
        base.scheme() == "https",
        "Technic Solder API URL must use HTTPS"
    );
    let pack_url = base.join(&format!("modpack/{}", metadata.slug))?;
    let response = metadata_http_client()
        .get(pack_url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "Technic Solder pack request failed with HTTP {status}"
    );
    let pack = serde_json::from_str::<Value>(&body)?;
    let pack_version = request
        .version_id
        .as_deref()
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .or_else(|| {
            pack.get("recommended")
                .and_then(Value::as_str)
                .map(str::trim)
        })
        .or_else(|| pack.get("latest").and_then(Value::as_str).map(str::trim))
        .or(metadata.pack_version.as_deref())
        .ok_or_else(|| anyhow!("Technic Solder pack is missing a recommended build"))?;
    ensure_safe_path_segment(pack_version, "Technic Solder build")?;
    let build_url = base.join(&format!("modpack/{}/{}", metadata.slug, pack_version))?;
    let response = metadata_http_client()
        .get(build_url)
        .header("User-Agent", THEBOYS_USER_AGENT)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "Technic Solder build request failed with HTTP {status}"
    );
    technic_solder_download_plan_from_build_json(
        metadata,
        pack.get("display_name")
            .and_then(Value::as_str)
            .unwrap_or(metadata.name.as_str()),
        pack_version,
        archive_root,
        archive_id,
        &body,
    )
}

fn technic_solder_download_plan_from_build_json(
    metadata: &TechnicModpackMetadata,
    display_name: &str,
    pack_version: &str,
    archive_root: &Path,
    archive_id: &str,
    json_text: &str,
) -> Result<TechnicSolderDownloadPlan> {
    let value = serde_json::from_str::<Value>(json_text)?;
    let minecraft_version = value
        .get("minecraft")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .unwrap_or(metadata.minecraft_version.as_str())
        .to_owned();
    ensure!(
        looks_like_minecraft_version(&minecraft_version),
        "Technic Solder pack has unsupported Minecraft version '{}'",
        minecraft_version
    );
    let modules = value
        .get("mods")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Technic Solder build is missing module downloads"))?;
    ensure!(!modules.is_empty(), "Technic Solder build has no modules");
    let mut items = Vec::new();
    let mut module_archive_paths = Vec::new();
    for module in modules {
        let module_name = module
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| anyhow!("Technic Solder module is missing a name"))?;
        ensure_safe_path_segment(module_name, "Technic Solder module name")?;
        let module_version = module
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|version| !version.is_empty())
            .ok_or_else(|| anyhow!("Technic Solder module '{module_name}' is missing a version"))?;
        ensure_safe_path_segment(module_version, "Technic Solder module version")?;
        let url = module
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .ok_or_else(|| anyhow!("Technic Solder module '{module_name}' is missing a URL"))?;
        validate_http_download_url(url)?;
        ensure!(
            url.starts_with("https://"),
            "Technic Solder module '{module_name}' URL must use HTTPS"
        );
        let md5 = module
            .get("md5")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|hash| !hash.is_empty())
            .map(|hash| hash.to_ascii_lowercase())
            .ok_or_else(|| {
                anyhow!("Technic Solder module '{module_name}' is missing an MD5 hash")
            })?;
        ensure!(
            md5.len() == 32 && md5.chars().all(|character| character.is_ascii_hexdigit()),
            "Technic Solder module '{module_name}' MD5 hash must be a 32-character hex value"
        );
        let file_name = filename_from_download_url(url)
            .unwrap_or_else(|_| format!("{module_name}-{module_version}.zip"));
        ensure_safe_path_segment(&file_name, "Technic Solder module file name")?;
        let destination = archive_root.join("modules").join(&file_name);
        module_archive_paths.push(destination.clone());
        items.push(DownloadItem {
            id: format!("technic-solder-{module_name}-{module_version}"),
            kind: DownloadKind::PackFile,
            url: url.to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: Some(md5),
            murmur2: None,
            size: module.get("filesize").and_then(Value::as_u64),
            destination: display_path(&destination),
        });
    }
    Ok(TechnicSolderDownloadPlan {
        name: display_name.trim().to_owned(),
        minecraft_version,
        pack_version: pack_version.to_owned(),
        download_plan: DownloadPlan {
            version_id: format!("technic-solder-{archive_id}"),
            items,
        },
        module_archive_paths,
    })
}

fn technic_modloader_from_download_plan(
    archive_path: &Path,
    download_plan: &TechnicModpackDownloadPlan,
) -> Result<(Option<String>, ModLoader, Option<String>)> {
    match download_plan.source_kind {
        TechnicModpackDownloadKind::DirectZip => technic_modloader_from_archive(archive_path),
        TechnicModpackDownloadKind::SolderModules => {
            for module_path in &download_plan.module_archive_paths {
                if let Ok(loader) = technic_modloader_from_archive(module_path) {
                    return Ok(loader);
                }
            }
            Err(anyhow!(
                "Technic Solder modules did not include supported launch metadata"
            ))
        }
    }
}

fn technic_modloader_from_archive(
    archive_path: &Path,
) -> Result<(Option<String>, ModLoader, Option<String>)> {
    let file = fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    if let Ok(mut version_entry) = archive.by_name("bin/version.json") {
        let mut body = String::new();
        version_entry.read_to_string(&mut body)?;
        return technic_modloader_from_version_json(&body);
    }
    if let Ok(mut modpack_jar_entry) = archive.by_name("bin/modpack.jar") {
        let mut bytes = Vec::new();
        modpack_jar_entry.read_to_end(&mut bytes)?;
        let mut jar = zip::ZipArchive::new(Cursor::new(bytes))?;
        if let Ok(mut version_entry) = jar.by_name("version.json") {
            let mut body = String::new();
            version_entry.read_to_string(&mut body)?;
            return technic_modloader_from_version_json(&body);
        }
        return technic_modloader_from_legacy_modpack_jar(&mut jar);
    }
    Err(anyhow!(
        "Technic archive is missing bin/version.json; only direct zip packs with standard launch metadata are supported right now"
    ))
}

fn technic_modloader_from_version_json(
    json_text: &str,
) -> Result<(Option<String>, ModLoader, Option<String>)> {
    let value = serde_json::from_str::<Value>(json_text)?;
    let minecraft_version = value
        .get("inheritsFrom")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .map(str::to_owned);
    let libraries = value
        .get("libraries")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Technic version.json is missing libraries"))?;
    for library in libraries {
        let Some(name) = library.get("name").and_then(Value::as_str) else {
            continue;
        };
        if let Some(version) = forge_loader_version_from_maven_coordinate(name) {
            ensure_safe_path_segment(&version, "Technic Forge version")?;
            return Ok((minecraft_version, ModLoader::Forge, Some(version)));
        }
        if let Some(version) = name.strip_prefix("net.fabricmc:fabric-loader:") {
            ensure_safe_path_segment(version, "Technic Fabric version")?;
            return Ok((
                minecraft_version,
                ModLoader::Fabric,
                Some(version.to_owned()),
            ));
        }
        if let Some(version) = name.strip_prefix("org.quiltmc:quilt-loader:") {
            ensure_safe_path_segment(version, "Technic Quilt version")?;
            return Ok((
                minecraft_version,
                ModLoader::Quilt,
                Some(version.to_owned()),
            ));
        }
    }
    Err(anyhow!(
        "Technic version.json did not declare a supported modloader"
    ))
}

fn technic_modloader_from_legacy_modpack_jar<R: Read + std::io::Seek>(
    jar: &mut zip::ZipArchive<R>,
) -> Result<(Option<String>, ModLoader, Option<String>)> {
    let mut forge_version_properties = match jar.by_name("forgeversion.properties") {
        Ok(entry) => entry,
        Err(_) => {
            return Err(anyhow!(
                "Technic legacy jar-mod pack is missing forgeversion.properties; this launcher cannot safely install that older jar patch format"
            ))
        }
    };
    let mut body = String::new();
    forge_version_properties.read_to_string(&mut body)?;
    let major = property_value(&body, "forge.major.number").ok_or_else(|| {
        anyhow!("Technic legacy forgeversion.properties is missing forge.major.number")
    })?;
    let minor = property_value(&body, "forge.minor.number").ok_or_else(|| {
        anyhow!("Technic legacy forgeversion.properties is missing forge.minor.number")
    })?;
    let revision = property_value(&body, "forge.revision.number").ok_or_else(|| {
        anyhow!("Technic legacy forgeversion.properties is missing forge.revision.number")
    })?;
    let build = property_value(&body, "forge.build.number").ok_or_else(|| {
        anyhow!("Technic legacy forgeversion.properties is missing forge.build.number")
    })?;
    let loader_version = format!("{major}.{minor}.{revision}.{build}");
    ensure_safe_path_segment(&loader_version, "Technic legacy Forge version")?;
    Ok((None, ModLoader::Forge, Some(loader_version)))
}

fn property_value(properties: &str, key: &str) -> Option<String> {
    properties.lines().find_map(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            return None;
        }
        let (candidate, value) = line.split_once('=').or_else(|| line.split_once(':'))?;
        if candidate.trim() == key {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
        None
    })
}

fn extract_technic_zip_root_to_profile(archive_path: &Path, profile_root: &Path) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut copied = 0usize;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw_name = entry.name().replace('\\', "/");
        if raw_name.is_empty() {
            continue;
        }
        ensure_safe_relative_path(raw_name.trim_end_matches('/'), "Technic archive path")?;
        let destination = profile_root.join(&raw_name);
        ensure!(
            path_starts_with(&destination, profile_root),
            "Technic archive destination is outside the profile directory"
        );
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
        } else {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = fs::File::create(&destination)?;
            std::io::copy(&mut entry, &mut output)?;
            copied += 1;
        }
    }
    ensure!(copied > 0, "Technic archive did not contain any files");
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FtbLegacyModpackMetadata {
    name: String,
    feed_kind: String,
    directory: String,
    file_name: String,
    minecraft_version: String,
    pack_version: String,
}

async fn fetch_ftb_legacy_modpack_metadata(
    request: &InstallDiscoveredModpackRequest,
) -> Result<FtbLegacyModpackMetadata> {
    let parsed_project_id = parse_ftb_legacy_project_id(&request.project_id);
    let mut metadata = match parsed_project_id {
        Ok((feed_kind, private_code, directory, file_name)) => {
            let feed_url = match feed_kind.as_str() {
                "public" => format!("{FTB_LEGACY_CDN_BASE_URL}/static/modpacks.xml"),
                "third-party" => format!("{FTB_LEGACY_CDN_BASE_URL}/static/thirdparty.xml"),
                "private" => {
                    let private_code = private_code
                        .as_deref()
                        .ok_or_else(|| anyhow!("FTB private pack code is required"))?;
                    format!("{FTB_LEGACY_CDN_BASE_URL}/static/privatepacks/{private_code}.xml")
                }
                other => return Err(anyhow!("unsupported FTB Legacy feed '{other}'")),
            };
            let response = metadata_http_client()
                .get(feed_url)
                .header("User-Agent", THEBOYS_USER_AGENT)
                .header("Cache-Control", "no-cache")
                .header("Pragma", "no-cache")
                .send()
                .await?;
            let status = response.status().as_u16();
            let body = response.text().await?;
            ensure!(
                status == 200,
                "FTB Legacy feed request failed with HTTP {status}"
            );
            ftb_legacy_metadata_from_xml(&body, &feed_kind, &directory, &file_name)?.ok_or_else(
                || {
                    anyhow!(
                        "FTB Legacy pack '{}' was not found in the live feed",
                        directory
                    )
                },
            )?
        }
        Err(_parse_error)
            if request.provider.trim() == "ftb_private" && !request.project_id.contains(':') =>
        {
            let private_code = request.project_id.trim();
            ensure_safe_path_segment(private_code, "FTB private pack code")?;
            let feed_url =
                format!("{FTB_LEGACY_CDN_BASE_URL}/static/privatepacks/{private_code}.xml");
            let response = metadata_http_client()
                .get(feed_url)
                .header("User-Agent", THEBOYS_USER_AGENT)
                .header("Cache-Control", "no-cache")
                .header("Pragma", "no-cache")
                .send()
                .await?;
            let status = response.status().as_u16();
            let body = response.text().await?;
            ensure!(
                status == 200,
                "FTB private pack request failed with HTTP {status}"
            );
            let mut results =
                ftb_legacy_search_results_from_xml(&body, "private", Some(private_code))?;
            if let Some(name) = request
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
            {
                results.sort_by_key(|result| result.title != name);
            }
            let result = results.into_iter().next().ok_or_else(|| {
                anyhow!("FTB private pack code did not return any compatible packs")
            })?;
            let (_, _, directory, file_name) = parse_ftb_legacy_project_id(&result.project_id)?;
            FtbLegacyModpackMetadata {
                name: result.title,
                feed_kind: "private".to_owned(),
                directory,
                file_name,
                minecraft_version: result.game_versions.first().cloned().ok_or_else(|| {
                    anyhow!("FTB private pack did not include a Minecraft version")
                })?,
                pack_version: result
                    .latest_version_id
                    .ok_or_else(|| anyhow!("FTB private pack did not include a pack version"))?,
            }
        }
        Err(parse_error) => return Err(parse_error),
    };
    if let Some(version) = request
        .version_id
        .as_deref()
        .map(str::trim)
        .filter(|version| !version.is_empty())
    {
        ensure_safe_path_segment(version, "FTB Legacy pack version")?;
        metadata.pack_version = version.to_owned();
    }
    Ok(metadata)
}

fn parse_ftb_legacy_project_id(
    project_id: &str,
) -> Result<(String, Option<String>, String, String)> {
    let parts = project_id.split(':').collect::<Vec<_>>();
    ensure!(
        parts.len() == 3 || parts.len() == 4,
        "FTB Legacy project id must include feed, directory, and file"
    );
    let feed_kind = parts[0].trim();
    ensure!(
        matches!(feed_kind, "public" | "third-party" | "private"),
        "unsupported FTB Legacy feed '{feed_kind}'"
    );
    ensure!(
        (feed_kind == "private" && parts.len() == 4)
            || (feed_kind != "private" && parts.len() == 3),
        "FTB private packs must include feed, code, directory, and file"
    );
    let (private_code, directory, file_name) = if feed_kind == "private" {
        let code = parts[1].trim();
        ensure_safe_path_segment(code, "FTB private pack code")?;
        (Some(code.to_owned()), parts[2].trim(), parts[3].trim())
    } else {
        (None, parts[1].trim(), parts[2].trim())
    };
    ensure_safe_path_segment(directory, "FTB Legacy pack directory")?;
    ensure_safe_path_segment(file_name, "FTB Legacy pack file")?;
    Ok((
        feed_kind.to_owned(),
        private_code,
        directory.to_owned(),
        file_name.to_owned(),
    ))
}

fn ftb_legacy_metadata_from_xml(
    xml_text: &str,
    feed_kind: &str,
    expected_directory: &str,
    expected_file_name: &str,
) -> Result<Option<FtbLegacyModpackMetadata>> {
    let mut reader = XmlReader::from_str(xml_text);
    reader.config_mut().trim_text(true);
    loop {
        match reader.read_event()? {
            XmlEvent::Start(event) | XmlEvent::Empty(event)
                if event.name().as_ref() == b"modpack" =>
            {
                let mut name = String::new();
                let mut current_version = String::new();
                let mut minecraft_version = String::new();
                let mut directory = String::new();
                let mut file_name = String::new();
                let mut old_versions = String::new();
                for attribute in event.attributes() {
                    let attribute = attribute?;
                    let value = attribute
                        .decode_and_unescape_value(reader.decoder())?
                        .into_owned();
                    match attribute.key.as_ref() {
                        b"name" => name = value,
                        b"version" => current_version = value,
                        b"mcVersion" => minecraft_version = value,
                        b"dir" => directory = value,
                        b"url" => file_name = value,
                        b"oldVersions" => old_versions = value,
                        _ => {}
                    }
                }
                if directory == expected_directory && file_name == expected_file_name {
                    ensure!(
                        !name.trim().is_empty(),
                        "FTB Legacy modpack name is required"
                    );
                    ensure!(
                        looks_like_minecraft_version(&minecraft_version),
                        "FTB Legacy pack has unsupported Minecraft version '{}'",
                        minecraft_version
                    );
                    ensure_safe_path_segment(&directory, "FTB Legacy pack directory")?;
                    ensure_safe_path_segment(&file_name, "FTB Legacy pack file")?;
                    let pack_version = ftb_legacy_latest_version(&current_version, &old_versions);
                    ensure_safe_path_segment(&pack_version, "FTB Legacy pack version")?;
                    return Ok(Some(FtbLegacyModpackMetadata {
                        name,
                        feed_kind: feed_kind.to_owned(),
                        directory,
                        file_name,
                        minecraft_version,
                        pack_version,
                    }));
                }
            }
            XmlEvent::Eof => return Ok(None),
            _ => {}
        }
    }
}

fn ftb_legacy_modloader_from_archive(archive_path: &Path) -> Result<(ModLoader, Option<String>)> {
    let file = fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    if archive.by_name("instMods/").is_ok() {
        return Err(anyhow!(
            "FTB Legacy archives with jar mods cannot be installed automatically"
        ));
    }
    let mut pack_json = match archive.by_name("minecraft/pack.json") {
        Ok(entry) => entry,
        Err(_) => {
            return Err(anyhow!(
                "FTB Legacy archive is missing minecraft/pack.json; older jar-mod-only packs cannot be installed automatically"
            ))
        }
    };
    let mut body = String::new();
    pack_json.read_to_string(&mut body)?;
    let value = serde_json::from_str::<Value>(&body)?;
    let libraries = value
        .get("libraries")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("FTB Legacy pack.json is missing libraries"))?;
    for library in libraries {
        let Some(name) = library.get("name").and_then(Value::as_str) else {
            continue;
        };
        if let Some(version) = forge_loader_version_from_maven_coordinate(name) {
            return Ok((ModLoader::Forge, Some(version)));
        }
    }
    Err(anyhow!(
        "FTB Legacy pack.json did not declare a Forge library this launcher can install automatically"
    ))
}

fn forge_loader_version_from_maven_coordinate(coordinate: &str) -> Option<String> {
    let mut parts = coordinate.split(':');
    let group = parts.next()?.trim();
    let artifact = parts.next()?.trim();
    let version = parts.next()?.trim();
    if group != "net.minecraftforge" {
        return None;
    }
    let loader_version = match artifact {
        "forge" => version
            .rsplit_once('-')
            .map(|(_, loader)| loader)
            .unwrap_or(version),
        "minecraftforge" => version,
        _ => return None,
    };
    if loader_version.is_empty() {
        return None;
    }
    Some(loader_version.to_owned())
}

fn extract_ftb_legacy_minecraft_dir_from_archive(
    archive_path: &Path,
    profile_root: &Path,
) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut copied = 0usize;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw_name = entry.name().replace('\\', "/");
        let Some(relative) = raw_name.strip_prefix("minecraft/") else {
            continue;
        };
        if relative.is_empty() {
            continue;
        }
        ensure_safe_relative_path(
            relative.trim_end_matches('/'),
            "FTB Legacy archive Minecraft path",
        )?;
        let destination = profile_root.join(relative);
        ensure!(
            path_starts_with(&destination, profile_root),
            "FTB Legacy archive destination is outside the profile directory"
        );
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
        } else {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = fs::File::create(&destination)?;
            std::io::copy(&mut entry, &mut output)?;
            copied += 1;
        }
    }
    ensure!(
        copied > 0,
        "FTB Legacy archive did not contain a minecraft/ directory"
    );
    Ok(())
}

fn ftb_install_plan_from_version_json(
    project_id: &str,
    version_id: &str,
    requested_name: Option<&str>,
    directories: &LauncherDirectories,
    json_text: &str,
) -> Result<FtbModpackInstallPlan> {
    let version = serde_json::from_str::<FtbVersionManifestResponse>(json_text)?;
    ensure!(
        version.status.as_deref().unwrap_or("success") == "success",
        "FTB version manifest did not report success"
    );
    let minecraft_version = ftb_target_version(&version.targets, "game", "minecraft")
        .ok_or_else(|| anyhow!("FTB version is missing a Minecraft target"))?;
    ensure!(
        looks_like_minecraft_version(&minecraft_version),
        "FTB pack has unsupported Minecraft version '{}'",
        minecraft_version
    );
    let (loader, loader_version) = ftb_modloader_from_targets(&version.targets)?;
    let name = requested_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("FTB Pack {project_id}"));
    let profile = ProfileSummary {
        id: format!("ftb-{project_id}"),
        name,
        loader,
        game_version: minecraft_version,
        installed_pack_version: Some(version_id.to_owned()),
        last_played: None,
        memory_mb: version
            .specs
            .as_ref()
            .and_then(|specs| specs.recommended)
            .or_else(|| version.specs.as_ref().and_then(|specs| specs.minimum))
            .unwrap_or(default_settings().max_memory_mb),
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    validate_profiles(std::slice::from_ref(&profile))?;
    let profile_root = profile_data_dir(directories, &profile.id)?;
    let file_download_plan =
        build_ftb_modpack_file_download_plan(&version.files, &profile.id, &profile_root)?;
    Ok(FtbModpackInstallPlan {
        profile,
        loader_version,
        file_download_plan,
    })
}

pub fn build_ftb_modpack_install_plan_from_version_json(
    project_id: &str,
    version_id: &str,
    requested_name: Option<&str>,
    directories: &LauncherDirectories,
    json_text: &str,
) -> Result<FtbModpackInstallPlan> {
    ftb_install_plan_from_version_json(
        project_id,
        version_id,
        requested_name,
        directories,
        json_text,
    )
}

fn ftb_target_version(
    targets: &[FtbTargetResponse],
    target_type: &str,
    name: &str,
) -> Option<String> {
    targets
        .iter()
        .find(|target| {
            target.target_type.as_deref() == Some(target_type)
                && target
                    .name
                    .as_deref()
                    .map(|value| value.eq_ignore_ascii_case(name))
                    .unwrap_or(false)
        })
        .and_then(|target| target.version.clone())
}

fn ftb_modloader_from_targets(
    targets: &[FtbTargetResponse],
) -> Result<(ModLoader, Option<String>)> {
    let Some(target) = targets
        .iter()
        .find(|target| target.target_type.as_deref() == Some("modloader"))
    else {
        return Ok((ModLoader::Vanilla, None));
    };
    let loader_name = target
        .name
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let loader = match loader_name.as_str() {
        "fabric" => ModLoader::Fabric,
        "forge" => ModLoader::Forge,
        "neoforge" => ModLoader::Neoforge,
        "quilt" => ModLoader::Quilt,
        other => return Err(anyhow!("unsupported FTB modloader '{other}'")),
    };
    if let Some(version) = target
        .version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        ensure_safe_path_segment(version, "FTB modloader version")?;
        Ok((loader, Some(version.to_owned())))
    } else {
        Ok((loader, None))
    }
}

fn build_ftb_modpack_file_download_plan(
    files: &[FtbVersionFileResponse],
    profile_id: &str,
    profile_root: &Path,
) -> Result<DownloadPlan> {
    let mut items = Vec::new();
    for file in files {
        if file.server_only || file.optional {
            continue;
        }
        ensure!(
            file.url.starts_with("https://"),
            "FTB file '{}' URL must use HTTPS",
            file.name
        );
        ensure_safe_path_segment(&file.name, "FTB file name")?;
        let relative_dir = ftb_file_relative_dir(file.path.as_deref().unwrap_or("./"))?;
        let relative_path = if relative_dir.is_empty() {
            PathBuf::from(&file.name)
        } else {
            PathBuf::from(&relative_dir).join(&file.name)
        };
        let destination = profile_root.join(&relative_path);
        ensure!(
            path_starts_with(&destination, profile_root),
            "FTB file destination is outside the profile directory"
        );
        items.push(DownloadItem {
            id: format!("ftb-file-{}", file.id.unwrap_or(items.len() as u64)),
            kind: DownloadKind::PackFile,
            url: file.url.clone(),
            sha1: file.sha1.clone(),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: file.size,
            destination: display_path(&destination),
        });
    }
    Ok(DownloadPlan {
        version_id: format!("{profile_id}-ftb-files"),
        items,
    })
}

fn ftb_file_relative_dir(raw_path: &str) -> Result<String> {
    let normalized = raw_path
        .trim()
        .trim_start_matches("./")
        .trim_start_matches('/')
        .trim_end_matches('/');
    if normalized.is_empty() {
        return Ok(String::new());
    }
    ensure_safe_relative_path(normalized, "FTB file path")?;
    Ok(normalized.to_owned())
}

fn discover_result_matches_query(result: &DiscoverModpackSearchResult, query: &str) -> bool {
    let haystack = format!(
        "{} {} {} {}",
        result.title, result.slug, result.description, result.author
    )
    .to_lowercase();
    haystack.contains(query)
}

fn modrinth_archive_resolution_from_versions_json(
    project_id: &str,
    json_text: &str,
) -> Result<ModrinthModpackArchiveResolution> {
    let versions = serde_json::from_str::<Vec<ModrinthProjectVersionResponse>>(json_text)?;
    for version in versions {
        let selected = version
            .files
            .iter()
            .find(|file| file.primary && file.filename.ends_with(".mrpack"))
            .or_else(|| {
                version
                    .files
                    .iter()
                    .find(|file| file.filename.ends_with(".mrpack"))
            });
        if let Some(file) = selected {
            ensure!(
                file.url.starts_with("https://"),
                "Modrinth archive URL must use HTTPS"
            );
            ensure_safe_path_segment(&file.filename, "Modrinth archive filename")?;
            return Ok(ModrinthModpackArchiveResolution {
                project_id: project_id.to_owned(),
                version_id: version.id,
                version_name: version.name,
                file_name: file.filename.clone(),
                url: file.url.clone(),
                size: file.size,
            });
        }
    }
    Err(anyhow!(
        "Modrinth project '{project_id}' has no downloadable .mrpack versions"
    ))
}

fn modrinth_archive_resolution_from_version_json(
    project_id: &str,
    json_text: &str,
) -> Result<ModrinthModpackArchiveResolution> {
    let version = serde_json::from_str::<ModrinthVersionResponse>(json_text)?;
    let selected = version
        .files
        .iter()
        .find(|file| file.primary && file.filename.ends_with(".mrpack"))
        .or_else(|| {
            version
                .files
                .iter()
                .find(|file| file.filename.ends_with(".mrpack"))
        })
        .ok_or_else(|| {
            anyhow!(
                "Modrinth version '{}' has no downloadable .mrpack file",
                version.id
            )
        })?;
    ensure!(
        selected.url.starts_with("https://"),
        "Modrinth archive URL must use HTTPS"
    );
    ensure_safe_path_segment(&selected.filename, "Modrinth archive filename")?;
    Ok(ModrinthModpackArchiveResolution {
        project_id: project_id.to_owned(),
        version_id: version.id.clone(),
        version_name: version.name.unwrap_or_else(|| version.id.clone()),
        file_name: selected.filename.clone(),
        url: selected.url.clone(),
        size: selected.size,
    })
}

async fn fetch_modrinth_packwiz_metafile_download_item(
    metafile_item: &DownloadItem,
    metafile: &PackwizMetafileToml,
) -> Result<Option<DownloadItem>> {
    let Some(modrinth) = metafile
        .update
        .as_ref()
        .and_then(|update| update.modrinth.as_ref())
    else {
        return Ok(None);
    };
    let version_url = modrinth_version_api_url(&modrinth.version)?;
    let response = metadata_http_client()
        .get(version_url)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "Modrinth version '{}' request failed with HTTP {status}",
        modrinth.version
    );
    modrinth_version_download_item_from_json(metafile_item, metafile, &body)
}

fn modrinth_version_download_item_from_json(
    metafile_item: &DownloadItem,
    metafile: &PackwizMetafileToml,
    json_text: &str,
) -> Result<Option<DownloadItem>> {
    let version = serde_json::from_str::<ModrinthVersionResponse>(json_text)?;
    let file = version
        .files
        .iter()
        .find(|file| file.primary)
        .or_else(|| {
            version
                .files
                .iter()
                .find(|file| file.filename == metafile.filename)
        })
        .or_else(|| version.files.first())
        .ok_or_else(|| anyhow!("Modrinth version '{}' has no files", version.id))?;
    validate_http_download_url(&file.url)?;
    let sha1 = file
        .hashes
        .sha1
        .as_deref()
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
        .ok_or_else(|| anyhow!("Modrinth file '{}' is missing a SHA-1 hash", file.filename))?
        .to_ascii_lowercase();
    ensure!(
        sha1.len() == 40 && sha1.chars().all(|character| character.is_ascii_hexdigit()),
        "Modrinth file '{}' SHA-1 hash must be a 40-character hex value",
        file.filename
    );

    Ok(Some(DownloadItem {
        id: packwiz_metafile_resolved_id(metafile_item),
        kind: metafile_item.kind.clone(),
        url: file.url.clone(),
        sha1: Some(sha1),
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: file.size,
        destination: packwiz_metafile_destination(metafile_item, &metafile.filename)?,
    }))
}

fn packwiz_metafile_resolved_id(metafile_item: &DownloadItem) -> String {
    format!(
        "{}-resolved",
        metafile_item.id.trim_end_matches("-metafile")
    )
}

fn modrinth_version_api_url(version_id: &str) -> Result<String> {
    let version_id = version_id.trim();
    ensure_modrinth_identifier(version_id, "Modrinth version id")?;
    Ok(format!("https://api.modrinth.com/v2/version/{version_id}"))
}

fn curseforge_download_url(project_id: u64, file_id: u64, filename: &str) -> Result<String> {
    ensure!(project_id > 0, "CurseForge project id is required");
    ensure!(file_id > 0, "CurseForge file id is required");
    let filename = filename.trim();
    ensure!(!filename.is_empty(), "CurseForge filename is required");
    let file_group = file_id / 1000;
    let file_remainder = file_id % 1000;
    Ok(format!(
        "https://edge.forgecdn.net/files/{file_group}/{file_remainder}/{}",
        url_path_segment_encode(filename)
    ))
}

fn url_path_segment_encode(segment: &str) -> String {
    let mut encoded = String::new();
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn packwiz_metafile_applies_to_client(metafile: &PackwizMetafileToml) -> bool {
    if metafile
        .side
        .as_deref()
        .map(|side| side.eq_ignore_ascii_case("server"))
        .unwrap_or(false)
    {
        return false;
    }
    if metafile
        .option
        .as_ref()
        .map(|option| option.optional && !option.default.unwrap_or(false))
        .unwrap_or(false)
    {
        return false;
    }
    true
}

fn packwiz_metafile_destination(metafile_item: &DownloadItem, filename: &str) -> Result<String> {
    let destination = PathBuf::from(&metafile_item.destination);
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow!("packwiz metafile destination must have a parent directory"))?;
    let resolved = parent.join(filename);
    ensure!(
        path_starts_with(&resolved, parent),
        "packwiz metafile filename escapes the metafile directory"
    );
    Ok(display_path(&resolved))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MinecraftVersionManifest {
    pub latest: MinecraftLatestVersions,
    pub versions: Vec<MinecraftVersionManifestEntry>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftLatestVersions {
    pub release: String,
    pub snapshot: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MinecraftVersionManifestEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub version_type: String,
    pub url: String,
    #[serde(default)]
    pub sha1: Option<String>,
    pub time: String,
    pub release_time: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MinecraftVersionDetails {
    pub id: String,
    #[serde(default, rename = "type")]
    pub version_type: Option<String>,
    #[serde(default)]
    pub arguments: Option<MinecraftVersionArguments>,
    #[serde(default, rename = "minecraftArguments")]
    pub minecraft_arguments: Option<String>,
    pub asset_index: MinecraftAssetIndex,
    pub downloads: MinecraftVersionDownloads,
    #[serde(default)]
    pub java_version: Option<MinecraftJavaVersion>,
    #[serde(default)]
    pub libraries: Vec<MinecraftLibrary>,
    #[serde(default)]
    pub main_class: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MinecraftJavaVersion {
    pub component: String,
    pub major_version: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftVersionArguments {
    #[serde(default)]
    pub game: Vec<MinecraftArgument>,
    #[serde(default)]
    pub jvm: Vec<MinecraftArgument>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum MinecraftArgument {
    String(String),
    Object(MinecraftArgumentObject),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftArgumentObject {
    #[serde(default)]
    pub rules: Vec<MinecraftRule>,
    pub value: MinecraftArgumentValue,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum MinecraftArgumentValue {
    String(String),
    List(Vec<String>),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MinecraftAssetIndex {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftAssetIndexObjects {
    pub objects: HashMap<String, MinecraftAssetObject>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftAssetObject {
    pub hash: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftVersionDownloads {
    pub client: MinecraftClientDownload,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftLibrary {
    pub name: String,
    pub downloads: MinecraftLibraryDownloads,
    #[serde(default)]
    pub natives: Option<HashMap<String, String>>,
    #[serde(default)]
    pub rules: Vec<MinecraftRule>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftLibraryDownloads {
    #[serde(default)]
    pub artifact: Option<MinecraftDownloadArtifact>,
    #[serde(default)]
    pub classifiers: HashMap<String, MinecraftDownloadArtifact>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftDownloadArtifact {
    pub path: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftClientDownload {
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftRule {
    pub action: MinecraftRuleAction,
    #[serde(default)]
    pub features: Option<MinecraftRuleFeatures>,
    pub os: Option<MinecraftRuleOs>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct MinecraftRuleFeatures {
    #[serde(default)]
    pub has_custom_resolution: Option<bool>,
    #[serde(default)]
    pub is_demo_user: Option<bool>,
    #[serde(default)]
    pub has_quick_plays_support: Option<bool>,
    #[serde(default)]
    pub is_quick_play_singleplayer: Option<bool>,
    #[serde(default)]
    pub is_quick_play_multiplayer: Option<bool>,
    #[serde(default)]
    pub is_quick_play_realms: Option<bool>,
    #[serde(default, flatten)]
    pub extra: HashMap<String, bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MinecraftRuleAction {
    Allow,
    Disallow,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MinecraftRuleOs {
    pub name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ModloaderMetadataEntry {
    loader: ModloaderMavenCoordinate,
    #[serde(default)]
    intermediary: Option<ModloaderMavenCoordinate>,
    #[serde(default)]
    hashed: Option<ModloaderMavenCoordinate>,
    launcher_meta: ModloaderLauncherMeta,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
enum ModloaderMetadataResponse {
    Entries(Vec<ModloaderMetadataEntry>),
    Entry(Box<ModloaderMetadataEntry>),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct ModloaderMavenCoordinate {
    #[serde(default)]
    maven: Option<String>,
    #[serde(default)]
    file_size: Option<u64>,
    #[serde(default)]
    hashes: Option<ModloaderHashes>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
struct ModloaderHashes {
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ModloaderLauncherMeta {
    libraries: ModloaderLauncherLibraries,
    main_class: ModloaderLauncherMainClass,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
struct ModloaderLauncherLibraries {
    #[serde(default)]
    client: Vec<ModloaderLauncherLibrary>,
    #[serde(default)]
    common: Vec<ModloaderLauncherLibrary>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct ModloaderLauncherLibrary {
    name: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
enum ModloaderLauncherMainClass {
    ClientOnly(String),
    PerSide { client: String },
}

impl ModloaderLauncherMainClass {
    fn client(&self) -> &str {
        match self {
            Self::ClientOnly(main_class) => main_class,
            Self::PerSide { client } => client,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct GeneratedModloaderVersionJson {
    #[serde(default)]
    id: Option<String>,
    main_class: String,
    #[serde(default)]
    arguments: Option<MinecraftVersionArguments>,
    #[serde(default)]
    libraries: Vec<MinecraftLibrary>,
    #[serde(
        default,
        rename = "installerProcessors",
        skip_serializing_if = "Vec::is_empty"
    )]
    installer_processors: Vec<ModloaderInstallerProcessor>,
    #[serde(
        default,
        rename = "installerData",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    installer_data: BTreeMap<String, ModloaderInstallerDataValue>,
    #[serde(
        default,
        rename = "installerPath",
        skip_serializing_if = "Option::is_none"
    )]
    installer_path: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ModloaderInstallerProfileJson {
    #[serde(default)]
    version_info: Option<GeneratedModloaderVersionJson>,
    #[serde(default)]
    libraries: Vec<MinecraftLibrary>,
    #[serde(default)]
    data: BTreeMap<String, ModloaderInstallerDataValue>,
    #[serde(default)]
    processors: Vec<ModloaderInstallerProcessor>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct ModloaderInstallerDataValue {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ModloaderInstallerProcessor {
    #[serde(default)]
    sides: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    jar: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    classpath: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    args: Vec<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    outputs: BTreeMap<String, Value>,
}

impl From<&MinecraftVersionManifestEntry> for MinecraftVersionSummary {
    fn from(value: &MinecraftVersionManifestEntry) -> Self {
        Self {
            id: value.id.clone(),
            version_type: parse_version_type(&value.version_type),
            url: value.url.clone(),
            sha1: value.sha1.clone(),
            release_time: value.release_time.clone(),
        }
    }
}

fn library_allowed_on_current_os(library: &MinecraftLibrary) -> bool {
    if library.rules.is_empty() {
        return true;
    }

    let current_os = minecraft_os_name();
    let mut allowed = false;
    for rule in &library.rules {
        let os_matches = rule
            .os
            .as_ref()
            .and_then(|os| os.name.as_deref())
            .map(|name| name == current_os)
            .unwrap_or(true);

        if os_matches {
            allowed = matches!(rule.action, MinecraftRuleAction::Allow);
        }
    }
    allowed
}

fn native_library_artifact_for_current_os(
    library: &MinecraftLibrary,
) -> Option<(String, &MinecraftDownloadArtifact)> {
    let classifier = library
        .natives
        .as_ref()
        .and_then(|natives| natives.get(minecraft_os_name()))
        .map(|classifier| classifier.replace("${arch}", "64"))
        .or_else(|| Some(format!("natives-{}", minecraft_os_name())))?;
    let artifact = library.downloads.classifiers.get(&classifier)?;
    Some((classifier, artifact))
}

fn native_library_coordinate_classifier_for_current_os(library: &MinecraftLibrary) -> Option<&str> {
    let classifier = library.name.split(':').nth(3)?;
    native_classifier_matches_current_os(classifier).then_some(classifier)
}

fn native_classifier_matches_current_os(classifier: &str) -> bool {
    match minecraft_os_name() {
        "windows" => classifier == "natives-windows",
        "linux" => classifier == "natives-linux",
        "osx" => classifier == "natives-macos" || classifier == "natives-osx",
        _ => false,
    }
}

fn minecraft_os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

fn parse_version_type(version_type: &str) -> MinecraftVersionType {
    match version_type {
        "release" => MinecraftVersionType::Release,
        "snapshot" => MinecraftVersionType::Snapshot,
        "old_beta" => MinecraftVersionType::OldBeta,
        "old_alpha" => MinecraftVersionType::OldAlpha,
        _ => MinecraftVersionType::Unknown,
    }
}

pub fn prepare_launcher_directories() -> Result<LauncherDirectories> {
    let data_dir = launcher_data_dir()?;
    let config_dir = launcher_config_dir()?;
    let cache_dir = launcher_cache_dir()?;
    let log_dir = launcher_log_dir(&data_dir)?;

    for dir in [&data_dir, &config_dir, &cache_dir, &log_dir] {
        fs::create_dir_all(dir)?;
    }

    Ok(LauncherDirectories {
        data_dir: display_path(&data_dir),
        config_dir: display_path(&config_dir),
        cache_dir: display_path(&cache_dir),
        log_dir: display_path(&log_dir),
    })
}

fn launcher_project_dirs() -> Result<ProjectDirs> {
    ProjectDirs::from("com", "theboys", "TheBoysLauncher")
        .ok_or_else(|| anyhow!("could not resolve launcher directories"))
}

fn launcher_root_dir() -> Result<Option<PathBuf>> {
    env_path("THEBOYS_LAUNCHER_ROOT_DIR")
}

fn launcher_data_dir() -> Result<PathBuf> {
    if let Some(path) = env_path("THEBOYS_LAUNCHER_DATA_DIR")? {
        return Ok(path);
    }
    if let Some(root) = launcher_root_dir()? {
        return Ok(root.join("data"));
    }
    let project_dirs = ProjectDirs::from("com", "theboys", "TheBoysLauncher")
        .ok_or_else(|| anyhow!("could not resolve launcher data directory"))?;
    Ok(project_dirs.data_dir().to_path_buf())
}

fn launcher_config_dir() -> Result<PathBuf> {
    if let Some(path) = env_path("THEBOYS_LAUNCHER_CONFIG_DIR")? {
        return Ok(path);
    }
    if let Some(root) = launcher_root_dir()? {
        return Ok(root.join("config"));
    }
    Ok(launcher_project_dirs()?.config_dir().to_path_buf())
}

fn launcher_cache_dir() -> Result<PathBuf> {
    if let Some(path) = env_path("THEBOYS_LAUNCHER_CACHE_DIR")? {
        return Ok(path);
    }
    if let Some(root) = launcher_root_dir()? {
        return Ok(root.join("cache"));
    }
    Ok(launcher_project_dirs()?.cache_dir().to_path_buf())
}

fn launcher_log_dir(data_dir: &Path) -> Result<PathBuf> {
    if let Some(path) = env_path("THEBOYS_LAUNCHER_LOG_DIR")? {
        return Ok(path);
    }
    if let Some(root) = launcher_root_dir()? {
        return Ok(root.join("logs"));
    }
    Ok(data_dir.join("logs"))
}

fn env_path(name: &str) -> Result<Option<PathBuf>> {
    let Some(value) = env::var_os(name) else {
        return Ok(None);
    };
    ensure!(
        !value.is_empty(),
        "{name} must not be empty when it is configured"
    );
    Ok(Some(PathBuf::from(value)))
}

fn default_import_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        roots.push(PathBuf::from(home));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(appdata));
    }
    if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local_appdata));
    }

    roots
}

fn scan_prism_like_instances(
    instances_dir: &Path,
    kind: ImportKind,
    source: &str,
    candidates: &mut BTreeMap<String, ImportCandidate>,
) -> Result<()> {
    if !instances_dir.is_dir() {
        return Ok(());
    }

    for entry in fs::read_dir(instances_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };

        if has_import_marker(&path) {
            let id = import_id(&kind, &path);
            let detected_loader = detect_import_loader(&path);
            let detected_game_version = detect_import_game_version(&path);
            let metadata = inspect_import_candidate_metadata(&path);
            let identity = detect_import_identity(&path);
            candidates.insert(
                id.clone(),
                ImportCandidate {
                    id,
                    source: source.to_owned(),
                    name: name.to_owned(),
                    path: display_path(&path),
                    kind: kind.clone(),
                    detected_loader,
                    detected_game_version,
                    detected_name: identity.name,
                    detected_summary: identity.summary,
                    detected_icon_path: identity.icon_path,
                    importable_file_count: metadata.file_count,
                    importable_total_bytes: metadata.total_bytes,
                    last_modified_unix_seconds: metadata.last_modified_unix_seconds,
                },
            );
        }
    }

    Ok(())
}

fn has_import_marker(path: &Path) -> bool {
    [
        "instance.cfg",
        "mmc-pack.json",
        "manifest.json",
        "minecraftinstance.json",
        "instance.json",
    ]
    .iter()
    .any(|marker| path.join(marker).is_file())
}

fn import_data_root(source_path: &Path) -> PathBuf {
    let minecraft_dir = source_path.join(".minecraft");
    if minecraft_dir.is_dir() && importable_profile_path_exists(&minecraft_dir) {
        return minecraft_dir;
    }
    source_path.to_path_buf()
}

fn importable_profile_path_exists(source_path: &Path) -> bool {
    IMPORTABLE_PROFILE_PATHS
        .iter()
        .any(|(_, relative_path)| source_path.join(relative_path).exists())
}

fn scan_official_minecraft(
    minecraft_dir: &Path,
    candidates: &mut BTreeMap<String, ImportCandidate>,
) -> Result<()> {
    if !minecraft_dir.join("launcher_profiles.json").is_file() {
        return Ok(());
    }

    let id = import_id(&ImportKind::Minecraft, minecraft_dir);
    let metadata = inspect_import_candidate_metadata(minecraft_dir);
    let identity = detect_official_minecraft_identity(minecraft_dir);
    candidates.insert(
        id.clone(),
        ImportCandidate {
            id,
            source: "Minecraft Launcher".to_owned(),
            name: "Official Minecraft".to_owned(),
            path: display_path(minecraft_dir),
            kind: ImportKind::Minecraft,
            detected_loader: Some(ModLoader::Vanilla),
            detected_game_version: identity.game_version,
            detected_name: identity.name,
            detected_summary: identity.summary,
            detected_icon_path: find_import_icon_path(minecraft_dir),
            importable_file_count: metadata.file_count,
            importable_total_bytes: metadata.total_bytes,
            last_modified_unix_seconds: metadata.last_modified_unix_seconds,
        },
    );
    Ok(())
}

fn import_id(kind: &ImportKind, path: &Path) -> String {
    let kind = match kind {
        ImportKind::Prism => "prism",
        ImportKind::Multimc => "multimc",
        ImportKind::Minecraft => "minecraft",
        ImportKind::Gdlauncher => "gdlauncher",
        ImportKind::Atlauncher => "atlauncher",
        ImportKind::FtbApp => "ftb-app",
    };
    let path = display_path(path).to_ascii_lowercase();
    let slug = path
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    format!("{kind}-{slug}")
}

fn detect_import_loader(source_path: &Path) -> Option<ModLoader> {
    if let Some(loader) = detect_import_loader_from_mmc_pack(source_path) {
        return Some(loader);
    }
    detect_import_loader_from_json_metadata(source_path)
}

fn detect_import_loader_from_mmc_pack(source_path: &Path) -> Option<ModLoader> {
    let pack = read_mmc_pack(source_path)?;
    let components = pack.get("components")?.as_array()?;
    let mut loader = ModLoader::Vanilla;

    for component in components {
        let uid = component
            .get("uid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        loader = match uid {
            "net.fabricmc.fabric-loader" => ModLoader::Fabric,
            "org.quiltmc.quilt-loader" => ModLoader::Quilt,
            "net.minecraftforge" => ModLoader::Forge,
            "net.neoforged" => ModLoader::Neoforge,
            _ => loader,
        };
    }

    Some(loader)
}

fn detect_import_game_version(source_path: &Path) -> Option<String> {
    detect_import_game_version_from_mmc_pack(source_path)
        .or_else(|| detect_import_game_version_from_json_metadata(source_path))
}

fn detect_import_game_version_from_mmc_pack(source_path: &Path) -> Option<String> {
    let pack = read_mmc_pack(source_path)?;
    let components = pack.get("components")?.as_array()?;

    components.iter().find_map(|component| {
        let uid = component.get("uid").and_then(Value::as_str)?;
        if uid == "net.minecraft" {
            component
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            None
        }
    })
}

fn detect_import_loader_from_json_metadata(source_path: &Path) -> Option<ModLoader> {
    for metadata in read_import_json_metadata(source_path) {
        for key in [
            "loader",
            "modLoader",
            "modloader",
            "loaderType",
            "modLoaderType",
        ] {
            if let Some(loader) = metadata.get(key).and_then(Value::as_str) {
                if let Some(loader) = parse_mod_loader(loader) {
                    return Some(loader);
                }
            }
        }
        if let Some(loader) = detect_import_loader_from_nested_minecraft_metadata(&metadata) {
            return Some(loader);
        }
    }
    None
}

fn detect_import_game_version_from_json_metadata(source_path: &Path) -> Option<String> {
    for metadata in read_import_json_metadata(source_path) {
        for key in ["gameVersion", "minecraftVersion", "mcVersion", "version"] {
            if let Some(version) = metadata.get(key).and_then(Value::as_str) {
                if looks_like_minecraft_version(version) {
                    return Some(version.to_owned());
                }
            }
        }
        if let Some(version) = metadata
            .get("minecraft")
            .and_then(|minecraft| minecraft.get("version"))
            .and_then(Value::as_str)
            .filter(|version| looks_like_minecraft_version(version))
        {
            return Some(version.to_owned());
        }
    }
    None
}

fn detect_import_loader_from_nested_minecraft_metadata(metadata: &Value) -> Option<ModLoader> {
    let mod_loaders = metadata
        .get("minecraft")
        .and_then(|minecraft| minecraft.get("modLoaders"))
        .and_then(Value::as_array)?;

    mod_loaders
        .iter()
        .filter(|loader| {
            loader
                .get("primary")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .chain(mod_loaders.iter())
        .find_map(|loader| {
            loader
                .get("id")
                .and_then(Value::as_str)
                .and_then(parse_mod_loader)
        })
}

fn parse_mod_loader(loader: &str) -> Option<ModLoader> {
    let loader = loader.trim().to_ascii_lowercase();
    match loader.as_str() {
        "vanilla" | "minecraft" => Some(ModLoader::Vanilla),
        "fabric" | "fabric-loader" => Some(ModLoader::Fabric),
        "quilt" | "quilt-loader" => Some(ModLoader::Quilt),
        "forge" | "minecraftforge" => Some(ModLoader::Forge),
        "neoforge" | "neo_forge" | "neo-forge" => Some(ModLoader::Neoforge),
        _ if loader.starts_with("fabric-") => Some(ModLoader::Fabric),
        _ if loader.starts_with("quilt-") => Some(ModLoader::Quilt),
        _ if loader.starts_with("neoforge-") || loader.starts_with("neo-forge-") => {
            Some(ModLoader::Neoforge)
        }
        _ if loader.starts_with("forge-") => Some(ModLoader::Forge),
        _ => None,
    }
}

fn read_import_json_metadata(source_path: &Path) -> Vec<Value> {
    ["manifest.json", "minecraftinstance.json", "instance.json"]
        .into_iter()
        .filter_map(|relative_path| {
            serde_json::from_slice(&fs::read(source_path.join(relative_path)).ok()?).ok()
        })
        .collect()
}

fn read_mmc_pack(source_path: &Path) -> Option<Value> {
    let path = source_path.join("mmc-pack.json");
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

struct OfficialMinecraftIdentity {
    name: Option<String>,
    game_version: Option<String>,
    summary: Option<String>,
}

fn detect_official_minecraft_identity(minecraft_dir: &Path) -> OfficialMinecraftIdentity {
    let mut identity = OfficialMinecraftIdentity {
        name: None,
        game_version: None,
        summary: None,
    };
    let path = minecraft_dir.join("launcher_profiles.json");
    let Ok(value) = serde_json::from_slice::<Value>(&fs::read(path).unwrap_or_default()) else {
        return identity;
    };
    let Some(profiles) = value.get("profiles").and_then(Value::as_object) else {
        return identity;
    };

    let selected_profile_id = value.get("selectedProfile").and_then(Value::as_str);
    let selected_profile = selected_profile_id
        .and_then(|id| profiles.get(id))
        .or_else(|| profiles.values().next());

    if let Some(profile) = selected_profile {
        identity.name = profile
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        identity.game_version = profile
            .get("lastVersionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|version| looks_like_minecraft_version(version))
            .map(str::to_owned);
    }

    let profile_count = profiles.len();
    if profile_count > 0 {
        identity.summary = Some(if profile_count == 1 {
            "1 launcher profile detected".to_owned()
        } else {
            format!("{profile_count} launcher profiles detected")
        });
    }

    identity
}

struct ImportIdentityMetadata {
    name: Option<String>,
    summary: Option<String>,
    icon_path: Option<String>,
}

fn detect_import_identity(source_path: &Path) -> ImportIdentityMetadata {
    let mut identity = ImportIdentityMetadata {
        name: None,
        summary: None,
        icon_path: None,
    };

    apply_instance_cfg_identity(source_path, &mut identity);
    apply_json_identity(source_path, "manifest.json", &mut identity);
    apply_json_identity(source_path, "minecraftinstance.json", &mut identity);
    apply_json_identity(source_path, "instance.json", &mut identity);
    if identity.icon_path.is_none() {
        identity.icon_path = find_import_icon_path(source_path);
    }
    identity
}

fn apply_instance_cfg_identity(source_path: &Path, identity: &mut ImportIdentityMetadata) {
    let Ok(content) = fs::read_to_string(source_path.join("instance.cfg")) else {
        return;
    };
    for line in content.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "name" | "Name" => set_if_empty(&mut identity.name, value),
            "notes" | "Notes" | "description" | "Description" => {
                set_if_empty(&mut identity.summary, value)
            }
            "iconKey" | "icon" | "Icon" if identity.icon_path.is_none() => {
                identity.icon_path = resolve_import_icon_reference(source_path, value);
            }
            _ => {}
        }
    }
}

fn apply_json_identity(
    source_path: &Path,
    relative_path: &str,
    identity: &mut ImportIdentityMetadata,
) {
    let Ok(bytes) = fs::read(source_path.join(relative_path)) else {
        return;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    for key in [
        "name",
        "displayName",
        "title",
        "instanceName",
        "modpackName",
    ] {
        if let Some(name) = value.get(key).and_then(Value::as_str) {
            set_if_empty(&mut identity.name, name);
        }
    }
    for key in ["summary", "description", "synopsis", "notes"] {
        if let Some(summary) = value.get(key).and_then(Value::as_str) {
            set_if_empty(&mut identity.summary, summary);
        }
    }
    for key in ["icon", "iconPath", "logo", "image"] {
        if let Some(icon) = value.get(key).and_then(Value::as_str) {
            if identity.icon_path.is_none() {
                identity.icon_path = resolve_import_icon_reference(source_path, icon);
            }
        }
    }
}

fn set_if_empty(target: &mut Option<String>, value: &str) {
    let value = value.trim();
    if target.is_none() && !value.is_empty() {
        *target = Some(value.to_owned());
    }
}

fn resolve_import_icon_reference(source_path: &Path, value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.starts_with("http://") || value.starts_with("https://") {
        return None;
    }
    let direct = source_path.join(value);
    if direct.is_file() {
        return Some(display_path(&direct));
    }
    for extension in ["png", "jpg", "jpeg", "ico"] {
        let candidate = source_path.join(format!("{value}.{extension}"));
        if candidate.is_file() {
            return Some(display_path(&candidate));
        }
    }
    None
}

fn find_import_icon_path(source_path: &Path) -> Option<String> {
    for relative_path in [
        "icon.png",
        "icon.jpg",
        "icon.jpeg",
        "icon.ico",
        "instance.png",
        "logo.png",
    ] {
        let path = source_path.join(relative_path);
        if path.is_file() {
            return Some(display_path(&path));
        }
    }
    None
}

struct ImportCandidateMetadata {
    file_count: Option<u64>,
    total_bytes: Option<u64>,
    last_modified_unix_seconds: Option<u64>,
}

fn inspect_import_candidate_metadata(source_path: &Path) -> ImportCandidateMetadata {
    let mut file_count = 0;
    let mut total_bytes = 0;
    let mut newest = None;
    let source_data_path = import_data_root(source_path);

    for (_, relative_path) in IMPORTABLE_PROFILE_PATHS {
        collect_import_path_metadata(
            &source_data_path.join(relative_path),
            &mut file_count,
            &mut total_bytes,
            &mut newest,
        );
    }

    ImportCandidateMetadata {
        file_count: Some(file_count),
        total_bytes: Some(total_bytes),
        last_modified_unix_seconds: newest,
    }
}

fn collect_import_path_metadata(
    path: &Path,
    file_count: &mut u64,
    total_bytes: &mut u64,
    newest: &mut Option<u64>,
) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    update_newest_modified(metadata.modified().ok(), newest);
    if metadata.is_file() {
        *file_count += 1;
        *total_bytes += metadata.len();
        return;
    }
    if !metadata.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        collect_import_path_metadata(&entry.path(), file_count, total_bytes, newest);
    }
}

fn update_newest_modified(modified: Option<SystemTime>, newest: &mut Option<u64>) {
    let Some(modified) = modified else {
        return;
    };
    let Ok(seconds) = modified.duration_since(SystemTime::UNIX_EPOCH) else {
        return;
    };
    let seconds = seconds.as_secs();
    if newest.map(|current| seconds > current).unwrap_or(true) {
        *newest = Some(seconds);
    }
}

fn copy_path_recursively(source: &Path, destination: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)
        .context("The import source changed. Preview the pack again.")?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    if metadata.is_file() {
        let mut input = fs::File::open(source)?;
        let mut output = fs::File::create_new(destination)?;
        std::io::copy(&mut input, &mut output)?;
        return Ok(());
    }
    ensure!(
        metadata.is_dir(),
        "Linked or special files cannot be imported."
    );
    fs::create_dir(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let child_source = entry.path();
        let child_destination = destination.join(entry.file_name());
        copy_path_recursively(&child_source, &child_destination)?;
    }
    Ok(())
}

// Copy before touching the old destination. An interrupted or full-disk copy
// must not discard a player's existing world or settings.
fn replace_import_item(source: &Path, destination: &Path) -> Result<()> {
    let parent = destination.parent().context("Missing import folder")?;
    fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    let replacement = stage.path().join("new");
    copy_path_recursively(source, &replacement)?;
    let backup = stage.path().join("previous");
    let has_backup = destination.try_exists()?;
    if has_backup {
        fs::rename(destination, &backup)?;
    }
    if let Err(error) = fs::rename(replacement, destination) {
        if has_backup && fs::rename(&backup, destination).is_err() {
            let saved = stage.keep();
            bail!(
                "Could not restore the original files. The backup is in {}",
                saved.display()
            );
        }
        return Err(error.into());
    }
    Ok(())
}

fn next_available_import_destination(destination: &Path) -> Result<PathBuf> {
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow!("import destination must have a parent directory"))?;
    let stem = destination
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| anyhow!("import destination must have a file name"))?;
    let extension = destination
        .extension()
        .and_then(|extension| extension.to_str());

    for index in 1..=1000 {
        let suffix = if index == 1 {
            "-imported".to_owned()
        } else {
            format!("-imported-{index}")
        };
        let file_name = match extension {
            Some(extension) => format!("{stem}{suffix}.{extension}"),
            None => format!("{stem}{suffix}"),
        };
        let candidate = parent.join(file_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }

    Err(anyhow!(
        "could not find an available renamed import destination for {}",
        display_path(destination)
    ))
}

fn path_starts_with(path: &Path, root: &Path) -> bool {
    path.components()
        .zip(root.components())
        .all(|(left, right)| left == right)
        && path.components().count() >= root.components().count()
}

fn ensure_safe_path_segment(value: &str, label: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty()
            && value == value.trim()
            && !value.contains('/')
            && !value.contains('\\')
            && !value.contains(':')
            && value != "."
            && value != "..",
        "{label} must be a safe path segment"
    );
    Ok(())
}

fn ensure_safe_relative_path(value: &str, label: &str) -> Result<()> {
    ensure!(
        value.split('/').all(|part| {
            !part.is_empty()
                && part == part.trim()
                && part != "."
                && part != ".."
                && !part.contains('\\')
                && !part.contains(':')
        }),
        "{label} must be a safe relative path"
    );
    Ok(())
}

fn import_plan_item_label(kind: &ImportPlanItemKind) -> &'static str {
    match kind {
        ImportPlanItemKind::Saves => "saves",
        ImportPlanItemKind::Options => "options",
        ImportPlanItemKind::ResourcePacks => "resource packs",
        ImportPlanItemKind::ShaderPacks => "shader packs",
        ImportPlanItemKind::Screenshots => "screenshots",
        ImportPlanItemKind::Config => "config",
        ImportPlanItemKind::Mods => "mods",
    }
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn looks_like_minecraft_version(version: &str) -> bool {
    let version = version.trim();
    if looks_like_minecraft_snapshot_version(version) {
        return true;
    }
    let (base, suffix) = version
        .split_once('-')
        .map(|(base, suffix)| (base, Some(suffix)))
        .unwrap_or((version, None));
    let mut parts = base.split('.');
    let Some(major) = parts.next() else {
        return false;
    };
    let year_based = major.len() == 2
        && major.bytes().all(|ch| ch.is_ascii_digit())
        && major.parse::<u32>().is_ok_and(|year| year >= 26);
    if major != "1" && !year_based {
        return false;
    }
    let decimal = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|ch| ch.is_ascii_digit())
            && part.parse::<u32>().is_ok()
    };
    if !parts.next().is_some_and(decimal) {
        return false;
    }
    if let Some(patch) = parts.next() {
        if !decimal(patch) {
            return false;
        }
    }
    if parts.next().is_some() {
        return false;
    }
    match suffix {
        None => true,
        Some(suffix) => {
            let number = if year_based {
                suffix
                    .strip_prefix("pre-")
                    .or_else(|| suffix.strip_prefix("rc-"))
                    .or_else(|| suffix.strip_prefix("snapshot-"))
            } else {
                suffix
                    .strip_prefix("pre")
                    .or_else(|| suffix.strip_prefix("rc"))
            };
            number.is_some_and(|number| {
                decimal(number) && number.parse::<u32>().is_ok_and(|number| number > 0)
            })
        }
    }
}

fn looks_like_minecraft_snapshot_version(version: &str) -> bool {
    let mut chars = version.chars();
    chars.by_ref().take(2).all(|ch| ch.is_ascii_digit())
        && matches!(chars.next(), Some('w'))
        && chars.by_ref().take(2).all(|ch| ch.is_ascii_digit())
        && matches!(chars.next(), Some(ch) if ch.is_ascii_lowercase())
        && chars.next().is_none()
}

fn offline_uuid_seed(username: &str) -> String {
    let seed = format!("OfflinePlayer:{}", username.trim());
    let mut digest: [u8; 16] = Md5::digest(seed.as_bytes()).into();
    digest[6] = (digest[6] & 0x0f) | 0x30;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    Uuid::from_bytes(digest).simple().to_string()
}

fn profile_id_from_name(name: &str) -> String {
    let slug = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");

    if slug.is_empty() {
        "profile".to_owned()
    } else {
        slug
    }
}

fn receipt(
    action: LauncherAction,
    subject_id: Option<String>,
    message: impl Into<String>,
) -> ActionReceipt {
    ActionReceipt {
        id: Uuid::new_v4(),
        action,
        subject_id,
        status: ActionStatus::Queued,
        message: message.into(),
    }
}

fn operation_event(
    operation_id: Uuid,
    kind: LauncherEventKind,
    message: impl Into<String>,
    progress_percent: Option<u8>,
) -> LauncherEvent {
    LauncherEvent {
        id: Uuid::new_v4(),
        operation_id,
        operation: None,
        subject_id: None,
        kind,
        message: message.into(),
        progress_percent,
        occurred_at_unix_seconds: current_unix_seconds(),
    }
}

fn demo_packs() -> Vec<PackSummary> {
    bundled_pack_summaries()
}

fn pack_summaries_from_catalog(catalog: Vec<ModpackCatalogEntry>) -> Vec<PackSummary> {
    catalog
        .into_iter()
        .map(pack_summary_from_catalog_entry)
        .collect()
}

async fn pack_summaries_from_catalog_with_packwiz_versions(
    catalog: Vec<ModpackCatalogEntry>,
) -> Vec<PackSummary> {
    let mut summaries = Vec::with_capacity(catalog.len());
    for entry in catalog {
        let mut summary = pack_summary_from_catalog_entry(entry.clone());
        if let Ok(info) = fetch_packwiz_pack_info(&entry.pack_url).await {
            if !info.pack_version.trim().is_empty() {
                summary.version = info.pack_version;
            }
        }
        summaries.push(summary);
    }
    summaries
}

fn pack_summaries_with_profile_status(
    packs: Vec<PackSummary>,
    profiles: &[ProfileSummary],
) -> Vec<PackSummary> {
    packs
        .into_iter()
        .map(|mut pack| {
            pack.status = profiles
                .iter()
                .find(|profile| profile.id == pack.id)
                .map(|profile| {
                    if profile.installed_pack_version.as_deref() == Some(pack.version.as_str()) {
                        PackStatus::Installed
                    } else if profile.installed_pack_version.is_some() {
                        PackStatus::UpdateAvailable
                    } else {
                        PackStatus::Installed
                    }
                })
                .unwrap_or(PackStatus::NotInstalled);
            pack
        })
        .collect()
}

fn trimmed_optional(value: Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn modpack_catalog_entry(pack_id: &str) -> Result<ModpackCatalogEntry> {
    bundled_modpack_catalog()
        .into_iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))
}

fn pack_profile_from_catalog_entry_and_pack_info(
    entry: &ModpackCatalogEntry,
    info: &PackwizPackInfo,
) -> Result<ProfileSummary> {
    ensure!(!entry.id.trim().is_empty(), "catalog pack id is required");
    ensure!(
        looks_like_minecraft_version(&info.minecraft_version),
        "pack.toml declares unsupported Minecraft version '{}'",
        info.minecraft_version
    );

    let name = entry
        .display_name
        .as_deref()
        .or(info.name.as_deref())
        .unwrap_or(entry.instance_name.as_str())
        .trim()
        .to_owned();
    let memory_mb = entry
        .recommended_ram
        .unwrap_or(default_settings().max_memory_mb);

    let profile = ProfileSummary {
        id: entry.id.trim().to_owned(),
        name,
        loader: info.loader.clone(),
        game_version: info.minecraft_version.clone(),
        installed_pack_version: Some(info.pack_version.clone()),
        last_played: None,
        memory_mb,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    validate_profiles(std::slice::from_ref(&profile))?;
    Ok(profile)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct PackwizPackToml {
    name: Option<String>,
    author: Option<String>,
    version: String,
    #[serde(rename = "pack-format")]
    pack_format: Option<String>,
    index: Option<PackwizIndexToml>,
    versions: PackwizVersionsToml,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct PackwizIndexToml {
    file: String,
    #[serde(rename = "hash-format")]
    hash_format: String,
    hash: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizIndexFileToml {
    hash_format: String,
    #[serde(default)]
    files: Vec<PackwizIndexFileEntryToml>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizIndexFileEntryToml {
    file: String,
    hash: String,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    metafile: bool,
    #[serde(default)]
    preserve: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizMetafileToml {
    #[serde(default)]
    name: Option<String>,
    filename: String,
    #[serde(default)]
    side: Option<String>,
    #[serde(default)]
    download: Option<PackwizMetafileDownloadToml>,
    #[serde(default)]
    update: Option<PackwizMetafileUpdateToml>,
    #[serde(default)]
    option: Option<PackwizMetafileOptionToml>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizMetafileDownloadToml {
    #[serde(default)]
    url: Option<String>,
    hash_format: String,
    hash: String,
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizMetafileUpdateToml {
    #[serde(default)]
    curseforge: Option<PackwizMetafileCurseForgeUpdateToml>,
    #[serde(default)]
    modrinth: Option<PackwizMetafileModrinthUpdateToml>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizMetafileCurseForgeUpdateToml {
    project_id: u64,
    file_id: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizMetafileModrinthUpdateToml {
    #[serde(default)]
    mod_id: Option<String>,
    version: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct ModrinthSearchResponse {
    #[serde(default)]
    hits: Vec<ModrinthSearchHit>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct ModrinthSearchHit {
    project_id: String,
    #[serde(default)]
    project_type: Option<String>,
    slug: String,
    title: String,
    description: String,
    author: String,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default)]
    follows: Option<u64>,
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    latest_version: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct CurseForgeSearchResponse {
    #[serde(default)]
    data: Vec<CurseForgeModResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct CurseForgeModEnvelope {
    data: CurseForgeModResponse,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CurseForgeModResponse {
    id: u64,
    name: String,
    slug: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    authors: Vec<CurseForgeAuthorResponse>,
    #[serde(default)]
    logo: Option<CurseForgeLogoResponse>,
    #[serde(default)]
    download_count: Option<u64>,
    #[serde(default)]
    latest_files: Vec<CurseForgeFileResponse>,
    #[serde(default)]
    latest_files_indexes: Vec<CurseForgeLatestFileIndex>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct CurseForgeAuthorResponse {
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CurseForgeLogoResponse {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    thumbnail_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct CurseForgeFileEnvelope {
    data: CurseForgeFileResponse,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct CurseForgeFilesEnvelope {
    #[serde(default)]
    data: Vec<CurseForgeFileResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CurseForgeFileResponse {
    id: u64,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    file_length: Option<u64>,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    hashes: Vec<CurseForgeFileHashResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct CurseForgeFileHashResponse {
    value: String,
    #[serde(default)]
    algo: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CurseForgeLatestFileIndex {
    #[serde(default)]
    game_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CurseForgeKeylessDiscoverPack {
    slug: &'static str,
    title: &'static str,
    description: &'static str,
    author: &'static str,
    game_versions: &'static [&'static str],
    loaders: &'static [&'static str],
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct AtlauncherPacksResponse {
    #[serde(default)]
    data: Vec<AtlauncherPackResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AtlauncherPackResponse {
    name: String,
    safe_name: String,
    #[serde(default, rename = "type")]
    pack_type: Option<String>,
    #[serde(default)]
    versions: Vec<AtlauncherPackVersionResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct AtlauncherPackVersionResponse {
    version: String,
    #[serde(default)]
    minecraft: Option<String>,
    #[serde(default)]
    published: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct AtlauncherConfigManifest {
    version: String,
    minecraft: String,
    #[serde(default)]
    loader: Option<AtlauncherLoaderConfig>,
    #[serde(default)]
    mods: Vec<AtlauncherModFileConfig>,
    #[serde(default)]
    configs: Option<AtlauncherConfigsConfig>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct AtlauncherLoaderConfig {
    #[serde(default, rename = "type")]
    loader_type: String,
    #[serde(default)]
    metadata: Option<AtlauncherLoaderMetadata>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AtlauncherLoaderMetadata {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    raw_version: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct AtlauncherModFileConfig {
    name: String,
    #[serde(default, rename = "type")]
    mod_type: Option<String>,
    #[serde(default)]
    download: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    md5: Option<String>,
    #[serde(default)]
    filesize: Option<u64>,
    #[serde(default, rename = "extractTo")]
    extract_to: Option<String>,
    #[serde(default, rename = "extractFolder")]
    extract_folder: Option<String>,
    #[serde(default = "default_true")]
    client: bool,
    #[serde(default)]
    optional: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct AtlauncherConfigsConfig {
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    filesize: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbModpackIndexResponse {
    #[serde(default)]
    packs: Vec<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbModpackResponse {
    id: u64,
    name: String,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default)]
    installs: Option<u64>,
    #[serde(default)]
    plays: Option<u64>,
    #[serde(default)]
    authors: Vec<FtbAuthorResponse>,
    #[serde(default)]
    versions: Vec<FtbVersionResponse>,
    #[serde(default)]
    art: Vec<FtbArtResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbAuthorResponse {
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbVersionResponse {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    updated: Option<u64>,
    #[serde(default)]
    specs: Option<FtbSpecsResponse>,
    #[serde(default)]
    targets: Vec<FtbTargetResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbVersionManifestResponse {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    specs: Option<FtbSpecsResponse>,
    #[serde(default)]
    targets: Vec<FtbTargetResponse>,
    #[serde(default)]
    files: Vec<FtbVersionFileResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbSpecsResponse {
    #[serde(default)]
    minimum: Option<u32>,
    #[serde(default)]
    recommended: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbTargetResponse {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default, rename = "type")]
    target_type: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbArtResponse {
    #[serde(default)]
    url: Option<String>,
    #[serde(default, rename = "type")]
    art_type: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct FtbVersionFileResponse {
    #[serde(default)]
    id: Option<u64>,
    name: String,
    #[serde(default)]
    path: Option<String>,
    url: String,
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    optional: bool,
    #[serde(default, rename = "serveronly")]
    server_only: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct ModrinthProjectVersionResponse {
    id: String,
    name: String,
    #[serde(default)]
    files: Vec<ModrinthVersionFile>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct ModrinthVersionResponse {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    files: Vec<ModrinthVersionFile>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct ModrinthVersionFile {
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    size: Option<u64>,
    hashes: ModrinthVersionFileHashes,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
struct ModrinthVersionFileHashes {
    #[serde(default)]
    sha1: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizMetafileOptionToml {
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    default: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
struct PackwizVersionsToml {
    minecraft: String,
    forge: Option<String>,
    fabric: Option<String>,
    quilt: Option<String>,
    neoforge: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackwizPackInfo {
    pub name: Option<String>,
    pub author: Option<String>,
    pub pack_version: String,
    pub pack_format: Option<String>,
    pub minecraft_version: String,
    pub loader: ModLoader,
    pub loader_version: Option<String>,
    pub index_file: Option<String>,
    pub index_hash_format: Option<String>,
    pub index_hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PackwizIndexInfo {
    hash_format: String,
    files: Vec<PackwizIndexEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PackwizIndexEntry {
    file: String,
    hash: String,
    alias: Option<String>,
    metafile: bool,
    preserve: bool,
}

fn parse_packwiz_pack_toml(toml_text: &str) -> Result<PackwizPackInfo> {
    let config = toml::from_str::<PackwizPackToml>(toml_text)?;
    ensure!(
        !config.version.trim().is_empty(),
        "pack.toml version is required"
    );
    ensure!(
        !config.versions.minecraft.trim().is_empty(),
        "pack.toml versions.minecraft is required"
    );

    let loader_versions = [
        (ModLoader::Forge, config.versions.forge),
        (ModLoader::Fabric, config.versions.fabric),
        (ModLoader::Quilt, config.versions.quilt),
        (ModLoader::Neoforge, config.versions.neoforge),
    ];
    let selected_loaders = loader_versions
        .into_iter()
        .filter_map(|(loader, version)| {
            version
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| (loader, value.to_owned()))
        })
        .collect::<Vec<_>>();
    ensure!(
        selected_loaders.len() <= 1,
        "pack.toml declares multiple supported modloaders"
    );
    let (loader, loader_version) = selected_loaders
        .into_iter()
        .next()
        .map(|(loader, version)| (loader, Some(version)))
        .unwrap_or((ModLoader::Vanilla, None));

    let index = config.index;
    if let Some(index) = index.as_ref() {
        let index_file = index.file.trim();
        ensure!(!index_file.is_empty(), "pack.toml index file is required");
        ensure_safe_relative_path(index_file, "pack.toml index file")?;
        packwiz_download_hashes(&index.hash_format, &index.hash)?;
    }
    Ok(PackwizPackInfo {
        name: trimmed_optional(config.name),
        author: trimmed_optional(config.author),
        pack_version: config.version.trim().to_owned(),
        pack_format: trimmed_optional(config.pack_format),
        minecraft_version: config.versions.minecraft.trim().to_owned(),
        loader,
        loader_version,
        index_file: index
            .as_ref()
            .and_then(|value| trimmed_optional(Some(value.file.clone()))),
        index_hash_format: index
            .as_ref()
            .and_then(|value| trimmed_optional(Some(value.hash_format.clone()))),
        index_hash: index.and_then(|value| trimmed_optional(Some(value.hash))),
    })
}

pub async fn fetch_packwiz_pack_info(pack_url: &str) -> Result<PackwizPackInfo> {
    validate_http_download_url(pack_url)?;
    let response = metadata_http_client()
        .get(pack_url.trim())
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(status == 200, "pack.toml request failed with HTTP {status}");
    parse_packwiz_pack_toml(&body)
}

fn parse_packwiz_index_toml(toml_text: &str) -> Result<PackwizIndexInfo> {
    let index = toml::from_str::<PackwizIndexFileToml>(toml_text)?;
    let hash_format = index.hash_format.trim().to_ascii_lowercase();
    ensure!(
        matches!(
            hash_format.as_str(),
            "md5" | "murmur2" | "sha1" | "sha256" | "sha512"
        ),
        "unsupported packwiz index hash-format '{hash_format}'"
    );

    let mut files = Vec::with_capacity(index.files.len());
    for raw in index.files {
        let file = raw.file.trim().to_owned();
        let hash = raw.hash.trim().to_ascii_lowercase();
        ensure_safe_relative_path(&file, "packwiz index file path")?;
        packwiz_download_hashes(&hash_format, &hash)?;
        let alias = trimmed_optional(raw.alias);
        if let Some(alias) = alias.as_deref() {
            ensure_safe_relative_path(alias, "packwiz index file alias")?;
        }
        files.push(PackwizIndexEntry {
            file,
            hash,
            alias,
            metafile: raw.metafile,
            preserve: raw.preserve,
        });
    }

    Ok(PackwizIndexInfo { hash_format, files })
}

#[derive(Default)]
struct PackwizHashes {
    sha1: Option<String>,
    sha256: Option<String>,
    sha512: Option<String>,
    md5: Option<String>,
    murmur2: Option<String>,
}

fn packwiz_download_hashes(hash_format: &str, hash: &str) -> Result<PackwizHashes> {
    let hash_format = hash_format.trim().to_ascii_lowercase();
    let hash = hash.trim().to_ascii_lowercase();
    let mut hashes = PackwizHashes::default();
    let (field, expected_len) = match hash_format.as_str() {
        "md5" => (&mut hashes.md5, 32),
        "sha1" => (&mut hashes.sha1, 40),
        "sha256" => (&mut hashes.sha256, 64),
        "sha512" => (&mut hashes.sha512, 128),
        "murmur2" => {
            ensure!(!hash.is_empty(), "packwiz murmur2 hash is required");
            hash.parse::<u32>().map_err(|error| {
                anyhow!("packwiz murmur2 hash must be an unsigned 32-bit decimal value: {error}")
            })?;
            hashes.murmur2 = Some(hash);
            return Ok(hashes);
        }
        _ => bail!("unsupported packwiz hash-format '{hash_format}'"),
    };
    ensure!(
        hash.len() == expected_len && hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "packwiz {hash_format} hash must be a {expected_len}-character hex value"
    );
    *field = Some(hash);
    Ok(hashes)
}

fn parse_packwiz_metafile_toml(toml_text: &str) -> Result<PackwizMetafileToml> {
    let mut metafile = toml::from_str::<PackwizMetafileToml>(toml_text)?;
    metafile.name = trimmed_optional(metafile.name);
    metafile.filename = metafile.filename.trim().to_owned();
    ensure!(
        !metafile.filename.is_empty(),
        "packwiz metafile filename is required"
    );
    ensure_safe_relative_path(&metafile.filename, "packwiz metafile filename")?;

    metafile.side = trimmed_optional(metafile.side).map(|side| side.to_ascii_lowercase());
    if let Some(side) = metafile.side.as_deref() {
        ensure!(
            matches!(side, "client" | "server" | "both"),
            "unsupported packwiz metafile side '{side}'"
        );
    }

    if let Some(download) = metafile.download.as_mut() {
        download.url = trimmed_optional(download.url.take());
        if let Some(url) = download.url.as_deref() {
            validate_http_download_url(url)?;
        }
        download.mode =
            trimmed_optional(download.mode.take()).map(|mode| mode.to_ascii_lowercase());
        if let Some(mode) = download.mode.as_deref() {
            ensure!(
                matches!(mode, "metadata:curseforge" | "metadata:modrinth"),
                "unsupported packwiz metafile download mode '{mode}'"
            );
        }
        download.hash_format = download.hash_format.trim().to_ascii_lowercase();
        download.hash = download.hash.trim().to_ascii_lowercase();
        packwiz_download_hashes(&download.hash_format, &download.hash)
            .context("invalid packwiz metafile download")?;
    }
    if let Some(curseforge) = metafile
        .update
        .as_ref()
        .and_then(|update| update.curseforge.as_ref())
    {
        ensure!(
            curseforge.project_id > 0,
            "CurseForge project id is required"
        );
        ensure!(curseforge.file_id > 0, "CurseForge file id is required");
        ensure!(
            metafile.download.is_some(),
            "CurseForge packwiz metafile requires [download] hash metadata"
        );
    }
    if let Some(modrinth) = metafile
        .update
        .as_mut()
        .and_then(|update| update.modrinth.as_mut())
    {
        modrinth.mod_id = trimmed_optional(modrinth.mod_id.take());
        if let Some(mod_id) = modrinth.mod_id.as_deref() {
            ensure_modrinth_identifier(mod_id, "Modrinth project id")?;
        }
        modrinth.version = modrinth.version.trim().to_owned();
        ensure_modrinth_identifier(&modrinth.version, "Modrinth version id")?;
    }
    ensure!(
        metafile.download.is_some()
            || metafile
                .update
                .as_ref()
                .and_then(|update| update.curseforge.as_ref())
                .is_some()
            || metafile
                .update
                .as_ref()
                .and_then(|update| update.modrinth.as_ref())
                .is_some(),
        "packwiz metafile requires either [download], [update.curseforge], or [update.modrinth]"
    );
    Ok(metafile)
}

fn ensure_modrinth_identifier(value: &str, label: &str) -> Result<()> {
    ensure!(!value.trim().is_empty(), "{label} is required");
    ensure!(
        value
            .trim()
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-')),
        "{label} contains unsupported characters"
    );
    Ok(())
}

fn resolve_packwiz_relative_url(pack_url: &str, relative_path: &str) -> Result<String> {
    validate_http_download_url(pack_url)?;
    ensure_safe_relative_path(relative_path, "packwiz relative URL path")?;
    let base = reqwest::Url::parse(pack_url.trim())?;
    let resolved = base.join(relative_path)?;
    Ok(resolved.to_string())
}

async fn fetch_packwiz_index(
    pack_url: &str,
    pack_info: &PackwizPackInfo,
) -> Result<PackwizIndexInfo> {
    let index_file = pack_info
        .index_file
        .as_deref()
        .ok_or_else(|| anyhow!("pack.toml does not declare an index file"))?;
    let index_url = resolve_packwiz_relative_url(pack_url, index_file)?;
    let response = metadata_http_client()
        .get(&index_url)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.bytes().await?;
    ensure!(
        status == 200,
        "packwiz index request failed with HTTP {status}"
    );
    if let (Some(hash_format), Some(hash)) = (
        pack_info.index_hash_format.as_deref(),
        pack_info.index_hash.as_deref(),
    ) {
        let hashes = packwiz_download_hashes(hash_format, hash)?;
        let index_item = DownloadItem {
            id: "packwiz-index".to_owned(),
            kind: DownloadKind::PackFile,
            url: index_url,
            sha1: hashes.sha1,
            sha256: hashes.sha256,
            sha512: hashes.sha512,
            md5: hashes.md5,
            murmur2: hashes.murmur2,
            size: None,
            destination: "index.toml".to_owned(),
        };
        validate_download_bytes(&index_item, &body)?;
    }
    let body = std::str::from_utf8(&body)
        .map_err(|error| anyhow!("packwiz index response is not valid UTF-8: {error}"))?;
    parse_packwiz_index_toml(body)
}

pub async fn fetch_remote_modpack_catalog() -> Result<Vec<ModpackCatalogEntry>> {
    let response = metadata_http_client()
        .get(REMOTE_MODPACK_CATALOG_URL)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    ensure!(
        status == 200,
        "modpack catalog request failed with HTTP {status}"
    );
    Ok(parse_modpack_catalog_json(&body)?)
}

pub async fn fetch_modpack_catalog_with_fallback() -> Vec<ModpackCatalogEntry> {
    match fetch_remote_modpack_catalog().await {
        Ok(catalog) if !catalog.is_empty() => catalog,
        _ => bundled_modpack_catalog(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CuratedPackFile {
    id: String,
    url: String,
    sha1: Option<String>,
    sha256: Option<String>,
    sha512: Option<String>,
    md5: Option<String>,
    murmur2: Option<String>,
    size: Option<u64>,
    target_path: String,
    preserve: bool,
}

fn curated_pack_files_for_entry(entry: &ModpackCatalogEntry) -> Result<Vec<CuratedPackFile>> {
    Ok(vec![CuratedPackFile {
        id: format!("{}-packwiz-manifest", entry.id),
        url: entry.pack_url.clone(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        target_path: "pack.toml".to_owned(),
        preserve: false,
    }])
}

fn pack_file_download_item(profile_root: &Path, file: CuratedPackFile) -> Result<DownloadItem> {
    ensure!(!file.id.trim().is_empty(), "pack file id is required");
    validate_http_download_url(&file.url)?;
    ensure_safe_relative_path(&file.target_path, "pack file target path")?;
    let destination = profile_root.join(&file.target_path);
    ensure!(
        path_starts_with(&destination, profile_root),
        "pack file destination is outside the profile directory"
    );

    Ok(DownloadItem {
        id: file.id,
        kind: if file.preserve {
            DownloadKind::PreservedPackFile
        } else {
            DownloadKind::PackFile
        },
        url: file.url,
        sha1: file.sha1,
        sha256: file.sha256,
        sha512: file.sha512,
        md5: file.md5,
        murmur2: file.murmur2,
        size: file.size,
        destination: display_path(&destination),
    })
}

fn build_modloader_download_plan_for_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let loader_version = local_curseforge_loader_version_for_profile(profile, directories)?;
    build_modloader_download_plan_for_profile_and_version(
        profile,
        loader_version.as_deref(),
        directories,
    )
}

fn build_modloader_download_plan_for_profile_and_version(
    profile: &ProfileSummary,
    loader_version_override: Option<&str>,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let imported_loader_version = if loader_version_override.is_none() {
        imports::imported_loader_version(profile, directories)?
    } else {
        None
    };
    let loader_version_override = loader_version_override.or(imported_loader_version.as_deref());
    ensure!(
        profile.loader != ModLoader::Vanilla,
        "vanilla profiles do not require a modloader download plan"
    );
    ensure!(
        looks_like_minecraft_version(&profile.game_version),
        "profile '{}' has an unsupported Minecraft version '{}'",
        profile.id,
        profile.game_version
    );

    let item = match profile.loader {
        ModLoader::Fabric => modloader_metadata_item(
            profile,
            "fabric-loader",
            "https://meta.fabricmc.net/v2/versions/loader",
            loader_version_override,
            directories,
        )?,
        ModLoader::Quilt => modloader_metadata_item(
            profile,
            "quilt-loader",
            "https://meta.quiltmc.org/v3/versions/loader",
            loader_version_override,
            directories,
        )?,
        ModLoader::Forge => {
            let loader_version = modloader_version_or_seed(loader_version_override, || {
                forge_installer_version_for_minecraft(&profile.game_version)
            })?;
            modloader_installer_item(
                profile,
                "forge",
                &loader_version,
                "https://maven.minecraftforge.net/net/minecraftforge/forge",
                ModloaderInstallerCoordinate::MinecraftAndLoaderVersion,
                directories,
            )?
        }
        ModLoader::Neoforge => {
            let loader_version = modloader_version_or_seed(loader_version_override, || {
                neoforge_installer_version_for_minecraft(&profile.game_version)
            })?;
            modloader_installer_item(
                profile,
                "neoforge",
                &loader_version,
                "https://maven.neoforged.net/releases/net/neoforged/neoforge",
                ModloaderInstallerCoordinate::LoaderVersionOnly,
                directories,
            )?
        }
        ModLoader::Vanilla => unreachable!("vanilla rejected above"),
    };

    Ok(DownloadPlan {
        version_id: format!("{}-{}", profile.id, modloader_slug(&profile.loader)),
        items: vec![item],
    })
}

fn modloader_version_or_seed(
    override_version: Option<&str>,
    seed_version: impl FnOnce() -> Result<&'static str>,
) -> Result<String> {
    if let Some(version) = override_version
        .map(str::trim)
        .filter(|version| !version.is_empty())
    {
        ensure_safe_path_segment(version, "modloader version")?;
        return Ok(version.to_owned());
    }
    seed_version().map(str::to_owned)
}

fn modloader_metadata_item(
    profile: &ProfileSummary,
    loader_id: &str,
    base_url: &str,
    loader_version_override: Option<&str>,
    directories: &LauncherDirectories,
) -> Result<DownloadItem> {
    validate_http_download_url(base_url)?;
    ensure_safe_path_segment(loader_id, "modloader id")?;
    ensure_safe_path_segment(&profile.game_version, "modloader Minecraft version")?;
    let url = if let Some(loader_version) = loader_version_override
        .map(str::trim)
        .filter(|version| !version.is_empty())
    {
        ensure_safe_path_segment(loader_version, "modloader version")?;
        format!("{base_url}/{}/{loader_version}", profile.game_version)
    } else {
        format!("{base_url}/{}", profile.game_version)
    };
    validate_http_download_url(&url)?;

    Ok(DownloadItem {
        id: format!("{}-metadata-{}", loader_id, profile.game_version),
        kind: DownloadKind::ModLoaderMetadata,
        url,
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: format!(
            "{}/modloaders/{}/{}/metadata.json",
            directories.cache_dir, loader_id, profile.game_version
        ),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModloaderInstallerCoordinate {
    MinecraftAndLoaderVersion,
    LoaderVersionOnly,
}

fn modloader_installer_item(
    profile: &ProfileSummary,
    loader_id: &str,
    loader_version: &str,
    base_url: &str,
    coordinate: ModloaderInstallerCoordinate,
    directories: &LauncherDirectories,
) -> Result<DownloadItem> {
    validate_http_download_url(base_url)?;
    ensure_safe_path_segment(loader_id, "modloader id")?;
    ensure_safe_path_segment(loader_version, "modloader version")?;
    ensure_safe_path_segment(&profile.game_version, "modloader Minecraft version")?;

    let artifact_version = match coordinate {
        ModloaderInstallerCoordinate::MinecraftAndLoaderVersion => {
            format!("{}-{loader_version}", profile.game_version)
        }
        ModloaderInstallerCoordinate::LoaderVersionOnly => loader_version.to_owned(),
    };
    let url = format!("{base_url}/{artifact_version}/{loader_id}-{artifact_version}-installer.jar");
    validate_http_download_url(&url)?;

    Ok(DownloadItem {
        id: format!("{loader_id}-installer-{artifact_version}"),
        kind: DownloadKind::ModLoaderInstaller,
        url,
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: format!(
            "{}/modloaders/{loader_id}/{artifact_version}/{loader_id}-installer.jar",
            directories.cache_dir
        ),
    })
}

fn forge_installer_version_for_minecraft(minecraft_version: &str) -> Result<&'static str> {
    match minecraft_version {
        "1.20.1" => Ok("47.4.10"),
        _ => Err(anyhow!(
            "Forge installer version for Minecraft '{minecraft_version}' is not in the seed catalog"
        )),
    }
}

fn neoforge_installer_version_for_minecraft(minecraft_version: &str) -> Result<&'static str> {
    match minecraft_version {
        "1.21.1" => Ok("21.1.1"),
        _ => Err(anyhow!(
            "NeoForge installer version for Minecraft '{minecraft_version}' is not in the seed catalog"
        )),
    }
}

fn modloader_slug(loader: &ModLoader) -> &'static str {
    match loader {
        ModLoader::Vanilla => "vanilla",
        ModLoader::Fabric => "fabric",
        ModLoader::Quilt => "quilt",
        ModLoader::Forge => "forge",
        ModLoader::Neoforge => "neoforge",
    }
}

fn demo_profiles() -> Vec<ProfileSummary> {
    vec![ProfileSummary {
        id: "latest-release".to_owned(),
        name: "Latest Release".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }]
}

#[cfg(test)]
mod tests;
