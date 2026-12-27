mod accounts;
mod auth;
mod events;
pub mod imports;
mod java;
mod processes;
mod profiles;
mod storage;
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
use sha2::{Sha256, Sha512};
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
const DOWNLOAD_MAX_ATTEMPTS: usize = 3;
const DOWNLOAD_RETRY_DELAY: Duration = Duration::from_millis(250);
const DOWNLOAD_CONCURRENCY_ENV: &str = "THEBOYS_DOWNLOAD_CONCURRENCY";
const DEFAULT_DOWNLOAD_CONCURRENCY: usize = 8;
const MAX_DOWNLOAD_CONCURRENCY: usize = 32;
const METADATA_HTTP_TIMEOUT: Duration = Duration::from_secs(30);

static DOWNLOAD_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
static METADATA_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn download_http_client() -> &'static reqwest::Client {
    DOWNLOAD_HTTP_CLIENT.get_or_init(reqwest::Client::new)
}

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
        let source_stats = collect_path_stats(&source);
        items.push(ImportPlanItem {
            kind: kind.clone(),
            source: display_path(&source),
            destination: display_path(&destination),
            exists: source.exists(),
            destination_exists: destination.exists(),
            resolution: None,
            file_count: Some(source_stats.file_count),
            total_bytes: Some(source_stats.total_bytes),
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
            path_starts_with(&source, &source_root),
            "import item source is outside the source profile"
        );
        ensure!(
            path_starts_with(&destination, &destination_root),
            "import item destination is outside the target profile"
        );
        let destination_conflicts = item.destination_exists || destination.exists();
        let mut skipped = false;
        if destination_conflicts {
            match item.resolution.as_ref() {
                Some(ImportConflictResolution::Skip) => {
                    skipped = true;
                }
                Some(ImportConflictResolution::Overwrite) => {
                    remove_existing_path(&destination)?;
                }
                Some(ImportConflictResolution::Rename) => {
                    destination = next_available_import_destination(&destination)?;
                    ensure!(
                        path_starts_with(&destination, &destination_root),
                        "renamed import destination is outside the target profile"
                    );
                }
                Some(ImportConflictResolution::Abort) | None => {
                    return Err(anyhow!(
                        "import item destination already exists: {}",
                        item.destination
                    ));
                }
            }
        }
        if source.exists() && !skipped {
            copy_path_recursively(&source, &destination)?;
        }
        let progress = 25 + (((index + 1) * 60) / total) as u8;
        let message = if skipped {
            format!("Skipped existing {}.", import_plan_item_label(&item.kind))
        } else if destination_conflicts
            && matches!(
                item.resolution.as_ref(),
                Some(ImportConflictResolution::Rename)
            )
        {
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

pub fn load_settings() -> Result<LauncherSettings> {
    load_settings_from_path(&settings_path()?)
}

pub fn save_settings(settings: &LauncherSettings) -> Result<LauncherSettings> {
    save_settings_to_path(&settings_path()?, settings)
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
    let bytes = fs::read(&installer_path)?;
    let mut extracted = extract_modloader_installer_metadata(&bytes)?;
    extracted.version.installer_path = Some(installer.destination.clone());
    extract_modloader_installer_data_files_for_profile(
        &bytes,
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

fn extract_modloader_installer_metadata(
    bytes: &[u8],
) -> Result<ExtractedModloaderInstallerMetadata> {
    let reader = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader)?;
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

fn extract_modloader_installer_data_files_for_profile(
    bytes: &[u8],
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

    let reader = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader)?;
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
    let bytes = fs::read(path)?;
    let reader = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader)?;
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

pub async fn download_item(item: &DownloadItem) -> Result<DownloadOutcome> {
    validate_http_download_url(&item.url)?;
    let destination = PathBuf::from(&item.destination);
    if destination.is_file()
        && (is_preserved_download_item(item) || download_item_matches(&destination, item)?)
    {
        return Ok(DownloadOutcome::AlreadyPresent);
    }
    for attempt in 1..=DOWNLOAD_MAX_ATTEMPTS {
        let response = match download_http_client().get(&item.url).send().await {
            Ok(response) => response,
            Err(error) if should_retry_reqwest_error(&error, attempt) => {
                tokio::time::sleep(DOWNLOAD_RETRY_DELAY).await;
                continue;
            }
            Err(error) => {
                return Err(anyhow!(
                    "download '{}' failed after {} attempt(s): {}",
                    item.id,
                    attempt,
                    error
                ));
            }
        };
        let status = response.status();
        if is_retryable_download_status(status) && attempt < DOWNLOAD_MAX_ATTEMPTS {
            tokio::time::sleep(DOWNLOAD_RETRY_DELAY).await;
            continue;
        }
        ensure!(
            status.is_success(),
            "download '{}' failed with HTTP status {} after {} attempt(s)",
            item.id,
            status.as_u16(),
            attempt
        );
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) if should_retry_reqwest_error(&error, attempt) => {
                tokio::time::sleep(DOWNLOAD_RETRY_DELAY).await;
                continue;
            }
            Err(error) => {
                return Err(anyhow!(
                    "download '{}' failed after {} attempt(s): {}",
                    item.id,
                    attempt,
                    error
                ));
            }
        };
        return write_download_item_bytes(item, &bytes);
    }
    unreachable!("download retry loop always returns on final attempt")
}

fn should_retry_reqwest_error(error: &reqwest::Error, attempt: usize) -> bool {
    // Response::bytes reports a truncated transfer as a decode error.
    attempt < DOWNLOAD_MAX_ATTEMPTS
        && (error.is_timeout() || error.is_connect() || error.is_body() || error.is_decode())
}

fn is_retryable_download_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::REQUEST_TIMEOUT
        || status == reqwest::StatusCode::TOO_EARLY
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

pub async fn execute_download_plan(plan: &DownloadPlan) -> Result<OperationPlan> {
    execute_download_plan_with_concurrent_writer_and_events(
        plan,
        |item| async move { download_item(&item).await },
        |_event| Ok(()),
    )
    .await
}

pub async fn execute_download_plan_with_event_callback<F>(
    plan: &DownloadPlan,
    on_event: F,
) -> Result<OperationPlan>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    execute_download_plan_with_concurrent_writer_and_events(
        plan,
        |item| async move { download_item(&item).await },
        on_event,
    )
    .await
}

pub fn execute_download_plan_with_bytes(
    plan: &DownloadPlan,
    bytes_by_id: &HashMap<String, Vec<u8>>,
) -> Result<OperationPlan> {
    execute_download_plan_with_outcomes(plan, |item| {
        let bytes = bytes_by_id
            .get(&item.id)
            .ok_or_else(|| anyhow!("missing fixture bytes for download '{}'", item.id))?;
        write_download_item_bytes(item, bytes)
    })
}

pub fn plan_download_artifacts(plan: &DownloadPlan) -> OperationPlan {
    build_download_operation_plan(plan, &HashMap::new())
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

fn is_preserved_download_item(item: &DownloadItem) -> bool {
    item.kind == DownloadKind::PreservedPackFile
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

#[cfg(test)]
async fn execute_download_plan_with_writer_and_events<F, Fut, E>(
    plan: &DownloadPlan,
    mut writer: F,
    mut on_event: E,
) -> Result<OperationPlan>
where
    F: FnMut(&DownloadItem) -> Fut,
    Fut: std::future::Future<Output = Result<DownloadOutcome>>,
    E: FnMut(LauncherEvent) -> Result<()>,
{
    let operation_id = Uuid::new_v4();
    let total = plan.items.len().max(1);
    let mut events = Vec::new();
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Queued,
            format!("File download queued for {}", plan.version_id),
            Some(0),
        ),
    )?;
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Planning,
            download_plan_summary_message(plan),
            Some(10),
        ),
    )?;

    if plan.items.is_empty() {
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Completed,
                format!("No files to download for {}.", plan.version_id),
                Some(100),
            ),
        )?;

        return Ok(OperationPlan {
            operation_id,
            operation: LauncherOperation::DownloadArtifacts,
            subject_id: plan.version_id.clone(),
            events,
        });
    }

    for (index, item) in plan.items.iter().enumerate() {
        let start_progress = 10 + ((index * 75) / total) as u8;
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Downloading,
                format!("Downloading file: {}", download_item_label(item)),
                Some(start_progress.min(84)),
            ),
        )?;

        let progress = 10 + (((index + 1) * 75) / total) as u8;
        let outcome = match writer(item).await {
            Ok(outcome) => outcome,
            Err(error) => {
                push_download_event(
                    &mut events,
                    &mut on_event,
                    download_operation_event(
                        operation_id,
                        plan,
                        LauncherEventKind::Failed,
                        format!("Failed file: {}", download_item_label(item)),
                        Some(progress.min(85)),
                    ),
                )?;
                return Err(download_artifact_error(item, error));
            }
        };
        let message = match outcome {
            DownloadOutcome::AlreadyPresent => {
                format!("File already present: {}", download_item_label(item))
            }
            DownloadOutcome::Downloaded => {
                format!("Downloaded file: {}", download_item_label(item))
            }
        };
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Downloading,
                message,
                Some(progress.min(85)),
            ),
        )?;
    }

    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Verifying,
            "Verified downloaded files.",
            Some(92),
        ),
    )?;
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Completed,
            format!(
                "File download completed: {}.",
                download_plan_size_label(plan)
            ),
            Some(100),
        ),
    )?;

    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: plan.version_id.clone(),
        events,
    })
}

async fn execute_download_plan_with_concurrent_writer_and_events<F, Fut, E>(
    plan: &DownloadPlan,
    writer: F,
    mut on_event: E,
) -> Result<OperationPlan>
where
    F: Fn(DownloadItem) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<DownloadOutcome>> + Send + 'static,
    E: FnMut(LauncherEvent) -> Result<()>,
{
    let operation_id = Uuid::new_v4();
    let total = plan.items.len().max(1);
    let mut events = Vec::new();
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Queued,
            format!("File download queued for {}", plan.version_id),
            Some(0),
        ),
    )?;
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Planning,
            download_plan_summary_message(plan),
            Some(10),
        ),
    )?;

    if plan.items.is_empty() {
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Completed,
                format!("No files to download for {}.", plan.version_id),
                Some(100),
            ),
        )?;

        return Ok(OperationPlan {
            operation_id,
            operation: LauncherOperation::DownloadArtifacts,
            subject_id: plan.version_id.clone(),
            events,
        });
    }

    let concurrency = if download_plan_has_duplicate_destinations(plan) {
        1
    } else {
        download_concurrency_limit()
    };
    let mut outcomes = HashMap::new();
    let mut join_set = tokio::task::JoinSet::new();
    let mut next_index = 0usize;
    let mut completed = 0usize;
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Downloading,
            format!(
                "Preparing files: 0 of {} ready. Downloads are starting.",
                plan.items.len()
            ),
            Some(10),
        ),
    )?;

    while next_index < plan.items.len() || !join_set.is_empty() {
        while next_index < plan.items.len() && join_set.len() < concurrency {
            let item = plan.items[next_index].clone();
            let writer = writer.clone();
            join_set.spawn(async move {
                let outcome = writer(item.clone()).await;
                (item, outcome)
            });
            next_index += 1;
        }

        let joined = join_set
            .join_next()
            .await
            .ok_or_else(|| anyhow!("download worker set ended unexpectedly"))?;
        let (item, outcome) = joined.map_err(|error| anyhow!("download worker failed: {error}"))?;
        completed += 1;
        let progress = (20 + ((completed * 65) / total) as u8).min(85);
        let category = download_item_category(&item, &plan.version_id);
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                push_download_event(
                    &mut events,
                    &mut on_event,
                    download_operation_event(
                        operation_id,
                        plan,
                        LauncherEventKind::Failed,
                        format!(
                            "Preparing files failed after {} of {} files. Problem area: {}.",
                            completed.saturating_sub(1),
                            plan.items.len(),
                            category
                        ),
                        Some(progress),
                    ),
                )?;
                return Err(download_artifact_error(&item, error));
            }
        };
        let message = match outcome {
            DownloadOutcome::AlreadyPresent => {
                format!(
                    "Preparing files: {} of {} ready. Already had {}.",
                    completed,
                    plan.items.len(),
                    category
                )
            }
            DownloadOutcome::Downloaded => {
                format!(
                    "Preparing files: {} of {} ready. Downloaded {}.",
                    completed,
                    plan.items.len(),
                    category
                )
            }
        };
        outcomes.insert(item.id.clone(), outcome);
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Downloading,
                message,
                Some(progress),
            ),
        )?;
    }

    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Verifying,
            "Verified downloaded files.",
            Some(92),
        ),
    )?;
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Completed,
            format!(
                "File download completed: {}.",
                download_plan_size_label(plan)
            ),
            Some(100),
        ),
    )?;

    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: plan.version_id.clone(),
        events,
    })
}

fn download_artifact_error(item: &DownloadItem, error: anyhow::Error) -> anyhow::Error {
    anyhow!("failed to download file '{}': {error:#}", item.id)
}

fn download_concurrency_limit() -> usize {
    env::var(DOWNLOAD_CONCURRENCY_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .map(|value| value.min(MAX_DOWNLOAD_CONCURRENCY))
        .unwrap_or(DEFAULT_DOWNLOAD_CONCURRENCY)
}

fn download_plan_has_duplicate_destinations(plan: &DownloadPlan) -> bool {
    let mut destinations = BTreeSet::new();
    plan.items
        .iter()
        .any(|item| !destinations.insert(item.destination.clone()))
}

fn execute_download_plan_with_outcomes<F>(
    plan: &DownloadPlan,
    mut writer: F,
) -> Result<OperationPlan>
where
    F: FnMut(&DownloadItem) -> Result<DownloadOutcome>,
{
    let mut outcomes = HashMap::new();
    for item in &plan.items {
        outcomes.insert(item.id.clone(), writer(item)?);
    }
    Ok(build_download_operation_plan(plan, &outcomes))
}

fn build_download_operation_plan(
    plan: &DownloadPlan,
    outcomes: &HashMap<String, DownloadOutcome>,
) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let total = plan.items.len().max(1);
    let mut events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("File download queued for {}", plan.version_id),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            download_plan_summary_message(plan),
            Some(10),
        ),
    ];

    if plan.items.is_empty() {
        events.push(operation_event(
            operation_id,
            LauncherEventKind::Completed,
            format!("No files to download for {}.", plan.version_id),
            Some(100),
        ));

        return OperationPlan {
            operation_id,
            operation: LauncherOperation::DownloadArtifacts,
            subject_id: plan.version_id.clone(),
            events,
        };
    }

    for (index, item) in plan.items.iter().enumerate() {
        let progress = 10 + (((index + 1) * 75) / total) as u8;
        let message = match outcomes.get(&item.id) {
            Some(DownloadOutcome::AlreadyPresent) => {
                format!("File already present: {}", download_item_label(item))
            }
            Some(DownloadOutcome::Downloaded) => {
                format!("Downloaded file: {}", download_item_label(item))
            }
            None => format!("Artifact pending: {}", download_item_label(item)),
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
        "Verified downloaded files.",
        Some(92),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        format!(
            "File download completed: {}.",
            download_plan_size_label(plan)
        ),
        Some(100),
    ));

    OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: plan.version_id.clone(),
        events,
    }
}

fn push_download_event<F>(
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

fn download_operation_event(
    operation_id: Uuid,
    plan: &DownloadPlan,
    kind: LauncherEventKind,
    message: impl Into<String>,
    progress_percent: Option<u8>,
) -> LauncherEvent {
    let mut event = operation_event(operation_id, kind, message, progress_percent);
    event.operation = Some(LauncherOperation::DownloadArtifacts);
    event.subject_id = Some(plan.version_id.clone());
    event
}

fn download_plan_summary_message(plan: &DownloadPlan) -> String {
    if plan.items.is_empty() {
        return format!("Resolved no files for {}.", plan.version_id);
    }
    format!(
        "Resolved {} file(s), {}.",
        plan.items.len(),
        download_plan_size_label(plan)
    )
}

fn download_plan_size_label(plan: &DownloadPlan) -> String {
    let known_size = plan.items.iter().filter_map(|item| item.size).sum::<u64>();
    let unknown_count = plan.items.iter().filter(|item| item.size.is_none()).count();
    match (known_size, unknown_count) {
        (0, 0) => "0 B".to_owned(),
        (_, 0) => format_download_size(known_size),
        (0, 1) => "1 file with unknown size".to_owned(),
        (0, count) => format!("{count} files with unknown sizes"),
        (_, 1) => format!(
            "{} known plus 1 unknown-size file",
            format_download_size(known_size)
        ),
        (_, count) => format!(
            "{} known plus {count} unknown-size files",
            format_download_size(known_size)
        ),
    }
}

fn download_item_label(item: &DownloadItem) -> String {
    match item.size {
        Some(size) => format!(
            "{} ({}, {})",
            item.id,
            download_kind_label(&item.kind),
            format_download_size(size)
        ),
        None => format!("{} ({})", item.id, download_kind_label(&item.kind)),
    }
}

fn download_item_category(item: &DownloadItem, subject_id: &str) -> &'static str {
    let subject = subject_id.to_ascii_lowercase();
    let category = match item.kind {
        DownloadKind::VersionJson => "Minecraft version metadata",
        DownloadKind::ClientJar => "Minecraft client",
        DownloadKind::AssetIndex | DownloadKind::AssetObject => "Minecraft assets",
        DownloadKind::Library => "Minecraft libraries",
        DownloadKind::NativeLibrary => "Minecraft native files",
        DownloadKind::PackFile | DownloadKind::PreservedPackFile => "pack files",
        DownloadKind::ModLoaderMetadata | DownloadKind::ModLoaderInstaller => "mod loader files",
        DownloadKind::JavaRuntimeArchive => "Java files",
    };
    if matches!(category, "pack files" | "Minecraft libraries")
        && (subject.contains("modloader")
            || subject.contains("forge")
            || subject.contains("neoforge")
            || subject.contains("fabric")
            || subject.contains("quilt"))
    {
        "mod loader files"
    } else {
        category
    }
}

fn download_kind_label(kind: &DownloadKind) -> &'static str {
    match kind {
        DownloadKind::VersionJson => "version metadata",
        DownloadKind::ClientJar => "client jar",
        DownloadKind::AssetIndex => "asset index",
        DownloadKind::AssetObject => "asset object",
        DownloadKind::Library => "library",
        DownloadKind::NativeLibrary => "native library",
        DownloadKind::PackFile => "pack file",
        DownloadKind::PreservedPackFile => "preserved pack file",
        DownloadKind::ModLoaderMetadata => "modloader metadata",
        DownloadKind::ModLoaderInstaller => "modloader installer",
        DownloadKind::JavaRuntimeArchive => "Java runtime archive",
    }
}

fn format_download_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else if bytes < GB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    }
}

pub fn write_download_item_bytes(item: &DownloadItem, bytes: &[u8]) -> Result<DownloadOutcome> {
    let destination = PathBuf::from(&item.destination);

    if destination.is_file()
        && (is_preserved_download_item(item) || download_item_matches(&destination, item)?)
    {
        return Ok(DownloadOutcome::AlreadyPresent);
    }

    validate_download_bytes(item, bytes)?;

    write_file_atomic(&destination, bytes)
        .with_context(|| format!("failed to save download to {}", display_path(&destination)))?;
    Ok(DownloadOutcome::Downloaded)
}

pub fn download_item_matches(path: &Path, item: &DownloadItem) -> Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }

    let bytes = fs::read(path)?;
    if validate_download_bytes(item, &bytes).is_err() {
        return Ok(false);
    }
    // Stock Java downloads have no manifest digest. On retry, read through
    // the archive checksums so a truncated cache cannot block every install.
    // Fresh downloads are already decompressed by the installer.
    if item.kind == DownloadKind::JavaRuntimeArchive {
        return Ok(check_cached_java_archive(path, &bytes).is_ok());
    }
    Ok(true)
}

fn check_cached_java_archive(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut sink = std::io::sink();
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
        ensure!(!archive.is_empty(), "Empty Java archive");
        for i in 0..archive.len() {
            std::io::copy(&mut archive.by_index(i)?, &mut sink)?;
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
        let mut entries = archive.entries()?;
        ensure!(entries.next().transpose()?.is_some(), "Empty Java archive");
        for entry in entries {
            entry?;
        }
        // Tar can end before the gzip footer. Check that footer too.
        std::io::copy(&mut archive.into_inner(), &mut sink)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadOutcome {
    Downloaded,
    AlreadyPresent,
}

fn validate_download_bytes(item: &DownloadItem, bytes: &[u8]) -> Result<()> {
    if let Some(expected_size) = item.size {
        ensure!(
            bytes.len() as u64 == expected_size,
            "download '{}' size mismatch",
            item.id
        );
    }
    if let Some(expected_sha1) = item.sha1.as_deref() {
        ensure!(
            sha1_hex(bytes) == expected_sha1,
            "download '{}' sha1 mismatch",
            item.id
        );
    }
    if let Some(expected_sha256) = item.sha256.as_deref() {
        ensure!(
            sha256_hex(bytes) == expected_sha256,
            "download '{}' sha256 mismatch",
            item.id
        );
    }
    if let Some(expected_sha512) = item.sha512.as_deref() {
        ensure!(
            sha512_hex(bytes) == expected_sha512,
            "download '{}' sha512 mismatch",
            item.id
        );
    }
    if let Some(expected_md5) = item.md5.as_deref() {
        ensure!(
            md5_hex(bytes) == expected_md5,
            "download '{}' md5 mismatch",
            item.id
        );
    }
    if let Some(expected_murmur2) = item.murmur2.as_deref() {
        ensure!(
            murmur2_fingerprint(bytes).to_string() == expected_murmur2,
            "download '{}' murmur2 mismatch",
            item.id
        );
    }
    // Forge and NeoForge installer URLs have no expected size or digest.
    // Check the same metadata that launch preparation needs before caching.
    if item.kind == DownloadKind::ModLoaderInstaller {
        extract_modloader_installer_metadata(bytes)
            .with_context(|| format!("Invalid installer for '{}'", item.id))?;
    }
    Ok(())
}

fn sha1_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha1::digest(bytes))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sha512_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha512::digest(bytes))
}

fn md5_hex(bytes: &[u8]) -> String {
    format!("{:x}", Md5::digest(bytes))
}

fn murmur2_fingerprint(bytes: &[u8]) -> u32 {
    let filtered = bytes
        .iter()
        .copied()
        .filter(|byte| !matches!(byte, b'\t' | b'\n' | b'\r' | b' '))
        .collect::<Vec<_>>();
    murmur2_32(&filtered, 1)
}

fn murmur2_32(bytes: &[u8], seed: u32) -> u32 {
    const M: u32 = 0x5bd1e995;
    const R: u32 = 24;

    let mut hash = seed ^ bytes.len() as u32;
    let mut chunks = bytes.chunks_exact(4);
    for chunk in &mut chunks {
        let mut value = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        value = value.wrapping_mul(M);
        value ^= value >> R;
        value = value.wrapping_mul(M);

        hash = hash.wrapping_mul(M);
        hash ^= value;
    }

    let remaining = chunks.remainder();
    match remaining.len() {
        3 => {
            hash ^= (remaining[2] as u32) << 16;
            hash ^= (remaining[1] as u32) << 8;
            hash ^= remaining[0] as u32;
            hash = hash.wrapping_mul(M);
        }
        2 => {
            hash ^= (remaining[1] as u32) << 8;
            hash ^= remaining[0] as u32;
            hash = hash.wrapping_mul(M);
        }
        1 => {
            hash ^= remaining[0] as u32;
            hash = hash.wrapping_mul(M);
        }
        _ => {}
    }

    hash ^= hash >> 13;
    hash = hash.wrapping_mul(M);
    hash ^= hash >> 15;
    hash
}

fn validate_http_download_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    ensure!(!trimmed.is_empty(), "download url is required");
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|error| anyhow!("download url '{trimmed}' is invalid: {error}"))?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https"),
        "download url '{}' must use http or https",
        trimmed
    );
    ensure!(
        parsed.host_str().is_some(),
        "download url '{}' must include a host",
        trimmed
    );
    Ok(())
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

fn settings_path() -> Result<PathBuf> {
    let config_dir = launcher_config_dir()?;
    fs::create_dir_all(&config_dir)?;
    Ok(config_dir.join("settings.json"))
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

fn load_settings_from_path(path: &Path) -> Result<LauncherSettings> {
    if !path.is_file() {
        let settings = default_settings();
        save_settings_to_path(path, &settings)?;
        return Ok(settings);
    }

    let settings = serde_json::from_slice::<LauncherSettings>(&fs::read(path)?)?;
    validate_settings(&settings)?;
    Ok(settings)
}

fn save_settings_to_path(path: &Path, settings: &LauncherSettings) -> Result<LauncherSettings> {
    validate_settings(settings)?;
    write_private_file_atomic(path, &serde_json::to_vec_pretty(settings)?)?;
    Ok(settings.clone())
}

fn validate_settings(settings: &LauncherSettings) -> Result<()> {
    ensure!(
        settings.min_memory_mb >= MIN_MEMORY_MB,
        "minimum memory must be at least 512 MB"
    );
    ensure!(
        settings.max_memory_mb >= settings.min_memory_mb,
        "maximum memory must be greater than or equal to minimum memory"
    );
    ensure!(
        settings.max_memory_mb <= MAX_MEMORY_MB,
        "maximum memory must be 32768 MB or lower"
    );
    ensure!(
        !settings.offline_username.trim().is_empty(),
        "offline username is required"
    );
    if let Some(path) = settings.java_runtime_override_path.as_deref() {
        ensure!(
            !path.trim().is_empty(),
            "global Java runtime override path must not be empty"
        );
    }
    Ok(())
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
    let Ok(metadata) = fs::metadata(path) else {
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

#[derive(Default)]
struct PathStats {
    file_count: u64,
    total_bytes: u64,
}

fn collect_path_stats(path: &Path) -> PathStats {
    let Ok(metadata) = fs::metadata(path) else {
        return PathStats::default();
    };
    if metadata.is_file() {
        return PathStats {
            file_count: 1,
            total_bytes: metadata.len(),
        };
    }
    if !metadata.is_dir() {
        return PathStats::default();
    }
    let Ok(entries) = fs::read_dir(path) else {
        return PathStats::default();
    };
    let mut stats = PathStats::default();
    for entry in entries.flatten() {
        let child_stats = collect_path_stats(&entry.path());
        stats.file_count += child_stats.file_count;
        stats.total_bytes += child_stats.total_bytes;
    }
    stats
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
    if source.is_file() {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, destination)?;
        return Ok(());
    }

    ensure!(source.is_dir(), "import source item does not exist");
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let child_source = entry.path();
        let child_destination = destination.join(entry.file_name());
        copy_path_recursively(&child_source, &child_destination)?;
    }
    Ok(())
}

fn remove_existing_path(path: &Path) -> Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)?;
    } else if path.exists() {
        fs::remove_file(path)?;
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

fn default_settings() -> LauncherSettings {
    LauncherSettings {
        max_memory_mb: 6144,
        min_memory_mb: 2048,
        offline_username: "Player".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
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
mod tests {
    use super::*;
    use crate::{
        accounts::minecraft_session_path,
        java::JAVA_RUNTIME_DISCOVERY_OVERRIDE,
        processes::{classpath_entries, launch_plan_argument_value},
        profiles::{create_profile_at_path, save_profiles_to_path},
    };
    use shared::{
        CreateProfileRequest, DeleteProfileRequest, JavaRuntimeSource, JavaRuntimeSummary,
        PackStatus, ProfileResolution,
    };
    use std::{
        ffi::OsString,
        io::Write,
        sync::{
            atomic::{AtomicU64, Ordering},
            Arc, Mutex as TestMutex, MutexGuard as TestMutexGuard,
        },
        thread,
        time::Duration,
    };

    static ENV_LOCK: TestMutex<()> = TestMutex::new(());
    static JAVA_RUNTIME_OVERRIDE_LOCK: TestMutex<()> = TestMutex::new(());
    const LAUNCHER_DIR_ENV_KEYS: [&str; 5] = [
        "THEBOYS_LAUNCHER_ROOT_DIR",
        "THEBOYS_LAUNCHER_DATA_DIR",
        "THEBOYS_LAUNCHER_CONFIG_DIR",
        "THEBOYS_LAUNCHER_CACHE_DIR",
        "THEBOYS_LAUNCHER_LOG_DIR",
    ];

    pub(super) struct LauncherDirEnvGuard {
        _lock: TestMutexGuard<'static, ()>,
        previous: Vec<(&'static str, Option<OsString>)>,
    }

    impl LauncherDirEnvGuard {
        pub(super) fn isolated() -> Self {
            let lock = ENV_LOCK.lock().expect("env lock should be available");
            let previous = LAUNCHER_DIR_ENV_KEYS
                .iter()
                .map(|key| (*key, env::var_os(key)))
                .collect::<Vec<_>>();
            for key in LAUNCHER_DIR_ENV_KEYS {
                env::remove_var(key);
            }
            Self {
                _lock: lock,
                previous,
            }
        }
    }

    impl Drop for LauncherDirEnvGuard {
        fn drop(&mut self) {
            for key in LAUNCHER_DIR_ENV_KEYS {
                env::remove_var(key);
            }
            for (key, value) in &self.previous {
                if let Some(value) = value {
                    env::set_var(key, value);
                }
            }
        }
    }

    pub(super) fn winterpack_profile_fixture() -> ProfileSummary {
        ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: Some("2.3.7".to_owned()),
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }
    }

    pub(super) fn seed_profiles_for_current_env(profiles: &[ProfileSummary]) {
        let path = profiles_path().expect("profiles path should resolve");
        save_profiles_to_path(&path, profiles).expect("profiles should save");
    }

    struct LiveSmokeRoot {
        _env: LauncherDirEnvGuard,
        _temp: Option<tempfile::TempDir>,
    }

    impl LiveSmokeRoot {
        fn new() -> Self {
            let requested_root = env::var_os("THEBOYS_LAUNCHER_LIVE_TEST_ROOT").map(PathBuf::from);
            let requested_cache =
                env::var_os("THEBOYS_LAUNCHER_LIVE_TEST_CACHE").map(PathBuf::from);
            let env = LauncherDirEnvGuard::isolated();
            let (root, temp) = if let Some(root) = requested_root {
                fs::create_dir_all(&root).expect("live smoke root should create");
                (root, None)
            } else {
                let temp = tempfile::tempdir().expect("tempdir should be available");
                (temp.path().to_path_buf(), Some(temp))
            };
            env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", &root);
            if let Some(cache) = requested_cache {
                fs::create_dir_all(&cache).expect("live smoke cache should create");
                env::set_var("THEBOYS_LAUNCHER_CACHE_DIR", cache);
            }
            Self {
                _env: env,
                _temp: temp,
            }
        }
    }

    struct JavaRuntimeDiscoveryGuard {
        _lock: TestMutexGuard<'static, ()>,
        previous: Option<Vec<JavaRuntimeSummary>>,
    }

    impl JavaRuntimeDiscoveryGuard {
        fn java_8() -> Self {
            Self::with_runtime(8, "1.8.0_402")
        }

        fn java_21() -> Self {
            Self::with_runtime(21, "21.0.4")
        }

        fn with_runtime(major_version: u32, version: &str) -> Self {
            let lock = JAVA_RUNTIME_OVERRIDE_LOCK
                .lock()
                .expect("Java runtime test override lock should be available");
            let mut override_slot = JAVA_RUNTIME_DISCOVERY_OVERRIDE
                .lock()
                .expect("Java runtime override lock should be available");
            let previous = override_slot.clone();
            *override_slot = Some(vec![JavaRuntimeSummary {
                id: format!("java-{major_version}-test"),
                path: format!("C:/TheBoysLauncher/runtimes/java-{major_version}/bin/java.exe"),
                version: version.to_owned(),
                major_version,
                source: JavaRuntimeSource::Bundled,
            }]);
            Self {
                _lock: lock,
                previous,
            }
        }
    }

    impl Drop for JavaRuntimeDiscoveryGuard {
        fn drop(&mut self) {
            let mut override_slot = JAVA_RUNTIME_DISCOVERY_OVERRIDE
                .lock()
                .expect("Java runtime override lock should be available");
            *override_slot = self.previous.clone();
        }
    }

    fn write_zip_archive(path: &Path, entries: &[(&str, &[u8])]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("zip parent should create");
        }
        let file = fs::File::create(path).expect("zip fixture should create");
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, contents) in entries {
            zip.start_file(*name, options)
                .expect("zip entry should start");
            zip.write_all(contents).expect("zip entry should write");
        }
        zip.finish().expect("zip fixture should finish");
    }

    fn write_jar_with_main_class(path: &Path, main_class: &str) {
        let manifest = format!("Manifest-Version: 1.0\r\nMain-Class: {main_class}\r\n\r\n");
        write_zip_archive(path, &[("META-INF/MANIFEST.MF", manifest.as_bytes())]);
    }

    fn write_tar_gz_archive(path: &Path, entries: &[(&str, &[u8])]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("tar.gz parent should create");
        }
        let file = fs::File::create(path).expect("tar.gz fixture should create");
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut archive = tar::Builder::new(encoder);
        for (name, contents) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(if *name == "bin/java" { 0o755 } else { 0o644 });
            header.set_cksum();
            archive
                .append_data(&mut header, *name, *contents)
                .expect("tar.gz entry should append");
        }
        archive.finish().expect("tar.gz fixture should finish");
    }

    fn write_raw_tar_gz_archive(path: &Path, entries: &[(&str, &[u8])]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("raw tar.gz parent should create");
        }
        let file = fs::File::create(path).expect("raw tar.gz fixture should create");
        let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        for (name, contents) in entries {
            let mut header = [0u8; 512];
            let name_bytes = name.as_bytes();
            header[..name_bytes.len().min(100)]
                .copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
            write_tar_octal(&mut header[100..108], 0o644);
            write_tar_octal(&mut header[108..116], 0);
            write_tar_octal(&mut header[116..124], 0);
            write_tar_octal(&mut header[124..136], contents.len() as u64);
            write_tar_octal(&mut header[136..148], 0);
            header[148..156].fill(b' ');
            header[156] = b'0';
            header[257..263].copy_from_slice(b"ustar\0");
            header[263..265].copy_from_slice(b"00");
            let checksum = header.iter().map(|byte| *byte as u32).sum::<u32>();
            write_tar_checksum(&mut header[148..156], checksum);
            encoder
                .write_all(&header)
                .expect("raw tar header should write");
            encoder
                .write_all(contents)
                .expect("raw tar contents should write");
            let padding = (512 - (contents.len() % 512)) % 512;
            if padding > 0 {
                encoder
                    .write_all(&vec![0u8; padding])
                    .expect("raw tar padding should write");
            }
        }
        encoder
            .write_all(&[0u8; 1024])
            .expect("raw tar terminator should write");
        encoder.finish().expect("raw tar.gz should finish");
    }

    fn write_tar_octal(field: &mut [u8], value: u64) {
        field.fill(0);
        let value = format!("{value:0width$o}", width = field.len() - 1);
        field[..value.len()].copy_from_slice(value.as_bytes());
    }

    fn write_tar_checksum(field: &mut [u8], value: u32) {
        field.fill(b' ');
        let value = format!("{value:06o}\0 ");
        field[..value.len()].copy_from_slice(value.as_bytes());
    }

    #[test]
    fn snapshot_contains_local_launcher_data_without_demo_friends() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        seed_profiles_for_current_env(&demo_profiles());

        let snapshot = bootstrap_snapshot().expect("snapshot should build");

        assert_eq!(snapshot.settings.max_memory_mb, 6144);
        assert_eq!(
            snapshot.directories.data_dir,
            display_path(&root.path().join("data"))
        );
        assert!(snapshot.friends.is_empty());
        assert!(snapshot.packs.iter().any(|pack| pack.id == "winterpack"));
        assert!(snapshot
            .profiles
            .iter()
            .any(|profile| profile.id == "latest-release" && profile.loader == ModLoader::Vanilla));
    }

    #[test]
    fn launcher_root_env_override_is_used_for_all_local_directories() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());

        let directories = prepare_launcher_directories().expect("directories should prepare");

        assert_eq!(
            directories.data_dir,
            display_path(&root.path().join("data"))
        );
        assert_eq!(
            directories.config_dir,
            display_path(&root.path().join("config"))
        );
        assert_eq!(
            directories.cache_dir,
            display_path(&root.path().join("cache"))
        );
        assert_eq!(directories.log_dir, display_path(&root.path().join("logs")));
        assert!(root.path().join("data").is_dir());
        assert!(root.path().join("config").is_dir());
        assert!(root.path().join("cache").is_dir());
        assert!(root.path().join("logs").is_dir());

        save_settings(&default_settings()).expect("settings should save under override");
        assert!(root.path().join("config/settings.json").is_file());

        load_profiles().expect("profiles should load under override");
        assert!(root.path().join("config/profiles.json").is_file());

        clear_minecraft_session().expect("session clear should use override");
        assert_eq!(
            minecraft_session_path().expect("session path should resolve"),
            root.path().join("config/minecraft-session.json")
        );
    }

    #[test]
    fn launcher_specific_directory_env_overrides_win_over_root() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        let explicit = tempfile::tempdir().expect("tempdir should be available");
        let data = explicit.path().join("portable-data");
        let config = explicit.path().join("portable-config");
        let cache = explicit.path().join("portable-cache");
        let logs = explicit.path().join("portable-logs");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        env::set_var("THEBOYS_LAUNCHER_DATA_DIR", &data);
        env::set_var("THEBOYS_LAUNCHER_CONFIG_DIR", &config);
        env::set_var("THEBOYS_LAUNCHER_CACHE_DIR", &cache);
        env::set_var("THEBOYS_LAUNCHER_LOG_DIR", &logs);

        let directories = prepare_launcher_directories().expect("directories should prepare");

        assert_eq!(directories.data_dir, display_path(&data));
        assert_eq!(directories.config_dir, display_path(&config));
        assert_eq!(directories.cache_dir, display_path(&cache));
        assert_eq!(directories.log_dir, display_path(&logs));
        assert!(data.is_dir());
        assert!(config.is_dir());
        assert!(cache.is_dir());
        assert!(logs.is_dir());
    }

    #[test]
    fn snapshot_from_catalog_uses_supplied_pack_metadata() {
        let catalog = vec![ModpackCatalogEntry {
            id: "remote-winterpack".to_owned(),
            display_name: Some("Remote WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/remote-winterpack/pack.toml".to_owned(),
            instance_name: "Remote WinterPack".to_owned(),
            description: Some("Fresh remote metadata".to_owned()),
            author: Some("Dylan".to_owned()),
            tags: vec!["featured".to_owned()],
            last_updated: Some("10/30/2025".to_owned()),
            category: Some("themed".to_owned()),
            min_ram: Some(4096),
            recommended_ram: Some(6144),
            default_server: None,
            changelog: Some("Version 2.0.2".to_owned()),
            default: true,
        }];
        let snapshot = snapshot_from_parts(
            default_settings(),
            LauncherDirectories {
                data_dir: "C:/data".to_owned(),
                config_dir: "C:/config".to_owned(),
                cache_dir: "C:/cache".to_owned(),
                log_dir: "C:/logs".to_owned(),
            },
            None,
            pack_summaries_from_catalog(catalog),
            Vec::new(),
            Vec::new(),
        )
        .expect("snapshot should build");

        assert_eq!(snapshot.packs.len(), 1);
        assert_eq!(snapshot.packs[0].id, "remote-winterpack");
        assert_eq!(snapshot.packs[0].name, "Remote WinterPack");
        assert_eq!(snapshot.packs[0].version, "10/30/2025");
        assert_eq!(snapshot.packs[0].status, PackStatus::NotInstalled);
    }

    #[test]
    fn native_actions_validate_required_subjects() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

        assert!(launch_profile("").is_err());
        assert!(install_pack("winterpack").is_ok());
        let setup_receipt = repair_profile("winterpack").expect("profile setup should queue");
        assert_eq!(setup_receipt.message, "Profile setup planned and queued.");
    }

    #[test]
    fn install_pack_plan_has_ordered_progress_events() {
        let plan = plan_install_pack("winterpack").expect("install plan should build");

        assert_eq!(plan.operation, LauncherOperation::InstallPack);
        assert_eq!(plan.subject_id, "winterpack");
        assert_eq!(plan.events.len(), 5);
        assert_eq!(
            plan.events.first().map(|event| &event.kind),
            Some(&LauncherEventKind::Queued)
        );
        assert_eq!(
            plan.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
        assert!(plan.events.windows(2).all(|pair| {
            pair[0].progress_percent.unwrap_or(0) <= pair[1].progress_percent.unwrap_or(0)
        }));
    }

    #[test]
    fn install_pack_plan_can_use_remote_only_catalog_entry() {
        let catalog = vec![ModpackCatalogEntry {
            id: "remote-pack".to_owned(),
            display_name: Some("Remote Pack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/remote-pack/pack.toml".to_owned(),
            instance_name: "Remote Pack".to_owned(),
            description: Some("Remote-only pack".to_owned()),
            author: Some("Dylan".to_owned()),
            tags: vec!["featured".to_owned()],
            last_updated: Some("11/01/2025".to_owned()),
            category: Some("testing".to_owned()),
            min_ram: Some(2048),
            recommended_ram: Some(4096),
            default_server: None,
            changelog: Some("Remote pack release".to_owned()),
            default: false,
        }];

        let plan = plan_install_pack_from_catalog("remote-pack", &catalog)
            .expect("remote-only pack should plan");

        assert_eq!(plan.operation, LauncherOperation::InstallPack);
        assert_eq!(plan.subject_id, "remote-pack");
        assert!(plan
            .events
            .iter()
            .any(|event| event.message.contains("Remote Pack")));
    }

    #[test]
    fn install_pack_plan_reports_update_for_outdated_installed_profile() {
        let catalog = vec![ModpackCatalogEntry {
            id: "remote-pack".to_owned(),
            display_name: Some("Remote Pack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/remote-pack/pack.toml".to_owned(),
            instance_name: "Remote Pack".to_owned(),
            description: Some("Remote-only pack".to_owned()),
            author: Some("Dylan".to_owned()),
            tags: vec!["featured".to_owned()],
            last_updated: Some("11/01/2025".to_owned()),
            category: Some("testing".to_owned()),
            min_ram: Some(2048),
            recommended_ram: Some(4096),
            default_server: None,
            changelog: Some("Remote pack release".to_owned()),
            default: false,
        }];
        let profiles = vec![ProfileSummary {
            id: "remote-pack".to_owned(),
            name: "Remote Pack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: Some("10/01/2025".to_owned()),
            last_played: None,
            memory_mb: 6144,
            jvm_args: vec!["-Dcustom=true".to_owned()],
            resolution: Some(ProfileResolution {
                width: 1600,
                height: 900,
            }),
            default_server: Some(ServerLaunchTarget {
                name: Some("The Cabin".to_owned()),
                address: "play.theboys.example".to_owned(),
                port: Some(25565),
            }),
            java_runtime_override_path: None,
        }];

        let plan = plan_install_pack_from_catalog_with_profiles("remote-pack", &catalog, &profiles)
            .expect("outdated pack should plan as update");

        assert_eq!(plan.operation, LauncherOperation::InstallPack);
        assert_eq!(plan.subject_id, "remote-pack");
        assert!(plan
            .events
            .first()
            .expect("plan has first event")
            .message
            .contains("Update queued for Remote Pack"));
        assert!(plan
            .events
            .last()
            .expect("plan has final event")
            .message
            .contains("Update plan is ready to execute"));
    }

    #[test]
    fn install_pack_plan_reports_prepare_for_current_installed_profile() {
        let catalog = vec![ModpackCatalogEntry {
            id: "remote-pack".to_owned(),
            display_name: Some("Remote Pack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/remote-pack/pack.toml".to_owned(),
            instance_name: "Remote Pack".to_owned(),
            description: Some("Remote-only pack".to_owned()),
            author: Some("Dylan".to_owned()),
            tags: vec!["featured".to_owned()],
            last_updated: Some("11/01/2025".to_owned()),
            category: Some("testing".to_owned()),
            min_ram: Some(2048),
            recommended_ram: Some(4096),
            default_server: None,
            changelog: Some("Remote pack release".to_owned()),
            default: false,
        }];
        let profiles = vec![ProfileSummary {
            id: "remote-pack".to_owned(),
            name: "Remote Pack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: Some("11/01/2025".to_owned()),
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }];

        let plan = plan_install_pack_from_catalog_with_profiles("remote-pack", &catalog, &profiles)
            .expect("current pack should plan as reinstall");

        assert!(plan
            .events
            .first()
            .expect("plan has first event")
            .message
            .contains("Prepare queued for Remote Pack"));
    }

    #[test]
    fn install_pack_plan_uses_setup_label_for_repair_needed_profiles() {
        let pack = PackSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            tagline: "Private pack".to_owned(),
            version: "2.3.7".to_owned(),
            status: PackStatus::RepairNeeded,
            accent: "#38d996".to_owned(),
            installed_players: 0,
            default_server: None,
        };

        let plan = build_install_operation_plan(&pack);

        assert!(plan
            .events
            .first()
            .expect("plan has first event")
            .message
            .contains("Set up queued for WinterPack"));
    }

    #[test]
    fn curated_pack_file_plan_can_use_remote_only_catalog_entry() {
        let entry = ModpackCatalogEntry {
            id: "remote-pack".to_owned(),
            display_name: Some("Remote Pack".to_owned()),
            pack_url: "https://cdn.example/remote-pack/pack.toml".to_owned(),
            instance_name: "Remote Pack".to_owned(),
            description: None,
            author: Some("Dylan".to_owned()),
            tags: Vec::new(),
            last_updated: Some("11/01/2025".to_owned()),
            category: Some("testing".to_owned()),
            min_ram: Some(2048),
            recommended_ram: Some(4096),
            default_server: None,
            changelog: None,
            default: false,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        let plan = build_curated_pack_file_download_plan_from_entry(&entry, &directories)
            .expect("remote-only curated pack file plan should build");

        assert_eq!(plan.version_id, "remote-pack");
        assert_eq!(plan.items.len(), 1);
        assert_eq!(
            plan.items[0].url,
            "https://cdn.example/remote-pack/pack.toml"
        );
        assert_eq!(
            plan.items[0].destination,
            "C:/data/profiles/remote-pack/pack.toml"
        );
    }

    #[test]
    fn pack_summaries_mark_missing_profiles_not_installed() {
        let packs = vec![PackSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            tagline: "Curated pack".to_owned(),
            version: "2026-01-01".to_owned(),
            status: PackStatus::UpdateAvailable,
            accent: "#67e8b9".to_owned(),
            installed_players: 4,
            default_server: Some("The Cabin".to_owned()),
        }];

        let packs = pack_summaries_with_profile_status(packs, &[]);

        assert_eq!(packs[0].status, PackStatus::NotInstalled);
    }

    #[test]
    fn pack_summaries_mark_matching_installed_pack_version_ready() {
        let packs = vec![PackSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            tagline: "Curated pack".to_owned(),
            version: "2026-01-01".to_owned(),
            status: PackStatus::NotInstalled,
            accent: "#67e8b9".to_owned(),
            installed_players: 4,
            default_server: Some("The Cabin".to_owned()),
        }];
        let profiles = vec![ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: Some("2026-01-01".to_owned()),
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }];

        let packs = pack_summaries_with_profile_status(packs, &profiles);

        assert_eq!(packs[0].status, PackStatus::Installed);
    }

    #[test]
    fn pack_summaries_mark_mismatched_installed_pack_version_update_available() {
        let packs = vec![PackSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            tagline: "Curated pack".to_owned(),
            version: "2026-01-01".to_owned(),
            status: PackStatus::NotInstalled,
            accent: "#67e8b9".to_owned(),
            installed_players: 4,
            default_server: Some("The Cabin".to_owned()),
        }];
        let profiles = vec![ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: Some("2025-12-01".to_owned()),
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }];

        let packs = pack_summaries_with_profile_status(packs, &profiles);

        assert_eq!(packs[0].status, PackStatus::UpdateAvailable);
    }

    #[test]
    fn pack_summaries_treat_legacy_installed_profile_as_ready() {
        let packs = vec![PackSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            tagline: "Curated pack".to_owned(),
            version: "2026-01-01".to_owned(),
            status: PackStatus::NotInstalled,
            accent: "#67e8b9".to_owned(),
            installed_players: 4,
            default_server: Some("The Cabin".to_owned()),
        }];
        let profiles = vec![ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }];

        let packs = pack_summaries_with_profile_status(packs, &profiles);

        assert_eq!(packs[0].status, PackStatus::Installed);
    }

    #[test]
    fn pack_install_version_prefers_matching_profile_game_version() {
        let packs = vec![PackSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            tagline: "Curated pack".to_owned(),
            version: "1.0.3".to_owned(),
            status: PackStatus::UpdateAvailable,
            accent: "#67e8b9".to_owned(),
            installed_players: 4,
            default_server: Some("The Cabin".to_owned()),
        }];
        let profiles = vec![ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }];

        let version =
            pack_install_game_version_from_catalog("winterpack", &packs, &profiles).unwrap();

        assert_eq!(version, "1.21.1");
    }

    #[test]
    fn pack_install_version_can_fall_back_to_minecraft_versioned_pack() {
        let packs = vec![PackSummary {
            id: "vanilla-plus".to_owned(),
            name: "Vanilla Plus".to_owned(),
            tagline: "Curated pack".to_owned(),
            version: "1.21.8".to_owned(),
            status: PackStatus::Installed,
            accent: "#7dd3fc".to_owned(),
            installed_players: 2,
            default_server: Some("Survival".to_owned()),
        }];

        let version = pack_install_game_version_from_catalog("vanilla-plus", &packs, &[]).unwrap();

        assert_eq!(version, "1.21.8");
    }

    #[test]
    fn pack_install_version_rejects_unknown_game_version() {
        let packs = vec![PackSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            tagline: "Curated pack".to_owned(),
            version: "4.0.0".to_owned(),
            status: PackStatus::UpdateAvailable,
            accent: "#67e8b9".to_owned(),
            installed_players: 4,
            default_server: Some("The Cabin".to_owned()),
        }];

        assert!(pack_install_game_version_from_catalog("winterpack", &packs, &[]).is_err());
    }

    #[test]
    fn modpack_catalog_parses_legacy_remote_shape() {
        let catalog = parse_modpack_catalog_json(
            r#"[
              {
                "id": " winterpack ",
                "displayName": " WinterPack ",
                "packUrl": " https://modpacks.dylan.lol/winterpack-modpack/pack.toml ",
                "instanceName": " WinterPack ",
                "description": " Official WinterPack release ",
                "author": " Dylan ",
                "tags": [" winter ", "", "featured"],
                "lastUpdated": "10/30/2025",
                "category": "themed",
                "default": true,
                "minRam": 4096,
                "recommendedRam": 6144,
                "changelog": "Version 2.0.2"
              }
            ]"#,
        )
        .expect("catalog should parse");

        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].id, "winterpack");
        assert_eq!(catalog[0].display_name.as_deref(), Some("WinterPack"));
        assert_eq!(
            catalog[0].pack_url,
            "https://modpacks.dylan.lol/winterpack-modpack/pack.toml"
        );
        assert_eq!(catalog[0].tags, vec!["winter", "featured"]);
        assert_eq!(catalog[0].recommended_ram, Some(6144));
        assert!(catalog[0].default);
    }

    #[tokio::test]
    #[ignore = "hits live modpacks.dylan.lol and packwiz metadata endpoints"]
    async fn live_dylan_catalog_and_winterpack_packwiz_metadata_parse() {
        let catalog = fetch_remote_modpack_catalog()
            .await
            .expect("live catalog should fetch");
        assert!(catalog.iter().any(|entry| entry.id == "winterpack"));
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let plan = fetch_packwiz_pack_file_download_plan("winterpack", &directories)
            .await
            .expect("live winterpack packwiz plan should build");

        assert!(plan
            .items
            .iter()
            .any(|item| item.destination == "C:/data/profiles/winterpack/pack.toml"));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/index.toml"
            && item.sha256.is_some()));
        assert!(plan
            .items
            .iter()
            .any(|item| item.destination.ends_with(".pw.toml")));
    }

    #[tokio::test]
    #[ignore = "hits live modpacks.dylan.lol, packwiz metadata, and modloader metadata endpoints"]
    async fn live_remote_winterpack_install_planning_uses_packwiz_and_forge_metadata() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        let profile = fetch_pack_install_profile_with_remote_catalog("winterpack")
            .await
            .expect("live winterpack profile should derive from remote pack.toml");
        assert_eq!(profile.id, "winterpack");
        assert_eq!(profile.name, "WinterPack");
        assert_eq!(profile.loader, ModLoader::Forge);
        assert_eq!(profile.game_version, "1.20.1");
        assert_eq!(profile.installed_pack_version.as_deref(), Some("2.3.7"));

        let plan =
            fetch_packwiz_pack_file_download_plan_with_remote_catalog("winterpack", &directories)
                .await
                .expect("live winterpack remote-catalog packwiz plan should build");
        assert!(plan.items.len() > 100);
        assert!(plan
            .items
            .iter()
            .any(|item| item.destination == "C:/data/profiles/winterpack/pack.toml"));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/index.toml"
            && item.sha256.is_some()));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/mods/mouse-tweaks.pw.toml"
            && item.sha256.is_some()));

        let auxiliary_plan =
            fetch_install_auxiliary_download_plan_for_pack_profile_with_remote_catalog(
                &profile,
                &directories,
            )
            .await
            .expect("live winterpack auxiliary plan should combine packwiz and Forge artifacts");
        assert!(auxiliary_plan
            .items
            .iter()
            .any(|item| item.kind == DownloadKind::ModLoaderInstaller));
        assert!(auxiliary_plan.items.iter().any(|item| item.destination
            == "C:/cache/modloaders/forge/1.20.1-47.4.0/forge-installer.jar"
            && item.url.ends_with("/forge-1.20.1-47.4.0-installer.jar")));
        assert!(auxiliary_plan
            .items
            .iter()
            .any(|item| item.destination.ends_with(".pw.toml")));
    }

    #[tokio::test]
    #[ignore = "hits a public GitHub-hosted packwiz Fabric pack plus Fabric metadata planning"]
    async fn live_public_fabric_packwiz_install_planning_uses_standard_pack_metadata() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let entry = public_fabric_smoke_catalog_entry();

        let profile = fetch_pack_install_profile_from_catalog_entry(&entry)
            .await
            .expect("live Fabric pack profile should derive from standard pack.toml");
        assert_eq!(profile.id, "more-mod-variants");
        assert_eq!(profile.name, "More Mod Variants");
        assert_eq!(profile.loader, ModLoader::Fabric);
        assert_eq!(profile.game_version, "1.21.1");
        assert_eq!(profile.installed_pack_version.as_deref(), Some("0.1.0"));

        let plan = fetch_install_auxiliary_download_plan_for_catalog_entry_profile(
            &entry,
            &profile,
            &directories,
        )
        .await
        .expect("live Fabric auxiliary plan should combine packwiz files and Fabric metadata");

        assert_eq!(plan.version_id, "more-mod-variants");
        assert!(plan.items.iter().any(|item| {
            item.kind == DownloadKind::PackFile
                && item.destination == "C:/data/profiles/more-mod-variants/pack.toml"
        }));
        assert!(plan.items.iter().any(|item| {
            item.kind == DownloadKind::PackFile
                && item.destination.ends_with("mods/fabric-api.pw.toml")
                && item.sha256.is_some()
        }));
        assert!(plan.items.iter().any(|item| {
            item.kind == DownloadKind::ModLoaderMetadata
                && item.url == "https://meta.fabricmc.net/v2/versions/loader/1.21.1"
        }));
    }

    #[tokio::test]
    #[ignore = "downloads live public Fabric packwiz, Fabric loader, and vanilla artifacts before launch preflight"]
    async fn live_public_fabric_packwiz_install_artifacts_pass_launch_preflight() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile = install_live_public_fabric_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live Fabric artifacts should install");

        let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
            .expect("installed Fabric launch plan should build");
        let command = build_process_command_spec(&launch_plan)
            .expect("installed Fabric artifacts should preflight");
        assert!(command
            .args
            .iter()
            .any(|arg| arg == "net.fabricmc.loader.impl.launch.knot.KnotClient"));
    }

    #[tokio::test]
    #[ignore = "downloads live public Fabric packwiz artifacts, starts the real Minecraft Java process, verifies it survives startup, and stops it"]
    async fn live_public_fabric_packwiz_launch_process_survives_startup_and_can_stop() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile = install_live_public_fabric_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live Fabric artifacts should install");

        let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
            .expect("installed Fabric launch plan should build");
        let command = build_process_command_spec(&launch_plan)
            .expect("installed Fabric artifacts should preflight");
        let registry = ProcessRegistry::new();
        let process = registry
            .spawn(command)
            .expect("installed Fabric Java process should spawn");
        let startup = registry
            .wait_for_startup(process.id, Duration::from_secs(20))
            .expect("startup wait should complete");

        if startup.state == ManagedProcessState::Exited {
            let output_tail = startup
                .output
                .iter()
                .rev()
                .take(120)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|line| format!("{:?}: {}", line.stream, line.line))
                .collect::<Vec<_>>()
                .join("\n");
            panic!(
                "Fabric smoke process exited during startup with {:?}; output tail:\n{}",
                startup.exit_code, output_tail
            );
        }
        assert_eq!(startup.state, ManagedProcessState::Running);

        let stopped = registry
            .stop(startup.id)
            .expect("Fabric process should stop cleanly after smoke");
        assert_eq!(stopped.state, ManagedProcessState::Exited);
    }

    async fn install_live_public_fabric_artifacts_for_preflight(
        settings: &LauncherSettings,
        directories: &LauncherDirectories,
    ) -> Result<ProfileSummary> {
        let entry = public_fabric_smoke_catalog_entry();
        let profile = fetch_pack_install_profile_from_catalog_entry(&entry).await?;
        ensure!(
            profile.id == "more-mod-variants",
            "unexpected Fabric smoke profile id"
        );
        ensure!(
            profile.loader == ModLoader::Fabric,
            "Fabric smoke profile should use Fabric"
        );
        persist_installed_pack_profile(profile.clone())?;
        ensure_live_managed_java_for_profile(&profile, directories).await?;

        let vanilla_plan =
            build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
        execute_download_plan(&vanilla_plan).await?;
        extract_native_libraries_from_download_plan(&vanilla_plan)?;

        let auxiliary_plan = fetch_install_auxiliary_download_plan_for_catalog_entry_profile(
            &entry,
            &profile,
            directories,
        )
        .await?;
        execute_live_winterpack_auxiliary_artifacts(
            &profile,
            settings,
            directories,
            &auxiliary_plan,
        )
        .await?;

        Ok(profile)
    }

    #[tokio::test]
    #[ignore = "hits live Modrinth search and project-version APIs without downloading the archive"]
    async fn live_modrinth_discover_search_resolves_installable_archive() {
        let results = search_modrinth_modpacks("fabulously optimized", 6)
            .await
            .expect("live Modrinth modpack search should respond");
        assert!(
            !results.is_empty(),
            "live Modrinth search should return modpack results"
        );
        let selected = results
            .iter()
            .find(|result| result.slug == "fabulously-optimized")
            .unwrap_or(&results[0]);
        assert!(!selected.project_id.trim().is_empty());
        assert!(!selected.title.trim().is_empty());
        assert!(
            selected.loaders.iter().any(|loader| loader == "fabric")
                || !selected.game_versions.is_empty(),
            "search result should include useful loader/version metadata"
        );

        let archive = resolve_modrinth_modpack_archive(&selected.project_id)
            .await
            .expect("live Modrinth project should resolve an installable archive");
        assert_eq!(archive.project_id, selected.project_id);
        assert!(archive.file_name.ends_with(".mrpack"));
        assert!(archive.url.starts_with("https://"));
        assert!(
            archive.size.unwrap_or_default() > 0,
            "archive should report a positive file size"
        );
    }

    #[tokio::test]
    #[ignore = "downloads the live Enigmatica 9 Expert CurseForge export and validates archive planning without downloading every mod"]
    async fn live_curseforge_archive_plan_reads_enigmatica_export() -> Result<()> {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let archive_path = PathBuf::from(&directories.cache_dir)
            .join("live-smoke")
            .join("Enigmatica9Expert-1.27.0.zip");
        let archive_plan = DownloadPlan {
            version_id: "live-curseforge-enigmatica-archive".to_owned(),
            items: vec![DownloadItem {
                id: "live-curseforge-enigmatica-archive".to_owned(),
                kind: DownloadKind::PackFile,
                url: public_curseforge_enigmatica_smoke_url().to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive_path),
            }],
        };
        execute_download_plan(&archive_plan).await?;

        let install_plan =
            build_curseforge_modpack_archive_install_plan(&archive_path, None, &directories)
                .expect("live CurseForge export should plan");
        assert_eq!(install_plan.profile.id, "enigmatica9expert");
        assert_eq!(install_plan.profile.name, "Enigmatica9Expert");
        assert_eq!(install_plan.profile.loader, ModLoader::Forge);
        assert_eq!(install_plan.profile.game_version, "1.19.2");
        assert_eq!(install_plan.loader_version.as_deref(), Some("43.4.23"));
        assert_eq!(
            install_plan.mod_download_plan.items.len(),
            232,
            "Enigmatica export should expose every required mod as a planned download"
        );
        assert!(install_plan.mod_download_plan.items.iter().all(|item| {
            item.kind == DownloadKind::PackFile
                && item.url.starts_with("https://edge.forgecdn.net/")
                && item
                    .destination
                    .contains("profiles/enigmatica9expert/mods/")
        }));

        extract_curseforge_modpack_archive(&archive_path, &install_plan, &directories)
            .expect("live CurseForge overrides should extract");
        let profile_root = PathBuf::from(&directories.data_dir).join("profiles/enigmatica9expert");
        assert!(profile_root
            .join(".theboys/curseforge/manifest.json")
            .is_file());
        assert!(profile_root
            .join("config/AdvancedBackups.properties")
            .is_file());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "downloads a live public Modrinth .mrpack, Fabric loader, pack files, and vanilla artifacts before launch preflight"]
    async fn live_public_modrinth_mrpack_install_artifacts_pass_launch_preflight() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile =
            install_live_public_modrinth_mrpack_artifacts_for_preflight(&settings, &directories)
                .await
                .expect("live Modrinth .mrpack artifacts should install");

        let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
            .expect("installed Modrinth .mrpack launch plan should build");
        let command = build_process_command_spec(&launch_plan)
            .expect("installed Modrinth .mrpack artifacts should preflight");
        assert!(command
            .args
            .iter()
            .any(|arg| arg == "net.fabricmc.loader.impl.launch.knot.KnotClient"));
        assert!(PathBuf::from(&directories.data_dir)
            .join(format!(
                "profiles/{}/.theboys/modrinth/modrinth.index.json",
                profile.id
            ))
            .is_file());
    }

    #[tokio::test]
    #[ignore = "downloads live Fabric, Forge, NeoForge, and Quilt Modrinth packs plus loader and vanilla artifacts before launch preflight"]
    async fn live_modrinth_loader_matrix_install_artifacts_pass_launch_preflight() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let cases = [
            ModrinthLoaderMatrixCase {
                label: "Fabric Haste",
                project_id: "L9xxumt0",
                version_id: "iQyGNliq",
                expected_loader: ModLoader::Fabric,
                expected_game_version: "1.21.1",
                expected_main_class_fragment: "net.fabricmc.loader.impl.launch.knot.KnotClient",
                min_pack_files: 1,
            },
            ModrinthLoaderMatrixCase {
                label: "Zombie Invade Forge",
                project_id: "l9m9tuPN",
                version_id: "6OMYdNAO",
                expected_loader: ModLoader::Forge,
                expected_game_version: "1.20.1",
                expected_main_class_fragment: "cpw.mods.bootstraplauncher.BootstrapLauncher",
                min_pack_files: 100,
            },
            ModrinthLoaderMatrixCase {
                label: "BlockFront NeoForge",
                project_id: "tT6OXNXX",
                version_id: "hjOotcfZ",
                expected_loader: ModLoader::Neoforge,
                expected_game_version: "1.21.1",
                expected_main_class_fragment: "cpw.mods.bootstraplauncher.BootstrapLauncher",
                min_pack_files: 2,
            },
            ModrinthLoaderMatrixCase {
                label: "Adrenaline Quilt",
                project_id: "BYN9yKrV",
                version_id: "5rQpVqI5",
                expected_loader: ModLoader::Quilt,
                expected_game_version: "1.20.1",
                expected_main_class_fragment: "org.quiltmc.loader.impl.launch.knot.KnotClient",
                min_pack_files: 10,
            },
        ];

        for case in cases {
            let profile = install_live_modrinth_version_artifacts_for_preflight(
                &case,
                &settings,
                &directories,
            )
            .await
            .with_context(|| format!("{} should install artifacts", case.label))
            .unwrap();
            assert_eq!(profile.loader, case.expected_loader, "{}", case.label);
            assert_eq!(
                profile.game_version, case.expected_game_version,
                "{}",
                case.label
            );

            let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
                .with_context(|| format!("{} launch plan should build", case.label))
                .unwrap();
            let command = build_process_command_spec(&launch_plan)
                .with_context(|| format!("{} artifacts should pass launch preflight", case.label))
                .unwrap();
            assert!(
                command
                    .args
                    .iter()
                    .any(|arg| arg.contains(case.expected_main_class_fragment)),
                "{} launch command did not include expected loader entrypoint {}; args: {:#?}",
                case.label,
                case.expected_main_class_fragment,
                command.args
            );
        }
    }

    #[derive(Clone)]
    struct ModrinthLoaderMatrixCase {
        label: &'static str,
        project_id: &'static str,
        version_id: &'static str,
        expected_loader: ModLoader,
        expected_game_version: &'static str,
        expected_main_class_fragment: &'static str,
        min_pack_files: usize,
    }

    async fn install_live_modrinth_version_artifacts_for_preflight(
        case: &ModrinthLoaderMatrixCase,
        settings: &LauncherSettings,
        directories: &LauncherDirectories,
    ) -> Result<ProfileSummary> {
        let archive = resolve_modrinth_modpack_archive_version(case.project_id, case.version_id)
            .await
            .with_context(|| format!("{} archive should resolve", case.label))?;
        let archive_path = PathBuf::from(&directories.cache_dir)
            .join("live-smoke")
            .join(&archive.file_name);
        let archive_plan = DownloadPlan {
            version_id: format!("live-modrinth-loader-matrix-{}", case.version_id),
            items: vec![DownloadItem {
                id: format!("live-modrinth-loader-matrix-{}", case.version_id),
                kind: DownloadKind::PackFile,
                url: archive.url,
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: archive.size,
                destination: display_path(&archive_path),
            }],
        };
        execute_download_plan(&archive_plan)
            .await
            .with_context(|| format!("{} archive should download", case.label))?;
        ensure!(
            modpack_archive_contains_modrinth_index(&archive_path)?,
            "{} archive should contain modrinth.index.json",
            case.label
        );

        let install_plan =
            build_modrinth_modpack_archive_install_plan(&archive_path, None, directories)
                .with_context(|| format!("{} archive should plan", case.label))?;
        ensure!(
            install_plan.profile.loader == case.expected_loader,
            "{} resolved loader {:?}, expected {:?}",
            case.label,
            install_plan.profile.loader,
            case.expected_loader
        );
        ensure!(
            install_plan.profile.game_version == case.expected_game_version,
            "{} resolved Minecraft {}, expected {}",
            case.label,
            install_plan.profile.game_version,
            case.expected_game_version
        );
        ensure!(
            install_plan.file_download_plan.items.len() >= case.min_pack_files,
            "{} planned {} pack files, expected at least {}",
            case.label,
            install_plan.file_download_plan.items.len(),
            case.min_pack_files
        );

        let profile = install_plan.profile.clone();
        extract_modrinth_modpack_archive(&archive_path, &install_plan, directories)
            .with_context(|| format!("{} archive should extract", case.label))?;
        persist_installed_pack_profile(profile.clone())
            .with_context(|| format!("{} profile should persist", case.label))?;

        let vanilla_plan = build_vanilla_download_plan(Some(&profile.game_version), directories)
            .await
            .with_context(|| format!("{} vanilla artifacts should plan", case.label))?;
        execute_download_plan(&vanilla_plan)
            .await
            .with_context(|| format!("{} vanilla artifacts should download", case.label))?;
        extract_native_libraries_from_download_plan(&vanilla_plan)
            .with_context(|| format!("{} native libraries should extract", case.label))?;
        ensure_live_managed_java_for_profile(&profile, directories)
            .await
            .with_context(|| format!("{} managed Java should be ready", case.label))?;

        let mut auxiliary_plan = install_plan.file_download_plan.clone();
        let modloader_plan = build_modloader_download_plan_for_profile_with_loader_version(
            &profile,
            install_plan.loader_version.as_deref(),
            directories,
        )
        .with_context(|| format!("{} modloader artifacts should plan", case.label))?;
        auxiliary_plan.items.extend(modloader_plan.items);
        execute_live_winterpack_auxiliary_artifacts(
            &profile,
            settings,
            directories,
            &auxiliary_plan,
        )
        .await
        .with_context(|| format!("{} auxiliary artifacts should install", case.label))?;

        Ok(profile)
    }

    async fn install_live_public_modrinth_mrpack_artifacts_for_preflight(
        settings: &LauncherSettings,
        directories: &LauncherDirectories,
    ) -> Result<ProfileSummary> {
        let archive_path = PathBuf::from(&directories.cache_dir)
            .join("live-smoke")
            .join("haste.mrpack");
        let archive_plan = DownloadPlan {
            version_id: "live-public-modrinth-mrpack-archive".to_owned(),
            items: vec![DownloadItem {
                id: "live-public-modrinth-mrpack-archive".to_owned(),
                kind: DownloadKind::PackFile,
                url: public_modrinth_mrpack_smoke_url().to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive_path),
            }],
        };
        execute_download_plan(&archive_plan).await?;
        ensure!(
            modpack_archive_contains_modrinth_index(&archive_path)?,
            "live Modrinth smoke archive should contain modrinth.index.json"
        );

        let install_plan =
            build_modrinth_modpack_archive_install_plan(&archive_path, None, directories)?;
        let profile = install_plan.profile.clone();
        ensure!(profile.id == "fabric-haste-1-21-1", "unexpected profile id");
        ensure!(
            profile.loader == ModLoader::Fabric,
            "profile should use Fabric"
        );
        ensure!(
            profile.game_version == "1.21.1",
            "profile should target Minecraft 1.21.1"
        );
        extract_modrinth_modpack_archive(&archive_path, &install_plan, directories)?;
        persist_installed_pack_profile(profile.clone())?;

        let vanilla_plan =
            build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
        execute_download_plan(&vanilla_plan).await?;
        extract_native_libraries_from_download_plan(&vanilla_plan)?;
        ensure_live_managed_java_for_profile(&profile, directories).await?;

        let mut auxiliary_plan = install_plan.file_download_plan.clone();
        let modloader_plan = build_modloader_download_plan_for_profile_with_loader_version(
            &profile,
            install_plan.loader_version.as_deref(),
            directories,
        )?;
        auxiliary_plan.items.extend(modloader_plan.items);
        execute_live_winterpack_auxiliary_artifacts(
            &profile,
            settings,
            directories,
            &auxiliary_plan,
        )
        .await?;

        Ok(profile)
    }

    fn public_modrinth_mrpack_smoke_url() -> &'static str {
        "https://cdn.modrinth.com/data/L9xxumt0/versions/iQyGNliq/%5BFabric%5DHaste-1.21.1%201.21.1.mrpack"
    }

    fn public_curseforge_enigmatica_smoke_url() -> &'static str {
        "https://i.dylan.lol/dylan/Enigmatica9Expert-1.27.0.zip"
    }

    fn public_fabric_smoke_catalog_entry() -> ModpackCatalogEntry {
        ModpackCatalogEntry {
            id: "more-mod-variants".to_owned(),
            display_name: Some("More Mod Variants".to_owned()),
            pack_url: "https://raw.githubusercontent.com/LieOnStudios/more_mod_variants/refs/heads/main/pack.toml".to_owned(),
            instance_name: "More Mod Variants".to_owned(),
            description: Some("Public packwiz Fabric smoke fixture.".to_owned()),
            author: Some("LieOnLion, Pnku".to_owned()),
            tags: vec!["fabric".to_owned(), "packwiz".to_owned()],
            last_updated: Some("live".to_owned()),
            category: Some("external-smoke".to_owned()),
            min_ram: Some(2048),
            recommended_ram: Some(4096),
            default_server: None,
            changelog: None,
            default: false,
        }
    }

    #[tokio::test]
    #[ignore = "downloads the live Forge installer declared by the current WinterPack pack.toml"]
    async fn live_winterpack_forge_installer_extracts_launch_metadata_and_dependencies() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let profile = fetch_pack_install_profile_with_remote_catalog("winterpack")
            .await
            .expect("live winterpack profile should derive from remote pack.toml");
        assert_eq!(profile.loader, ModLoader::Forge);
        assert_eq!(profile.game_version, "1.20.1");

        let auxiliary_plan =
            fetch_install_auxiliary_download_plan_for_pack_profile_with_remote_catalog(
                &profile,
                &directories,
            )
            .await
            .expect("live winterpack auxiliary plan should include Forge installer");
        let installer_items = auxiliary_plan
            .items
            .iter()
            .filter(|item| item.kind == DownloadKind::ModLoaderInstaller)
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(installer_items.len(), 1);
        assert!(installer_items[0]
            .url
            .ends_with("/forge-1.20.1-47.4.0-installer.jar"));

        let installer_plan = DownloadPlan {
            version_id: "winterpack-live-forge-installer".to_owned(),
            items: installer_items,
        };
        let download_operation = execute_download_plan(&installer_plan)
            .await
            .expect("live Forge installer should download");
        assert!(download_operation
            .events
            .iter()
            .any(|event| event.kind == LauncherEventKind::Completed));

        let extraction = extract_modloader_installer_metadata_for_profile(
            &profile,
            &installer_plan,
            &directories,
        )
        .expect("live Forge installer metadata should extract")
        .expect("Forge installer should produce metadata operation");
        assert!(extraction
            .events
            .iter()
            .any(|event| event.message.contains("Cached forge launch metadata")));
        let launch_metadata = load_cached_modloader_launch_metadata(&profile, &directories)
            .expect("cached live Forge metadata should be readable")
            .expect("live Forge metadata should be cached");
        assert_eq!(
            launch_metadata.main_class,
            "cpw.mods.bootstraplauncher.BootstrapLauncher"
        );
        assert!(launch_metadata
            .classpath_entries
            .iter()
            .any(|entry| entry.ends_with("fmlloader/1.20.1-47.4.0/fmlloader-1.20.1-47.4.0.jar")));
        assert!(launch_metadata
            .classpath_entries
            .iter()
            .any(|entry| entry.ends_with("bootstraplauncher/1.1.2/bootstraplauncher-1.1.2.jar")));

        let dependency_plan =
            build_modloader_dependency_download_plan_for_profile(&profile, &directories)
                .expect("dependency plan should build from live Forge metadata")
                .expect("live Forge metadata should produce dependencies");
        let dependency_urls = dependency_plan
            .items
            .iter()
            .map(|item| item.url.as_str())
            .collect::<Vec<_>>();
        assert!(
            dependency_urls
                .iter()
                .any(|url| url.ends_with("/fmlloader-1.20.1-47.4.0.jar")),
            "live Forge dependency plan did not include fmlloader; urls: {dependency_urls:#?}"
        );
        assert!(dependency_urls
            .iter()
            .any(|url| url.ends_with("/fmlearlydisplay-1.20.1-47.4.0.jar")));
        assert!(dependency_urls
            .iter()
            .any(|url| url.ends_with("/bootstraplauncher-1.1.2.jar")));
        assert!(dependency_urls
            .iter()
            .any(|url| url.ends_with("/fmlcore-1.20.1-47.4.0.jar")));
        assert!(dependency_urls
            .iter()
            .any(|url| url.ends_with("/forge-1.20.1-47.4.0-universal.jar")));
        assert!(dependency_urls
            .iter()
            .any(|url| url.contains("/net/minecraftforge/")));
    }

    #[tokio::test]
    #[ignore = "downloads the live NeoForge seed-catalog installer and verifies extracted launch dependencies"]
    async fn live_neoforge_installer_extracts_launch_metadata_and_dependencies() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let profile = ProfileSummary {
            id: "neoforge-live".to_owned(),
            name: "NeoForge Live".to_owned(),
            loader: ModLoader::Neoforge,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let installer_plan = build_modloader_download_plan_for_profile(&profile, &directories)
            .expect("live NeoForge installer plan should build from the seed catalog");
        assert_eq!(installer_plan.items.len(), 1);
        assert_eq!(
            installer_plan.items[0].kind,
            DownloadKind::ModLoaderInstaller
        );
        assert!(installer_plan.items[0]
            .url
            .ends_with("/neoforge-21.1.1-installer.jar"));

        let download_operation = execute_download_plan(&installer_plan)
            .await
            .expect("live NeoForge installer should download");
        assert!(download_operation
            .events
            .iter()
            .any(|event| event.kind == LauncherEventKind::Completed));

        let extraction = extract_modloader_installer_metadata_for_profile(
            &profile,
            &installer_plan,
            &directories,
        )
        .expect("live NeoForge installer metadata should extract")
        .expect("NeoForge installer should produce metadata operation");
        assert!(extraction
            .events
            .iter()
            .any(|event| event.message.contains("Cached neoforge launch metadata")));
        let launch_metadata = load_cached_modloader_launch_metadata(&profile, &directories)
            .expect("cached live NeoForge metadata should be readable")
            .expect("live NeoForge metadata should be cached");
        assert_eq!(
            launch_metadata.main_class,
            "cpw.mods.bootstraplauncher.BootstrapLauncher"
        );
        assert!(launch_metadata
            .classpath_entries
            .iter()
            .any(|entry| entry.contains("bootstraplauncher")));
        assert!(launch_metadata.game_arguments.iter().any(|arg| {
            matches!(
                arg,
                MinecraftArgument::String(value) if value == "--fml.neoForgeVersion"
            )
        }));
        assert!(launch_metadata.game_arguments.iter().any(|arg| {
            matches!(
                arg,
                MinecraftArgument::String(value) if value == "21.1.1"
            )
        }));

        let dependency_plan =
            build_modloader_dependency_download_plan_for_profile(&profile, &directories)
                .expect("dependency plan should build from live NeoForge metadata")
                .expect("live NeoForge metadata should produce dependencies");
        let dependency_urls = dependency_plan
            .items
            .iter()
            .map(|item| item.url.as_str())
            .collect::<Vec<_>>();
        assert!(
            dependency_urls
                .iter()
                .any(|url| url.contains("maven.neoforged.net")
                    && url.ends_with("/neoforge-21.1.1-universal.jar")),
            "live NeoForge dependency plan did not include the universal jar; urls: {dependency_urls:#?}"
        );
        assert!(dependency_urls.iter().any(|url| {
            url.contains("maven.neoforged.net") && url.contains("/net/neoforged/neoforge/21.1.1/")
        }));
        assert!(dependency_urls
            .iter()
            .any(|url| url.ends_with("/bootstraplauncher-2.0.2.jar")));
    }

    #[tokio::test]
    #[ignore = "downloads real NeoForge installer dependencies and resolves client processor Java command specs"]
    async fn live_neoforge_installer_processors_resolve_command_specs_from_real_jars() {
        let _smoke_root = LiveSmokeRoot::new();
        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let profile = ProfileSummary {
            id: "neoforge-live".to_owned(),
            name: "NeoForge Live".to_owned(),
            loader: ModLoader::Neoforge,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let installer_plan = build_modloader_download_plan_for_profile(&profile, &directories)
            .expect("live NeoForge installer plan should build from the seed catalog");
        execute_download_plan(&installer_plan)
            .await
            .expect("live NeoForge installer should download");
        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
            .expect("live NeoForge installer metadata should extract")
            .expect("NeoForge installer should produce metadata operation");

        let dependency_plan =
            build_modloader_dependency_download_plan_for_profile(&profile, &directories)
                .expect("dependency plan should build from live NeoForge metadata")
                .expect("live NeoForge metadata should produce dependencies");
        assert!(dependency_plan.items.iter().any(|item| {
            item.url
                == "https://maven.neoforged.net/releases/net/neoforged/installertools/jarsplitter/2.1.2/jarsplitter-2.1.2.jar"
        }));
        execute_download_plan(&dependency_plan)
            .await
            .expect("live NeoForge processor dependencies should download");

        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        ensure_live_managed_java_for_profile(&profile, &directories)
            .await
            .expect("managed Java should be available for live NeoForge processors");
        let processors =
            build_modloader_installer_processor_plan_for_profile(&profile, &settings, &directories)
                .expect("live NeoForge processor plans should build")
                .expect("live NeoForge metadata should include client processors");
        assert!(
            processors.len() >= 3,
            "expected several live NeoForge client processors, got {}",
            processors.len()
        );
        assert!(
            processors
                .iter()
                .all(|processor| processor.expected_outputs.is_empty()),
            "live NeoForge 21.1.1 processors route generated artifacts through installer data instead of output hashes"
        );
        let processor_args = processors
            .iter()
            .flat_map(|processor| processor.args.iter())
            .collect::<Vec<_>>();
        assert!(processor_args.iter().any(|arg| {
            arg.contains("cache")
                && arg.contains("libraries")
                && arg.contains("net/minecraft/client/1.21.1-20240808.144430/client-1.21.1-20240808.144430-slim.jar")
        }));
        assert!(processor_args.iter().any(|arg| {
            arg.contains("cache")
                && arg.contains("libraries")
                && arg.contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-client.jar")
        }));
        let installer_data_inputs = processors
            .iter()
            .flat_map(|processor| processor.args.iter())
            .filter(|arg| arg.contains("installer-data"))
            .collect::<Vec<_>>();
        assert!(
            !installer_data_inputs.is_empty(),
            "live NeoForge processor plans should reference installer data extracted from the jar"
        );
        assert!(installer_data_inputs
            .iter()
            .all(|arg| Path::new(arg).is_file()));
        let specs = build_modloader_installer_processor_command_specs_for_profile(
            &profile,
            &settings,
            &directories,
        )
        .expect("live NeoForge processor command specs should build")
        .expect("live NeoForge metadata should include client processors");

        assert_eq!(specs.len(), processors.len());
        assert!(specs.iter().any(|spec| {
            spec.args
                .iter()
                .any(|arg| arg == "net.neoforged.jarsplitter.ConsoleTool")
        }));
        assert!(specs.iter().any(|spec| {
            spec.args
                .iter()
                .any(|arg| arg == "net.neoforged.binarypatcher.ConsoleTool")
        }));
        assert!(specs.iter().all(|spec| {
            spec.args
                .iter()
                .all(|arg| !arg.contains('{') && !arg.contains('}'))
        }));
        assert!(specs.iter().all(|spec| spec
            .env
            .iter()
            .any(|env| env.key == "THEBOYSLAUNCHER_MODLOADER_PROCESSOR")));
    }

    #[tokio::test]
    #[ignore = "downloads live NeoForge, vanilla, and processor artifacts before launch preflight"]
    async fn live_neoforge_install_artifacts_pass_launch_preflight() {
        let _smoke_root = LiveSmokeRoot::new();
        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile = install_live_neoforge_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live NeoForge artifacts should install");

        let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
            .expect("installed NeoForge launch plan should build");
        assert!(launch_plan
            .arguments
            .iter()
            .any(|arg| arg == "cpw.mods.bootstraplauncher.BootstrapLauncher"));
        let command = build_process_command_spec(&launch_plan)
            .expect("installed NeoForge artifacts should pass launch preflight");
        assert!(command
            .args
            .iter()
            .any(|arg| arg == "cpw.mods.bootstraplauncher.BootstrapLauncher"));
        let classpath = launch_plan_argument_value(&launch_plan.arguments, "-cp")
            .expect("NeoForge launch plan should include a classpath");
        assert!(
            !classpath.contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar"),
            "NeoForge universal jar must stay off the classpath so the NeoForge PathBasedLocator can load it as the neoforge mod"
        );
        let module_path = launch_plan_argument_value(&launch_plan.arguments, "-p")
            .expect("NeoForge launch plan should include a module path");
        assert!(
            module_path.contains("cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar")
                && module_path
                    .contains("cpw/mods/securejarhandler/3.0.8/securejarhandler-3.0.8.jar"),
            "NeoForge launch plan should reference BootstrapLauncher module-path artifacts"
        );
    }

    #[tokio::test]
    #[ignore = "downloads live NeoForge artifacts, starts the real Minecraft Java process, verifies it survives startup, and stops it"]
    async fn live_neoforge_launch_process_survives_startup_and_can_stop() {
        let _smoke_root = LiveSmokeRoot::new();
        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile = install_live_neoforge_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live NeoForge artifacts should install");

        let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
            .expect("installed NeoForge launch plan should build");
        let command = build_process_command_spec(&launch_plan)
            .expect("installed NeoForge artifacts should pass launch preflight");
        let registry = ProcessRegistry::new();
        let process = registry
            .spawn(command)
            .expect("installed NeoForge Java process should spawn");
        let startup = registry
            .wait_for_startup(process.id, Duration::from_secs(20))
            .expect("startup wait should complete");

        if startup.state == ManagedProcessState::Exited {
            let output_tail = startup
                .output
                .iter()
                .rev()
                .take(120)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|line| format!("{:?}: {}", line.stream, line.line))
                .collect::<Vec<_>>()
                .join("\n");
            panic!(
                "NeoForge smoke process exited during startup with {:?}; output tail:\n{}",
                startup.exit_code, output_tail
            );
        }
        assert_eq!(startup.state, ManagedProcessState::Running);

        let stopped = registry
            .stop(startup.id)
            .expect("NeoForge process should stop cleanly after smoke");
        assert_eq!(stopped.state, ManagedProcessState::Exited);
    }

    async fn install_live_neoforge_artifacts_for_preflight(
        settings: &LauncherSettings,
        directories: &LauncherDirectories,
    ) -> Result<ProfileSummary> {
        let profile = ProfileSummary {
            id: "neoforge-live".to_owned(),
            name: "NeoForge Live".to_owned(),
            loader: ModLoader::Neoforge,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: Some(ProfileResolution {
                width: 1280,
                height: 720,
            }),
            default_server: None,
            java_runtime_override_path: None,
        };
        persist_installed_pack_profile(profile.clone())?;
        ensure_live_managed_java_for_profile(&profile, directories).await?;

        let vanilla_plan =
            build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
        execute_download_plan(&vanilla_plan).await?;
        extract_native_libraries_from_download_plan(&vanilla_plan)?;

        let installer_plan = build_modloader_download_plan_for_profile(&profile, directories)?;
        execute_download_plan(&installer_plan).await?;
        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, directories)?;
        if let Some(dependency_plan) =
            build_modloader_dependency_download_plan_for_profile(&profile, directories)?
        {
            execute_download_plan(&dependency_plan).await?;
        }
        execute_modloader_installer_processors_for_profile(&profile, settings, directories)?;

        Ok(profile)
    }

    #[tokio::test]
    #[ignore = "downloads live vanilla Minecraft artifacts, starts the real Java process, verifies it survives startup, and stops it"]
    async fn live_vanilla_launch_process_survives_startup_and_can_stop() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile = install_live_vanilla_artifacts_for_preflight(&directories, "1.21.8")
            .await
            .expect("live vanilla artifacts should install");

        let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
            .expect("installed vanilla launch plan should build");
        let command = build_process_command_spec(&launch_plan)
            .expect("installed vanilla artifacts should preflight");
        assert!(command
            .args
            .iter()
            .any(|arg| arg == "net.minecraft.client.main.Main"));

        let registry = ProcessRegistry::new();
        let process = registry
            .spawn(command)
            .expect("installed vanilla Java process should spawn");
        let startup = registry
            .wait_for_startup(process.id, Duration::from_secs(20))
            .expect("startup wait should complete");

        if startup.state == ManagedProcessState::Exited {
            let output_tail = startup
                .output
                .iter()
                .rev()
                .take(120)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|line| format!("{:?}: {}", line.stream, line.line))
                .collect::<Vec<_>>()
                .join("\n");
            panic!(
                "Vanilla smoke process exited during startup with {:?}; output tail:\n{}",
                startup.exit_code, output_tail
            );
        }
        assert_eq!(startup.state, ManagedProcessState::Running);

        let stopped = registry
            .stop(startup.id)
            .expect("vanilla process should stop cleanly after smoke");
        assert_eq!(stopped.state, ManagedProcessState::Exited);
    }

    #[tokio::test]
    #[ignore = "downloads live vanilla Minecraft artifacts, deletes the managed profile instance, and verifies shared cache is retained"]
    async fn live_vanilla_delete_removes_profile_data_but_keeps_shared_cache() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile = install_live_vanilla_artifacts_for_preflight(&directories, "1.21.8")
            .await
            .expect("live vanilla artifacts should install");

        let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
            .expect("installed vanilla launch plan should build");
        build_process_command_spec(&launch_plan)
            .expect("installed vanilla artifacts should preflight");

        let profile_dir = PathBuf::from(&directories.data_dir)
            .join("profiles")
            .join(&profile.id);
        fs::create_dir_all(&profile_dir).expect("profile directory should create");
        let profile_options = profile_dir.join("options.txt");
        fs::write(&profile_options, b"live vanilla profile data")
            .expect("profile-owned file should write");
        assert!(profile_dir.is_dir());
        assert!(profile_options.is_file());

        let assets_dir = launch_plan_argument_value(&launch_plan.arguments, "--assetsDir")
            .expect("launch plan should include assets directory");
        let asset_index = launch_plan_argument_value(&launch_plan.arguments, "--assetIndex")
            .expect("launch plan should include asset index");
        let shared_asset_index = PathBuf::from(assets_dir)
            .join("indexes")
            .join(format!("{asset_index}.json"));
        assert!(shared_asset_index.is_file());
        let cache_dir = PathBuf::from(&directories.cache_dir);
        let client_jar = cache_dir
            .join("versions")
            .join(&profile.game_version)
            .join("client.jar");
        assert!(client_jar.is_file());

        let deleted = delete_profile(DeleteProfileRequest {
            id: profile.id.clone(),
        })
        .expect("live vanilla profile should delete");
        let profiles = load_profiles().expect("profiles should reload after delete");

        assert_eq!(deleted.id, profile.id);
        assert!(!profiles.iter().any(|saved| saved.id == profile.id));
        assert!(!profile_dir.exists());
        assert!(!profile_options.exists());
        assert!(shared_asset_index.is_file());
        assert!(client_jar.is_file());
    }

    #[tokio::test]
    #[ignore = "downloads and launches the vanilla Minecraft version from THEBOYS_VANILLA_COMPAT_VERSION, then stops it"]
    async fn live_vanilla_compat_version_launch_process_survives_startup_and_can_stop() {
        let _smoke_root = LiveSmokeRoot::new();
        let version = env::var("THEBOYS_VANILLA_COMPAT_VERSION")
            .expect("THEBOYS_VANILLA_COMPAT_VERSION must be set");
        assert!(
            !version.trim().is_empty(),
            "THEBOYS_VANILLA_COMPAT_VERSION must not be blank"
        );

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile = install_live_vanilla_artifacts_for_preflight(&directories, version.trim())
            .await
            .expect("live vanilla compatibility artifacts should install");

        let launch_plan = if env::var("THEBOYS_VANILLA_COMPAT_AUTH").as_deref() == Ok("stored") {
            let stored_session = load_minecraft_session()
                .expect("stored Minecraft session should load")
                .expect(
                    "stored Minecraft session should exist for stored-auth compatibility smoke",
                );
            build_stored_authenticated_launch_plan(
                &profile.id,
                &settings,
                &directories,
                &stored_session,
                None,
            )
            .expect("installed vanilla compatibility stored-auth launch plan should build")
        } else {
            build_offline_launch_plan(&profile.id, &settings, &directories)
                .expect("installed vanilla compatibility launch plan should build")
        };
        let command = build_process_command_spec(&launch_plan)
            .expect("installed vanilla compatibility artifacts should preflight");

        let registry = ProcessRegistry::new();
        let process = registry
            .spawn(command)
            .expect("installed vanilla compatibility Java process should spawn");
        let startup = registry
            .wait_for_startup(process.id, Duration::from_secs(20))
            .expect("startup wait should complete");

        if startup.state == ManagedProcessState::Exited {
            let output_tail = startup
                .output
                .iter()
                .rev()
                .take(120)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|line| format!("{:?}: {}", line.stream, line.line))
                .collect::<Vec<_>>()
                .join("\n");
            panic!(
                "Vanilla compatibility smoke for {} exited during startup with {:?}; output tail:\n{}",
                version, startup.exit_code, output_tail
            );
        }
        assert_eq!(startup.state, ManagedProcessState::Running);

        let stopped = registry
            .stop(startup.id)
            .expect("vanilla compatibility process should stop cleanly after smoke");
        assert_eq!(stopped.state, ManagedProcessState::Exited);
    }

    async fn install_live_vanilla_artifacts_for_preflight(
        directories: &LauncherDirectories,
        game_version: &str,
    ) -> Result<ProfileSummary> {
        let safe_profile_id = game_version
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() {
                    character.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_owned();
        let profile = ProfileSummary {
            id: format!("vanilla-{safe_profile_id}"),
            name: format!("Vanilla {game_version}"),
            loader: ModLoader::Vanilla,
            game_version: game_version.to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: Some(ProfileResolution {
                width: 1280,
                height: 720,
            }),
            default_server: None,
            java_runtime_override_path: None,
        };
        persist_installed_pack_profile(profile.clone())?;

        let vanilla_plan =
            build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
        execute_download_plan(&vanilla_plan).await?;
        extract_native_libraries_from_download_plan(&vanilla_plan)?;
        ensure_live_managed_java_for_profile(&profile, directories).await?;

        Ok(profile)
    }

    async fn ensure_live_managed_java_for_profile(
        profile: &ProfileSummary,
        directories: &LauncherDirectories,
    ) -> Result<()> {
        let cached_version_details =
            load_cached_minecraft_version_details(&profile.game_version, directories)?;
        let required_java = required_java_major_for_profile_version(
            &profile.game_version,
            cached_version_details.as_ref(),
        );
        if select_java_runtime(&discover_java_runtimes(), required_java).is_some() {
            return Ok(());
        }

        let manifest = fetch_recommended_java_runtime_manifest().await?;
        let runtime = manifest
            .iter()
            .filter(|entry| entry.major_version >= required_java)
            .min_by_key(|entry| entry.major_version)
            .ok_or_else(|| {
                anyhow!(
                    "no recommended Java runtime satisfies Minecraft {} requirement Java {}",
                    profile.game_version,
                    required_java
                )
            })?;
        let request = java_runtime_request_from_manifest_entry(runtime);
        let plan = build_managed_java_runtime_download_plan(request, directories)?;
        execute_download_plan(&plan).await?;
        execute_managed_java_runtime_install(&plan)?;

        ensure!(
            select_java_runtime(&discover_java_runtimes(), required_java).is_some(),
            "managed Java runtime install did not produce a Java {}+ executable",
            required_java
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "downloads full live WinterPack vanilla, packwiz, Forge, and mod artifacts before launch preflight"]
    async fn live_winterpack_install_artifacts_pass_launch_preflight() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        install_live_winterpack_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live WinterPack artifacts should install");

        let launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
            .expect("installed WinterPack launch plan should build");
        let command =
            build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");

        assert_eq!(command.executable, launch_plan.java_executable);
        assert!(command
            .args
            .iter()
            .any(|arg| arg == "cpw.mods.bootstraplauncher.BootstrapLauncher"));
    }

    #[tokio::test]
    #[ignore = "downloads full live WinterPack artifacts, deletes a Forge dependency, repairs it, and verifies launch preflight"]
    async fn live_winterpack_repair_restores_deleted_launch_dependency() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let profile = install_live_winterpack_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live WinterPack artifacts should install");
        let launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
            .expect("installed WinterPack launch plan should build");
        build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");

        let deleted_dependency =
            live_winterpack_fmlloader_classpath_entry(&launch_plan).expect("fmlloader is required");
        fs::remove_file(&deleted_dependency).expect("dependency should be removable");
        let missing_error = build_process_command_spec(&launch_plan)
            .expect_err("deleted dependency should fail launch preflight");
        assert!(
            missing_error.to_string().contains("fmlloader"),
            "missing dependency error should mention fmlloader: {missing_error}"
        );

        let vanilla_plan = build_vanilla_download_plan(Some(&profile.game_version), &directories)
            .await
            .expect("repair vanilla download plan should build");
        execute_download_plan(&vanilla_plan)
            .await
            .expect("repair vanilla artifacts should download");
        extract_native_libraries_from_download_plan(&vanilla_plan)
            .expect("repair native libraries should extract");
        let auxiliary_plan = fetch_repair_auxiliary_download_plan_for_profile_with_remote_catalog(
            &profile,
            &directories,
        )
        .await
        .expect("WinterPack repair auxiliary plan should build");
        execute_live_winterpack_auxiliary_artifacts(
            &profile,
            &settings,
            &directories,
            &auxiliary_plan,
        )
        .await
        .expect("repair auxiliary artifacts should download and process");

        let repaired_launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
            .expect("repaired WinterPack launch plan should build");
        build_process_command_spec(&repaired_launch_plan)
            .expect("repair should restore deleted launch dependency");
    }

    #[test]
    #[ignore = "requires an existing live smoke root with installed WinterPack artifacts and a stored Microsoft/Minecraft session"]
    fn live_winterpack_stored_authenticated_command_uses_saved_session() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let stored_session = load_minecraft_session()
            .expect("stored Minecraft session should load")
            .expect("stored Minecraft session should exist");
        let server = ServerLaunchTarget {
            name: Some("The Cabin".to_owned()),
            address: "play.theboys.example".to_owned(),
            port: Some(25565),
        };

        let launch_plan = build_stored_authenticated_launch_plan(
            "winterpack",
            &settings,
            &directories,
            &stored_session,
            Some(&server),
        )
        .expect("stored authenticated WinterPack launch plan should build");
        let command =
            build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");

        assert!(command
            .args
            .windows(2)
            .any(|pair| pair[0] == "--username" && pair[1] == stored_session.session.username));
        assert!(command.args.windows(2).any(|pair| pair[0] == "--uuid"
            && pair[1] == stored_session.session.uuid.simple().to_string()));
        assert!(command.args.windows(2).any(|pair| {
            pair[0] == "--accessToken"
                && pair[1] == stored_session.session.access_token
                && !pair[1].starts_with("dpapi:")
        }));
        assert!(command
            .args
            .windows(2)
            .any(|pair| pair[0] == "--server" && pair[1] == "play.theboys.example"));
        assert!(command
            .args
            .windows(2)
            .any(|pair| pair[0] == "--port" && pair[1] == "25565"));
    }

    #[test]
    #[ignore = "requires an existing live smoke root with installed WinterPack artifacts and a stored Microsoft/Minecraft session, then starts real Java"]
    fn live_winterpack_stored_authenticated_launch_process_survives_startup_and_can_stop() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        let stored_session = load_minecraft_session()
            .expect("stored Minecraft session should load")
            .expect("stored Minecraft session should exist");
        let server = ServerLaunchTarget {
            name: Some("The Cabin".to_owned()),
            address: "play.theboys.example".to_owned(),
            port: Some(25565),
        };

        let launch_plan = build_stored_authenticated_launch_plan(
            "winterpack",
            &settings,
            &directories,
            &stored_session,
            Some(&server),
        )
        .expect("stored authenticated WinterPack launch plan should build");
        let command =
            build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");
        assert!(command.args.windows(2).any(|pair| {
            pair[0] == "--accessToken"
                && pair[1] == stored_session.session.access_token
                && !pair[1].starts_with("dpapi:")
        }));
        assert!(command
            .args
            .windows(2)
            .any(|pair| pair[0] == "--server" && pair[1] == "play.theboys.example"));

        let registry = ProcessRegistry::new();
        let process = registry
            .spawn(command)
            .expect("stored authenticated WinterPack Java process should spawn");
        let startup = registry
            .wait_for_startup(process.id, Duration::from_secs(20))
            .expect("startup wait should complete");

        if startup.state == ManagedProcessState::Exited {
            let output_tail = startup
                .output
                .iter()
                .rev()
                .take(120)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|line| format!("{:?}: {}", line.stream, line.line))
                .collect::<Vec<_>>()
                .join("\n");
            panic!(
                "stored authenticated WinterPack process exited during startup with {:?}; output tail:\n{}",
                startup.exit_code, output_tail
            );
        }
        assert_eq!(startup.state, ManagedProcessState::Running);

        let stopped = registry
            .stop(startup.id)
            .expect("stored authenticated WinterPack process should stop cleanly after smoke");
        assert_eq!(stopped.state, ManagedProcessState::Exited);
    }

    #[tokio::test]
    #[ignore = "downloads full live WinterPack artifacts, starts the real Minecraft Java process, verifies it survives startup, and stops it"]
    async fn live_winterpack_launch_process_survives_startup_and_can_stop() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        install_live_winterpack_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live WinterPack artifacts should install");

        let launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
            .expect("installed WinterPack launch plan should build");
        let command =
            build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");
        let registry = ProcessRegistry::new();
        let process = registry
            .spawn(command)
            .expect("installed WinterPack Java process should spawn");
        let startup = registry
            .wait_for_startup(process.id, Duration::from_secs(20))
            .expect("startup wait should complete");

        if startup.state == ManagedProcessState::Exited {
            let output_tail = startup
                .output
                .iter()
                .rev()
                .take(120)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|line| format!("{:?}: {}", line.stream, line.line))
                .collect::<Vec<_>>()
                .join("\n");
            panic!(
                "WinterPack process exited during startup with {:?}; output tail:\n{}",
                startup.exit_code, output_tail
            );
        }
        assert_eq!(startup.state, ManagedProcessState::Running);

        let stopped = registry
            .stop(startup.id)
            .expect("WinterPack process should stop cleanly after smoke");
        assert_eq!(stopped.state, ManagedProcessState::Exited);
    }

    #[tokio::test]
    #[ignore = "downloads full live WinterPack artifacts, deletes the managed profile instance, and verifies shared cache is retained"]
    async fn live_winterpack_delete_removes_profile_data_but_keeps_shared_cache() {
        let _smoke_root = LiveSmokeRoot::new();

        let directories = prepare_launcher_directories().expect("isolated directories prepare");
        let settings = load_settings().expect("isolated settings load");
        install_live_winterpack_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live WinterPack artifacts should install");

        let launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
            .expect("installed WinterPack launch plan should build");
        build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");

        let profile_dir = PathBuf::from(&directories.data_dir).join("profiles/winterpack");
        let pack_manifest = profile_dir.join("pack.toml");
        assert!(pack_manifest.is_file());

        let assets_dir = launch_plan_argument_value(&launch_plan.arguments, "--assetsDir")
            .expect("launch plan should include assets directory");
        let asset_index = launch_plan_argument_value(&launch_plan.arguments, "--assetIndex")
            .expect("launch plan should include asset index");
        let shared_asset_index = PathBuf::from(assets_dir)
            .join("indexes")
            .join(format!("{asset_index}.json"));
        assert!(shared_asset_index.is_file());
        let cache_dir = PathBuf::from(&directories.cache_dir);

        let deleted = delete_profile(DeleteProfileRequest {
            id: "winterpack".to_owned(),
        })
        .expect("live WinterPack profile should delete");
        let profiles = load_profiles().expect("profiles should reload after delete");

        assert_eq!(deleted.id, "winterpack");
        assert!(!profiles.iter().any(|profile| profile.id == "winterpack"));
        assert!(!profile_dir.exists());
        assert!(shared_asset_index.is_file());
        assert!(cache_dir.join("versions").is_dir());
    }

    async fn install_live_winterpack_artifacts_for_preflight(
        settings: &LauncherSettings,
        directories: &LauncherDirectories,
    ) -> Result<ProfileSummary> {
        let profile = fetch_pack_install_profile_with_remote_catalog("winterpack").await?;
        persist_installed_pack_profile(profile.clone())?;

        let vanilla_plan =
            build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
        execute_download_plan(&vanilla_plan).await?;
        extract_native_libraries_from_download_plan(&vanilla_plan)?;

        let auxiliary_plan =
            fetch_install_auxiliary_download_plan_for_pack_profile_with_remote_catalog(
                &profile,
                directories,
            )
            .await?;
        execute_live_winterpack_auxiliary_artifacts(
            &profile,
            settings,
            directories,
            &auxiliary_plan,
        )
        .await?;

        Ok(profile)
    }

    async fn execute_live_winterpack_auxiliary_artifacts(
        profile: &ProfileSummary,
        settings: &LauncherSettings,
        directories: &LauncherDirectories,
        auxiliary_plan: &DownloadPlan,
    ) -> Result<()> {
        if let Some(direct_pack_plan) = direct_pack_file_download_plan(auxiliary_plan)? {
            execute_download_plan(&direct_pack_plan).await?;
        }
        if let Some(metafile_plan) = fetch_packwiz_metafile_download_plan(auxiliary_plan).await? {
            execute_download_plan(&metafile_plan).await?;
        }

        let metadata_plan = DownloadPlan {
            version_id: format!("{}-modloader-artifacts", profile.id),
            items: auxiliary_plan
                .items
                .iter()
                .filter(|item| {
                    matches!(
                        item.kind,
                        DownloadKind::ModLoaderMetadata | DownloadKind::ModLoaderInstaller
                    )
                })
                .cloned()
                .collect(),
        };
        execute_download_plan(&metadata_plan).await?;
        extract_modloader_installer_metadata_for_profile(profile, &metadata_plan, directories)?;
        if let Some(dependency_plan) =
            build_modloader_dependency_download_plan_for_profile(profile, directories)?
        {
            execute_download_plan(&dependency_plan).await?;
        }
        execute_modloader_installer_processors_for_profile(profile, settings, directories)?;
        Ok(())
    }

    fn live_winterpack_fmlloader_classpath_entry(launch_plan: &LaunchPlan) -> Option<PathBuf> {
        let classpath = launch_plan_argument_value(&launch_plan.arguments, "-cp")?;
        classpath_entries(&classpath)
            .into_iter()
            .find(|entry| entry.contains("fmlloader") && entry.ends_with(".jar"))
            .map(PathBuf::from)
    }

    #[test]
    fn packwiz_pack_toml_parses_standard_manifest_versions() {
        let pack = parse_packwiz_pack_toml(
            r#"name = "WinterPack"
author = "Dylan"
version = "2.3.7"
pack-format = "packwiz:1.1.0"

[index]
file = "index.toml"
hash-format = "sha256"
hash = "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701"

[versions]
forge = "47.4.0"
minecraft = "1.20.1"
"#,
        )
        .expect("pack.toml should parse");

        assert_eq!(pack.name.as_deref(), Some("WinterPack"));
        assert_eq!(pack.author.as_deref(), Some("Dylan"));
        assert_eq!(pack.pack_version, "2.3.7");
        assert_eq!(pack.pack_format.as_deref(), Some("packwiz:1.1.0"));
        assert_eq!(pack.minecraft_version, "1.20.1");
        assert_eq!(pack.loader, ModLoader::Forge);
        assert_eq!(pack.loader_version.as_deref(), Some("47.4.0"));
        assert_eq!(pack.index_file.as_deref(), Some("index.toml"));
        assert_eq!(pack.index_hash_format.as_deref(), Some("sha256"));
    }

    #[test]
    fn packwiz_pack_toml_rejects_multiple_modloaders() {
        assert!(parse_packwiz_pack_toml(
            r#"version = "1.0.0"

[versions]
minecraft = "1.20.1"
forge = "47.4.0"
fabric = "0.16.10"
"#,
        )
        .is_err());
    }

    #[test]
    fn packwiz_index_toml_parses_file_entries() {
        let index = parse_packwiz_index_toml(
            r#"hash-format = "sha256"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

[[files]]
file = "mods/example.pw.toml"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
alias = "mods/example.jar"
metafile = true
preserve = true
"#,
        )
        .expect("index should parse");

        assert_eq!(index.hash_format, "sha256");
        assert_eq!(index.files.len(), 2);
        assert_eq!(index.files[0].file, "config/example.toml");
        assert_eq!(index.files[1].alias.as_deref(), Some("mods/example.jar"));
        assert!(index.files[1].metafile);
        assert!(index.files[1].preserve);
    }

    #[test]
    fn packwiz_index_toml_rejects_escaping_file_paths() {
        assert!(parse_packwiz_index_toml(
            r#"hash-format = "sha256"

[[files]]
file = "../escape.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
        )
        .is_err());
    }

    #[tokio::test]
    async fn packwiz_index_fetch_rejects_pack_manifest_hash_mismatch() {
        let index_body = r#"hash-format = "sha256"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#;
        let (pack_url, request_count) =
            serve_http_responses(vec![http_response("200 OK", index_body)]);
        let pack_info = PackwizPackInfo {
            name: Some("WinterPack".to_owned()),
            author: None,
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "1.20.1".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: Some("index.toml".to_owned()),
            index_hash_format: Some("sha256".to_owned()),
            index_hash: Some(
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
            ),
        };

        let error = fetch_packwiz_index(&format!("{pack_url}/pack.toml"), &pack_info)
            .await
            .expect_err("index hash mismatch should fail before parsing plan files");

        assert!(
            error.to_string().contains("sha256 mismatch"),
            "expected index hash mismatch error, got {error:#}"
        );
        assert_eq!(request_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn packwiz_index_download_plan_resolves_manifest_index_and_files() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let catalog = ModpackCatalogEntry {
            id: "winterpack".to_owned(),
            display_name: Some("WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
            instance_name: "WinterPack".to_owned(),
            description: None,
            author: None,
            tags: Vec::new(),
            last_updated: None,
            category: None,
            min_ram: None,
            recommended_ram: None,
            default_server: None,
            changelog: None,
            default: false,
        };
        let pack = PackwizPackInfo {
            name: Some("WinterPack".to_owned()),
            author: None,
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "1.20.1".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: Some("index.toml".to_owned()),
            index_hash_format: Some("sha256".to_owned()),
            index_hash: Some(
                "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701".to_owned(),
            ),
        };
        let index = parse_packwiz_index_toml(
            r#"hash-format = "sha256"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

[[files]]
file = "mods/example.pw.toml"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
alias = "mods/example.jar"
metafile = true
"#,
        )
        .expect("index should parse");

        let plan =
            build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
                .expect("download plan should build");

        assert_eq!(plan.version_id, "winterpack");
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/pack.toml"
            && item.url == "https://modpacks.dylan.lol/winterpack-modpack/pack.toml"));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/index.toml"
            && item.url == "https://modpacks.dylan.lol/winterpack-modpack/index.toml"
            && item.sha256.as_deref()
                == Some("e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701")));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/config/example.toml"
            && item.url == "https://modpacks.dylan.lol/winterpack-modpack/config/example.toml"
            && item.sha256.as_deref()
                == Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/mods/example.jar"
            && item.url == "https://modpacks.dylan.lol/winterpack-modpack/mods/example.pw.toml"));
    }

    #[test]
    fn packwiz_index_download_plan_marks_preserved_files() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let catalog = ModpackCatalogEntry {
            id: "winterpack".to_owned(),
            display_name: Some("WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
            instance_name: "WinterPack".to_owned(),
            description: None,
            author: None,
            tags: Vec::new(),
            last_updated: None,
            category: None,
            min_ram: None,
            recommended_ram: None,
            default_server: None,
            changelog: None,
            default: false,
        };
        let pack = PackwizPackInfo {
            name: Some("WinterPack".to_owned()),
            author: None,
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "1.20.1".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: Some("index.toml".to_owned()),
            index_hash_format: Some("sha256".to_owned()),
            index_hash: Some(
                "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701".to_owned(),
            ),
        };
        let index = parse_packwiz_index_toml(
            r#"hash-format = "sha256"

[[files]]
file = "config/user-options.txt"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
preserve = true
"#,
        )
        .expect("index should parse");

        let plan =
            build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
                .expect("download plan should build");

        let preserved = plan
            .items
            .iter()
            .find(|item| item.destination == "C:/data/profiles/winterpack/config/user-options.txt")
            .expect("preserved config should be planned");
        assert_eq!(preserved.kind, DownloadKind::PreservedPackFile);
        assert_eq!(
            preserved.sha256.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }

    #[test]
    fn packwiz_index_download_plan_preserves_sha1_hashes() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let catalog = ModpackCatalogEntry {
            id: "winterpack".to_owned(),
            display_name: Some("WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
            instance_name: "WinterPack".to_owned(),
            description: None,
            author: None,
            tags: Vec::new(),
            last_updated: None,
            category: None,
            min_ram: None,
            recommended_ram: None,
            default_server: None,
            changelog: None,
            default: false,
        };
        let pack = PackwizPackInfo {
            name: Some("WinterPack".to_owned()),
            author: None,
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "1.20.1".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: Some("index.toml".to_owned()),
            index_hash_format: Some("sha1".to_owned()),
            index_hash: Some("1111111111111111111111111111111111111111".to_owned()),
        };
        let index = parse_packwiz_index_toml(
            r#"hash-format = "sha1"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
        )
        .expect("sha1 index should parse");

        let plan =
            build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
                .expect("download plan should build");

        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/index.toml"
            && item.sha1.as_deref() == Some("1111111111111111111111111111111111111111")
            && item.sha256.is_none()));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/config/example.toml"
            && item.sha1.as_deref() == Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            && item.sha256.is_none()));
    }

    #[test]
    fn packwiz_index_download_plan_preserves_sha512_and_md5_hashes() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let catalog = ModpackCatalogEntry {
            id: "winterpack".to_owned(),
            display_name: Some("WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
            instance_name: "WinterPack".to_owned(),
            description: None,
            author: None,
            tags: Vec::new(),
            last_updated: None,
            category: None,
            min_ram: None,
            recommended_ram: None,
            default_server: None,
            changelog: None,
            default: false,
        };
        let pack = PackwizPackInfo {
            name: Some("WinterPack".to_owned()),
            author: None,
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "1.20.1".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: Some("index.toml".to_owned()),
            index_hash_format: Some("md5".to_owned()),
            index_hash: Some("0123456789abcdef0123456789abcdef".to_owned()),
        };
        let index = parse_packwiz_index_toml(
            r#"hash-format = "sha512"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
        )
        .expect("sha512 index should parse");

        let plan =
            build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
                .expect("download plan should build");

        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/index.toml"
            && item.md5.as_deref() == Some("0123456789abcdef0123456789abcdef")
            && item.sha1.is_none()
            && item.sha256.is_none()
            && item.sha512.is_none()));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/config/example.toml"
            && item.sha512.as_deref()
                == Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            && item.sha1.is_none()
            && item.sha256.is_none()
            && item.md5.is_none()));
    }

    #[test]
    fn packwiz_index_download_plan_preserves_murmur2_hashes() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let catalog = ModpackCatalogEntry {
            id: "winterpack".to_owned(),
            display_name: Some("WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
            instance_name: "WinterPack".to_owned(),
            description: None,
            author: None,
            tags: Vec::new(),
            last_updated: None,
            category: None,
            min_ram: None,
            recommended_ram: None,
            default_server: None,
            changelog: None,
            default: false,
        };
        let pack = PackwizPackInfo {
            name: Some("WinterPack".to_owned()),
            author: None,
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "1.20.1".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: Some("index.toml".to_owned()),
            index_hash_format: Some("murmur2".to_owned()),
            index_hash: Some("1234567890".to_owned()),
        };
        let index = parse_packwiz_index_toml(
            r#"hash-format = "murmur2"

[[files]]
file = "mods/example.jar"
hash = "987654321"
"#,
        )
        .expect("murmur2 index should parse");

        let plan =
            build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
                .expect("download plan should build");

        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/index.toml"
            && item.murmur2.as_deref() == Some("1234567890")
            && item.sha1.is_none()
            && item.sha256.is_none()
            && item.sha512.is_none()
            && item.md5.is_none()));
        assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/mods/example.jar"
            && item.murmur2.as_deref() == Some("987654321")
            && item.sha1.is_none()
            && item.sha256.is_none()
            && item.sha512.is_none()
            && item.md5.is_none()));
    }

    #[test]
    fn pack_profile_uses_catalog_and_packwiz_metadata() {
        let catalog = ModpackCatalogEntry {
            id: "winterpack".to_owned(),
            display_name: Some("WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
            instance_name: "WinterPack".to_owned(),
            description: Some("Official WinterPack release".to_owned()),
            author: Some("Dylan".to_owned()),
            tags: vec!["featured".to_owned()],
            last_updated: Some("10/30/2025".to_owned()),
            category: Some("themed".to_owned()),
            min_ram: Some(4096),
            recommended_ram: Some(6144),
            default_server: None,
            changelog: Some("Version 2.0.2".to_owned()),
            default: true,
        };
        let pack = PackwizPackInfo {
            name: Some("Pack TOML Name".to_owned()),
            author: Some("Dylan".to_owned()),
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "1.20.1".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: Some("index.toml".to_owned()),
            index_hash_format: Some("sha256".to_owned()),
            index_hash: Some(
                "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701".to_owned(),
            ),
        };

        let profile = pack_profile_from_catalog_entry_and_pack_info(&catalog, &pack)
            .expect("profile should build");

        assert_eq!(profile.id, "winterpack");
        assert_eq!(profile.name, "WinterPack");
        assert_eq!(profile.loader, ModLoader::Forge);
        assert_eq!(profile.game_version, "1.20.1");
        assert_eq!(profile.installed_pack_version.as_deref(), Some("2.3.7"));
        assert_eq!(profile.memory_mb, 6144);
    }

    #[test]
    fn pack_profile_rejects_invalid_packwiz_minecraft_version() {
        let catalog = ModpackCatalogEntry {
            id: "winterpack".to_owned(),
            display_name: Some("WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
            instance_name: "WinterPack".to_owned(),
            description: None,
            author: None,
            tags: Vec::new(),
            last_updated: None,
            category: None,
            min_ram: None,
            recommended_ram: None,
            default_server: None,
            changelog: None,
            default: false,
        };
        let pack = PackwizPackInfo {
            name: Some("WinterPack".to_owned()),
            author: None,
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "not-a-version".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: None,
            index_hash_format: None,
            index_hash: None,
        };

        assert!(pack_profile_from_catalog_entry_and_pack_info(&catalog, &pack).is_err());
    }

    #[test]
    fn profile_repair_version_comes_from_profile_catalog() {
        let profiles = vec![ProfileSummary {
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
        }];

        let version = profile_game_version_from_profiles("latest-release", &profiles).unwrap();

        assert_eq!(version, "1.21.8");
    }

    #[test]
    fn install_pack_rejects_unknown_packs() {
        assert!(plan_install_pack("missing-pack").is_err());
        assert!(install_pack("missing-pack").is_err());
    }

    #[test]
    fn offline_launch_plan_uses_profile_settings_and_directories() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/Users/test/AppData/Roaming/TheBoysLauncher".to_owned(),
            config_dir: "C:/Users/test/AppData/Roaming/TheBoysLauncher/config".to_owned(),
            cache_dir: "C:/Users/test/AppData/Local/TheBoysLauncher/cache".to_owned(),
            log_dir: "C:/Users/test/AppData/Roaming/TheBoysLauncher/logs".to_owned(),
        };

        let plan =
            build_offline_launch_plan("winterpack", &settings, &directories).expect("plan builds");

        assert_eq!(plan.profile_name, "WinterPack");
        assert_eq!(plan.memory_mb, 6144);
        assert!(plan.arguments.contains(&"--username".to_owned()));
        assert!(plan.arguments.contains(&"Builder".to_owned()));
        assert!(plan.working_dir.ends_with("/profiles/winterpack"));
        assert_eq!(
            launch_argument_value(&plan.arguments, "--gameDir").as_deref(),
            Some("C:/Users/test/AppData/Roaming/TheBoysLauncher/profiles/winterpack")
        );
        assert_eq!(
            launch_argument_value(&plan.arguments, "--assetsDir").as_deref(),
            Some("C:/Users/test/AppData/Local/TheBoysLauncher/cache/assets")
        );
        let classpath = launch_argument_value(&plan.arguments, "-cp").expect("classpath exists");
        assert!(classpath.contains(
            "C:/Users/test/AppData/Local/TheBoysLauncher/cache/versions/1.20.1/client.jar"
        ));
        assert!(classpath.contains("C:/Users/test/AppData/Local/TheBoysLauncher/cache/libraries/*"));
    }

    #[test]
    fn launch_plan_uses_profile_jvm_args_resolution_and_default_server() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: Some("Yesterday".to_owned()),
            memory_mb: 6144,
            jvm_args: vec!["-Dtheboyslauncher.pack=winterpack".to_owned()],
            resolution: Some(ProfileResolution {
                width: 1280,
                height: 720,
            }),
            default_server: Some(ServerLaunchTarget {
                name: Some("The Cabin".to_owned()),
                address: "play.theboys.example".to_owned(),
                port: Some(25565),
            }),
            java_runtime_override_path: None,
        };

        let plan = build_launch_plan_for_profile(&profile, &settings, &directories, None, None)
            .expect("plan builds");

        assert!(plan
            .arguments
            .contains(&"-Dtheboyslauncher.pack=winterpack".to_owned()));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--width" && pair[1] == "1280"));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--height" && pair[1] == "720"));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--server" && pair[1] == "play.theboys.example"));
    }

    #[test]
    fn launch_plan_can_use_minecraft_version_json_arguments_and_main_class() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "vanilla-1218".to_owned(),
            name: "Vanilla 1.21.8".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: vec!["-Dcustom=true".to_owned()],
            resolution: Some(ProfileResolution {
                width: 1280,
                height: 720,
            }),
            default_server: None,
            java_runtime_override_path: None,
        };
        let details = minecraft_details_fixture();

        let plan = build_launch_plan_for_profile_with_version_details(
            &profile,
            &settings,
            &directories,
            None,
            None,
            Some(&details),
        )
        .expect("metadata launch plan should build");

        assert!(plan.arguments.contains(&"-Dcustom=true".to_owned()));
        assert!(plan
            .arguments
            .contains(&"com.example.minecraft.Main".to_owned()));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--username" && pair[1] == "Builder"));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--gameDir" && pair[1] == "C:/data/profiles/vanilla-1218"));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--width" && pair[1] == "1280"));
        let classpath = launch_argument_value(&plan.arguments, "-cp").expect("classpath exists");
        assert!(classpath.contains("C:/cache/libraries/com/example/core/1.0.0/core-1.0.0.jar"));
        assert!(!classpath.contains("lwjgl-glfw-3.3.1-natives-windows.jar"));
        assert!(classpath.contains("C:/cache/versions/1.21.8/client.jar"));
        assert!(!classpath.contains("libraries/*"));
        let has_windows_native_path = plan
            .arguments
            .iter()
            .any(|argument| argument == "-Djava.library.path=C:/cache/natives/1.21.8");
        assert_eq!(has_windows_native_path, cfg!(windows));
    }

    #[test]
    fn launch_plan_prepends_modern_jna_for_old_narrator_snapshots() {
        let _java = JavaRuntimeDiscoveryGuard::java_8();
        let settings = LauncherSettings {
            max_memory_mb: 4096,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "vanilla-17w17a".to_owned(),
            name: "Vanilla 17w17a".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "17w17a".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let mut details = minecraft_details_fixture();
        details.id = "17w17a".to_owned();
        details.libraries.push(
            serde_json::from_str(
                r#"{
                  "name": "net.java.dev.jna:jna:4.2.2",
                  "downloads": {
                    "artifact": {
                      "path": "net/java/dev/jna/jna/4.2.2/jna-4.2.2.jar",
                      "sha1": "old-jna-sha",
                      "size": 1137286,
                      "url": "https://libraries.minecraft.net/net/java/dev/jna/jna/4.2.2/jna-4.2.2.jar"
                    }
                  }
                }"#,
            )
            .expect("old JNA library should deserialize"),
        );

        let plan = build_launch_plan_for_profile_with_version_details(
            &profile,
            &settings,
            &directories,
            None,
            None,
            Some(&details),
        )
        .expect("launch plan should build");
        let classpath = launch_argument_value(&plan.arguments, "-cp").expect("classpath exists");
        let first_entry = classpath_entries(&classpath)
            .into_iter()
            .next()
            .expect("classpath should have entries");

        assert_eq!(
            first_entry,
            "cache/libraries/net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar"
        );
    }

    #[test]
    fn launch_plan_uses_legacy_minecraft_arguments_string() {
        let _java = JavaRuntimeDiscoveryGuard::java_8();
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "legacy-vanilla".to_owned(),
            name: "Legacy Vanilla".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "1.7.10".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 2048,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let mut details = minecraft_details_fixture();
        details.id = "1.7.10".to_owned();
        details.arguments = None;
        details.minecraft_arguments = Some(
            "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --assetsDir ${assets_root} --gameAssets ${game_assets} --assetIndex ${assets_index_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} --session ${auth_session} --userProperties ${user_properties} --userType ${user_type}".to_owned(),
        );
        details.asset_index.id = "1.7.10".to_owned();

        let plan = build_launch_plan_for_profile_with_version_details(
            &profile,
            &settings,
            &directories,
            None,
            None,
            Some(&details),
        )
        .expect("legacy launch plan should build");

        assert_eq!(
            launch_argument_value(&plan.arguments, "--assetsDir").as_deref(),
            Some("C:/cache/assets")
        );
        assert_eq!(
            launch_argument_value(&plan.arguments, "--assetIndex").as_deref(),
            Some("1.7.10")
        );
        assert_eq!(
            launch_argument_value(&plan.arguments, "--gameAssets").as_deref(),
            Some("C:/cache/assets/virtual/legacy")
        );
        assert_eq!(
            launch_argument_value(&plan.arguments, "--userProperties").as_deref(),
            Some("{}")
        );
        assert_eq!(
            launch_argument_value(&plan.arguments, "--session").as_deref(),
            Some("0")
        );
        assert!(plan
            .arguments
            .iter()
            .any(|argument| argument == "-Djava.library.path=C:/cache/natives/1.7.10"));
    }

    #[test]
    fn legacy_minecraft_arguments_do_not_get_modern_resolution_flags() {
        let _java = JavaRuntimeDiscoveryGuard::java_8();
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "legacy-snapshot".to_owned(),
            name: "Legacy Snapshot".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "13w23a".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 2048,
            jvm_args: Vec::new(),
            resolution: Some(ProfileResolution {
                width: 1280,
                height: 720,
            }),
            default_server: None,
            java_runtime_override_path: None,
        };
        let mut details = minecraft_details_fixture();
        details.id = "13w23a".to_owned();
        details.arguments = None;
        details.minecraft_arguments = Some(
            "--username ${auth_player_name} --session ${auth_session} --version ${version_name} --gameDir ${game_directory} --assetsDir ${game_assets}".to_owned(),
        );
        details.asset_index.id = "legacy".to_owned();

        let plan = build_launch_plan_for_profile_with_version_details(
            &profile,
            &settings,
            &directories,
            None,
            None,
            Some(&details),
        )
        .expect("legacy snapshot launch plan should build");

        assert!(!plan.arguments.contains(&"--width".to_owned()));
        assert!(!plan.arguments.contains(&"--height".to_owned()));
        assert_eq!(
            launch_argument_value(&plan.arguments, "--assetsDir").as_deref(),
            Some("C:/cache/assets/virtual/legacy")
        );
    }

    #[test]
    fn launch_plan_honors_minecraft_argument_feature_rules() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "vanilla-1218".to_owned(),
            name: "Vanilla 1.21.8".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let details = minecraft_details_fixture();

        let plan = build_launch_plan_for_profile_with_version_details(
            &profile,
            &settings,
            &directories,
            None,
            None,
            Some(&details),
        )
        .expect("metadata launch plan should build");

        assert!(!plan.arguments.contains(&"--width".to_owned()));
        assert!(!plan.arguments.contains(&"--height".to_owned()));
    }

    #[test]
    fn launch_plan_substitutes_minecraft_version_type_from_metadata() {
        let _java = JavaRuntimeDiscoveryGuard::java_8();
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "snapshot".to_owned(),
            name: "Snapshot".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "25w31a".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let mut details = minecraft_details_fixture();
        details.id = "25w31a".to_owned();
        details.version_type = Some("snapshot".to_owned());
        details
            .arguments
            .as_mut()
            .expect("fixture has arguments")
            .game
            .extend([
                MinecraftArgument::String("--versionType".to_owned()),
                MinecraftArgument::String("${version_type}".to_owned()),
            ]);

        let plan = build_launch_plan_for_profile_with_version_details(
            &profile,
            &settings,
            &directories,
            None,
            None,
            Some(&details),
        )
        .expect("snapshot metadata launch plan should build");

        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--versionType" && pair[1] == "snapshot"));
    }

    #[test]
    fn launch_plan_uses_cached_minecraft_version_details_when_available() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let version_path = cached_minecraft_version_details_path("1.21.8", &directories)
            .expect("version path should build");
        fs::create_dir_all(version_path.parent().expect("version path has parent"))
            .expect("version dir should create");
        fs::write(
            &version_path,
            serde_json::to_vec_pretty(&minecraft_details_fixture()).expect("fixture serializes"),
        )
        .expect("cached version details should write");
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let profile = ProfileSummary {
            id: "cached-vanilla".to_owned(),
            name: "Cached Vanilla".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_launch_plan_for_profile(&profile, &settings, &directories, None, None)
            .expect("cached metadata launch plan should build");

        assert!(plan
            .arguments
            .contains(&"com.example.minecraft.Main".to_owned()));
        let classpath = launch_argument_value(&plan.arguments, "-cp").expect("classpath exists");
        assert!(classpath.contains("cache/libraries/com/example/core/1.0.0/core-1.0.0.jar"));
        assert!(!classpath.contains("libraries/*"));
    }

    #[test]
    fn launch_plan_uses_cached_fabric_metadata_for_main_class_and_classpath() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let version_path = cached_minecraft_version_details_path("1.21.8", &directories)
            .expect("version path should build");
        fs::create_dir_all(version_path.parent().expect("version path has parent"))
            .expect("version dir should create");
        fs::write(
            &version_path,
            serde_json::to_vec_pretty(&minecraft_details_fixture()).expect("fixture serializes"),
        )
        .expect("cached version details should write");
        let metadata_path = modloader_metadata_path("fabric-loader", "1.21.8", &directories)
            .expect("metadata path should build");
        fs::create_dir_all(metadata_path.parent().expect("metadata path has parent"))
            .expect("metadata dir should create");
        fs::write(&metadata_path, fabric_loader_metadata_fixture())
            .expect("fabric metadata should write");
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let profile = ProfileSummary {
            id: "fabric-1218".to_owned(),
            name: "Fabric 1.21.8".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_launch_plan_for_profile(&profile, &settings, &directories, None, None)
            .expect("cached Fabric launch plan should build");

        assert!(plan
            .arguments
            .contains(&"net.fabricmc.loader.impl.launch.knot.KnotClient".to_owned()));
        assert!(!plan
            .arguments
            .contains(&"com.example.minecraft.Main".to_owned()));
        let classpath = launch_argument_value(&plan.arguments, "-cp").expect("classpath exists");
        assert!(classpath.contains(
            "cache/libraries/net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar"
        ));
        assert!(classpath
            .contains("cache/libraries/net/fabricmc/intermediary/1.21.8/intermediary-1.21.8.jar"));
        assert!(classpath.contains("cache/libraries/org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"));
        assert!(classpath.contains("cache/versions/1.21.8/client.jar"));
    }

    #[test]
    fn modloader_classpath_deduplicates_vanilla_library_entries() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let details = minecraft_details_fixture();
        let duplicate_library = "cache/libraries/com/example/core/1.0.0/core-1.0.0.jar";
        let metadata = ModloaderLaunchMetadata {
            main_class: "cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned(),
            classpath_entries: vec![
                duplicate_library.to_owned(),
                "cache/libraries/cpw/mods/bootstraplauncher/1.1.2/bootstraplauncher-1.1.2.jar"
                    .to_owned(),
            ],
            jvm_arguments: Vec::new(),
            game_arguments: Vec::new(),
        };

        let classpath = minecraft_classpath(&details, &directories, Some(&metadata))
            .expect("classpath should build");
        let duplicate_count = classpath_entries(&classpath)
            .into_iter()
            .filter(|entry| *entry == duplicate_library)
            .count();

        assert_eq!(duplicate_count, 1);
    }

    #[test]
    fn modloader_classpath_prefers_later_maven_artifact_versions() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let mut details = minecraft_details_fixture();
        details.libraries.push(MinecraftLibrary {
            name: "org.apache.logging.log4j:log4j-slf4j2-impl:2.22.1".to_owned(),
            downloads: MinecraftLibraryDownloads {
                artifact: Some(MinecraftDownloadArtifact {
                    path: "org/apache/logging/log4j/log4j-slf4j2-impl/2.22.1/log4j-slf4j2-impl-2.22.1.jar".to_owned(),
                    sha1: "sha1".to_owned(),
                    size: 1,
                    url: "https://libraries.minecraft.net/org/apache/logging/log4j/log4j-slf4j2-impl/2.22.1/log4j-slf4j2-impl-2.22.1.jar".to_owned(),
                }),
                classifiers: HashMap::new(),
            },
            natives: None,
            rules: Vec::new(),
        });
        let metadata = ModloaderLaunchMetadata {
            main_class: "cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned(),
            classpath_entries: vec![
                "C:/cache/libraries/org/apache/logging/log4j/log4j-slf4j2-impl/2.19.0/log4j-slf4j2-impl-2.19.0.jar"
                    .to_owned(),
            ],
            jvm_arguments: Vec::new(),
            game_arguments: Vec::new(),
        };

        let classpath = minecraft_classpath(&details, &directories, Some(&metadata))
            .expect("classpath should build");

        assert!(!classpath.contains("log4j-slf4j2-impl-2.19.0.jar"));
        assert!(classpath.contains("log4j-slf4j2-impl-2.22.1.jar"));
    }

    #[test]
    fn modloader_classpath_keeps_classified_maven_artifacts() {
        let mut entries = vec![
            "C:/cache/libraries/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar".to_owned(),
            "C:/cache/libraries/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar".to_owned(),
        ];

        deduplicate_classpath_entries(&mut entries);

        assert!(entries
            .iter()
            .any(|entry| entry.ends_with("lwjgl-3.3.3.jar")));
        assert!(entries
            .iter()
            .any(|entry| entry.ends_with("lwjgl-3.3.3-natives-windows.jar")));
    }

    #[test]
    fn forge_installer_metadata_feeds_dependencies_and_launch_plan() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let version_path = cached_minecraft_version_details_path("1.21.8", &directories)
            .expect("version path should build");
        fs::create_dir_all(version_path.parent().expect("version path has parent"))
            .expect("version dir should create");
        fs::write(
            &version_path,
            serde_json::to_vec_pretty(&minecraft_details_fixture()).expect("fixture serializes"),
        )
        .expect("cached version details should write");
        let installer_path = root
            .path()
            .join("cache")
            .join("modloaders")
            .join("forge")
            .join("1.21.8-52.0.1")
            .join("forge-installer.jar");
        fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
            .expect("installer dir should create");
        write_zip_archive(
            &installer_path,
            &[(
                "version.json",
                generated_forge_version_json_fixture().as_bytes(),
            )],
        );
        let profile = ProfileSummary {
            id: "forge-1218".to_owned(),
            name: "Forge 1.21.8".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let installer_plan = DownloadPlan {
            version_id: "forge-1218-forge".to_owned(),
            items: vec![DownloadItem {
                id: "forge-installer-1.21.8-52.0.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };

        let extraction = extract_modloader_installer_metadata_for_profile(
            &profile,
            &installer_plan,
            &directories,
        )
        .expect("installer metadata should extract")
        .expect("forge installer should produce metadata operation");
        assert!(extraction
            .events
            .iter()
            .any(|event| event.message.contains("Cached forge launch metadata")));

        let dependency_plan =
            build_modloader_dependency_download_plan_for_profile(&profile, &directories)
                .expect("dependency plan should build")
                .expect("forge dependencies should exist");
        assert!(dependency_plan.items.iter().any(|item| {
            item.url == "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar"
                && item.destination.ends_with("cache/libraries/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar")
        }));

        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        let plan = build_launch_plan_for_profile(&profile, &settings, &directories, None, None)
            .expect("cached Forge launch plan should build");

        assert!(plan
            .arguments
            .contains(&"cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned()));
        assert!(plan.arguments.contains(&"--launchTarget".to_owned()));
        assert!(plan.arguments.contains(&"forgeclient".to_owned()));
        assert!(plan
            .arguments
            .contains(&"-Dforge.logging.console.level=info".to_owned()));
        assert!(plan
            .arguments
            .iter()
            .any(|arg| arg.ends_with("cache/libraries") && arg.starts_with("-DlibraryDirectory=")));
        let classpath_separator = if cfg!(windows) { ";" } else { ":" };
        assert!(plan.arguments.iter().any(|arg| {
            arg.starts_with("-DlegacyClassPath=")
                && arg.contains(&format!("example/example.jar{classpath_separator}"))
                && arg.ends_with("cache/libraries/other/other.jar")
                && !arg.contains("${")
        }));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--fml.mcVersion" && pair[1] == "1.21.8"));
        let classpath = launch_argument_value(&plan.arguments, "-cp").expect("classpath exists");
        assert!(classpath.contains(
            "cache/libraries/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar"
        ));
    }

    #[test]
    fn forge_install_profile_preserves_client_processors_in_cached_metadata() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let installer_path = root
            .path()
            .join("cache")
            .join("modloaders")
            .join("forge")
            .join("1.21.8-52.0.1")
            .join("forge-installer.jar");
        fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
            .expect("installer dir should create");
        write_zip_archive(
            &installer_path,
            &[(
                "install_profile.json",
                generated_forge_install_profile_json_fixture().as_bytes(),
            )],
        );
        let profile = ProfileSummary {
            id: "forge-1218".to_owned(),
            name: "Forge 1.21.8".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let installer_plan = DownloadPlan {
            version_id: "forge-1218-forge".to_owned(),
            items: vec![DownloadItem {
                id: "forge-installer-1.21.8-52.0.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };

        let extraction = extract_modloader_installer_metadata_for_profile(
            &profile,
            &installer_plan,
            &directories,
        )
        .expect("installer metadata should extract")
        .expect("forge installer should produce metadata operation");

        assert!(extraction.events.iter().any(|event| event
            .message
            .contains("Discovered 2 client forge installer processors")));
        let metadata_path = modloader_metadata_path("forge", "1.21.8", &directories)
            .expect("metadata path should build");
        let metadata = fs::read_to_string(metadata_path).expect("metadata should write");
        let cached = serde_json::from_str::<GeneratedModloaderVersionJson>(&metadata)
            .expect("metadata parses");
        assert_eq!(cached.installer_processors.len(), 2);
        assert!(cached
            .installer_processors
            .iter()
            .any(|processor| processor.jar.as_deref()
                == Some("net.minecraftforge:installertools:1.4.0")
                && processor.sides.is_empty()));
        assert!(cached
            .installer_processors
            .iter()
            .any(|processor| processor.jar.as_deref()
                == Some("net.minecraftforge:binarypatcher:1.1.1")
                && processor
                    .sides
                    .iter()
                    .any(|side| side.eq_ignore_ascii_case("client"))));
        assert!(!cached
            .installer_processors
            .iter()
            .any(|processor| processor.jar.as_deref()
                == Some("net.minecraftforge:server-only:1.0.0")));
        let launch_metadata = load_cached_modloader_launch_metadata(&profile, &directories)
            .expect("cached Forge launch metadata should read")
            .expect("Forge launch metadata should exist");
        assert!(!launch_metadata
            .classpath_entries
            .iter()
            .any(|entry| entry.contains("installertools")));
        assert!(!launch_metadata
            .classpath_entries
            .iter()
            .any(|entry| entry.contains("binarypatcher")));
        let dependency_plan =
            build_modloader_dependency_download_plan_for_profile(&profile, &directories)
                .expect("dependency plan should build")
                .expect("forge dependencies should exist");
        assert!(dependency_plan.items.iter().any(|item| {
            item.url == "https://maven.minecraftforge.net/net/minecraftforge/installertools/1.4.0/installertools-1.4.0.jar"
                && item.destination.ends_with(
                    "cache/libraries/net/minecraftforge/installertools/1.4.0/installertools-1.4.0.jar",
                )
        }));
        assert!(dependency_plan.items.iter().any(|item| {
            item.url == "https://maven.minecraftforge.net/net/minecraftforge/binarypatcher/1.1.1/binarypatcher-1.1.1.jar"
                && item.destination.ends_with(
                    "cache/libraries/net/minecraftforge/binarypatcher/1.1.1/binarypatcher-1.1.1.jar",
                )
        }));
        assert!(!dependency_plan.items.iter().any(|item| {
            item.url.contains("server-only") || item.destination.contains("server-only")
        }));
    }

    #[test]
    fn installer_with_version_json_preserves_top_level_install_profile_libraries() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let installer_path = root
            .path()
            .join("cache")
            .join("modloaders")
            .join("neoforge")
            .join("21.1.1")
            .join("neoforge-installer.jar");
        fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
            .expect("installer dir should create");
        write_zip_archive(
            &installer_path,
            &[
                (
                    "version.json",
                    generated_neoforge_version_json_fixture().as_bytes(),
                ),
                (
                    "install_profile.json",
                    generated_neoforge_install_profile_with_top_level_libraries_fixture()
                        .as_bytes(),
                ),
            ],
        );
        let profile = ProfileSummary {
            id: "neoforge-1211".to_owned(),
            name: "NeoForge 1.21.1".to_owned(),
            loader: ModLoader::Neoforge,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let installer_plan = DownloadPlan {
            version_id: "neoforge-1211-neoforge".to_owned(),
            items: vec![DownloadItem {
                id: "neoforge-installer-21.1.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };

        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
            .expect("installer metadata should extract")
            .expect("neoforge installer should produce metadata operation");
        let metadata_path = modloader_metadata_path("neoforge", "1.21.1", &directories)
            .expect("metadata path should build");
        let metadata = fs::read_to_string(metadata_path).expect("metadata should write");
        let cached = serde_json::from_str::<GeneratedModloaderVersionJson>(&metadata)
            .expect("metadata parses");
        assert!(cached
            .libraries
            .iter()
            .any(|library| library.name == "net.neoforged:neoforge:21.1.1:universal"));
        let launch_metadata = load_cached_modloader_launch_metadata(&profile, &directories)
            .expect("cached NeoForge launch metadata should read")
            .expect("NeoForge launch metadata should exist");
        assert_eq!(
            launch_metadata.main_class,
            "cpw.mods.bootstraplauncher.BootstrapLauncher"
        );
        assert!(
            !launch_metadata.classpath_entries.iter().any(|entry| {
                entry.ends_with("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar")
            }),
            "NeoForge universal jar must be downloaded but excluded from the runtime classpath"
        );
        assert!(!launch_metadata
            .jvm_arguments
            .iter()
            .any(|argument| match argument {
                MinecraftArgument::String(value) => {
                    value.contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar")
                }
                MinecraftArgument::Object(object) => match &object.value {
                    MinecraftArgumentValue::String(value) => value
                        .contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar"),
                    MinecraftArgumentValue::List(values) => values.iter().any(|value| {
                        value
                            .contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar")
                    }),
                },
            }));
        assert!(launch_metadata
            .jvm_arguments
            .iter()
            .any(|argument| matches!(
                argument,
                MinecraftArgument::String(value)
                    if value == "-DignoreList=neoforge-21.1.1-universal.jar"
            )));

        let dependency_plan =
            build_modloader_dependency_download_plan_for_profile(&profile, &directories)
                .expect("dependency plan should build")
                .expect("neoforge dependencies should exist");
        assert!(dependency_plan.items.iter().any(|item| {
            item.url == "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar"
                && item.destination.ends_with(
                    "cache/libraries/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar",
                )
        }));
    }

    #[test]
    fn forge_installer_processor_plan_substitutes_client_arguments() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let installer_path = root
            .path()
            .join("cache")
            .join("modloaders")
            .join("forge")
            .join("1.21.8-52.0.1")
            .join("forge-installer.jar");
        fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
            .expect("installer dir should create");
        write_zip_archive(
            &installer_path,
            &[(
                "install_profile.json",
                generated_forge_install_profile_json_fixture().as_bytes(),
            )],
        );
        let profile = ProfileSummary {
            id: "forge-1218".to_owned(),
            name: "Forge 1.21.8".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let installer_plan = DownloadPlan {
            version_id: "forge-1218-forge".to_owned(),
            items: vec![DownloadItem {
                id: "forge-installer-1.21.8-52.0.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };
        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
            .expect("installer metadata should extract")
            .expect("forge installer should produce metadata operation");
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };

        let processors =
            build_modloader_installer_processor_plan_for_profile(&profile, &settings, &directories)
                .expect("processor plan should build")
                .expect("forge processor plan should exist");

        assert_eq!(processors.len(), 2);
        assert!(processors.iter().all(|processor| !processor
            .args
            .iter()
            .any(|arg| arg.contains('{') || arg.contains('}'))));
        assert!(processors[0].executable_jar.ends_with(
            "cache/libraries/net/minecraftforge/installertools/1.4.0/installertools-1.4.0.jar"
        ));
        assert!(processors[0]
            .args
            .iter()
            .any(|arg| arg.ends_with("cache/versions/1.21.8/client.jar")));
        let binary_patcher = &processors[1];
        assert!(binary_patcher.classpath.iter().any(|entry| entry.ends_with(
            "cache/libraries/net/minecraftforge/binarypatcher/1.1.1/binarypatcher-1.1.1.jar"
        )));
        assert!(binary_patcher.args.iter().any(|arg| {
            arg.ends_with("cache/modloaders/forge/1.21.8/processor-outputs/binpatched.jar")
        }));
        assert_eq!(
            binary_patcher
                .expected_outputs
                .values()
                .next()
                .map(String::as_str),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
    }

    #[test]
    fn forge_installer_processor_command_specs_read_cached_jar_main_classes() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let installer_path = root
            .path()
            .join("cache")
            .join("modloaders")
            .join("forge")
            .join("1.21.8-52.0.1")
            .join("forge-installer.jar");
        fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
            .expect("installer dir should create");
        write_zip_archive(
            &installer_path,
            &[(
                "install_profile.json",
                generated_forge_install_profile_json_fixture().as_bytes(),
            )],
        );
        write_jar_with_main_class(
            &root.path().join(
                "cache/libraries/net/minecraftforge/installertools/1.4.0/installertools-1.4.0.jar",
            ),
            "net.minecraftforge.installertools.ConsoleTool",
        );
        write_jar_with_main_class(
            &root.path().join(
                "cache/libraries/net/minecraftforge/binarypatcher/1.1.1/binarypatcher-1.1.1.jar",
            ),
            "net.minecraftforge.binarypatcher.ConsoleTool",
        );
        let profile = ProfileSummary {
            id: "forge-1218".to_owned(),
            name: "Forge 1.21.8".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let installer_plan = DownloadPlan {
            version_id: "forge-1218-forge".to_owned(),
            items: vec![DownloadItem {
                id: "forge-installer-1.21.8-52.0.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };
        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
            .expect("installer metadata should extract")
            .expect("forge installer should produce metadata operation");
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };

        let specs = build_modloader_installer_processor_command_specs_for_profile(
            &profile,
            &settings,
            &directories,
        )
        .expect("processor command specs should build")
        .expect("forge processor command specs should exist");

        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].args[0], "-cp");
        assert!(specs[0].args[1].contains("installertools-1.4.0.jar"));
        assert_eq!(
            specs[0].args[2],
            "net.minecraftforge.installertools.ConsoleTool"
        );
        assert!(specs[0].args.iter().any(|arg| arg == "--task"));
        assert_eq!(
            specs[1].args[2],
            "net.minecraftforge.binarypatcher.ConsoleTool"
        );
        assert!(specs[1].args.iter().any(|arg| {
            arg.ends_with("cache/modloaders/forge/1.21.8/processor-outputs/binpatched.jar")
        }));
        assert_eq!(specs[0].env[0].key, "THEBOYSLAUNCHER_MODLOADER_PROCESSOR");
    }

    #[test]
    fn modloader_processor_command_spec_rejects_missing_main_class() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let jar_path = root.path().join("processor.jar");
        write_zip_archive(
            &jar_path,
            &[(
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\r\n".as_slice(),
            )],
        );
        let processor = ModloaderInstallerProcessorPlan {
            executable: "java".to_owned(),
            executable_jar: display_path(&jar_path),
            classpath: vec![display_path(&jar_path)],
            args: Vec::new(),
            working_dir: display_path(root.path()),
            expected_outputs: BTreeMap::new(),
        };

        let error = build_modloader_installer_processor_command_spec(&processor)
            .expect_err("missing Main-Class should fail");

        assert!(error.to_string().contains("Main-Class"));
    }

    #[test]
    fn modloader_processor_command_spec_rejects_missing_classpath_entries() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let jar_path = root.path().join("processor.jar");
        let missing_classpath = root.path().join("missing-dependency.jar");
        write_jar_with_main_class(&jar_path, "example.Processor");
        let processor = ModloaderInstallerProcessorPlan {
            executable: "java".to_owned(),
            executable_jar: display_path(&jar_path),
            classpath: vec![display_path(&jar_path), display_path(&missing_classpath)],
            args: Vec::new(),
            working_dir: display_path(root.path()),
            expected_outputs: BTreeMap::new(),
        };

        let error = build_modloader_installer_processor_command_spec(&processor)
            .expect_err("missing classpath dependency should fail");

        assert!(error
            .to_string()
            .contains("modloader processor classpath entry"));
        assert!(error
            .to_string()
            .contains("Set up the profile files before running installer processors"));
    }

    #[test]
    fn modloader_processor_command_spec_accepts_existing_classpath_entries() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let jar_path = root.path().join("processor.jar");
        let dependency_path = root.path().join("dependency.jar");
        write_jar_with_main_class(&jar_path, "example.Processor");
        write_jar_with_main_class(&dependency_path, "example.Dependency");
        let processor = ModloaderInstallerProcessorPlan {
            executable: "java".to_owned(),
            executable_jar: display_path(&jar_path),
            classpath: vec![display_path(&jar_path), display_path(&dependency_path)],
            args: Vec::new(),
            working_dir: display_path(root.path()),
            expected_outputs: BTreeMap::new(),
        };

        let spec = build_modloader_installer_processor_command_spec(&processor)
            .expect("complete classpath should build");

        assert_eq!(spec.args[0], "-cp");
        assert!(spec.args[1].contains("processor.jar"));
        assert!(spec.args[1].contains("dependency.jar"));
        assert_eq!(spec.args[2], "example.Processor");
    }

    #[test]
    fn modloader_processor_executor_runs_in_order_and_verifies_outputs() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let first_jar = root.path().join("first.jar");
        let second_jar = root.path().join("second.jar");
        write_jar_with_main_class(&first_jar, "example.First");
        write_jar_with_main_class(&second_jar, "example.Second");
        let first_output = root.path().join("first-output.jar");
        let second_output = root.path().join("second-output.jar");
        let first_bytes = b"first processor output";
        let second_bytes = b"second processor output";
        let processors = vec![
            ModloaderInstallerProcessorPlan {
                executable: "java".to_owned(),
                executable_jar: display_path(&first_jar),
                classpath: vec![display_path(&first_jar)],
                args: vec!["--first".to_owned()],
                working_dir: display_path(root.path()),
                expected_outputs: BTreeMap::from([(
                    display_path(&first_output),
                    sha1_hex(first_bytes),
                )]),
            },
            ModloaderInstallerProcessorPlan {
                executable: "java".to_owned(),
                executable_jar: display_path(&second_jar),
                classpath: vec![display_path(&second_jar)],
                args: vec!["--second".to_owned()],
                working_dir: display_path(root.path()),
                expected_outputs: BTreeMap::from([(
                    display_path(&second_output),
                    sha1_hex(second_bytes),
                )]),
            },
        ];
        let mut seen_main_classes = Vec::new();

        let operation = execute_modloader_installer_processor_plans_with_runner(
            "forge-1218",
            &processors,
            |spec| {
                seen_main_classes.push(spec.args[2].clone());
                if spec.args[2] == "example.First" {
                    fs::write(&first_output, first_bytes).expect("first output should write");
                } else {
                    fs::write(&second_output, second_bytes).expect("second output should write");
                }
                Ok(ProcessCompletion::success())
            },
        )
        .expect("processors should execute");

        assert_eq!(seen_main_classes, vec!["example.First", "example.Second"]);
        assert_eq!(operation.operation, LauncherOperation::DownloadArtifacts);
        assert_eq!(operation.subject_id, "forge-1218");
        assert_eq!(
            operation.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
        assert!(operation
            .events
            .iter()
            .all(|event| event.operation == Some(LauncherOperation::DownloadArtifacts)));
    }

    #[test]
    fn modloader_processor_executor_streams_events_as_processors_run() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let jar_path = root.path().join("processor.jar");
        write_jar_with_main_class(&jar_path, "example.Processor");
        let output_path = root.path().join("output.jar");
        let output_bytes = b"processor output";
        let processors = vec![ModloaderInstallerProcessorPlan {
            executable: "java".to_owned(),
            executable_jar: display_path(&jar_path),
            classpath: vec![display_path(&jar_path)],
            args: Vec::new(),
            working_dir: display_path(root.path()),
            expected_outputs: BTreeMap::from([(
                display_path(&output_path),
                sha1_hex(output_bytes),
            )]),
        }];
        let streamed = std::cell::RefCell::new(Vec::new());

        let operation = execute_modloader_installer_processor_plans_with_runner_and_events(
            "forge-1218",
            &processors,
            |_spec| {
                assert_eq!(
                    streamed
                        .borrow()
                        .last()
                        .map(|event: &LauncherEvent| &event.kind),
                    Some(&LauncherEventKind::Planning)
                );
                fs::write(&output_path, output_bytes).expect("output should write");
                Ok(ProcessCompletion::success())
            },
            |event| {
                streamed.borrow_mut().push(event);
                Ok(())
            },
        )
        .expect("processors should execute");

        let streamed = streamed.into_inner();
        assert_eq!(operation.events, streamed);
        assert_eq!(
            streamed.iter().map(|event| &event.kind).collect::<Vec<_>>(),
            vec![
                &LauncherEventKind::Queued,
                &LauncherEventKind::Planning,
                &LauncherEventKind::Verifying,
                &LauncherEventKind::Completed,
            ]
        );
    }

    #[test]
    fn modloader_processor_executor_rejects_output_hash_mismatch() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let jar_path = root.path().join("processor.jar");
        write_jar_with_main_class(&jar_path, "example.Processor");
        let output_path = root.path().join("output.jar");
        let processors = vec![ModloaderInstallerProcessorPlan {
            executable: "java".to_owned(),
            executable_jar: display_path(&jar_path),
            classpath: vec![display_path(&jar_path)],
            args: Vec::new(),
            working_dir: display_path(root.path()),
            expected_outputs: BTreeMap::from([(
                display_path(&output_path),
                "0000000000000000000000000000000000000000".to_owned(),
            )]),
        }];

        let error = execute_modloader_installer_processor_plans_with_runner(
            "forge-1218",
            &processors,
            |_spec| {
                fs::write(&output_path, b"unexpected bytes").expect("output should write");
                Ok(ProcessCompletion::success())
            },
        )
        .expect_err("hash mismatch should fail");

        assert!(error.to_string().contains("sha1 mismatch"));
    }

    #[test]
    fn modloader_processor_executor_streams_failed_event_before_error() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let jar_path = root.path().join("processor.jar");
        write_jar_with_main_class(&jar_path, "example.Processor");
        let processors = vec![ModloaderInstallerProcessorPlan {
            executable: "java".to_owned(),
            executable_jar: display_path(&jar_path),
            classpath: vec![display_path(&jar_path)],
            args: Vec::new(),
            working_dir: display_path(root.path()),
            expected_outputs: BTreeMap::new(),
        }];
        let mut streamed = Vec::new();

        let error = execute_modloader_installer_processor_plans_with_runner_and_events(
            "forge-1218",
            &processors,
            |_spec| {
                Ok(ProcessCompletion::failure(
                    42,
                    "processor stdout line",
                    "processor stderr line",
                ))
            },
            |event| {
                streamed.push(event);
                Ok(())
            },
        )
        .expect_err("non-zero exit should fail");

        assert!(error.to_string().contains("exited with code 42"));
        assert!(error.to_string().contains("processor stderr line"));
        assert!(error.to_string().contains("processor stdout line"));
        assert_eq!(
            streamed.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Failed)
        );
        assert_eq!(
            streamed
                .last()
                .and_then(|event| event.subject_id.as_deref()),
            Some("forge-1218")
        );
        let failed_message = streamed
            .last()
            .map(|event| event.message.as_str())
            .unwrap_or_default();
        assert!(failed_message.contains("exited with code 42"));
        assert!(failed_message.contains("processor stderr line"));
        assert!(failed_message.contains("processor stdout line"));
    }

    #[test]
    fn modloader_metadata_builds_dependency_download_plan() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "fabric-1218".to_owned(),
            name: "Fabric 1.21.8".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_modloader_dependency_download_plan_from_metadata(
            &profile,
            fabric_loader_metadata_fixture(),
            &directories,
        )
        .expect("dependency plan should build");

        assert_eq!(plan.version_id, "fabric-1218-fabric-dependencies");
        assert!(plan.items.iter().any(|item| item.id
            == "modloader-library-net-fabricmc-fabric-loader-0-19-3"
            && item.kind == DownloadKind::Library
            && item.url
                == "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar"
            && item.destination
                == "C:/cache/libraries/net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar"));
        assert!(plan.items.iter().any(|item| {
            item.url
            == "https://maven.fabricmc.net/net/fabricmc/intermediary/1.21.8/intermediary-1.21.8.jar"
        }));
        assert!(plan.items.iter().any(|item| item.url
            == "https://maven.fabricmc.net/org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"
            && item.sha1.as_deref() == Some("ada2141c0cc52ee8f5c48cd5fa4ce0e794f22236")
            && item.sha256.as_deref()
                == Some("ed825d10ab1399c8c0cb669e688cf0c8c82629b4c8399b58352b68e92ca10fcb")
            && item.size == Some(126151)));
    }

    #[test]
    fn quilt_coordinate_metadata_uses_maven_artifacts_without_stale_metadata_hashes() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "quilt-1201".to_owned(),
            name: "Quilt 1.20.1".to_owned(),
            loader: ModLoader::Quilt,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_modloader_dependency_download_plan_from_metadata(
            &profile,
            r#"{
              "loader": {
                "maven": "org.quiltmc:quilt-loader:0.26.0",
                "file_size": 1857031,
                "hashes": { "sha1": "4ea3d451fe820745b3e993cc53b3164035ff2ba1" }
              },
              "hashed": {
                "maven": "org.quiltmc:hashed:1.20.1",
                "file_size": 798778,
                "hashes": {
                  "sha1": "24d6332c2ed45545c8c8622ecb14ccc3022cb873",
                  "sha256": "d330b9d6bc63d865667c51346a8a7ead0a42b71ab47c8a7257a2b257af652881"
                }
              },
              "intermediary": { "maven": "net.fabricmc:intermediary:1.20.1" },
              "launcherMeta": {
                "libraries": { "client": [], "common": [] },
                "mainClass": {
                  "client": "org.quiltmc.loader.impl.launch.knot.KnotClient"
                }
              }
            }"#,
            &directories,
        )
        .expect("Quilt dependency plan should build");

        let hashed = plan
            .items
            .iter()
            .find(|item| item.id == "modloader-library-org-quiltmc-hashed-1-20-1")
            .expect("hashed jar should be planned");
        assert_eq!(hashed.sha1, None);
        assert_eq!(hashed.sha256, None);
        assert_eq!(
            hashed.url,
            "https://maven.quiltmc.org/repository/release/org/quiltmc/hashed/1.20.1/hashed-1.20.1.jar"
        );
        let loader = plan
            .items
            .iter()
            .find(|item| item.id == "modloader-library-org-quiltmc-quilt-loader-0-26-0")
            .expect("Quilt loader jar should be planned");
        assert_eq!(loader.sha1, None);
        assert_eq!(loader.sha256, None);
        assert_eq!(
            loader.url,
            "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-loader/0.26.0/quilt-loader-0.26.0.jar"
        );
    }

    #[test]
    fn modloader_metadata_accepts_string_main_class() {
        let metadata = parse_modloader_launch_metadata(
            &ModLoader::Fabric,
            r#"[
              {
                "loader": { "maven": "net.fabricmc:fabric-loader:0.16.14" },
                "intermediary": { "maven": "net.fabricmc:intermediary:1.21.1" },
                "launcherMeta": {
                  "libraries": { "client": [], "common": [] },
                  "mainClass": "net.minecraft.launchwrapper.Launch"
                }
              }
            ]"#,
            "C:/cache",
        )
        .expect("string mainClass metadata should parse");

        assert_eq!(metadata.main_class, "net.minecraft.launchwrapper.Launch");
    }

    #[test]
    fn modloader_metadata_accepts_single_entry_response() {
        let metadata = parse_modloader_launch_metadata(
            &ModLoader::Quilt,
            r#"{
              "loader": {
                "maven": "org.quiltmc:quilt-loader:0.26.0",
                "file_size": 1857031,
                "hashes": { "sha1": "4ea3d451fe820745b3e993cc53b3164035ff2ba1" }
              },
              "hashed": { "maven": "org.quiltmc:hashed:1.20.1" },
              "intermediary": { "maven": "net.fabricmc:intermediary:1.20.1" },
              "launcherMeta": {
                "libraries": {
                  "client": [],
                  "common": [{ "name": "org.quiltmc:quilt-json5:1.0.4+final" }]
                },
                "mainClass": {
                  "client": "org.quiltmc.loader.impl.launch.knot.KnotClient"
                }
              }
            }"#,
            "C:/cache",
        )
        .expect("single-entry metadata should parse");

        assert_eq!(
            metadata.main_class,
            "org.quiltmc.loader.impl.launch.knot.KnotClient"
        );
        assert!(metadata.classpath_entries.iter().any(|entry| {
            entry.ends_with("org/quiltmc/quilt-loader/0.26.0/quilt-loader-0.26.0.jar")
        }));
    }

    #[test]
    fn direct_pack_file_plan_skips_packwiz_metafiles() {
        let source = DownloadPlan {
            version_id: "winterpack".to_owned(),
            items: vec![
                DownloadItem {
                    id: "packwiz-manifest".to_owned(),
                    kind: DownloadKind::PackFile,
                    url: "https://packs.example/winterpack/pack.toml".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/data/profiles/winterpack/pack.toml".to_owned(),
                },
                DownloadItem {
                    id: "packwiz-index".to_owned(),
                    kind: DownloadKind::PackFile,
                    url: "https://packs.example/winterpack/index.toml".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/data/profiles/winterpack/index.toml".to_owned(),
                },
                DownloadItem {
                    id: "direct-config".to_owned(),
                    kind: DownloadKind::PackFile,
                    url: "https://packs.example/winterpack/config/example.toml".to_owned(),
                    sha1: None,
                    sha256: Some(
                        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                            .to_owned(),
                    ),
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/data/profiles/winterpack/config/example.toml".to_owned(),
                },
                DownloadItem {
                    id: "modrinth-metafile".to_owned(),
                    kind: DownloadKind::PackFile,
                    url: "https://packs.example/winterpack/mods/example.pw.toml".to_owned(),
                    sha1: None,
                    sha256: Some(
                        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                            .to_owned(),
                    ),
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/data/profiles/winterpack/mods/example.jar".to_owned(),
                },
                DownloadItem {
                    id: "fabric-loader".to_owned(),
                    kind: DownloadKind::ModLoaderMetadata,
                    url: "https://meta.fabricmc.net/v2/versions/loader/1.21.8".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/cache/modloaders/fabric-loader/1.21.8/metadata.json"
                        .to_owned(),
                },
            ],
        };

        let direct = direct_pack_file_download_plan(&source)
            .expect("direct plan should build")
            .expect("direct pack files exist");

        assert_eq!(direct.version_id, "winterpack-direct-pack-files");
        assert_eq!(direct.items.len(), 3);
        assert!(direct
            .items
            .iter()
            .any(|item| item.id == "packwiz-manifest"));
        assert!(direct.items.iter().any(|item| item.id == "packwiz-index"));
        assert!(direct.items.iter().any(|item| item.id == "direct-config"));
        assert!(!direct
            .items
            .iter()
            .any(|item| item.id == "modrinth-metafile"));
    }

    #[test]
    fn packwiz_metafile_resolves_direct_url_download_item() {
        let metafile_item = DownloadItem {
            id: "sodium-metafile".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://packs.example/winterpack/mods/sodium.pw.toml".to_owned(),
            sha1: None,
            sha256: Some(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            ),
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: "C:/data/profiles/winterpack/mods/sodium.pw.toml".to_owned(),
        };
        let resolved = packwiz_metafile_download_item(
            &metafile_item,
            r#"
name = "Sodium"
filename = "sodium-fabric.jar"
side = "client"

[download]
url = "https://cdn.example/mods/sodium-fabric.jar"
hash-format = "sha256"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
"#,
        )
        .expect("metafile should resolve")
        .expect("client metafile should apply");

        assert_eq!(resolved.id, "sodium-resolved");
        assert_eq!(resolved.kind, DownloadKind::PackFile);
        assert_eq!(resolved.url, "https://cdn.example/mods/sodium-fabric.jar");
        assert_eq!(resolved.sha1, None);
        assert_eq!(
            resolved.sha256.as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
        assert_eq!(
            resolved.destination,
            "C:/data/profiles/winterpack/mods/sodium-fabric.jar"
        );
    }

    #[tokio::test]
    async fn packwiz_metafile_fetch_rejects_index_hash_mismatch() {
        let metafile_body = r#"
name = "Sodium"
filename = "sodium-fabric.jar"
side = "client"

[download]
url = "https://cdn.example/mods/sodium-fabric.jar"
hash-format = "sha256"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
"#;
        let (url, request_count) =
            serve_http_responses(vec![http_response("200 OK", metafile_body)]);
        let metafile_url = format!("{url}/sodium.pw.toml");
        let plan = DownloadPlan {
            version_id: "winterpack".to_owned(),
            items: vec![DownloadItem {
                id: "sodium-metafile".to_owned(),
                kind: DownloadKind::PackFile,
                url: metafile_url,
                sha1: None,
                sha256: Some(
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                ),
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(metafile_body.len() as u64),
                destination: "C:/data/profiles/winterpack/mods/sodium.pw.toml".to_owned(),
            }],
        };

        let error = fetch_packwiz_metafile_download_plan(&plan)
            .await
            .expect_err("metafile hash mismatch should fail before resolving download metadata");

        assert!(
            error.to_string().contains("sha256 mismatch"),
            "expected hash mismatch error, got {error:#}"
        );
        assert_eq!(request_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn packwiz_client_inventory_includes_disabled_options_but_never_server_mods() {
        let body = r#"
name = "Optional client mod"
filename = "optional.jar"
side = "client"
[download]
url = "https://cdn.example/optional.jar"
hash-format = "sha256"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
[option]
optional = true
default = false
"#;
        let server = body.replace("side = \"client\"", "side = \"server\"");
        let responses = vec![
            http_response("200 OK", body),
            http_response("200 OK", &server),
            http_response("200 OK", body),
            http_response("200 OK", &server),
        ];
        let (url, requests) = serve_http_responses(responses);
        let items = [("client", body), ("server", server.as_str())]
            .into_iter()
            .map(|(name, body)| DownloadItem {
                id: name.into(),
                kind: DownloadKind::PackFile,
                url: format!("{url}/{name}.pw.toml"),
                sha1: None,
                sha256: Some(format!("{:x}", Sha256::digest(body.as_bytes()))),
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(body.len() as u64),
                destination: format!("/fixture/mods/{name}.pw.toml"),
            })
            .collect();
        let plan = DownloadPlan {
            version_id: "fixture".into(),
            items,
        };
        let mods = fetch_packwiz_client_mods(&plan).await.unwrap();
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].name, "Optional client mod");
        assert!(mods[0].optional);
        assert!(!mods[0].default);
        assert!(mods[0].download.destination.ends_with("optional.jar"));
        assert!(fetch_packwiz_metafile_download_plan(&plan)
            .await
            .unwrap()
            .is_none());
        assert_eq!(requests.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn packwiz_metafile_skips_server_only_and_disabled_optional_files() {
        let metafile_item = DownloadItem {
            id: "server-only-metafile".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://packs.example/winterpack/mods/server-only.pw.toml".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: "C:/data/profiles/winterpack/mods/server-only.pw.toml".to_owned(),
        };

        let server_only = packwiz_metafile_download_item(
            &metafile_item,
            r#"
filename = "server-only.jar"
side = "server"

[download]
url = "https://cdn.example/mods/server-only.jar"
hash-format = "sha1"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
        )
        .expect("server-only metafile should parse");
        assert!(server_only.is_none());

        let disabled_optional = packwiz_metafile_download_item(
            &metafile_item,
            r#"
filename = "optional.jar"
side = "both"

[download]
url = "https://cdn.example/mods/optional.jar"
hash-format = "sha1"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

[option]
optional = true
default = false
"#,
        )
        .expect("optional metafile should parse");
        assert!(disabled_optional.is_none());
    }

    #[test]
    fn packwiz_metafile_rejects_unsafe_filename_and_unsupported_hash() {
        let metafile_item = DownloadItem {
            id: "bad-metafile".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://packs.example/winterpack/mods/bad.pw.toml".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: "C:/data/profiles/winterpack/mods/bad.pw.toml".to_owned(),
        };

        let traversal = packwiz_metafile_download_item(
            &metafile_item,
            r#"
filename = "../bad.jar"

[download]
url = "https://cdn.example/mods/bad.jar"
hash-format = "sha256"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
"#,
        );
        assert!(traversal.is_err());

        let unsupported_hash = packwiz_metafile_download_item(
            &metafile_item,
            r#"
filename = "bad.jar"

[download]
url = "https://cdn.example/mods/bad.jar"
hash-format = "sha384"
hash = "1234"
"#,
        );
        assert!(unsupported_hash.is_err());
    }

    #[test]
    fn modrinth_search_results_keep_modpack_hits_and_loader_summary() {
        let results = modrinth_search_results_from_json(
            r#"{
              "hits": [
                {
                  "project_id": "5FFgwNNP",
                  "project_type": "modpack",
                  "slug": "cobblemon-fabric",
                  "author": "CobbledStudios",
                  "title": "Cobblemon Official Modpack [Fabric]",
                  "description": "The official modpack of the Cobblemon mod, for Fabric!",
                  "categories": ["adventure", "fabric", "multiplayer", "fabric"],
                  "versions": ["1.20.1", "1.21.1"],
                  "downloads": 8260045,
                  "follows": 2433,
                  "icon_url": "https://cdn.modrinth.com/data/5FFgwNNP/icon.png",
                  "latest_version": "Lydu1ZNo"
                },
                {
                  "project_id": "sodium",
                  "project_type": "mod",
                  "slug": "sodium",
                  "author": "JellySquid",
                  "title": "Sodium",
                  "description": "Not a modpack",
                  "categories": ["fabric"],
                  "versions": ["1.21.1"]
                }
              ],
              "offset": 0,
              "limit": 2,
              "total_hits": 2
            }"#,
        )
        .expect("search response should parse");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].project_id, "5FFgwNNP");
        assert_eq!(results[0].title, "Cobblemon Official Modpack [Fabric]");
        assert_eq!(results[0].loaders, vec!["fabric"]);
        assert_eq!(results[0].game_versions, vec!["1.20.1", "1.21.1"]);
        assert_eq!(results[0].latest_version_id.as_deref(), Some("Lydu1ZNo"));
    }

    #[test]
    fn curseforge_search_results_select_downloadable_modpack_file() {
        let results = curseforge_search_results_from_json(
            r#"{
              "data": [
                {
                  "id": 890405,
                  "name": "Enigmatica 9 Expert",
                  "slug": "enigmatica9expert",
                  "summary": "An expert pack.",
                  "downloadCount": 2400000,
                  "authors": [{ "name": "EnigmaticaModpacks" }],
                  "logo": {
                    "thumbnailUrl": "https://media.forgecdn.net/avatars/890/icon.png"
                  },
                  "latestFiles": [
                    {
                      "id": 5650506,
                      "displayName": "1.27.0",
                      "fileName": "Enigmatica9Expert-1.27.0.zip",
                      "downloadUrl": "https://edge.forgecdn.net/files/5650/506/Enigmatica9Expert-1.27.0.zip",
                      "gameVersions": ["1.19.2", "Forge"],
                      "hashes": [{ "value": "0123456789abcdef0123456789abcdef01234567", "algo": 1 }]
                    }
                  ]
                }
              ]
            }"#,
        )
        .expect("CurseForge search response should parse");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].provider, "curseforge");
        assert_eq!(results[0].project_id, "890405");
        assert_eq!(results[0].latest_version_id.as_deref(), Some("5650506"));
        assert_eq!(results[0].game_versions, vec!["1.19.2"]);
        assert_eq!(results[0].loaders, vec!["forge"]);
        assert!(results[0].install_available);
    }

    #[test]
    fn curseforge_search_results_keep_pack_files_without_direct_download_url() {
        let results = curseforge_search_results_from_json(
            r#"{
              "data": [
                {
                  "id": 890405,
                  "name": "Enigmatica 9 Expert",
                  "slug": "enigmatica9expert",
                  "summary": "An expert pack.",
                  "downloadCount": 2400000,
                  "authors": [{ "name": "EnigmaticaModpacks" }],
                  "latestFiles": [
                    {
                      "id": 5650506,
                      "displayName": "1.27.0",
                      "fileName": "Enigmatica9Expert-1.27.0.zip",
                      "gameVersions": ["1.19.2", "Forge"],
                      "hashes": [{ "value": "0123456789abcdef0123456789abcdef01234567", "algo": 1 }]
                    }
                  ]
                }
              ]
            }"#,
        )
        .expect("CurseForge search response should parse");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].latest_version_id.as_deref(), Some("5650506"));
        assert!(results[0].install_available);
    }

    #[test]
    fn curseforge_project_id_resolves_from_slug_search_results() {
        let project_id = curseforge_project_id_from_search_json(
            r#"{
              "data": [
                {
                  "id": 890405,
                  "name": "Enigmatica 9 Expert",
                  "slug": "enigmatica9expert",
                  "summary": "An expert pack."
                },
                {
                  "id": 123,
                  "name": "Different Pack",
                  "slug": "different-pack",
                  "summary": "Not the requested pack."
                }
              ]
            }"#,
            "enigmatica9expert",
        )
        .expect("CurseForge slug should resolve");

        assert_eq!(project_id, 890405);
    }

    #[test]
    fn curseforge_exact_project_id_query_accepts_prism_style_hash_id() {
        assert_eq!(
            curseforge_exact_project_id_query("#890405").expect("exact project query should parse"),
            Some(890405)
        );
        assert_eq!(
            curseforge_exact_project_id_query("enigmatica").expect("non exact query should parse"),
            None
        );
    }

    #[test]
    fn curseforge_project_response_builds_search_result_with_icon() {
        let result = curseforge_search_result_from_project_json(
            r#"{
              "data": {
                "id": 890405,
                "name": "Enigmatica 9 Expert",
                "slug": "enigmatica9expert",
                "summary": "An expert pack.",
                "downloadCount": 2400000,
                "authors": [{ "name": "EnigmaticaModpacks" }],
                "logo": {
                  "title": "icon.png",
                  "thumbnailUrl": "https://media.forgecdn.net/avatars/890/icon.png",
                  "url": "https://media.forgecdn.net/avatars/890/full.png"
                },
                "latestFiles": [
                  {
                    "id": 5650506,
                    "displayName": "1.27.0",
                    "fileName": "Enigmatica9Expert-1.27.0.zip",
                    "downloadUrl": "https://edge.forgecdn.net/files/5650/506/Enigmatica9Expert-1.27.0.zip",
                    "gameVersions": ["1.19.2", "Forge"]
                  }
                ]
              }
            }"#,
        )
        .expect("CurseForge project response should parse");

        assert_eq!(result.provider, "curseforge");
        assert_eq!(result.project_id, "890405");
        assert_eq!(result.slug, "enigmatica9expert");
        assert_eq!(
            result.icon_url.as_deref(),
            Some("https://media.forgecdn.net/avatars/890/icon.png")
        );
        assert_eq!(result.latest_version_id.as_deref(), Some("5650506"));
        assert!(result.install_available);
    }

    #[test]
    fn curseforge_keyless_search_browses_seed_packs_without_api_key() {
        let results = curseforge_keyless_search_results("", 2)
            .expect("keyless CurseForge browse should return seed packs");

        assert_eq!(results.len(), 2);
        assert_eq!(results[0].provider, "curseforge");
        assert_eq!(results[0].project_id, "enigmatica9expert");
        assert_eq!(results[0].title, "Enigmatica 9 Expert");
        assert!(results[0].install_available);
        assert!(results[0].latest_version_id.is_none());
        assert_eq!(results[0].loaders, vec!["forge"]);
    }

    #[test]
    fn curseforge_keyless_search_matches_known_pack_query() {
        let results = curseforge_keyless_search_results("enigmatica", 12)
            .expect("keyless CurseForge search should match known packs");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].project_id, "enigmatica9expert");
        assert_eq!(results[0].game_versions, vec!["1.19.2"]);
    }

    #[test]
    fn curseforge_keyless_search_accepts_public_pack_page_url() {
        let results = curseforge_keyless_search_results(
            "https://www.curseforge.com/minecraft/modpacks/enigmatica9expert",
            12,
        )
        .expect("keyless CurseForge search should parse pack page links");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].project_id, "enigmatica9expert");
        assert_eq!(results[0].title, "Enigmatica 9 Expert");
    }

    #[test]
    fn curseforge_keyless_search_builds_installable_slug_guess() {
        let results = curseforge_keyless_search_results("Some New Pack", 12)
            .expect("keyless CurseForge search should build a slug suggestion");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].project_id, "some-new-pack");
        assert_eq!(results[0].title, "Some New Pack");
        assert!(results[0].install_available);
    }

    #[test]
    fn curseforge_file_response_builds_archive_download_plan() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let file = curseforge_file_from_file_json(
            r#"{
              "data": {
                "id": 5650506,
                "displayName": "1.27.0",
                "fileName": "Enigmatica9Expert-1.27.0.zip",
                "fileLength": 123456,
                "downloadUrl": "https://edge.forgecdn.net/files/5650/506/Enigmatica9Expert-1.27.0.zip",
                "gameVersions": ["1.19.2", "Forge"],
                "hashes": [
                  { "value": "0123456789abcdef0123456789abcdef01234567", "algo": 1 },
                  { "value": "0123456789abcdef0123456789abcdef", "algo": 2 }
                ]
              }
            }"#,
        )
        .expect("CurseForge file should parse");

        let plan = curseforge_download_plan_from_file(
            890405,
            Some("Enigmatica 9 Expert"),
            &file,
            &directories,
        )
        .expect("download plan should build");

        assert_eq!(plan.project_id, 890405);
        assert_eq!(plan.file_id, 5650506);
        assert_eq!(plan.name, "Enigmatica 9 Expert");
        assert_eq!(plan.archive_download_plan.items.len(), 1);
        let item = &plan.archive_download_plan.items[0];
        assert_eq!(
            item.url,
            "https://edge.forgecdn.net/files/5650/506/Enigmatica9Expert-1.27.0.zip"
        );
        assert_eq!(
            item.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(
            item.md5.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert!(item.destination.ends_with(
            "cache/modpack-archives/curseforge-890405-5650506/Enigmatica9Expert-1.27.0.zip"
        ));
    }

    #[test]
    fn curseforge_manifest_resolved_file_builds_mod_download_item() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let profile_root = root.path().join("profiles/stoneblock-4");
        let mods_dir = profile_root.join("mods");
        let manifest_file = CurseForgeManifestFile {
            project_id: 12345,
            file_id: 67890,
            file_name: None,
            download_url: None,
            required: true,
        };
        let resolved = CurseForgeFileResponse {
            id: 67890,
            display_name: Some("Example Mod".to_owned()),
            file_name: Some("example-neoforge.jar".to_owned()),
            file_length: Some(42),
            download_url: Some(
                "https://edge.forgecdn.net/files/67/890/example-neoforge.jar".to_owned(),
            ),
            game_versions: vec!["1.21.1".to_owned(), "NeoForge".to_owned()],
            hashes: vec![
                CurseForgeFileHashResponse {
                    value: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                    algo: 1,
                },
                CurseForgeFileHashResponse {
                    value: "0123456789abcdef0123456789abcdef".to_owned(),
                    algo: 2,
                },
            ],
        };

        let item = curseforge_manifest_download_item_from_resolved_file(
            &manifest_file,
            &resolved,
            &profile_root,
            &mods_dir,
        )
        .expect("resolved CurseForge file should build a mod download item");

        assert_eq!(item.id, "curseforge-mod-12345-67890");
        assert_eq!(item.kind, DownloadKind::PackFile);
        assert_eq!(
            item.url,
            "https://edge.forgecdn.net/files/67/890/example-neoforge.jar"
        );
        assert_eq!(
            item.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(
            item.md5.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(item.size, Some(42));
        assert!(item
            .destination
            .ends_with("profiles/stoneblock-4/mods/example-neoforge.jar"));
    }

    #[test]
    fn curseforge_manifest_resolved_file_falls_back_to_public_download_url() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let profile_root = root.path().join("profiles/stoneblock-4");
        let mods_dir = profile_root.join("mods");
        let manifest_file = CurseForgeManifestFile {
            project_id: 448233,
            file_id: 8287097,
            file_name: None,
            download_url: None,
            required: true,
        };
        let resolved = CurseForgeFileResponse {
            id: 8287097,
            display_name: None,
            file_name: Some("entityculling-neoforge-1.10.5-mc1.21.1.jar".to_owned()),
            file_length: Some(123),
            download_url: None,
            game_versions: Vec::new(),
            hashes: Vec::new(),
        };

        let item = curseforge_manifest_download_item_from_resolved_file(
            &manifest_file,
            &resolved,
            &profile_root,
            &mods_dir,
        )
        .expect("resolved CurseForge file without direct URL should use public fallback");

        assert_eq!(
            item.url,
            "https://www.curseforge.com/api/v1/mods/448233/files/8287097/download"
        );
        assert!(item
            .destination
            .ends_with("profiles/stoneblock-4/mods/entityculling-neoforge-1.10.5-mc1.21.1.jar"));
        assert_eq!(item.size, Some(123));
    }

    #[test]
    fn curseforge_exact_project_file_links_build_keyless_download_plan() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let request = InstallDiscoveredModpackRequest {
            provider: "curseforge".to_owned(),
            project_id: "890405".to_owned(),
            version_id: Some("5650506".to_owned()),
            name: Some("Enigmatica 9 Expert".to_owned()),
        };

        let plan = curseforge_exact_project_file_download_plan(&request, &directories)
            .expect("exact project file request should plan")
            .expect("numeric project/file request should use keyless direct plan");

        assert_eq!(plan.project_id, 890405);
        assert_eq!(plan.file_id, 5650506);
        assert_eq!(plan.name, "Enigmatica 9 Expert");
        assert_eq!(plan.file_name, "curseforge-890405-5650506.zip");
        let item = &plan.archive_download_plan.items[0];
        assert_eq!(
            item.url,
            "https://www.curseforge.com/api/v1/mods/890405/files/5650506/download"
        );
        assert!(item.sha1.is_none());
        assert!(item.md5.is_none());
        assert!(item.destination.ends_with(
            "cache/modpack-archives/curseforge-890405-5650506/curseforge-890405-5650506.zip"
        ));
    }

    #[test]
    fn curseforge_slug_file_links_build_keyless_download_plan() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let request = InstallDiscoveredModpackRequest {
            provider: "curseforge".to_owned(),
            project_id: "enigmatica9expert".to_owned(),
            version_id: Some("5650506".to_owned()),
            name: Some("Enigmatica 9 Expert".to_owned()),
        };

        let plan = curseforge_slug_file_download_plan(&request, &directories)
            .expect("slug file request should plan")
            .expect("slug/file request should use keyless web download plan");

        assert_eq!(plan.project_id, 0);
        assert_eq!(plan.file_id, 5650506);
        assert_eq!(plan.name, "Enigmatica 9 Expert");
        assert_eq!(plan.file_name, "curseforge-enigmatica9expert-5650506.zip");
        let item = &plan.archive_download_plan.items[0];
        assert_eq!(
            item.url,
            "https://www.curseforge.com/minecraft/modpacks/enigmatica9expert/download/5650506"
        );
        assert!(item.sha1.is_none());
        assert!(item.md5.is_none());
        assert!(item.destination.ends_with(
            "cache/modpack-archives/curseforge-enigmatica9expert-5650506/curseforge-enigmatica9expert-5650506.zip"
        ));
    }

    #[test]
    fn curseforge_plain_slug_links_build_keyless_latest_download_plan() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let request = InstallDiscoveredModpackRequest {
            provider: "curseforge".to_owned(),
            project_id: "enigmatica9expert".to_owned(),
            version_id: None,
            name: Some("Enigmatica 9 Expert".to_owned()),
        };

        let plan = curseforge_slug_latest_download_plan(&request, &directories)
            .expect("plain slug request should plan")
            .expect("plain slug request should use keyless latest download plan");

        assert_eq!(plan.project_id, 0);
        assert_eq!(plan.file_id, 0);
        assert_eq!(plan.name, "Enigmatica 9 Expert");
        assert_eq!(plan.file_name, "curseforge-enigmatica9expert-latest.zip");
        let item = &plan.archive_download_plan.items[0];
        assert_eq!(
            item.url,
            "https://www.curseforge.com/minecraft/modpacks/enigmatica9expert/download"
        );
        assert!(item.sha1.is_none());
        assert!(item.md5.is_none());
        assert!(item.destination.ends_with(
            "cache/modpack-archives/curseforge-enigmatica9expert-latest/curseforge-enigmatica9expert-latest.zip"
        ));
    }

    #[test]
    fn all_discover_search_uses_public_catalog_providers() {
        assert_eq!(
            DISCOVER_SEARCH_PROVIDERS,
            &[
                "curseforge",
                "modrinth",
                "atlauncher",
                "ftb",
                "ftb_legacy",
                "technic"
            ]
        );
        assert!(
            !DISCOVER_SEARCH_PROVIDERS.contains(&"ftb_private"),
            "private FTB packs require a code and should not be queried by All sources"
        );
    }

    #[test]
    fn all_discover_search_extracts_private_ftb_shortcut_codes() {
        assert_eq!(
            ftb_private_code_from_all_sources_query("private:FamilyCode"),
            Some("FamilyCode".to_owned())
        );
        assert_eq!(
            ftb_private_code_from_all_sources_query("ftb private FamilyCode"),
            Some("FamilyCode".to_owned())
        );
        assert_eq!(
            ftb_private_code_from_all_sources_query("ftb-private FamilyCode"),
            Some("FamilyCode".to_owned())
        );
        assert_eq!(
            ftb_private_code_from_all_sources_query("ftb_private FamilyCode"),
            Some("FamilyCode".to_owned())
        );
        assert_eq!(ftb_private_code_from_all_sources_query("private:"), None);
        assert_eq!(
            ftb_private_code_from_all_sources_query("private:family code"),
            None
        );
        assert_eq!(ftb_private_code_from_all_sources_query("family code"), None);
    }

    #[test]
    fn all_discover_search_interleaves_provider_results_before_truncating() {
        let results = interleave_discover_provider_results(
            vec![
                vec![
                    discover_test_result("curseforge", "curseforge-one"),
                    discover_test_result("curseforge", "curseforge-two"),
                    discover_test_result("curseforge", "curseforge-three"),
                ],
                vec![
                    discover_test_result("modrinth", "modrinth-one"),
                    discover_test_result("modrinth", "modrinth-two"),
                ],
                vec![discover_test_result("technic", "technic-one")],
            ],
            5,
        );

        assert_eq!(
            results
                .iter()
                .map(|result| format!("{}:{}", result.provider, result.slug))
                .collect::<Vec<_>>(),
            vec![
                "curseforge:curseforge-one",
                "modrinth:modrinth-one",
                "technic:technic-one",
                "curseforge:curseforge-two",
                "modrinth:modrinth-two",
            ]
        );
    }

    #[test]
    fn discover_provider_query_recognizes_provider_page_links() {
        let cases = [
            (
                "https://modrinth.com/modpack/fabulously-optimized/version/abc123",
                "modrinth",
                "fabulously-optimized",
                Some("abc123"),
            ),
            (
                "https://www.curseforge.com/minecraft/modpacks/enigmatica9expert/files/5650506",
                "curseforge",
                "enigmatica9expert",
                Some("5650506"),
            ),
            (
                "https://atlauncher.com/pack/SevTechAges/versions/3.2.3",
                "atlauncher",
                "SevTechAges",
                Some("3.2.3"),
            ),
            (
                "https://feed-the-beast.com/modpacks/126-ftb-presents-direwolf20-1-21/versions/12482",
                "ftb",
                "126",
                Some("12482"),
            ),
            (
                "https://dist.creeper.host/FTB2/modpacks/FTBAcademy/1_1_0/FTBAcademy.zip",
                "ftb_legacy",
                "public:FTBAcademy:FTBAcademy.zip",
                Some("1.1.0"),
            ),
            (
                "https://www.technicpack.net/modpack/tekxit-3-official-1122.123456",
                "technic",
                "tekxit-3-official-1122",
                None,
            ),
            (
                "prismlauncher://install?platform=modrinth&projectId=fabulously-optimized&versionId=preview",
                "modrinth",
                "fabulously-optimized",
                Some("preview"),
            ),
            (
                "multimc://install?platform=flame&addonId=890405&fileId=5650506",
                "curseforge",
                "890405",
                Some("5650506"),
            ),
            (
                "prismlauncher://install?platform=atlauncher&pack=SevTechAges&version=3.2.3",
                "atlauncher",
                "SevTechAges",
                Some("3.2.3"),
            ),
            (
                "prismlauncher://install?platform=ftb&packId=126&versionId=12482",
                "ftb",
                "126",
                Some("12482"),
            ),
            (
                "prismlauncher://install?platform=ftb-legacy&pack=FTBAcademy&file=FTBAcademy.zip&version=1.1.0",
                "ftb_legacy",
                "public:FTBAcademy:FTBAcademy.zip",
                Some("1.1.0"),
            ),
            (
                "prismlauncher://install?platform=ftb-private&code=familycode",
                "ftb_private",
                "familycode",
                None,
            ),
            (
                "prismlauncher://install?platform=technic&slug=hexxit&build=1.0.10",
                "technic",
                "hexxit",
                Some("1.0.10"),
            ),
        ];

        for (url, provider, project_id, version_id) in cases {
            let result = discover_provider_result_from_query(url)
                .expect("provider link should parse")
                .expect("provider link should return a result");
            assert_eq!(result.provider, provider);
            assert_eq!(result.project_id, project_id);
            assert_eq!(result.latest_version_id.as_deref(), version_id);
            assert!(result.install_available);
        }
    }

    #[test]
    fn discover_provider_query_recognizes_curseforge_install_scheme() {
        let result = discover_provider_result_from_query(
            "curseforge://install?addonId=890405&fileId=5650506",
        )
        .expect("curseforge install link should parse")
        .expect("curseforge install link should return a result");

        assert_eq!(result.provider, "curseforge");
        assert_eq!(result.project_id, "890405");
        assert_eq!(result.latest_version_id.as_deref(), Some("5650506"));
        assert!(result.install_available);
    }

    fn discover_test_result(provider: &str, slug: &str) -> DiscoverModpackSearchResult {
        DiscoverModpackSearchResult {
            provider: provider.to_owned(),
            project_id: slug.to_owned(),
            slug: slug.to_owned(),
            title: slug.to_owned(),
            description: "Test modpack.".to_owned(),
            author: "Test".to_owned(),
            icon_url: None,
            downloads: 0,
            follows: 0,
            game_versions: Vec::new(),
            loaders: Vec::new(),
            latest_version_id: None,
            install_available: true,
            install_note: None,
        }
    }

    #[test]
    fn atlauncher_search_results_filter_public_packs() {
        let results = atlauncher_search_results_from_json(
            r#"{
              "error": false,
              "code": 200,
              "data": [
                {
                  "id": 468,
                  "name": "SevTech: Ages",
                  "safeName": "SevTechAges",
                  "type": "public",
                  "versions": [
                    { "version": "3.2.2", "minecraft": "1.12.2", "published": 1639190275 },
                    { "version": "3.2.3", "minecraft": "1.12.2", "published": 1639772583 }
                  ]
                },
                {
                  "id": 11,
                  "name": "Private Server",
                  "safeName": "PrivateServer",
                  "type": "private",
                  "versions": []
                }
              ]
            }"#,
            "sevtech",
            12,
        )
        .expect("ATLauncher response should parse");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].provider, "atlauncher");
        assert_eq!(results[0].project_id, "SevTechAges");
        assert_eq!(results[0].title, "SevTech: Ages");
        assert_eq!(results[0].game_versions, vec!["1.12.2"]);
        assert_eq!(results[0].latest_version_id.as_deref(), Some("3.2.3"));
        assert!(results[0].install_available);
        assert!(results[0].install_note.is_none());
    }

    #[test]
    fn atlauncher_latest_version_resolves_from_pack_index() {
        let version = latest_atlauncher_version_id_from_packs_json(
            r#"{
              "data": [
                {
                  "name": "SevTech: Ages",
                  "safeName": "SevTechAges",
                  "type": "public",
                  "versions": [
                    { "version": "3.2.2", "minecraft": "1.12.2", "published": 1639190275 },
                    { "version": "3.2.3", "minecraft": "1.12.2", "published": 1639772583 }
                  ]
                }
              ]
            }"#,
            "sevtechages",
        )
        .expect("ATLauncher latest version should resolve");

        assert_eq!(version, "3.2.3");
    }

    #[test]
    fn atlauncher_install_plan_builds_profile_and_downloads() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let plan = atlauncher_install_plan_from_config_json(
            "SevTechAges",
            "3.2.3",
            Some("SevTech: Ages"),
            &directories,
            r#"{
              "version": "3.2.3",
              "minecraft": "1.12.2",
              "loader": {
                "type": "forge",
                "metadata": {
                  "minecraft": "1.12.2",
                  "version": "14.23.5.2860",
                  "rawVersion": "1.12.2-14.23.5.2860"
                }
              },
              "mods": [
                {
                  "name": "No World Gen 5 You",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/SevTechAges/files/3.2.3/NoWorldgen5You-1.12.2-1.0.6.jar",
                  "file": "NoWorldgen5You-1.12.2-1.0.6.jar",
                  "md5": "232105adbce120e493bb7f53ccdb232b",
                  "filesize": 16882,
                  "client": true,
                  "server": true,
                  "optional": false
                },
                {
                  "name": "Server Script",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/SevTechAges/files/3.2.3/server-only.jar",
                  "file": "server-only.jar",
                  "client": false,
                  "server": true,
                  "optional": false
                },
                {
                  "name": "Optional Client Mod",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/SevTechAges/files/3.2.3/optional.jar",
                  "file": "optional.jar",
                  "client": true,
                  "optional": true
                }
              ]
            }"#,
        )
        .expect("ATLauncher install plan should parse");

        assert_eq!(plan.profile.id, "atlauncher-sevtechages");
        assert_eq!(plan.profile.name, "SevTech: Ages");
        assert_eq!(plan.profile.loader, ModLoader::Forge);
        assert_eq!(plan.profile.game_version, "1.12.2");
        assert_eq!(plan.loader_version.as_deref(), Some("14.23.5.2860"));
        assert_eq!(plan.file_download_plan.items.len(), 1);
        let item = &plan.file_download_plan.items[0];
        assert_eq!(item.kind, DownloadKind::PackFile);
        assert_eq!(
            item.url,
            "https://download.nodecdn.net/containers/atl/packs/SevTechAges/files/3.2.3/NoWorldgen5You-1.12.2-1.0.6.jar"
        );
        assert_eq!(
            item.md5.as_deref(),
            Some("232105adbce120e493bb7f53ccdb232b")
        );
        assert!(item.destination.replace('\\', "/").ends_with(
            "data/profiles/atlauncher-sevtechages/mods/NoWorldgen5You-1.12.2-1.0.6.jar"
        ));
    }

    #[test]
    fn atlauncher_install_plan_downloads_and_extracts_configs_bundle() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let plan = atlauncher_install_plan_from_config_json(
            "SevTechAges",
            "3.2.3",
            Some("SevTech: Ages"),
            &directories,
            r#"{
              "version": "3.2.3",
              "minecraft": "1.12.2",
              "loader": {
                "type": "forge",
                "metadata": {
                  "minecraft": "1.12.2",
                  "version": "14.23.5.2860",
                  "rawVersion": "1.12.2-14.23.5.2860"
                }
              },
              "mods": [
                {
                  "name": "No World Gen 5 You",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/SevTechAges/files/3.2.3/NoWorldgen5You-1.12.2-1.0.6.jar",
                  "file": "NoWorldgen5You-1.12.2-1.0.6.jar",
                  "client": true,
                  "optional": false
                }
              ],
              "configs": {
                "sha1": "d7ab58e918e97e30e751df6c2a58383c432d4185",
                "filesize": 20926719
              }
            }"#,
        )
        .expect("ATLauncher install plan should parse configs");

        let config_archive = plan
            .extract_archives
            .iter()
            .find(|archive| archive.label == "config files")
            .expect("config archive path should be planned");
        let config_item = plan
            .file_download_plan
            .items
            .iter()
            .find(|item| item.id == "atlauncher-configs-atlauncher-sevtechages")
            .expect("configs download should be included");
        assert_eq!(
            config_item.url,
            "https://download.nodecdn.net/containers/atl/packs/SevTechAges/versions/3.2.3/Configs.zip"
        );
        assert_eq!(
            config_item.sha1.as_deref(),
            Some("d7ab58e918e97e30e751df6c2a58383c432d4185")
        );
        assert_eq!(config_item.size, Some(20926719));

        write_zip_archive(
            &config_archive.archive_path,
            &[
                ("config/example.cfg", b"enabled=true"),
                ("scripts/main.zs", b"print('hi');"),
            ],
        );
        let extraction =
            extract_atlauncher_archives(&plan.extract_archives, &plan.profile, &directories)
                .expect("configs should extract");

        assert_eq!(extraction.operation, LauncherOperation::ImportProfile);
        assert!(root
            .path()
            .join("data/profiles/atlauncher-sevtechages/config/example.cfg")
            .is_file());
        assert!(root
            .path()
            .join("data/profiles/atlauncher-sevtechages/scripts/main.zs")
            .is_file());
    }

    #[test]
    fn atlauncher_install_plan_extracts_client_archive_entries() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let plan = atlauncher_install_plan_from_config_json(
            "ExtractPack",
            "1.0.0",
            Some("Extract Pack"),
            &directories,
            r#"{
              "version": "1.0.0",
              "minecraft": "1.12.2",
              "loader": {
                "type": "forge",
                "metadata": { "version": "14.23.5.2860" }
              },
              "mods": [
                {
                  "name": "Client Scripts",
                  "type": "extract",
                  "extractTo": "root",
                  "extractFolder": "overrides",
                  "download": "server",
                  "url": "packs/ExtractPack/files/1.0.0/client-scripts.zip",
                  "file": "client-scripts.zip",
                  "md5": "0123456789abcdef0123456789abcdef",
                  "filesize": 1234,
                  "client": true,
                  "optional": false
                },
                {
                  "name": "Normal Mod",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/ExtractPack/files/1.0.0/normal.jar",
                  "file": "normal.jar",
                  "client": true,
                  "optional": false
                }
              ]
            }"#,
        )
        .expect("ATLauncher extract entry should plan");

        let extract_archive = plan
            .extract_archives
            .iter()
            .find(|archive| archive.label == "Client Scripts")
            .expect("extract archive should be planned");
        assert_eq!(extract_archive.destination_dir, PathBuf::new());
        assert_eq!(extract_archive.strip_prefix.as_deref(), Some("overrides"));
        let extract_item = plan
            .file_download_plan
            .items
            .iter()
            .find(|item| {
                item.id
                    .starts_with("atlauncher-extract-atlauncher-extractpack")
            })
            .expect("extract archive download should be included");
        assert_eq!(
            extract_item.url,
            "https://download.nodecdn.net/containers/atl/packs/ExtractPack/files/1.0.0/client-scripts.zip"
        );
        assert_eq!(
            extract_item.md5.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );

        write_zip_archive(
            &extract_archive.archive_path,
            &[
                ("overrides/scripts/main.zs", b"print('hi');"),
                ("overrides/config/example.cfg", b"enabled=true"),
                ("server-only/skip.txt", b"skip"),
            ],
        );
        extract_atlauncher_archives(&plan.extract_archives, &plan.profile, &directories)
            .expect("extract archive should unpack");

        assert!(root
            .path()
            .join("data/profiles/atlauncher-extractpack/scripts/main.zs")
            .is_file());
        assert!(root
            .path()
            .join("data/profiles/atlauncher-extractpack/config/example.cfg")
            .is_file());
        assert!(!root
            .path()
            .join("data/profiles/atlauncher-extractpack/server-only/skip.txt")
            .exists());
    }

    #[test]
    fn ftb_search_result_extracts_latest_version_targets() {
        let result = ftb_search_result_from_pack_json(
            r#"{
              "id": 126,
              "name": "FTB Presents Direwolf20 1.21",
              "synopsis": "Join Direwolf20 for an immersive Minecraft journey.",
              "installs": 47091,
              "plays": 239067,
              "authors": [{ "id": 8, "name": "FTB Team", "type": "team" }],
              "versions": [
                {
                  "id": 12482,
                  "name": "1.0.0",
                  "updated": 1726343594,
                  "targets": [
                    { "version": "21.1.51", "name": "neoforge", "type": "modloader" },
                    { "version": "1.21.1", "name": "minecraft", "type": "game" }
                  ]
                }
              ],
              "art": [
                { "url": "https://apps.modpacks.ch/modpacks/art/115/logo.png", "type": "square" }
              ]
            }"#,
        )
        .expect("FTB pack response should parse");

        assert_eq!(result.provider, "ftb");
        assert_eq!(result.project_id, "126");
        assert_eq!(result.title, "FTB Presents Direwolf20 1.21");
        assert_eq!(result.author, "FTB Team");
        assert_eq!(result.game_versions, vec!["1.21.1"]);
        assert_eq!(result.loaders, vec!["neoforge"]);
        assert_eq!(result.latest_version_id.as_deref(), Some("12482"));
        assert_eq!(
            result.icon_url.as_deref(),
            Some("https://apps.modpacks.ch/modpacks/art/115/logo.png")
        );
        assert!(result.install_available);
    }

    #[test]
    fn ftb_search_index_keeps_only_ftb_pack_ids() {
        let pack_ids = ftb_modpack_ids_from_index_json(
            r#"{
              "packs": [14, 24, 31],
              "curseforge": [281999, 1103362],
              "total": 5,
              "limit": 10,
              "refreshed": 1782935236
            }"#,
        )
        .expect("FTB search index should parse");

        assert_eq!(pack_ids, vec![14, 24, 31]);
    }

    #[test]
    fn ftb_latest_version_resolves_from_pack_detail() {
        let version = latest_ftb_version_id_from_pack_json(
            r#"{
              "id": 126,
              "name": "FTB Presents Direwolf20 1.21",
              "versions": [
                { "id": 12000, "updated": 1700000000, "targets": [] },
                { "id": 12482, "updated": 1726343594, "targets": [] }
              ]
            }"#,
        )
        .expect("FTB latest version should resolve");

        assert_eq!(version, "12482");
    }

    #[test]
    fn ftb_legacy_search_results_parse_public_feed() {
        let results = ftb_legacy_search_results_from_xml(
            r#"<modpacks>
              <modpack
                author="The FTB Team"
                description="Learn modded Minecraft.&lt;br&gt;Quest-guided."
                name="FTB Academy"
                version="1.1.0"
                mcVersion="1.12.2"
                dir="FTBAcademy"
                url="FTBAcademy.zip"
                oldVersions="1.1.0;1.0.0" />
              <modpack
                author="Broken"
                description="No version."
                name="Broken Pack"
                version=""
                mcVersion="1.12.2"
                dir="Broken"
                url="Broken.zip"
                oldVersions="" />
            </modpacks>"#,
            "public",
            None,
        )
        .expect("FTB Legacy feed should parse");

        assert_eq!(results.len(), 1);
        let result = &results[0];
        assert_eq!(result.provider, "ftb_legacy");
        assert_eq!(result.project_id, "public:FTBAcademy:FTBAcademy.zip");
        assert_eq!(result.slug, "FTBAcademy");
        assert_eq!(result.title, "FTB Academy");
        assert_eq!(result.author, "The FTB Team");
        assert_eq!(result.game_versions, vec!["1.12.2"]);
        assert_eq!(result.latest_version_id.as_deref(), Some("1.1.0"));
        assert!(result.install_available);
        assert!(result
            .install_note
            .as_deref()
            .unwrap_or_default()
            .contains("common FTB Legacy zips"));
        assert_eq!(result.description, "Learn modded Minecraft. Quest-guided.");
    }

    #[test]
    fn ftb_private_search_results_preserve_private_code() {
        let results = ftb_legacy_search_results_from_xml(
            r#"<modpacks>
              <modpack
                author=""
                description="Shared with friends."
                name="Family Pack"
                version="1.0.0"
                mcVersion="1.12.2"
                dir="FamilyPack"
                url="FamilyPack.zip"
                oldVersions="" />
            </modpacks>"#,
            "private",
            Some("familycode"),
        )
        .expect("FTB private feed should parse");

        assert_eq!(results.len(), 1);
        let result = &results[0];
        assert_eq!(result.provider, "ftb_private");
        assert_eq!(
            result.project_id,
            "private:familycode:FamilyPack:FamilyPack.zip"
        );
        assert_eq!(result.author, "Private FTB Legacy");
        assert_eq!(result.latest_version_id.as_deref(), Some("1.0.0"));
        assert!(result.install_available);
    }

    #[test]
    fn technic_search_results_parse_list_and_single_pack() {
        let results = technic_search_results_from_json(
            r#"{
              "modpacks": [
                {
                  "id": "552552",
                  "name": "Hexxit",
                  "slug": "hexxit",
                  "url": "https://www.technicpack.net/modpack/hexxit.552552",
                  "iconUrl": "https://cdn.technicpack.net/platform2/pack-icons/552552.png"
                },
                {
                  "id": "vanilla",
                  "name": "Vanilla",
                  "slug": "vanilla",
                  "iconUrl": "https://cdn.technicpack.net/platform2/pack-icons/vanilla.png"
                }
              ]
            }"#,
            12,
        )
        .expect("Technic search response should parse");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].provider, "technic");
        assert_eq!(results[0].project_id, "hexxit");
        assert_eq!(results[0].title, "Hexxit");
        assert!(!results[0].install_available);
        assert!(results[0]
            .install_note
            .as_deref()
            .unwrap_or_default()
            .contains("metadata/download resolution"));

        let single = technic_search_results_from_json(
            r#"{
              "id": 552552,
              "name": "hexxit",
              "displayName": "Hexxit",
              "user": "sct",
              "minecraft": "1.4.7",
              "version": "1.0.11",
              "url": "https://downloads.example.com/hexxit.zip",
              "installs": 7792104,
              "runs": 51297193,
              "description": "Gear up and set forth.",
              "icon": { "url": "https://cdn.technicpack.net/platform2/pack-icons/552552.png" }
            }"#,
            12,
        )
        .expect("Technic single response should parse");

        assert_eq!(single.len(), 1);
        assert_eq!(single[0].slug, "hexxit");
        assert_eq!(single[0].game_versions, vec!["1.4.7"]);
        assert_eq!(single[0].latest_version_id.as_deref(), Some("1.0.11"));
        assert_eq!(single[0].downloads, 7_792_104);
        assert!(single[0].install_available);
        assert!(single[0]
            .install_note
            .as_deref()
            .unwrap_or_default()
            .contains("direct Technic zip"));

        let solder = technic_search_results_from_json(
            r#"{
              "name": "the-1122-pack",
              "displayName": "The 1.12.2 Pack",
              "minecraft": "1.12.2",
              "solder": "https://solder.technicpack.net/api/"
            }"#,
            12,
        )
        .expect("Technic Solder response should parse");
        assert_eq!(solder.len(), 1);
        assert!(solder[0].install_available);
        assert!(solder[0]
            .install_note
            .as_deref()
            .unwrap_or_default()
            .contains("Solder"));
    }

    #[test]
    fn technic_archive_builds_install_plan_and_extracts_files() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let archive_path = root.path().join("tekxit.zip");
        write_zip_archive(
            &archive_path,
            &[
                (
                    "bin/version.json",
                    br#"{
                      "inheritsFrom": "1.12.2",
                      "libraries": [
                        { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }
                      ]
                    }"#,
                ),
                ("mods/example.jar", b"mod"),
                ("config/example.cfg", b"config"),
            ],
        );
        let download_plan = TechnicModpackDownloadPlan {
            slug: "tekxit-3-official-1122".to_owned(),
            name: "Tekxit 3 [Official]".to_owned(),
            minecraft_version: "1.12.2".to_owned(),
            pack_version: Some("1.3".to_owned()),
            archive_download_plan: DownloadPlan {
                version_id: "technic-archive-test".to_owned(),
                items: Vec::new(),
            },
            archive_path: archive_path.clone(),
            module_archive_paths: Vec::new(),
            source_kind: TechnicModpackDownloadKind::DirectZip,
        };

        let plan = build_technic_modpack_archive_install_plan(
            &archive_path,
            &download_plan,
            None,
            &directories,
        )
        .expect("Technic archive should build an install plan");
        assert_eq!(plan.profile.id, "technic-tekxit-3-official-1122");
        assert_eq!(plan.profile.loader, ModLoader::Forge);
        assert_eq!(plan.profile.game_version, "1.12.2");
        assert_eq!(plan.loader_version.as_deref(), Some("14.23.5.2860"));
        assert_eq!(plan.profile.installed_pack_version.as_deref(), Some("1.3"));

        extract_technic_modpack_archive(&archive_path, &plan, &directories)
            .expect("Technic archive should extract");
        let profile_root =
            profile_data_dir(&directories, &plan.profile.id).expect("profile root should resolve");
        assert!(profile_root.join("mods/example.jar").exists());
        assert!(profile_root.join("config/example.cfg").exists());
    }

    #[test]
    fn technic_legacy_modpack_jar_reads_forge_properties() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let nested_jar = root.path().join("modpack.jar");
        write_zip_archive(
            &nested_jar,
            &[(
                "forgeversion.properties",
                b"forge.major.number=7\nforge.minor.number=8\nforge.revision.number=1\nforge.build.number=738\n",
            )],
        );
        let nested_bytes = fs::read(&nested_jar).expect("nested jar should read");
        let archive_path = root.path().join("tekkit-lite.zip");
        write_zip_archive(
            &archive_path,
            &[
                ("bin/modpack.jar", nested_bytes.as_slice()),
                ("mods/example.jar", b"mod"),
                ("config/example.cfg", b"config"),
            ],
        );
        let download_plan = TechnicModpackDownloadPlan {
            slug: "tekkit-lite".to_owned(),
            name: "Tekkit Lite".to_owned(),
            minecraft_version: "1.4.7".to_owned(),
            pack_version: Some("0.6.6".to_owned()),
            archive_download_plan: DownloadPlan {
                version_id: "technic-legacy-archive-test".to_owned(),
                items: Vec::new(),
            },
            archive_path: archive_path.clone(),
            module_archive_paths: Vec::new(),
            source_kind: TechnicModpackDownloadKind::DirectZip,
        };

        let plan = build_technic_modpack_archive_install_plan(
            &archive_path,
            &download_plan,
            None,
            &directories,
        )
        .expect("Technic legacy archive should build an install plan");
        assert_eq!(plan.profile.loader, ModLoader::Forge);
        assert_eq!(plan.profile.game_version, "1.4.7");
        assert_eq!(plan.loader_version.as_deref(), Some("7.8.1.738"));

        extract_technic_modpack_archive(&archive_path, &plan, &directories)
            .expect("Technic legacy archive should extract");
        let profile_root =
            profile_data_dir(&directories, &plan.profile.id).expect("profile root should resolve");
        assert!(profile_root.join("bin/modpack.jar").exists());
        assert!(profile_root.join("mods/example.jar").exists());
        assert!(profile_root.join("config/example.cfg").exists());
    }

    #[test]
    fn technic_archive_rejects_unsafe_paths() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let archive_path = root.path().join("unsafe.zip");
        write_zip_archive(&archive_path, &[("../escape.txt", b"bad")]);

        let result =
            extract_technic_zip_root_to_profile(&archive_path, &root.path().join("profile"));
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Technic archive path"));
    }

    #[test]
    fn technic_solder_modules_build_plan_and_extract() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let modules_root = root.path().join("modules");
        let core_module = modules_root.join("core.zip");
        let files_module = modules_root.join("files.zip");
        let nested_version = root.path().join("modpack.jar");
        write_zip_archive(
            &nested_version,
            &[(
                "version.json",
                br#"{
                  "inheritsFrom": "1.12.2",
                  "libraries": [
                    { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }
                  ]
                }"#,
            )],
        );
        let nested_bytes = fs::read(&nested_version).expect("nested jar should read");
        write_zip_archive(
            &core_module,
            &[("bin/modpack.jar", nested_bytes.as_slice())],
        );
        write_zip_archive(
            &files_module,
            &[
                ("mods/example.jar", b"mod"),
                ("config/example.cfg", b"config"),
            ],
        );
        let metadata = TechnicModpackMetadata {
            slug: "the-1122-pack".to_owned(),
            name: "The 1.12.2 Pack".to_owned(),
            minecraft_version: "1.12.2".to_owned(),
            pack_version: Some("1.6.6".to_owned()),
            archive_url: None,
            solder_url: Some("https://solder.technicpack.net/api/".to_owned()),
        };
        let solder_plan = technic_solder_download_plan_from_build_json(
            &metadata,
            "The 1.12.2 Pack",
            "1.6.6",
            &modules_root,
            "test",
            r#"{
              "minecraft": "1.12.2",
              "mods": [
                {
                  "name": "core",
                  "version": "1.0.0",
                  "md5": "0123456789abcdef0123456789abcdef",
                  "url": "https://mirror.example.com/core.zip",
                  "filesize": 120
                },
                {
                  "name": "files",
                  "version": "1.0.0",
                  "md5": "fedcba9876543210fedcba9876543210",
                  "url": "https://mirror.example.com/files.zip",
                  "filesize": 80
                }
              ]
            }"#,
        )
        .expect("Solder build should parse");
        assert_eq!(solder_plan.download_plan.items.len(), 2);
        assert_eq!(
            solder_plan.download_plan.items[0].md5.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );

        let download_plan = TechnicModpackDownloadPlan {
            slug: metadata.slug,
            name: solder_plan.name,
            minecraft_version: solder_plan.minecraft_version,
            pack_version: Some(solder_plan.pack_version),
            archive_download_plan: solder_plan.download_plan,
            archive_path: modules_root.clone(),
            module_archive_paths: vec![core_module, files_module],
            source_kind: TechnicModpackDownloadKind::SolderModules,
        };
        let plan = build_technic_modpack_archive_install_plan(
            &download_plan.archive_path,
            &download_plan,
            None,
            &directories,
        )
        .expect("Technic Solder modules should build install plan");
        assert_eq!(plan.profile.loader, ModLoader::Forge);
        assert_eq!(plan.profile.game_version, "1.12.2");
        assert_eq!(plan.loader_version.as_deref(), Some("14.23.5.2860"));

        extract_technic_modpack_archive(&download_plan.archive_path, &plan, &directories)
            .expect("Technic Solder modules should extract");
        let profile_root =
            profile_data_dir(&directories, &plan.profile.id).expect("profile root should resolve");
        assert!(profile_root.join("bin/modpack.jar").exists());
        assert!(profile_root.join("mods/example.jar").exists());
        assert!(profile_root.join("config/example.cfg").exists());
    }

    #[test]
    fn ftb_legacy_metadata_builds_download_and_extract_plan() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let metadata = ftb_legacy_metadata_from_xml(
            r#"<modpacks>
              <modpack
                author="The FTB Team"
                name="FTB Academy"
                version="1.1.0"
                mcVersion="1.12.2"
                dir="FTBAcademy"
                url="FTBAcademy.zip"
                oldVersions="1.1.0;1.0.0" />
            </modpacks>"#,
            "public",
            "FTBAcademy",
            "FTBAcademy.zip",
        )
        .expect("FTB Legacy metadata feed should parse")
        .expect("metadata should be found");

        assert_eq!(metadata.name, "FTB Academy");
        assert_eq!(metadata.feed_kind, "public");
        assert_eq!(metadata.minecraft_version, "1.12.2");
        assert_eq!(metadata.pack_version, "1.1.0");

        let archive_path = root.path().join("FTBAcademy.zip");
        write_zip_archive(
            &archive_path,
            &[
                (
                    "minecraft/pack.json",
                    br#"{
                      "libraries": [
                        { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }
                      ]
                    }"#,
                ),
                ("minecraft/config/example.cfg", b"enabled=true".as_slice()),
            ],
        );
        let download_plan = FtbLegacyModpackDownloadPlan {
            name: metadata.name,
            feed_kind: metadata.feed_kind,
            directory: metadata.directory,
            file_name: metadata.file_name,
            minecraft_version: metadata.minecraft_version,
            pack_version: metadata.pack_version,
            archive_download_plan: DownloadPlan {
                version_id: "ftb-legacy-test-archive".to_owned(),
                items: Vec::new(),
            },
            archive_path: archive_path.clone(),
        };
        let plan = build_ftb_legacy_modpack_archive_install_plan(
            &archive_path,
            &download_plan,
            Some("FTB Academy"),
            &directories,
        )
        .expect("FTB Legacy archive plan should build");

        assert_eq!(plan.profile.id, "ftb-legacy-ftb-academy");
        assert_eq!(plan.profile.loader, ModLoader::Forge);
        assert_eq!(plan.profile.game_version, "1.12.2");
        assert_eq!(
            plan.profile.installed_pack_version.as_deref(),
            Some("1.1.0")
        );
        assert_eq!(plan.loader_version.as_deref(), Some("14.23.5.2860"));

        extract_ftb_legacy_modpack_archive(&archive_path, &plan, &directories)
            .expect("FTB Legacy archive should extract");
        assert!(root
            .path()
            .join("data/profiles/ftb-legacy-ftb-academy/config/example.cfg")
            .is_file());
    }

    #[test]
    fn ftb_legacy_archive_rejects_path_traversal() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let archive_path = root.path().join("BadLegacy.zip");
        write_zip_archive(
            &archive_path,
            &[
                (
                    "minecraft/pack.json",
                    br#"{
                      "libraries": [
                        { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }
                      ]
                    }"#,
                ),
                ("minecraft/../escape.txt", b"bad".as_slice()),
            ],
        );
        let profile = ProfileSummary {
            id: "ftb-legacy-bad".to_owned(),
            name: "Bad Legacy".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.12.2".to_owned(),
            installed_pack_version: Some("1.0.0".to_owned()),
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let plan = FtbLegacyModpackArchiveInstallPlan {
            profile,
            loader_version: Some("14.23.5.2860".to_owned()),
        };
        let error = extract_ftb_legacy_modpack_archive(&archive_path, &plan, &directories)
            .expect_err("path traversal should be rejected");
        assert!(error
            .to_string()
            .contains("FTB Legacy archive Minecraft path"));
    }

    #[test]
    fn ftb_install_plan_builds_profile_and_client_file_downloads() {
        let root = tempfile::tempdir().expect("tempdir should create");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let plan = ftb_install_plan_from_version_json(
            "126",
            "12482",
            Some("FTB Presents Direwolf20 1.21"),
            &directories,
            r#"{
              "status": "success",
              "targets": [
                { "version": "21.1.51", "id": 10353, "name": "neoforge", "type": "modloader" },
                { "version": "1.21.1", "id": 10271, "name": "minecraft", "type": "game" }
              ],
              "specs": { "minimum": 4096, "recommended": 6144 },
              "files": [
                {
                  "id": 359393,
                  "path": "./config/CoroUtil/",
                  "url": "https://dist.modpacks.ch/modpacks/example/config/CoroUtil/sha",
                  "sha1": "3bd7d98616d2c4ff4ee7c8e12257bf7e5891d955",
                  "size": 121,
                  "serveronly": false,
                  "optional": false,
                  "name": "General.toml"
                },
                {
                  "id": 1,
                  "path": "./mods/",
                  "url": "https://dist.modpacks.ch/server-only.jar",
                  "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "size": 1,
                  "serveronly": true,
                  "optional": false,
                  "name": "server-only.jar"
                },
                {
                  "id": 2,
                  "path": "./mods/",
                  "url": "https://dist.modpacks.ch/optional.jar",
                  "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                  "size": 1,
                  "serveronly": false,
                  "optional": true,
                  "name": "optional.jar"
                }
              ]
            }"#,
        )
        .expect("FTB install plan should parse");

        assert_eq!(plan.profile.id, "ftb-126");
        assert_eq!(plan.profile.name, "FTB Presents Direwolf20 1.21");
        assert_eq!(plan.profile.loader, ModLoader::Neoforge);
        assert_eq!(plan.profile.game_version, "1.21.1");
        assert_eq!(
            plan.profile.installed_pack_version.as_deref(),
            Some("12482")
        );
        assert_eq!(plan.profile.memory_mb, 6144);
        assert_eq!(plan.loader_version.as_deref(), Some("21.1.51"));
        assert_eq!(plan.file_download_plan.items.len(), 1);
        let item = &plan.file_download_plan.items[0];
        assert_eq!(item.id, "ftb-file-359393");
        assert_eq!(item.kind, DownloadKind::PackFile);
        assert_eq!(
            item.sha1.as_deref(),
            Some("3bd7d98616d2c4ff4ee7c8e12257bf7e5891d955")
        );
        assert!(item
            .destination
            .replace('\\', "/")
            .ends_with("data/profiles/ftb-126/config/CoroUtil/General.toml"));
    }

    #[test]
    fn modrinth_archive_resolution_prefers_primary_mrpack_file() {
        let resolution = modrinth_archive_resolution_from_versions_json(
            "1KVo5zza",
            r#"[
              {
                "id": "version-new",
                "name": "New version",
                "files": [
                  {
                    "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/new/signature.zip",
                    "filename": "signature.zip",
                    "primary": true,
                    "size": 100,
                    "hashes": { "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
                  },
                  {
                    "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/new/pack.mrpack",
                    "filename": "pack.mrpack",
                    "primary": false,
                    "size": 2048,
                    "hashes": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
                  }
                ]
              },
              {
                "id": "version-old",
                "name": "Old version",
                "files": [
                  {
                    "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/old/old.mrpack",
                    "filename": "old.mrpack",
                    "primary": true,
                    "size": 1024,
                    "hashes": { "sha1": "cccccccccccccccccccccccccccccccccccccccc" }
                  }
                ]
              }
            ]"#,
        )
        .expect("version response should resolve an archive");

        assert_eq!(resolution.project_id, "1KVo5zza");
        assert_eq!(resolution.version_id, "version-new");
        assert_eq!(resolution.file_name, "pack.mrpack");
        assert_eq!(resolution.size, Some(2048));
    }

    #[test]
    fn modrinth_archive_resolution_rejects_missing_archives() {
        let error = modrinth_archive_resolution_from_versions_json(
            "1KVo5zza",
            r#"[{
              "id": "version-new",
              "name": "New version",
              "files": [{
                "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/new/readme.txt",
                "filename": "readme.txt",
                "primary": true,
                "hashes": { "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
              }]
            }]"#,
        )
        .expect_err("versions without .mrpack should fail");

        assert!(error.to_string().contains("no downloadable .mrpack"));
    }

    #[test]
    fn modrinth_archive_resolution_from_version_json_uses_exact_version() {
        let resolution = modrinth_archive_resolution_from_version_json(
            "1KVo5zza",
            r#"{
              "id": "exact-version",
              "name": "Exact version",
              "files": [
                {
                  "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/exact/signature.zip",
                  "filename": "signature.zip",
                  "primary": true,
                  "size": 100,
                  "hashes": { "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
                },
                {
                  "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/exact/pack.mrpack",
                  "filename": "pack.mrpack",
                  "primary": false,
                  "size": 4096,
                  "hashes": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
                }
              ]
            }"#,
        )
        .expect("version response should resolve an archive");

        assert_eq!(resolution.project_id, "1KVo5zza");
        assert_eq!(resolution.version_id, "exact-version");
        assert_eq!(resolution.version_name, "Exact version");
        assert_eq!(resolution.file_name, "pack.mrpack");
        assert_eq!(resolution.size, Some(4096));
    }

    #[test]
    fn modrinth_archive_resolution_from_version_json_rejects_non_https_archive() {
        let error = modrinth_archive_resolution_from_version_json(
            "1KVo5zza",
            r#"{
              "id": "bad-version",
              "name": "Bad version",
              "files": [
                {
                  "url": "http://cdn.modrinth.com/data/1KVo5zza/versions/bad/pack.mrpack",
                  "filename": "pack.mrpack",
                  "primary": true,
                  "size": 4096,
                  "hashes": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
                }
              ]
            }"#,
        )
        .expect_err("non-HTTPS Modrinth archive should fail");

        assert!(error.to_string().contains("must use HTTPS"));
    }

    #[test]
    fn packwiz_metafile_resolves_direct_url_murmur2_download_item() {
        let metafile_item = DownloadItem {
            id: "sodium-metafile".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://packs.example/winterpack/mods/sodium.pw.toml".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: "C:/data/profiles/winterpack/mods/sodium.pw.toml".to_owned(),
        };
        let metafile = parse_packwiz_metafile_toml(
            r#"
name = "Sodium"
filename = "sodium.jar"

[download]
url = "https://cdn.example/mods/sodium.jar"
hash-format = "murmur2"
hash = "1234567890"
"#,
        )
        .expect("murmur2 metafile should parse");

        let item = packwiz_metafile_local_resolution(&metafile_item, &metafile)
            .expect("direct resolver should succeed")
            .expect("direct resolver should return item");

        assert_eq!(
            item.destination,
            "C:/data/profiles/winterpack/mods/sodium.jar"
        );
        assert_eq!(item.murmur2.as_deref(), Some("1234567890"));
        assert!(item.sha1.is_none());
        assert!(item.sha256.is_none());
        assert!(item.sha512.is_none());
        assert!(item.md5.is_none());
    }

    #[test]
    fn packwiz_metafile_resolves_modrinth_provider_download_item() {
        let metafile_item = DownloadItem {
            id: "iris-metafile".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://packs.example/winterpack/mods/iris.pw.toml".to_owned(),
            sha1: None,
            sha256: Some(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            ),
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: "C:/data/profiles/winterpack/mods/iris.pw.toml".to_owned(),
        };
        let metafile = parse_packwiz_metafile_toml(
            r#"
name = "Iris"
filename = "iris-fabric.jar"
side = "both"

[update.modrinth]
mod-id = "YL57xq9U"
version = "abc_123-Version"
"#,
        )
        .expect("provider-only metafile should parse");

        assert!(packwiz_metafile_local_resolution(&metafile_item, &metafile)
            .expect("direct resolver should not fail")
            .is_none());
        assert_eq!(
            modrinth_version_api_url(
                metafile
                    .update
                    .as_ref()
                    .and_then(|update| update.modrinth.as_ref())
                    .expect("modrinth metadata")
                    .version
                    .as_str()
            )
            .expect("version URL should build"),
            "https://api.modrinth.com/v2/version/abc_123-Version"
        );

        let resolved = modrinth_version_download_item_from_json(
            &metafile_item,
            &metafile,
            r#"
{
  "id": "abc_123-Version",
  "files": [
    {
      "url": "https://cdn.modrinth.com/data/YL57xq9U/versions/abc/iris-fabric-sources.jar",
      "filename": "iris-fabric-sources.jar",
      "primary": false,
      "size": 10,
      "hashes": { "sha1": "1111111111111111111111111111111111111111" }
    },
    {
      "url": "https://cdn.modrinth.com/data/YL57xq9U/versions/abc/iris-fabric.jar",
      "filename": "iris-fabric.jar",
      "primary": true,
      "size": 12345,
      "hashes": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
    }
  ]
}
"#,
        )
        .expect("Modrinth response should resolve")
        .expect("download item should be produced");

        assert_eq!(resolved.id, "iris-resolved");
        assert_eq!(resolved.kind, DownloadKind::PackFile);
        assert_eq!(
            resolved.url,
            "https://cdn.modrinth.com/data/YL57xq9U/versions/abc/iris-fabric.jar"
        );
        assert_eq!(
            resolved.sha1.as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
        assert_eq!(resolved.sha256, None);
        assert_eq!(resolved.size, Some(12345));
        assert_eq!(
            resolved.destination,
            "C:/data/profiles/winterpack/mods/iris-fabric.jar"
        );
    }

    #[test]
    fn packwiz_metafile_resolves_curseforge_provider_download_item() {
        let metafile_item = DownloadItem {
            id: "journeymap-metafile".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://packs.example/winterpack/mods/journeymap.pw.toml".to_owned(),
            sha1: None,
            sha256: Some(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            ),
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: "C:/data/profiles/winterpack/mods/journeymap.pw.toml".to_owned(),
        };
        let resolved = packwiz_metafile_download_item(
            &metafile_item,
            r#"
name = "JourneyMap"
filename = "journeymap.jar"
side = "both"

[download]
hash-format = "sha1"
hash = "cccccccccccccccccccccccccccccccccccccccc"
mode = "metadata:curseforge"

[update.curseforge]
project-id = 32274
file-id = 5622881
"#,
        )
        .expect("CurseForge metafile should resolve")
        .expect("client metafile should apply");

        assert_eq!(resolved.id, "journeymap-resolved");
        assert_eq!(resolved.kind, DownloadKind::PackFile);
        assert_eq!(
            resolved.url,
            "https://edge.forgecdn.net/files/5622/881/journeymap.jar"
        );
        assert_eq!(
            resolved.sha1.as_deref(),
            Some("cccccccccccccccccccccccccccccccccccccccc")
        );
        assert_eq!(resolved.sha256, None);
        assert_eq!(
            resolved.destination,
            "C:/data/profiles/winterpack/mods/journeymap.jar"
        );
    }

    #[test]
    fn curseforge_download_url_uses_file_id_path_and_encoded_filename() {
        let url = curseforge_download_url(930207, 5650506, "noisium-forge-2.3.0+mc1.20-1.20.1.jar")
            .expect("curseforge URL should build");

        assert_eq!(
            url,
            "https://edge.forgecdn.net/files/5650/506/noisium-forge-2.3.0%2Bmc1.20-1.20.1.jar"
        );
    }

    #[test]
    fn packwiz_metafile_rejects_bad_curseforge_metadata() {
        assert!(parse_packwiz_metafile_toml(
            r#"
filename = "bad.jar"

[download]
hash-format = "sha1"
hash = "cccccccccccccccccccccccccccccccccccccccc"
mode = "metadata:curseforge"

[update.curseforge]
project-id = 0
file-id = 5622881
"#,
        )
        .is_err());

        assert!(parse_packwiz_metafile_toml(
            r#"
filename = "bad.jar"

[update.curseforge]
project-id = 32274
file-id = 5622881
"#,
        )
        .is_err());

        assert!(parse_packwiz_metafile_toml(
            r#"
filename = "bad.jar"

[download]
hash-format = "sha1"
hash = "cccccccccccccccccccccccccccccccccccccccc"
mode = "metadata:unknown"
"#,
        )
        .is_err());
    }

    #[test]
    fn packwiz_metafile_rejects_bad_modrinth_metadata_and_response_hashes() {
        assert!(parse_packwiz_metafile_toml(
            r#"
filename = "bad.jar"

[update.modrinth]
version = "../escape"
"#,
        )
        .is_err());

        let metafile_item = DownloadItem {
            id: "bad-modrinth-metafile".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://packs.example/winterpack/mods/bad-modrinth.pw.toml".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: "C:/data/profiles/winterpack/mods/bad-modrinth.pw.toml".to_owned(),
        };
        let metafile = parse_packwiz_metafile_toml(
            r#"
filename = "bad.jar"

[update.modrinth]
version = "safeVersion"
"#,
        )
        .expect("safe provider metadata should parse");

        assert!(modrinth_version_download_item_from_json(
            &metafile_item,
            &metafile,
            r#"
{
  "id": "safeVersion",
  "files": [
    {
      "url": "https://cdn.modrinth.com/data/example/versions/safe/bad.jar",
      "filename": "bad.jar",
      "primary": true,
      "hashes": { "sha1": "not-a-valid-sha1" }
    }
  ]
}
"#,
        )
        .is_err());
    }

    #[test]
    fn vanilla_download_plan_can_cache_version_metadata_json() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let mut plan = build_download_plan(&minecraft_details_fixture(), &directories)
            .expect("download plan should build");
        let version = resolve_minecraft_version(&minecraft_manifest_fixture(), Some("1.21.8"))
            .expect("version resolves");

        prepend_version_json_download_item(&mut plan, &version, &directories)
            .expect("version metadata item should prepend");

        let item = &plan.items[0];
        assert_eq!(item.kind, DownloadKind::VersionJson);
        assert_eq!(item.id, "version-json-1.21.8");
        assert_eq!(item.url, "https://example.invalid/1.21.8.json");
        assert_eq!(item.sha1.as_deref(), Some("version-sha"));
        assert_eq!(item.destination, "C:/cache/versions/1.21.8/1.21.8.json");
    }

    fn launch_argument_value(arguments: &[String], name: &str) -> Option<String> {
        arguments
            .iter()
            .position(|argument| argument == name)
            .and_then(|index| arguments.get(index + 1))
            .cloned()
    }

    #[test]
    fn offline_launch_plan_can_include_server_quick_join() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let settings = default_settings();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let server = ServerLaunchTarget {
            name: Some("The Cabin".to_owned()),
            address: "play.theboys.example".to_owned(),
            port: Some(25565),
        };

        let plan = build_offline_launch_plan_with_server(
            "winterpack",
            &settings,
            &directories,
            Some(&server),
        )
        .expect("plan builds");

        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| { pair[0] == "--server" && pair[1] == "play.theboys.example" }));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--port" && pair[1] == "25565"));
    }

    #[test]
    fn explicit_server_quick_join_overrides_profile_default_server() {
        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let settings = default_settings();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let server = ServerLaunchTarget {
            name: Some("Creative".to_owned()),
            address: "creative.theboys.example".to_owned(),
            port: Some(25566),
        };
        let profile = ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: Some("Yesterday".to_owned()),
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: Some(ServerLaunchTarget {
                name: Some("The Cabin".to_owned()),
                address: "play.theboys.example".to_owned(),
                port: Some(25565),
            }),
            java_runtime_override_path: None,
        };

        let plan =
            build_launch_plan_for_profile(&profile, &settings, &directories, None, Some(&server))
                .expect("plan builds");

        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--server" && pair[1] == "creative.theboys.example"));
        assert!(!plan
            .arguments
            .iter()
            .any(|argument| argument == "play.theboys.example"));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--port" && pair[1] == "25566"));
    }

    #[test]
    fn offline_launch_plan_rejects_invalid_server_targets() {
        let settings = default_settings();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let server = ServerLaunchTarget {
            name: None,
            address: "bad address".to_owned(),
            port: Some(25565),
        };

        assert!(build_offline_launch_plan_with_server(
            "winterpack",
            &settings,
            &directories,
            Some(&server)
        )
        .is_err());
    }

    #[test]
    fn server_quick_join_rejects_url_like_addresses() {
        let invalid_addresses = [
            "https://play.theboys.example",
            "play.theboys.example/lobby",
            "play.theboys.example?token=secret",
            "play.theboys.example#spawn",
            "player@play.theboys.example",
            "play.theboys.example%0A--demo",
            "play.theboys.example\n--demo",
        ];

        for address in invalid_addresses {
            let server = ServerLaunchTarget {
                name: None,
                address: address.to_owned(),
                port: Some(25565),
            };

            assert!(
                server_launch_arguments(&server).is_err(),
                "{address} should be rejected"
            );
        }
    }

    #[test]
    fn server_quick_join_allows_common_host_forms() {
        let valid_addresses = [
            "play.theboys.example",
            "localhost",
            "127.0.0.1",
            "mc_server.internal",
            "[::1]",
        ];

        for address in valid_addresses {
            let server = ServerLaunchTarget {
                name: None,
                address: address.to_owned(),
                port: Some(25565),
            };

            let args = server_launch_arguments(&server).expect("server should be valid");
            assert_eq!(args[0], "--server");
            assert_eq!(args[1], address);
        }
    }

    #[test]
    fn profile_default_server_rejects_url_like_addresses() {
        let mut profile = ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: Some(ServerLaunchTarget {
                name: Some("Bad".to_owned()),
                address: "https://play.theboys.example".to_owned(),
                port: Some(25565),
            }),
            java_runtime_override_path: None,
        };

        assert!(validate_profiles(std::slice::from_ref(&profile)).is_err());

        profile.default_server = Some(ServerLaunchTarget {
            name: Some("Good".to_owned()),
            address: "play.theboys.example".to_owned(),
            port: Some(25565),
        });
        validate_profiles(std::slice::from_ref(&profile)).expect("valid profile should pass");
    }

    #[test]
    fn authenticated_launch_plan_uses_session_identity_and_token() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let settings = default_settings();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let session = MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-1234-567812345678").expect("uuid fixture"),
            access_token: "token-123".to_owned(),
        };

        let plan =
            build_authenticated_launch_plan("winterpack", &settings, &directories, &session, None)
                .expect("plan builds");

        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--username" && pair[1] == "Builder"));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| { pair[0] == "--uuid" && pair[1] == "12345678123456781234567812345678" }));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--accessToken" && pair[1] == "token-123"));
        assert_eq!(plan.offline_username, "Builder");
    }

    #[test]
    fn authenticated_launch_plan_rejects_invalid_session() {
        let settings = default_settings();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let session = MinecraftSession {
            username: "bad name".to_owned(),
            uuid: Uuid::nil(),
            access_token: String::new(),
        };

        assert!(build_authenticated_launch_plan(
            "winterpack",
            &settings,
            &directories,
            &session,
            None
        )
        .is_err());
    }

    #[test]
    fn stored_authenticated_launch_plan_uses_persisted_session_identity() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

        let _java = JavaRuntimeDiscoveryGuard::java_21();
        let settings = default_settings();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let now = current_unix_seconds();
        let stored_session = StoredMinecraftSession {
            session: MinecraftSession {
                username: "Builder".to_owned(),
                uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678")
                    .expect("uuid fixture"),
                access_token: "token-123".to_owned(),
            },
            account_id: Some("account-1".to_owned()),
            expires_at_unix_seconds: Some(now + 3600),
            microsoft_refresh_token: None,
            microsoft_client_id: None,
            microsoft_user_id: None,
            microsoft_scopes: None,
            stored_at_unix_seconds: now,
        };

        let plan = build_stored_authenticated_launch_plan(
            "winterpack",
            &settings,
            &directories,
            &stored_session,
            None,
        )
        .expect("stored session launch should build");

        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--username" && pair[1] == "Builder"));
        assert!(plan
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--accessToken" && pair[1] == "token-123"));
    }

    #[test]
    fn stored_authenticated_launch_plan_rejects_expired_session() {
        let settings = default_settings();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let now = current_unix_seconds();
        let stored_session = StoredMinecraftSession {
            session: MinecraftSession {
                username: "Builder".to_owned(),
                uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678")
                    .expect("uuid fixture"),
                access_token: "token-123".to_owned(),
            },
            account_id: None,
            expires_at_unix_seconds: Some(now.saturating_sub(1)),
            microsoft_refresh_token: None,
            microsoft_client_id: None,
            microsoft_user_id: None,
            microsoft_scopes: None,
            stored_at_unix_seconds: now.saturating_sub(3600),
        };

        assert!(build_stored_authenticated_launch_plan(
            "winterpack",
            &settings,
            &directories,
            &stored_session,
            None,
        )
        .is_err());
    }

    #[tokio::test]
    async fn metadata_http_client_times_out_slow_metadata_endpoints() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("test server should bind");
        let address = listener
            .local_addr()
            .expect("test server should expose local address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("test server should accept");
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer);
            thread::sleep(Duration::from_millis(250));
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nversion='1'",
            );
        });

        let client = metadata_http_client_with_timeout(Duration::from_millis(50))
            .expect("metadata client should build");
        let error = client
            .get(format!("http://{address}/pack.toml"))
            .send()
            .await
            .expect_err("slow metadata endpoint should time out");
        server.join().expect("test server should finish");

        assert!(error.is_timeout(), "expected timeout error, got {error}");
    }

    #[test]
    fn offline_uuid_seed_is_valid_deterministic_uuid() {
        let uuid = offline_uuid_seed("Player");

        assert_eq!(uuid, offline_uuid_seed("Player"));
        assert_eq!(uuid.len(), 32);
        assert!(Uuid::parse_str(&uuid).is_ok());
        assert_ne!(uuid, offline_uuid_seed("Builder"));
    }

    #[test]
    fn offline_launch_plan_rejects_unknown_profiles() {
        let settings = default_settings();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        assert!(build_offline_launch_plan("missing", &settings, &directories).is_err());
    }

    #[test]
    fn repair_operation_plan_has_ordered_progress_events() {
        let launch_plan = LaunchPlan {
            profile_id: "winterpack".to_owned(),
            profile_name: "WinterPack".to_owned(),
            java_executable: "java".to_owned(),
            working_dir: "C:/data/profiles/winterpack".to_owned(),
            arguments: Vec::new(),
            memory_mb: 4096,
            offline_username: "Builder".to_owned(),
        };

        let plan = build_repair_operation_plan("winterpack", &launch_plan);

        assert_eq!(plan.operation, LauncherOperation::RepairProfile);
        assert_eq!(plan.subject_id, "winterpack");
        assert_eq!(plan.events.len(), 5);
        assert_eq!(
            plan.events.first().map(|event| &event.kind),
            Some(&LauncherEventKind::Queued)
        );
        assert_eq!(
            plan.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
        assert_eq!(
            plan.events.last().and_then(|event| event.progress_percent),
            Some(100)
        );
        assert!(plan.events.windows(2).all(|pair| {
            pair[0].progress_percent.unwrap_or(0) <= pair[1].progress_percent.unwrap_or(0)
        }));
    }

    #[test]
    fn launch_operation_plan_records_started_process() {
        let launch_plan = LaunchPlan {
            profile_id: "winterpack".to_owned(),
            profile_name: "WinterPack".to_owned(),
            java_executable: "java".to_owned(),
            working_dir: "C:/data/profiles/winterpack".to_owned(),
            arguments: Vec::new(),
            memory_mb: 4096,
            offline_username: "Builder".to_owned(),
        };

        let plan = build_launch_operation_plan(&launch_plan, 42);

        assert_eq!(plan.operation, LauncherOperation::LaunchProfile);
        assert_eq!(plan.subject_id, "winterpack");
        assert_eq!(plan.events.len(), 3);
        assert_eq!(
            plan.events.first().map(|event| &event.kind),
            Some(&LauncherEventKind::Queued)
        );
        assert_eq!(
            plan.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
        assert!(plan
            .events
            .last()
            .map(|event| event.message.contains("pid 42"))
            .unwrap_or(false));
        assert!(plan
            .events
            .last()
            .map(|event| event.message.contains("using java"))
            .unwrap_or(false));
        assert!(plan.events.windows(2).all(|pair| {
            pair[0].progress_percent.unwrap_or(0) <= pair[1].progress_percent.unwrap_or(0)
        }));
    }

    #[test]
    fn launch_failed_operation_plan_records_spawn_error() {
        let launch_plan = LaunchPlan {
            profile_id: "winterpack".to_owned(),
            profile_name: "WinterPack".to_owned(),
            java_executable: "missing-java".to_owned(),
            working_dir: "C:/data/profiles/winterpack".to_owned(),
            arguments: Vec::new(),
            memory_mb: 4096,
            offline_username: "Builder".to_owned(),
        };

        let plan = build_launch_failed_operation_plan(&launch_plan, "program not found");

        assert_eq!(plan.operation, LauncherOperation::LaunchProfile);
        assert_eq!(plan.subject_id, "winterpack");
        assert_eq!(plan.events.len(), 3);
        assert_eq!(
            plan.events.first().map(|event| &event.kind),
            Some(&LauncherEventKind::Queued)
        );
        assert_eq!(
            plan.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Failed)
        );
        assert!(plan
            .events
            .last()
            .map(|event| event.message.contains("program not found"))
            .unwrap_or(false));
        assert!(plan
            .events
            .last()
            .map(|event| event.message.contains("using missing-java"))
            .unwrap_or(false));
        assert_eq!(
            plan.events.last().and_then(|event| event.progress_percent),
            Some(100)
        );
    }

    #[test]
    fn launch_planning_failed_operation_plan_records_java_error() {
        let plan = build_launch_planning_failed_operation_plan(
            "modern-vanilla",
            Some("Modern Vanilla"),
            "Minecraft requires Java 21 or newer",
        );

        assert_eq!(plan.operation, LauncherOperation::LaunchProfile);
        assert_eq!(plan.subject_id, "modern-vanilla");
        assert_eq!(plan.events.len(), 3);
        assert!(plan
            .events
            .iter()
            .any(|event| event.message == "Launch queued for Modern Vanilla"));
        assert!(plan.events.iter().any(|event| {
            event.kind == LauncherEventKind::Failed
                && event
                    .message
                    .contains("Minecraft requires Java 21 or newer")
        }));
    }

    #[test]
    fn managed_process_lifecycle_event_skips_running_output_updates() {
        let summary = ManagedProcessSummary {
            id: Uuid::new_v4(),
            process_id: 42,
            command: ProcessCommandSpec {
                executable: "java".to_owned(),
                args: Vec::new(),
                working_dir: "C:/data/profiles/winterpack".to_owned(),
                env: Vec::new(),
            },
            state: ManagedProcessState::Running,
            stop_requested: false,
            exit_code: None,
            started_at_unix_seconds: 10,
            exited_at_unix_seconds: None,
            runtime_seconds: 3,
            total_output_line_count: 1,
            dropped_output_line_count: 0,
            output: Vec::new(),
        };

        assert_eq!(managed_process_lifecycle_event(&summary), None);
    }

    #[test]
    fn managed_process_lifecycle_event_records_exits() {
        let summary = ManagedProcessSummary {
            id: Uuid::new_v4(),
            process_id: 42,
            command: ProcessCommandSpec {
                executable: "java".to_owned(),
                args: Vec::new(),
                working_dir: "C:/data/profiles/winterpack".to_owned(),
                env: Vec::new(),
            },
            state: ManagedProcessState::Exited,
            stop_requested: false,
            exit_code: Some(7),
            started_at_unix_seconds: 10,
            exited_at_unix_seconds: Some(15),
            runtime_seconds: 5,
            total_output_line_count: 2,
            dropped_output_line_count: 0,
            output: Vec::new(),
        };

        let event = managed_process_lifecycle_event(&summary).expect("exit should record");

        assert_eq!(event.operation_id, summary.id);
        assert_eq!(event.operation, Some(LauncherOperation::ManagedProcess));
        assert_eq!(
            event.subject_id.as_deref(),
            Some(summary.id.to_string().as_str())
        );
        assert_eq!(event.kind, LauncherEventKind::Failed);
        assert!(event.message.contains("exit code 7"));
        assert_eq!(event.progress_percent, Some(100));
    }

    #[test]
    fn managed_process_lifecycle_event_records_requested_stops_as_completed() {
        let summary = ManagedProcessSummary {
            id: Uuid::new_v4(),
            process_id: 42,
            command: ProcessCommandSpec {
                executable: "java".to_owned(),
                args: Vec::new(),
                working_dir: "C:/data/profiles/winterpack".to_owned(),
                env: Vec::new(),
            },
            state: ManagedProcessState::Exited,
            stop_requested: true,
            exit_code: Some(1),
            started_at_unix_seconds: 10,
            exited_at_unix_seconds: Some(15),
            runtime_seconds: 5,
            total_output_line_count: 2,
            dropped_output_line_count: 0,
            output: Vec::new(),
        };

        let event = managed_process_lifecycle_event(&summary).expect("stop should record");

        assert_eq!(event.kind, LauncherEventKind::Completed);
        assert!(event.message.contains("stopped after 5s"));
        assert!(!event.message.contains("exit code 1"));
    }

    #[test]
    fn repair_profile_rejects_unknown_profiles() {
        assert!(repair_profile("missing-profile").is_err());
    }

    #[test]
    fn repair_plan_does_not_require_java_runtime_selection() {
        let _env = LauncherDirEnvGuard::isolated();
        let root = tempfile::tempdir().expect("tempdir should be available");
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        let profiles_path = profiles_path().expect("profiles path should resolve");
        save_profiles_to_path(
            &profiles_path,
            &[ProfileSummary {
                id: "modern-vanilla".to_owned(),
                name: "Modern Vanilla".to_owned(),
                loader: ModLoader::Vanilla,
                game_version: "1.21.8".to_owned(),
                installed_pack_version: None,
                last_played: None,
                memory_mb: 4096,
                jvm_args: Vec::new(),
                resolution: None,
                default_server: None,
                java_runtime_override_path: None,
            }],
        )
        .expect("profile should save");

        let plan = plan_repair_profile("modern-vanilla")
            .expect("repair planning should not require Java runtime selection");

        assert_eq!(plan.operation, LauncherOperation::RepairProfile);
        assert_eq!(plan.subject_id, "modern-vanilla");
        assert_eq!(
            plan.events
                .first()
                .expect("setup plan should contain events")
                .message,
            "Setup queued for Modern Vanilla"
        );
        assert_eq!(
            plan.events
                .last()
                .expect("setup plan should contain events")
                .message,
            "Setup is ready to start."
        );
    }

    #[test]
    fn minecraft_manifest_resolves_latest_release_by_default() {
        let manifest = minecraft_manifest_fixture();

        let version = resolve_minecraft_version(&manifest, None).expect("version should resolve");

        assert_eq!(version.id, "1.21.8");
        assert_eq!(version.version_type, MinecraftVersionType::Release);
        assert_eq!(version.release_time, "2025-07-17T12:00:00+00:00");
    }

    #[test]
    fn minecraft_manifest_resolves_explicit_snapshot() {
        let manifest = minecraft_manifest_fixture();

        let version =
            resolve_minecraft_version(&manifest, Some("25w31a")).expect("version should resolve");

        assert_eq!(version.id, "25w31a");
        assert_eq!(version.version_type, MinecraftVersionType::Snapshot);
    }

    #[test]
    fn minecraft_manifest_rejects_unknown_versions() {
        let manifest = minecraft_manifest_fixture();

        assert!(resolve_minecraft_version(&manifest, Some("missing")).is_err());
    }

    #[test]
    fn download_plan_includes_client_asset_index_and_libraries() {
        let details = minecraft_details_fixture();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        let plan = build_download_plan(&details, &directories).expect("plan should build");

        assert_eq!(plan.version_id, "1.21.8");
        assert!(plan
            .items
            .iter()
            .any(|item| item.kind == DownloadKind::ClientJar
                && item.destination == "C:/cache/versions/1.21.8/client.jar"));
        assert!(plan
            .items
            .iter()
            .any(|item| item.kind == DownloadKind::AssetIndex
                && item.destination == "C:/cache/assets/indexes/17.json"));
        assert!(plan
            .items
            .iter()
            .any(|item| item.kind == DownloadKind::Library
                && item
                    .destination
                    .ends_with("com/example/core/1.0.0/core-1.0.0.jar")));
        let has_legacy_native = plan.items.iter().any(|item| {
            item.kind == DownloadKind::NativeLibrary
                && item.id == "native-library-com.example:native:1.0.0-natives-windows"
                && item.destination == "C:/cache/natives/1.21.8/native-1.0.0-natives-windows.jar"
        });
        assert_eq!(has_legacy_native, cfg!(windows));
        let has_modern_native = plan.items.iter().any(|item| {
            item.kind == DownloadKind::NativeLibrary
                && item.id == "native-library-org.lwjgl:lwjgl-glfw:3.3.1:natives-windows"
                && item.destination
                    == "C:/cache/natives/1.21.8/lwjgl-glfw-3.3.1-natives-windows.jar"
        });
        let modern_native_on_classpath = plan
            .items
            .iter()
            .any(|item| item.id == "library-org.lwjgl:lwjgl-glfw:3.3.1:natives-windows");
        assert_eq!(has_modern_native, cfg!(target_os = "windows"));
        assert!(!modern_native_on_classpath);
    }

    #[test]
    fn download_plan_adds_modern_jna_for_old_narrator_snapshots() {
        let mut details = minecraft_details_fixture();
        details.libraries.push(
            serde_json::from_str(
                r#"{
                  "name": "net.java.dev.jna:jna:4.2.2",
                  "downloads": {
                    "artifact": {
                      "path": "net/java/dev/jna/jna/4.2.2/jna-4.2.2.jar",
                      "sha1": "old-jna-sha",
                      "size": 1137286,
                      "url": "https://libraries.minecraft.net/net/java/dev/jna/jna/4.2.2/jna-4.2.2.jar"
                    }
                  }
                }"#,
            )
            .expect("old JNA library should deserialize"),
        );
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        let plan = build_download_plan(&details, &directories).expect("plan should build");
        let compat_jna = plan
            .items
            .iter()
            .find(|item| item.id == format!("library-{COMPAT_JNA_COORDINATE}"))
            .expect("compat JNA should be planned");

        assert_eq!(
            compat_jna.destination,
            "C:/cache/libraries/net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar"
        );
        assert_eq!(compat_jna.sha1.as_deref(), Some(COMPAT_JNA_SHA1));
    }

    #[test]
    fn download_plan_applies_os_rules_to_libraries() {
        let details = minecraft_details_fixture();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        let plan = build_download_plan(&details, &directories).expect("plan should build");
        let has_windows_only = plan
            .items
            .iter()
            .any(|item| item.id == "library-com.example:windows-only:1.0.0");

        assert_eq!(has_windows_only, cfg!(target_os = "windows"));
    }

    #[test]
    fn download_plan_rejects_non_http_manifest_urls() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let mut details = minecraft_details_fixture();
        details.downloads.client.url = "file:///C:/temp/client.jar".to_owned();

        assert!(build_download_plan(&details, &directories).is_err());
    }

    #[test]
    fn download_plan_rejects_escaping_library_paths() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let mut details = minecraft_details_fixture();
        details.libraries[0]
            .downloads
            .artifact
            .as_mut()
            .expect("fixture has artifact")
            .path = "../outside.jar".to_owned();

        assert!(build_download_plan(&details, &directories).is_err());
    }

    #[test]
    fn fabric_and_quilt_modloader_metadata_plans_use_requested_loader_version() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let fabric_profile = ProfileSummary {
            id: "fabric-versioned".to_owned(),
            name: "Fabric Versioned".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let quilt_profile = ProfileSummary {
            id: "quilt-versioned".to_owned(),
            name: "Quilt Versioned".to_owned(),
            loader: ModLoader::Quilt,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let fabric_plan = build_modloader_download_plan_for_profile_with_loader_version(
            &fabric_profile,
            Some("0.16.14"),
            &directories,
        )
        .expect("Fabric metadata plan should build");
        let quilt_plan = build_modloader_download_plan_for_profile_with_loader_version(
            &quilt_profile,
            Some("0.26.0"),
            &directories,
        )
        .expect("Quilt metadata plan should build");

        assert_eq!(
            fabric_plan.items[0].url,
            "https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.16.14"
        );
        assert_eq!(
            quilt_plan.items[0].url,
            "https://meta.quiltmc.org/v3/versions/loader/1.20.1/0.26.0"
        );
    }

    #[tokio::test]
    async fn minecraft_metadata_fetch_rejects_non_http_urls_before_requesting() {
        assert!(
            fetch_minecraft_version_details("file:///C:/temp/version.json")
                .await
                .is_err()
        );
        assert!(fetch_minecraft_asset_index("file:///C:/temp/assets.json")
            .await
            .is_err());
    }

    #[test]
    fn download_plan_extends_with_asset_objects() {
        let details = minecraft_details_fixture();
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let mut plan = build_download_plan(&details, &directories).expect("plan should build");
        let asset_index = minecraft_asset_index_fixture();

        extend_download_plan_with_assets(&mut plan, &asset_index, &directories)
            .expect("assets should plan");

        let asset_items = plan
            .items
            .iter()
            .filter(|item| item.kind == DownloadKind::AssetObject)
            .collect::<Vec<_>>();
        assert_eq!(asset_items.len(), 2);
        assert_eq!(
            asset_items[0].destination,
            "C:/cache/assets/objects/12/1234567890abcdef"
        );
        assert_eq!(
            asset_items[1].url,
            "https://resources.download.minecraft.net/ab/abcdef1234567890"
        );
    }

    #[test]
    fn curated_pack_file_download_plan_targets_profile_directory() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        let plan = build_curated_pack_file_download_plan("winterpack", &directories)
            .expect("pack files should plan");

        assert_eq!(plan.version_id, "winterpack");
        assert_eq!(plan.items.len(), 1);
        assert!(plan.items.iter().all(|item| {
            item.kind == DownloadKind::PackFile
                && item.destination.starts_with("C:/data/profiles/winterpack/")
        }));
        assert_eq!(
            plan.items[0].url,
            "https://modpacks.dylan.lol/winterpack-modpack/pack.toml"
        );
        assert!(plan.items[0].destination.ends_with("/pack.toml"));
        assert_eq!(plan.items[0].sha1, None);
    }

    #[test]
    fn curated_pack_file_download_plan_rejects_unknown_pack() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        assert!(build_curated_pack_file_download_plan("missing-pack", &directories).is_err());
    }

    #[test]
    fn pack_file_download_item_rejects_profile_escape_targets() {
        let root = Path::new("C:/data/profiles/winterpack");
        let file = CuratedPackFile {
            id: "bad-file".to_owned(),
            url: "https://cdn.theboys.example/bad.jar".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            target_path: "../escape.jar".to_owned(),
            preserve: false,
        };

        assert!(pack_file_download_item(root, file).is_err());
    }

    #[test]
    fn pack_file_download_item_rejects_non_http_urls() {
        let root = Path::new("C:/data/profiles/winterpack");
        let file = CuratedPackFile {
            id: "bad-file".to_owned(),
            url: "file:///C:/Users/server/.ssh/id_rsa".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            target_path: "mods/bad.jar".to_owned(),
            preserve: false,
        };

        assert!(pack_file_download_item(root, file).is_err());
    }

    #[test]
    fn modloader_download_plan_builds_fabric_metadata_item() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "fabric-night".to_owned(),
            name: "Fabric Night".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_modloader_download_plan_for_profile(&profile, &directories)
            .expect("modloader plan should build");

        assert_eq!(plan.version_id, "fabric-night-fabric");
        assert_eq!(plan.items.len(), 1);
        let item = &plan.items[0];
        assert_eq!(item.kind, DownloadKind::ModLoaderMetadata);
        assert_eq!(
            item.url,
            "https://meta.fabricmc.net/v2/versions/loader/1.21.8"
        );
        assert_eq!(
            item.destination,
            "C:/cache/modloaders/fabric-loader/1.21.8/metadata.json"
        );
    }

    #[test]
    fn modloader_download_plan_builds_forge_installer_item() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "forge-night".to_owned(),
            name: "Forge Night".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_modloader_download_plan_for_profile(&profile, &directories)
            .expect("modloader plan should build");

        assert_eq!(plan.version_id, "forge-night-forge");
        let item = &plan.items[0];
        assert_eq!(item.kind, DownloadKind::ModLoaderInstaller);
        assert!(item
            .url
            .ends_with("/1.20.1-47.4.10/forge-1.20.1-47.4.10-installer.jar"));
        assert_eq!(
            item.destination,
            "C:/cache/modloaders/forge/1.20.1-47.4.10/forge-installer.jar"
        );
    }

    #[test]
    fn modloader_download_plan_prefers_packwiz_forge_version() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_modloader_download_plan_for_profile_and_version(
            &profile,
            Some("47.4.0"),
            &directories,
        )
        .expect("modloader plan should build");

        assert_eq!(plan.version_id, "winterpack-forge");
        let item = &plan.items[0];
        assert_eq!(item.kind, DownloadKind::ModLoaderInstaller);
        assert!(item
            .url
            .ends_with("/1.20.1-47.4.0/forge-1.20.1-47.4.0-installer.jar"));
        assert_eq!(
            item.destination,
            "C:/cache/modloaders/forge/1.20.1-47.4.0/forge-installer.jar"
        );
    }

    #[test]
    fn modloader_download_plan_builds_neoforge_installer_item() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "neoforge-night".to_owned(),
            name: "NeoForge Night".to_owned(),
            loader: ModLoader::Neoforge,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_modloader_download_plan_for_profile(&profile, &directories)
            .expect("modloader plan should build");

        assert_eq!(plan.version_id, "neoforge-night-neoforge");
        let item = &plan.items[0];
        assert_eq!(item.kind, DownloadKind::ModLoaderInstaller);
        assert_eq!(
            item.url,
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-installer.jar"
        );
        assert_eq!(
            item.destination,
            "C:/cache/modloaders/neoforge/21.1.1/neoforge-installer.jar"
        );
    }

    #[test]
    fn modloader_download_plan_rejects_missing_installer_catalog_entries() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "forge-latest".to_owned(),
            name: "Forge Latest".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        assert!(build_modloader_download_plan_for_profile(&profile, &directories).is_err());
    }

    #[test]
    fn modloader_download_plan_rejects_vanilla_profiles() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "vanilla".to_owned(),
            name: "Vanilla".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        assert!(build_modloader_download_plan_for_profile(&profile, &directories).is_err());
    }

    #[test]
    fn managed_java_runtime_download_plan_targets_runtime_directory() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let plan = build_managed_java_runtime_download_plan(
            JavaRuntimeDownloadRequest {
                runtime_id: "Java 21 LTS".to_owned(),
                url: "https://downloads.example/java-21.zip".to_owned(),
                sha1: Some("abc123".to_owned()),
                size: Some(4096),
                archive_file_name: Some("java-21.zip".to_owned()),
            },
            &directories,
        )
        .expect("managed Java plan should build");

        assert_eq!(plan.version_id, "java-21-lts");
        assert_eq!(plan.items.len(), 1);
        let item = &plan.items[0];
        assert_eq!(item.kind, DownloadKind::JavaRuntimeArchive);
        assert_eq!(item.url, "https://downloads.example/java-21.zip");
        assert_eq!(item.sha1.as_deref(), Some("abc123"));
        assert_eq!(item.size, Some(4096));
        assert_eq!(
            item.destination,
            "C:/data/runtimes/java-21-lts/downloads/java-21.zip"
        );
    }

    #[test]
    fn managed_java_runtime_download_plan_rejects_archive_path_escape() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        assert!(build_managed_java_runtime_download_plan(
            JavaRuntimeDownloadRequest {
                runtime_id: "java-21".to_owned(),
                url: "https://downloads.example/java-21.zip".to_owned(),
                sha1: None,
                size: None,
                archive_file_name: Some("../escape.zip".to_owned()),
            },
            &directories,
        )
        .is_err());
    }

    #[test]
    fn managed_java_runtime_download_plan_rejects_non_http_urls() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        assert!(build_managed_java_runtime_download_plan(
            JavaRuntimeDownloadRequest {
                runtime_id: "java-21".to_owned(),
                url: "file:///C:/temp/java-21.zip".to_owned(),
                sha1: None,
                size: None,
                archive_file_name: Some("java-21.zip".to_owned()),
            },
            &directories,
        )
        .is_err());
    }

    #[test]
    fn managed_java_runtime_install_plan_validates_staged_archive() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive = root.path().join("runtimes/java-21/downloads/java-21.zip");
        fs::create_dir_all(archive.parent().expect("archive parent should exist"))
            .expect("archive parent should create");
        fs::write(&archive, "zip").expect("archive fixture should write");
        let plan = DownloadPlan {
            version_id: "java-21".to_owned(),
            items: vec![DownloadItem {
                id: "java-runtime-archive-java-21".to_owned(),
                kind: DownloadKind::JavaRuntimeArchive,
                url: "https://downloads.example/java-21.zip".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(3),
                destination: display_path(&archive),
            }],
        };

        let operation =
            plan_managed_java_runtime_install(&plan).expect("runtime install should plan");

        assert_eq!(operation.operation, LauncherOperation::InstallJavaRuntime);
        assert_eq!(operation.subject_id, "java-21");
        assert_eq!(
            operation
                .events
                .last()
                .and_then(|event| event.progress_percent),
            Some(100)
        );
        assert!(operation
            .events
            .iter()
            .any(|event| event.message.contains("ready for archive extraction")));
    }

    #[test]
    fn managed_java_runtime_install_plan_rejects_missing_archive() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive = root.path().join("runtimes/java-21/downloads/java-21.zip");
        let plan = DownloadPlan {
            version_id: "java-21".to_owned(),
            items: vec![DownloadItem {
                id: "java-runtime-archive-java-21".to_owned(),
                kind: DownloadKind::JavaRuntimeArchive,
                url: "https://downloads.example/java-21.zip".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive),
            }],
        };

        assert!(plan_managed_java_runtime_install(&plan).is_err());
    }

    #[test]
    fn managed_java_runtime_install_plan_rejects_non_runtime_items() {
        let plan = DownloadPlan {
            version_id: "java-21".to_owned(),
            items: vec![DownloadItem {
                id: "client-1.21.8".to_owned(),
                kind: DownloadKind::ClientJar,
                url: "https://downloads.example/client.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: "C:/cache/versions/1.21.8/client.jar".to_owned(),
            }],
        };

        assert!(plan_managed_java_runtime_install(&plan).is_err());
    }

    fn check_java_cache_repair(item: &DownloadItem) {
        let path = Path::new(&item.destination);
        let valid = fs::read(path).unwrap();
        fs::write(path, &valid[..valid.len() - 8]).unwrap();
        assert!(!download_item_matches(path, item).unwrap());
        assert_eq!(
            write_download_item_bytes(item, &valid).unwrap(),
            DownloadOutcome::Downloaded
        );
        assert!(download_item_matches(path, item).unwrap());
    }

    #[test]
    fn managed_java_runtime_install_extracts_zip_archive() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive = root.path().join("runtimes/java-21/downloads/java-21.zip");
        write_zip_archive(
            &archive,
            &[
                ("bin/java.exe", b"java binary".as_slice()),
                ("release", b"JAVA_VERSION=\"21\"".as_slice()),
            ],
        );
        let plan = DownloadPlan {
            version_id: "java-21".to_owned(),
            items: vec![DownloadItem {
                id: "java-runtime-archive-java-21".to_owned(),
                kind: DownloadKind::JavaRuntimeArchive,
                url: "https://downloads.example/java-21.zip".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive),
            }],
        };

        check_java_cache_repair(&plan.items[0]);
        let operation =
            execute_managed_java_runtime_install(&plan).expect("runtime archive should install");

        assert_eq!(operation.operation, LauncherOperation::InstallJavaRuntime);
        assert_eq!(operation.subject_id, "java-21");
        assert_eq!(
            fs::read(root.path().join("runtimes/java-21/bin/java.exe"))
                .expect("java binary should extract"),
            b"java binary"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("runtimes/java-21/release"))
                .expect("release file should extract"),
            "JAVA_VERSION=\"21\""
        );
        assert!(operation
            .events
            .iter()
            .any(|event| event.message.contains("Extracted 2 Java runtime file")));
        assert!(operation
            .events
            .last()
            .expect("completion event should exist")
            .message
            .contains("is installed"));
    }

    #[test]
    fn native_library_extraction_writes_allowed_native_files_only() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive = root
            .path()
            .join("cache/natives/1.21.8/native-1.0.0-natives-windows.jar");
        write_zip_archive(
            &archive,
            &[
                ("native.dll", b"dll".as_slice()),
                ("libnative.so", b"so".as_slice()),
                ("META-INF/MANIFEST.MF", b"manifest".as_slice()),
                ("windows/x64/org/example/nested.dll", b"nested".as_slice()),
                ("readme.txt", b"text".as_slice()),
                (
                    "windows/x64/org/example/nested.dll.sha1",
                    b"sidecar".as_slice(),
                ),
            ],
        );
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![DownloadItem {
                id: "native-library-example".to_owned(),
                kind: DownloadKind::NativeLibrary,
                url: "https://example.invalid/native.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive),
            }],
        };

        let extracted = extract_native_libraries_from_download_plan(&plan)
            .expect("native libraries should extract");

        assert_eq!(extracted, 3);
        assert_eq!(
            fs::read(root.path().join("cache/natives/1.21.8/native.dll"))
                .expect("native dll should extract"),
            b"dll"
        );
        assert_eq!(
            fs::read(root.path().join("cache/natives/1.21.8/libnative.so"))
                .expect("native so should extract"),
            b"so"
        );
        assert_eq!(
            fs::read(root.path().join("cache/natives/1.21.8/nested.dll"))
                .expect("nested native dll should extract flat"),
            b"nested"
        );
        assert_eq!(
            fs::read(root.path().join("cache/natives/1.21.8/java/native.dll"))
                .expect("native dll should mirror into java child directory"),
            b"dll"
        );
        assert_eq!(
            fs::read(root.path().join("cache/natives/1.21.8/java/nested.dll"))
                .expect("nested native dll should mirror flat into java child directory"),
            b"nested"
        );
        assert!(!root
            .path()
            .join("cache/natives/1.21.8/META-INF/MANIFEST.MF")
            .exists());
        assert!(!root
            .path()
            .join("cache/natives/1.21.8/nested.dll.sha1")
            .exists());
    }

    #[test]
    fn native_library_extraction_rejects_path_traversal() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive = root
            .path()
            .join("cache/natives/1.21.8/native-1.0.0-natives-windows.jar");
        write_zip_archive(&archive, &[("../escape.dll", b"escape".as_slice())]);
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![DownloadItem {
                id: "native-library-example".to_owned(),
                kind: DownloadKind::NativeLibrary,
                url: "https://example.invalid/native.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive),
            }],
        };

        assert!(extract_native_libraries_from_download_plan(&plan).is_err());
        assert!(!root.path().join("cache/natives/escape.dll").exists());
    }

    #[test]
    fn managed_java_runtime_install_extracts_tar_gz_archive() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive = root
            .path()
            .join("runtimes/java-21/downloads/java-21.tar.gz");
        write_tar_gz_archive(
            &archive,
            &[
                ("bin/java", b"java binary".as_slice()),
                ("release", b"JAVA_VERSION=\"21\"".as_slice()),
            ],
        );
        let plan = DownloadPlan {
            version_id: "java-21".to_owned(),
            items: vec![DownloadItem {
                id: "java-runtime-archive-java-21".to_owned(),
                kind: DownloadKind::JavaRuntimeArchive,
                url: "https://downloads.example/java-21.tar.gz".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive),
            }],
        };

        check_java_cache_repair(&plan.items[0]);
        let operation =
            execute_managed_java_runtime_install(&plan).expect("runtime archive should install");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |file: &str| {
                fs::metadata(root.path().join("runtimes/java-21").join(file))
                    .unwrap()
                    .permissions()
                    .mode()
            };
            assert_ne!(mode("bin/java") & 0o100, 0);
            assert_eq!(mode("release") & 0o111, 0);
        }
        assert_eq!(operation.operation, LauncherOperation::InstallJavaRuntime);
        assert_eq!(operation.subject_id, "java-21");
        assert_eq!(
            fs::read(root.path().join("runtimes/java-21/bin/java"))
                .expect("java binary should extract"),
            b"java binary"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("runtimes/java-21/release"))
                .expect("release file should extract"),
            "JAVA_VERSION=\"21\""
        );
        assert!(operation
            .events
            .iter()
            .any(|event| event.message.contains("Extracted 2 Java runtime file")));
    }

    #[test]
    fn managed_java_runtime_install_rejects_zip_path_traversal() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive = root.path().join("runtimes/java-21/downloads/java-21.zip");
        write_zip_archive(&archive, &[("../escape.txt", b"escape".as_slice())]);
        let plan = DownloadPlan {
            version_id: "java-21".to_owned(),
            items: vec![DownloadItem {
                id: "java-runtime-archive-java-21".to_owned(),
                kind: DownloadKind::JavaRuntimeArchive,
                url: "https://downloads.example/java-21.zip".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive),
            }],
        };

        assert!(execute_managed_java_runtime_install(&plan).is_err());
        assert!(!root.path().join("runtimes/escape.txt").exists());
    }

    #[test]
    fn runtime_aliases_only_copy_regular_files_from_the_same_archive() {
        for (target, valid) in [
            ("../java.base/LICENSE", true),
            ("../../outside", false),
            ("../../../../escape", false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            fs::write(root.join("outside"), b"not part of the archive").unwrap();
            let archive = root.join("java.tar.gz");
            let file = fs::File::create(&archive).unwrap();
            let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
                file,
                flate2::Compression::default(),
            ));
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_mode(0o777);
            link.set_size(0);
            tar.append_link(&mut link, "legal/java.desktop/LICENSE", target)
                .unwrap();
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(7);
            tar.append_data(&mut header, "legal/java.base/LICENSE", &b"license"[..])
                .unwrap();
            tar.into_inner().unwrap().finish().unwrap();
            let item = DownloadItem {
                id: "java".into(),
                kind: DownloadKind::JavaRuntimeArchive,
                url: "https://example.invalid/java.tar.gz".into(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive),
            };
            assert_eq!(
                extract_managed_java_runtime_tar_gz(&item, root).is_ok(),
                valid
            );
            let dest = root.join("legal/java.desktop/LICENSE");
            assert!(!dest.is_symlink());
            assert_eq!(dest.exists(), valid);
            if valid {
                assert_eq!(fs::read(dest).unwrap(), b"license");
            }
        }
    }

    #[test]
    fn managed_java_runtime_install_rejects_tar_gz_path_traversal() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive = root.path().join("runtimes/java-21/downloads/java-21.tgz");
        write_raw_tar_gz_archive(&archive, &[("../escape.txt", b"escape".as_slice())]);
        let plan = DownloadPlan {
            version_id: "java-21".to_owned(),
            items: vec![DownloadItem {
                id: "java-runtime-archive-java-21".to_owned(),
                kind: DownloadKind::JavaRuntimeArchive,
                url: "https://downloads.example/java-21.tgz".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&archive),
            }],
        };

        assert!(execute_managed_java_runtime_install(&plan).is_err());
        assert!(!root.path().join("runtimes/escape.txt").exists());
    }

    #[test]
    fn install_auxiliary_download_plan_combines_pack_files_and_modloader() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };

        let plan = build_install_auxiliary_download_plan_from_catalog(
            "winterpack",
            &demo_packs(),
            &[winterpack_profile_fixture()],
            &directories,
        )
        .expect("auxiliary plan should build");

        assert_eq!(plan.version_id, "winterpack");
        assert!(plan
            .items
            .iter()
            .any(|item| item.kind == DownloadKind::PackFile));
        assert!(plan
            .items
            .iter()
            .any(|item| item.kind == DownloadKind::ModLoaderInstaller));
    }

    #[test]
    fn install_auxiliary_download_plan_for_pack_profile_uses_packwiz_and_modloader() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = build_install_auxiliary_download_plan_for_pack_profile(&profile, &directories)
            .expect("auxiliary plan should build");

        assert_eq!(plan.version_id, "winterpack");
        assert!(plan.items.iter().any(|item| {
            item.kind == DownloadKind::PackFile
                && item.url == "https://modpacks.dylan.lol/winterpack-modpack/pack.toml"
        }));
        assert!(plan
            .items
            .iter()
            .any(|item| item.kind == DownloadKind::ModLoaderInstaller));
    }

    #[test]
    fn repair_auxiliary_download_plan_skips_modloader_for_vanilla_profiles() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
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
        };

        let plan = build_repair_auxiliary_download_plan_for_profile(&profile, &directories)
            .expect("auxiliary plan should build");

        assert_eq!(plan.version_id, "latest-release-auxiliary");
        assert!(plan.items.is_empty());
    }

    #[test]
    fn repair_pack_file_planning_only_uses_catalog_for_installed_pack_profiles() {
        let catalog = vec![ModpackCatalogEntry {
            id: "winterpack".to_owned(),
            display_name: Some("WinterPack".to_owned()),
            pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
            instance_name: "WinterPack".to_owned(),
            description: None,
            author: None,
            tags: Vec::new(),
            last_updated: Some("10/30/2025".to_owned()),
            category: None,
            min_ram: None,
            recommended_ram: None,
            default_server: None,
            changelog: None,
            default: false,
        }];
        let installed_profile = ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: Some("10/01/2025".to_owned()),
            last_played: None,
            memory_mb: 6144,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let manual_profile = ProfileSummary {
            installed_pack_version: None,
            ..installed_profile.clone()
        };

        assert_eq!(
            repair_catalog_entry_for_profile(&installed_profile, &catalog)
                .map(|entry| entry.id.as_str()),
            Some("winterpack")
        );
        assert!(repair_catalog_entry_for_profile(&manual_profile, &catalog).is_none());
    }

    #[test]
    fn packwiz_modloader_plan_uses_pack_metadata_over_stale_profile_loader() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let stale_profile = ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: Some("10/30/2025".to_owned()),
            last_played: Some("Yesterday".to_owned()),
            memory_mb: 6144,
            jvm_args: vec!["-Dtheboyslauncher.pack=winterpack".to_owned()],
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };
        let pack_info = PackwizPackInfo {
            name: Some("WinterPack".to_owned()),
            author: None,
            pack_version: "2.3.7".to_owned(),
            pack_format: Some("packwiz:1.1.0".to_owned()),
            minecraft_version: "1.20.1".to_owned(),
            loader: ModLoader::Forge,
            loader_version: Some("47.4.0".to_owned()),
            index_file: Some("index.toml".to_owned()),
            index_hash_format: Some("sha256".to_owned()),
            index_hash: Some(
                "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701".to_owned(),
            ),
        };
        let mut plan = DownloadPlan {
            version_id: "winterpack".to_owned(),
            items: Vec::new(),
        };

        append_modloader_items_for_pack_info(&mut plan, &stale_profile, &pack_info, &directories)
            .expect(
                "pack metadata should override stale profile loader during repair/update planning",
            );

        assert!(plan.items.iter().any(|item| {
            item.kind == DownloadKind::ModLoaderInstaller
                && item
                    .destination
                    .ends_with("modloaders/forge/1.20.1-47.4.0/forge-installer.jar")
                && item.url.ends_with("/forge-1.20.1-47.4.0-installer.jar")
        }));
        assert!(!plan.items.iter().any(|item| item.url.contains("fabric")));
    }

    #[tokio::test]
    async fn repair_auxiliary_download_plan_for_manual_profile_falls_back_to_modloader_only() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let profile = ProfileSummary {
            id: "manual-forge".to_owned(),
            name: "Manual Forge".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        };

        let plan = fetch_repair_auxiliary_download_plan_for_profile_with_catalog(
            &profile,
            &[],
            &directories,
        )
        .await
        .expect("manual profile repair should plan");

        assert_eq!(plan.version_id, "manual-forge-auxiliary");
        assert!(plan
            .items
            .iter()
            .all(|item| item.kind == DownloadKind::ModLoaderInstaller));
    }

    #[test]
    fn download_artifact_plan_reports_pending_items_without_execution() {
        let plan = DownloadPlan {
            version_id: "winterpack".to_owned(),
            items: vec![
                DownloadItem {
                    id: "pack-file".to_owned(),
                    kind: DownloadKind::PackFile,
                    url: "https://cdn.theboys.example/pack-file.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/data/profiles/winterpack/mods/pack-file.jar".to_owned(),
                },
                DownloadItem {
                    id: "fabric-loader".to_owned(),
                    kind: DownloadKind::ModLoaderMetadata,
                    url: "https://meta.fabricmc.net/v2/versions/loader/1.21.8".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/cache/modloaders/fabric/metadata.json".to_owned(),
                },
            ],
        };

        let operation = plan_download_artifacts(&plan);

        assert_eq!(operation.operation, LauncherOperation::DownloadArtifacts);
        assert_eq!(operation.subject_id, "winterpack");
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Artifact pending: pack-file (pack file)"));
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Artifact pending: fabric-loader (modloader metadata)"));
    }

    #[test]
    fn launcher_event_log_stores_player_facing_download_progress() {
        let plan = DownloadPlan {
            version_id: "winterpack-modloader-artifacts".to_owned(),
            items: vec![
                DownloadItem {
                    id: "client-1.21.8".to_owned(),
                    kind: DownloadKind::ClientJar,
                    url: "https://cdn.theboys.example/client.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(20),
                    destination: "C:/cache/versions/1.21.8/client.jar".to_owned(),
                },
                DownloadItem {
                    id: "asset-object-minecraft/sounds/random/click.ogg".to_owned(),
                    kind: DownloadKind::AssetObject,
                    url: "https://resources.download.minecraft.net/00/click.ogg".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(16),
                    destination: "C:/cache/assets/objects/00/click.ogg".to_owned(),
                },
                DownloadItem {
                    id: "forge-bootstrap".to_owned(),
                    kind: DownloadKind::ModLoaderInstaller,
                    url: "https://maven.minecraftforge.net/bootstrap.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(12),
                    destination: "C:/cache/modloaders/forge/bootstrap.jar".to_owned(),
                },
            ],
        };
        let raw_plan = plan_download_artifacts(&plan);
        let event_log = LauncherEventLog::new();

        event_log
            .record_plan(&raw_plan)
            .expect("plan should record");
        let events = event_log.list(None).expect("events should list");
        let messages = events
            .iter()
            .map(|event| event.message.as_str())
            .collect::<Vec<_>>();

        assert!(messages.contains(&"Waiting to download Minecraft client"));
        assert!(messages.contains(&"Waiting to download Minecraft assets"));
        assert!(messages.contains(&"Waiting to download mod loader files"));
        assert!(messages.contains(&"Checking downloaded files."));
        assert!(messages.contains(&"Files are ready."));
        assert!(messages.iter().all(|message| {
            !message.contains("Artifact pending:")
                && !message.contains("File download completed")
                && !message.contains("(client jar")
                && !message.contains("(modloader installer")
        }));
    }

    #[test]
    fn download_plan_rejects_invalid_asset_hashes() {
        let directories = LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        };
        let mut plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: Vec::new(),
        };
        let asset_index = MinecraftAssetIndexObjects {
            objects: HashMap::from([(
                "bad/hash".to_owned(),
                MinecraftAssetObject {
                    hash: "x".to_owned(),
                    size: 1,
                },
            )]),
        };

        assert!(extend_download_plan_with_assets(&mut plan, &asset_index, &directories).is_err());
    }

    #[tokio::test]
    async fn download_item_rejects_non_http_urls_before_requesting() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let item = DownloadItem {
            id: "fixture".to_owned(),
            kind: DownloadKind::ClientJar,
            url: "file:///C:/temp/client.jar".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&root.path().join("client.jar")),
        };

        assert!(download_item(&item).await.is_err());
        assert!(!Path::new(&item.destination).exists());
    }

    #[tokio::test]
    async fn download_item_retries_transient_status_and_interrupted_body() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let bytes = b"hello retry";
        let (url, request_count) = serve_http_responses(vec![
            http_response("503 Service Unavailable", ""),
            // The connection closes before all 11 promised bytes arrive.
            "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello".to_owned(),
            http_response(
                "200 OK",
                std::str::from_utf8(bytes).expect("fixture is utf8"),
            ),
        ]);
        let item = DownloadItem {
            id: "retry-client".to_owned(),
            kind: DownloadKind::ClientJar,
            url,
            sha1: Some(sha1_hex(bytes)),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(bytes.len() as u64),
            destination: display_path(&root.path().join("client.jar")),
        };

        let outcome = download_item(&item)
            .await
            .expect("transient failure should retry");

        assert_eq!(outcome, DownloadOutcome::Downloaded);
        assert_eq!(request_count.load(Ordering::SeqCst), 3);
        assert_eq!(
            fs::read(Path::new(&item.destination)).expect("download should write"),
            bytes
        );
    }

    #[tokio::test]
    async fn download_item_does_not_retry_non_transient_http_status() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let (url, request_count) =
            serve_http_responses(vec![http_response("404 Not Found", "missing")]);
        let item = DownloadItem {
            id: "missing-client".to_owned(),
            kind: DownloadKind::ClientJar,
            url,
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&root.path().join("client.jar")),
        };

        let error = download_item(&item)
            .await
            .expect_err("404 should fail without retry");

        assert!(error.to_string().contains("HTTP status 404"));
        assert_eq!(request_count.load(Ordering::SeqCst), 1);
        assert!(!Path::new(&item.destination).exists());
    }

    #[test]
    fn download_retry_status_classification_is_conservative() {
        assert!(is_retryable_download_status(
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        ));
        assert!(is_retryable_download_status(
            reqwest::StatusCode::TOO_MANY_REQUESTS
        ));
        assert!(!is_retryable_download_status(reqwest::StatusCode::OK));
        assert!(!is_retryable_download_status(
            reqwest::StatusCode::NOT_FOUND
        ));
    }

    fn serve_http_responses(responses: Vec<String>) -> (String, Arc<AtomicU64>) {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("test server should bind");
        let address = listener
            .local_addr()
            .expect("test server should expose local address");
        let request_count = Arc::new(AtomicU64::new(0));
        let server_request_count = Arc::clone(&request_count);

        thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().expect("test server should accept");
                server_request_count.fetch_add(1, Ordering::SeqCst);
                let mut buffer = [0_u8; 1024];
                let _ = stream.read(&mut buffer);
                stream
                    .write_all(response.as_bytes())
                    .expect("test response should write");
            }
        });

        (format!("http://{address}/artifact"), request_count)
    }

    fn http_response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn download_item_writer_persists_valid_bytes() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let bytes = b"hello launcher";
        let item = DownloadItem {
            id: "fixture".to_owned(),
            kind: DownloadKind::ClientJar,
            url: "https://example.invalid/client.jar".to_owned(),
            sha1: Some(sha1_hex(bytes)),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(bytes.len() as u64),
            destination: display_path(&root.path().join("versions/fixture/client.jar")),
        };

        let outcome = write_download_item_bytes(&item, bytes).expect("bytes should write");

        assert_eq!(outcome, DownloadOutcome::Downloaded);
        assert!(download_item_matches(Path::new(&item.destination), &item).expect("match checks"));
    }

    #[test]
    fn download_item_writer_replaces_existing_stale_pack_file() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let bytes = b"fresh pack config";
        let destination = root
            .path()
            .join("config/alexscaves_biome_generation/magnetic_caves.json");
        fs::create_dir_all(destination.parent().expect("destination has parent"))
            .expect("parent should create");
        fs::write(&destination, b"old config").expect("stale pack file should write");
        let item = DownloadItem {
            id: "winterpack-file-config-alexscaves-biome-generation-magnetic-caves-json".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://example.invalid/magnetic_caves.json".to_owned(),
            sha1: Some(sha1_hex(bytes)),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(bytes.len() as u64),
            destination: display_path(&destination),
        };

        let neighbor = destination.with_extension("download");
        fs::write(&neighbor, b"unrelated").unwrap();
        let outcome = write_download_item_bytes(&item, bytes).expect("stale file should replace");

        assert_eq!(fs::read(neighbor).unwrap(), b"unrelated");
        assert_eq!(outcome, DownloadOutcome::Downloaded);
        assert_eq!(
            fs::read(&destination).expect("destination should read"),
            bytes
        );
        assert!(download_item_matches(&destination, &item).expect("match checks"));
    }

    #[test]
    fn damaged_installer_can_be_repaired_without_accepting_bad_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("installer.jar");
        let item = DownloadItem {
            id: "forge-installer".into(),
            kind: DownloadKind::ModLoaderInstaller,
            url: "https://example.invalid/installer.jar".into(),
            destination: display_path(&path),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
        };
        fs::write(&path, b"interrupted").unwrap();
        assert!(!download_item_matches(&path, &item).unwrap());
        assert!(write_download_item_bytes(&item, b"not a jar").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"interrupted");
        let valid = dir.path().join("valid.jar");
        write_zip_archive(
            &valid,
            &[(
                "version.json",
                generated_forge_version_json_fixture().as_bytes(),
            )],
        );
        assert_eq!(
            write_download_item_bytes(&item, &fs::read(valid).unwrap()).unwrap(),
            DownloadOutcome::Downloaded
        );
        assert!(download_item_matches(&path, &item).unwrap());
    }

    #[test]
    fn download_item_writer_skips_existing_valid_file() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let bytes = b"already here";
        let destination = root.path().join("libraries/example.jar");
        fs::create_dir_all(destination.parent().expect("destination has parent"))
            .expect("parent should create");
        fs::write(&destination, bytes).expect("fixture should write");
        let item = DownloadItem {
            id: "fixture".to_owned(),
            kind: DownloadKind::Library,
            url: "https://example.invalid/example.jar".to_owned(),
            sha1: Some(sha1_hex(bytes)),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(bytes.len() as u64),
            destination: display_path(&destination),
        };

        let outcome = write_download_item_bytes(&item, bytes).expect("bytes should be accepted");

        assert_eq!(outcome, DownloadOutcome::AlreadyPresent);
    }

    #[test]
    fn download_item_writer_rejects_sha1_mismatch() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let item = DownloadItem {
            id: "fixture".to_owned(),
            kind: DownloadKind::ClientJar,
            url: "https://example.invalid/client.jar".to_owned(),
            sha1: Some("0000000000000000000000000000000000000000".to_owned()),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(5),
            destination: display_path(&root.path().join("client.jar")),
        };

        assert!(write_download_item_bytes(&item, b"hello").is_err());
        assert!(!Path::new(&item.destination).exists());
    }

    #[test]
    fn download_item_writer_rejects_sha256_mismatch() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let item = DownloadItem {
            id: "fixture".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://example.invalid/config/example.toml".to_owned(),
            sha1: None,
            sha256: Some(
                "0000000000000000000000000000000000000000000000000000000000000000".to_owned(),
            ),
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(5),
            destination: display_path(&root.path().join("config/example.toml")),
        };

        assert!(write_download_item_bytes(&item, b"hello").is_err());
        assert!(!Path::new(&item.destination).exists());
    }

    #[test]
    fn download_item_writer_validates_sha512_and_md5() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let bytes = b"extra digest coverage";
        let item = DownloadItem {
            id: "fixture".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://example.invalid/config/example.toml".to_owned(),
            sha1: None,
            sha256: None,
            sha512: Some(sha512_hex(bytes)),
            md5: Some(md5_hex(bytes)),
            murmur2: None,
            size: Some(bytes.len() as u64),
            destination: display_path(&root.path().join("config/example.toml")),
        };

        let outcome = write_download_item_bytes(&item, bytes).expect("bytes should write");

        assert_eq!(outcome, DownloadOutcome::Downloaded);
        assert!(download_item_matches(Path::new(&item.destination), &item).expect("match checks"));
    }

    #[test]
    fn download_item_writer_rejects_sha512_and_md5_mismatch() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let sha512_item = DownloadItem {
            id: "sha512-fixture".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://example.invalid/config/sha512.toml".to_owned(),
            sha1: None,
            sha256: None,
            sha512: Some("0".repeat(128)),
            md5: None,
            murmur2: None,
            size: Some(5),
            destination: display_path(&root.path().join("config/sha512.toml")),
        };
        let md5_item = DownloadItem {
            id: "md5-fixture".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://example.invalid/config/md5.toml".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: Some("0".repeat(32)),
            murmur2: None,
            size: Some(5),
            destination: display_path(&root.path().join("config/md5.toml")),
        };

        assert!(write_download_item_bytes(&sha512_item, b"hello").is_err());
        assert!(write_download_item_bytes(&md5_item, b"hello").is_err());
        assert!(!Path::new(&sha512_item.destination).exists());
        assert!(!Path::new(&md5_item.destination).exists());
    }

    #[test]
    fn download_item_writer_validates_murmur2() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let bytes = b"curseforge fingerprint coverage";
        let item = DownloadItem {
            id: "murmur2-fixture".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://example.invalid/mods/example.jar".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: Some(murmur2_fingerprint(bytes).to_string()),
            size: Some(bytes.len() as u64),
            destination: display_path(&root.path().join("mods/example.jar")),
        };

        let outcome = write_download_item_bytes(&item, bytes).expect("bytes should write");

        assert_eq!(outcome, DownloadOutcome::Downloaded);
        assert!(download_item_matches(Path::new(&item.destination), &item).expect("match checks"));
    }

    #[test]
    fn download_item_writer_rejects_murmur2_mismatch() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let item = DownloadItem {
            id: "murmur2-fixture".to_owned(),
            kind: DownloadKind::PackFile,
            url: "https://example.invalid/mods/example.jar".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: Some("0".to_owned()),
            size: Some(5),
            destination: display_path(&root.path().join("mods/example.jar")),
        };

        assert!(write_download_item_bytes(&item, b"hello").is_err());
        assert!(!Path::new(&item.destination).exists());
    }

    #[test]
    fn murmur2_fingerprint_ignores_curseforge_whitespace_bytes() {
        assert_eq!(
            murmur2_fingerprint(b"abc"),
            murmur2_fingerprint(b"a b\r\n\tc")
        );
    }

    #[test]
    fn download_plan_executor_writes_items_and_reports_progress() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let client_bytes = b"client";
        let library_bytes = b"library";
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![
                DownloadItem {
                    id: "client-1.21.8".to_owned(),
                    kind: DownloadKind::ClientJar,
                    url: "https://example.invalid/client.jar".to_owned(),
                    sha1: Some(sha1_hex(client_bytes)),
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(client_bytes.len() as u64),
                    destination: display_path(&root.path().join("versions/1.21.8/client.jar")),
                },
                DownloadItem {
                    id: "library-example".to_owned(),
                    kind: DownloadKind::Library,
                    url: "https://example.invalid/library.jar".to_owned(),
                    sha1: Some(sha1_hex(library_bytes)),
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(library_bytes.len() as u64),
                    destination: display_path(&root.path().join("libraries/example.jar")),
                },
            ],
        };
        let bytes_by_id = HashMap::from([
            ("client-1.21.8".to_owned(), client_bytes.to_vec()),
            ("library-example".to_owned(), library_bytes.to_vec()),
        ]);

        let operation =
            execute_download_plan_with_bytes(&plan, &bytes_by_id).expect("plan should execute");

        assert_eq!(operation.operation, LauncherOperation::DownloadArtifacts);
        assert_eq!(operation.subject_id, "1.21.8");
        assert!(Path::new(&plan.items[0].destination).is_file());
        assert!(Path::new(&plan.items[1].destination).is_file());
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Downloaded file: client-1.21.8 (client jar, 6 B)"));
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Downloaded file: library-example (library, 7 B)"));
        assert_eq!(
            operation.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
    }

    #[tokio::test]
    async fn download_plan_executor_streams_live_progress_events() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![
                DownloadItem {
                    id: "client-1.21.8".to_owned(),
                    kind: DownloadKind::ClientJar,
                    url: "https://example.invalid/client.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(6),
                    destination: display_path(&root.path().join("versions/1.21.8/client.jar")),
                },
                DownloadItem {
                    id: "library-example".to_owned(),
                    kind: DownloadKind::Library,
                    url: "https://example.invalid/library.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(7),
                    destination: display_path(&root.path().join("libraries/example.jar")),
                },
            ],
        };
        let mut streamed = Vec::new();

        let operation = execute_download_plan_with_writer_and_events(
            &plan,
            |item| {
                let outcome = if item.id == "client-1.21.8" {
                    DownloadOutcome::Downloaded
                } else {
                    DownloadOutcome::AlreadyPresent
                };
                std::future::ready(Ok(outcome))
            },
            |event| {
                streamed.push(event);
                Ok(())
            },
        )
        .await
        .expect("plan should execute");

        assert_eq!(streamed.len(), (plan.items.len() * 2) + 4);
        assert_eq!(operation.events, streamed);
        assert!(streamed
            .iter()
            .all(|event| event.operation == Some(LauncherOperation::DownloadArtifacts)));
        assert!(streamed
            .iter()
            .all(|event| event.subject_id.as_deref() == Some("1.21.8")));
        assert_eq!(
            streamed.first().map(|event| &event.kind),
            Some(&LauncherEventKind::Queued)
        );
        assert!(streamed
            .iter()
            .any(|event| event.message == "Downloaded file: client-1.21.8 (client jar, 6 B)"));
        assert!(streamed
            .iter()
            .any(|event| event.message == "File already present: library-example (library, 7 B)"));
        let client_start_index = streamed
            .iter()
            .position(|event| event.message == "Downloading file: client-1.21.8 (client jar, 6 B)")
            .expect("client start event should stream");
        let client_done_index = streamed
            .iter()
            .position(|event| event.message == "Downloaded file: client-1.21.8 (client jar, 6 B)")
            .expect("client done event should stream");
        assert!(client_start_index < client_done_index);
        assert!(streamed
            .windows(2)
            .all(|pair| pair[0].progress_percent.unwrap_or(0)
                <= pair[1].progress_percent.unwrap_or(0)));
        assert_eq!(
            streamed.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
    }

    #[tokio::test]
    async fn download_plan_executor_runs_independent_files_concurrently() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let plan = DownloadPlan {
            version_id: "fast-pack".to_owned(),
            items: (0..3)
                .map(|index| DownloadItem {
                    id: format!("file-{index}"),
                    kind: DownloadKind::PackFile,
                    url: format!("https://example.invalid/file-{index}.toml"),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(5),
                    destination: display_path(
                        &root.path().join(format!("config/file-{index}.toml")),
                    ),
                })
                .collect(),
        };
        let active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let max_active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let active_for_writer = std::sync::Arc::clone(&active);
        let max_for_writer = std::sync::Arc::clone(&max_active);

        let operation = execute_download_plan_with_concurrent_writer_and_events(
            &plan,
            move |_item| {
                let active = std::sync::Arc::clone(&active_for_writer);
                let max_active = std::sync::Arc::clone(&max_for_writer);
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    max_active.fetch_max(current, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(DownloadOutcome::Downloaded)
                }
            },
            |_event| Ok(()),
        )
        .await
        .expect("plan should execute");

        assert!(max_active.load(Ordering::SeqCst) > 1);
        assert_eq!(
            operation.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
    }

    #[tokio::test]
    async fn download_plan_executor_serializes_duplicate_destinations() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let shared_destination = display_path(&root.path().join("config/shared.toml"));
        let plan = DownloadPlan {
            version_id: "duplicate-pack".to_owned(),
            items: (0..2)
                .map(|index| DownloadItem {
                    id: format!("file-{index}"),
                    kind: DownloadKind::PackFile,
                    url: format!("https://example.invalid/file-{index}.toml"),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(5),
                    destination: shared_destination.clone(),
                })
                .collect(),
        };
        let active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let max_active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let active_for_writer = std::sync::Arc::clone(&active);
        let max_for_writer = std::sync::Arc::clone(&max_active);

        execute_download_plan_with_concurrent_writer_and_events(
            &plan,
            move |_item| {
                let active = std::sync::Arc::clone(&active_for_writer);
                let max_active = std::sync::Arc::clone(&max_for_writer);
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    max_active.fetch_max(current, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(DownloadOutcome::Downloaded)
                }
            },
            |_event| Ok(()),
        )
        .await
        .expect("plan should execute");

        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn download_plan_empty_plan_completes_without_verification_step() {
        let plan = DownloadPlan {
            version_id: "empty-pack".to_owned(),
            items: Vec::new(),
        };

        let operation = plan_download_artifacts(&plan);

        assert_eq!(operation.events.len(), 3);
        assert_eq!(
            operation
                .events
                .iter()
                .map(|event| &event.kind)
                .collect::<Vec<_>>(),
            vec![
                &LauncherEventKind::Queued,
                &LauncherEventKind::Planning,
                &LauncherEventKind::Completed,
            ]
        );
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Resolved no files for empty-pack."));
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "No files to download for empty-pack."));
    }

    #[tokio::test]
    async fn download_plan_empty_stream_completes_without_calling_writer() {
        let plan = DownloadPlan {
            version_id: "empty-pack".to_owned(),
            items: Vec::new(),
        };
        let mut streamed = Vec::new();

        let operation = execute_download_plan_with_writer_and_events(
            &plan,
            |_item| std::future::ready(Err(anyhow!("writer should not be called"))),
            |event| {
                streamed.push(event);
                Ok(())
            },
        )
        .await
        .expect("empty plan should complete");

        assert_eq!(streamed.len(), 3);
        assert_eq!(operation.events, streamed);
        assert_eq!(
            streamed.last().map(|event| event.message.as_str()),
            Some("No files to download for empty-pack.")
        );
    }

    #[tokio::test]
    async fn download_plan_executor_streams_failed_event_before_error() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![DownloadItem {
                id: "client-1.21.8".to_owned(),
                kind: DownloadKind::ClientJar,
                url: "https://example.invalid/client.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(6),
                destination: display_path(&root.path().join("versions/1.21.8/client.jar")),
            }],
        };
        let mut streamed = Vec::new();

        let error = execute_download_plan_with_writer_and_events(
            &plan,
            |_item| std::future::ready(Err(anyhow!("network unavailable"))),
            |event| {
                streamed.push(event);
                Ok(())
            },
        )
        .await
        .expect_err("failed download should return error");

        assert!(error
            .to_string()
            .contains("failed to download file 'client-1.21.8'"));
        assert!(error.to_string().contains("network unavailable"));
        assert!(streamed
            .iter()
            .any(|event| event.message == "Downloading file: client-1.21.8 (client jar, 6 B)"));
        assert_eq!(
            streamed.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Failed)
        );
        let failed = streamed.last().expect("failed event should stream");
        assert_eq!(failed.operation, Some(LauncherOperation::DownloadArtifacts));
        assert_eq!(failed.subject_id.as_deref(), Some("1.21.8"));
        assert_eq!(
            failed.message,
            "Failed file: client-1.21.8 (client jar, 6 B)"
        );
    }

    #[test]
    fn download_plan_executor_reuses_existing_valid_items() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let bytes = b"client";
        let destination = root.path().join("client.jar");
        fs::write(&destination, bytes).expect("fixture should write");
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![DownloadItem {
                id: "client-1.21.8".to_owned(),
                kind: DownloadKind::ClientJar,
                url: "https://example.invalid/client.jar".to_owned(),
                sha1: Some(sha1_hex(bytes)),
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(bytes.len() as u64),
                destination: display_path(&destination),
            }],
        };
        let bytes_by_id = HashMap::from([("client-1.21.8".to_owned(), bytes.to_vec())]);

        let operation =
            execute_download_plan_with_bytes(&plan, &bytes_by_id).expect("plan should execute");

        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "File already present: client-1.21.8 (client jar, 6 B)"));
    }

    #[test]
    fn preserved_pack_file_executor_keeps_existing_destination() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let destination = root
            .path()
            .join("profiles/winterpack/config/user-options.txt");
        fs::create_dir_all(destination.parent().expect("destination has parent"))
            .expect("fixture directory should write");
        fs::write(&destination, b"user edits").expect("fixture should write");
        let remote_bytes = b"remote defaults";
        let plan = DownloadPlan {
            version_id: "winterpack".to_owned(),
            items: vec![DownloadItem {
                id: "winterpack-preserved-config-user-options".to_owned(),
                kind: DownloadKind::PreservedPackFile,
                url: "https://example.invalid/config/user-options.txt".to_owned(),
                sha1: Some(sha1_hex(remote_bytes)),
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(remote_bytes.len() as u64),
                destination: display_path(&destination),
            }],
        };
        let bytes_by_id = HashMap::from([(
            "winterpack-preserved-config-user-options".to_owned(),
            remote_bytes.to_vec(),
        )]);

        let operation =
            execute_download_plan_with_bytes(&plan, &bytes_by_id).expect("plan should execute");

        assert_eq!(
            fs::read(&destination).expect("preserved file should remain readable"),
            b"user edits"
        );
        assert!(operation.events.iter().any(|event| event.message
            == "File already present: winterpack-preserved-config-user-options (preserved pack file, 15 B)"));
    }

    #[test]
    fn download_item_label_includes_kind_and_human_size() {
        let item = DownloadItem {
            id: "java-runtime".to_owned(),
            kind: DownloadKind::JavaRuntimeArchive,
            url: "https://example.invalid/java.zip".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(5 * 1024 * 1024),
            destination: "C:/data/runtimes/java/downloads/java.zip".to_owned(),
        };

        assert_eq!(
            download_item_label(&item),
            "java-runtime (Java runtime archive, 5.0 MB)"
        );
        assert_eq!(format_download_size(1536), "1.5 KB");
        assert_eq!(format_download_size(2 * 1024 * 1024 * 1024), "2.0 GB");
    }

    #[test]
    fn download_plan_summary_includes_known_and_unknown_sizes() {
        let plan = DownloadPlan {
            version_id: "mixed-pack".to_owned(),
            items: vec![
                DownloadItem {
                    id: "client".to_owned(),
                    kind: DownloadKind::ClientJar,
                    url: "https://example.invalid/client.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(6),
                    destination: "C:/cache/client.jar".to_owned(),
                },
                DownloadItem {
                    id: "metadata".to_owned(),
                    kind: DownloadKind::ModLoaderMetadata,
                    url: "https://example.invalid/metadata.json".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/cache/metadata.json".to_owned(),
                },
            ],
        };

        assert_eq!(
            download_plan_summary_message(&plan),
            "Resolved 2 file(s), 6 B known plus 1 unknown-size file."
        );
        assert_eq!(
            download_plan_size_label(&plan),
            "6 B known plus 1 unknown-size file"
        );
    }

    #[test]
    fn download_plan_executor_rejects_missing_fixture_bytes() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![DownloadItem {
                id: "client-1.21.8".to_owned(),
                kind: DownloadKind::ClientJar,
                url: "https://example.invalid/client.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&root.path().join("client.jar")),
            }],
        };

        assert!(execute_download_plan_with_bytes(&plan, &HashMap::new()).is_err());
    }

    #[test]
    fn curseforge_archive_plan_reads_manifest_and_extracts_overrides() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive_path = root.path().join("Enigmatica9Expert.zip");
        let data_dir = root.path().join("data");
        let directories = LauncherDirectories {
            data_dir: display_path(&data_dir),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let manifest = br#"{
          "name": "Enigmatica9Expert",
          "minecraft": {
            "version": "1.19.2",
            "modLoaders": [{ "primary": true, "id": "forge-43.4.23" }]
          },
          "manifestVersion": 1,
          "manifestType": "minecraftModpack",
          "version": "1.27.0",
          "files": [{
            "projectID": 306770,
            "fileID": 4031402,
            "downloadUrl": "https://edge.forgecdn.net/files/4031/402/Patchouli-1.19.2-77.jar",
            "required": true
          }],
          "overrides": "overrides"
        }"#;
        write_zip_archive(
            &archive_path,
            &[
                ("manifest.json", manifest),
                ("overrides/config/example.toml", b"enabled=true"),
            ],
        );

        let plan = build_curseforge_modpack_archive_install_plan(&archive_path, None, &directories)
            .expect("curseforge archive should plan");

        assert_eq!(plan.profile.id, "enigmatica9expert");
        assert_eq!(plan.profile.loader, ModLoader::Forge);
        assert_eq!(plan.profile.game_version, "1.19.2");
        assert_eq!(
            plan.profile.installed_pack_version.as_deref(),
            Some("1.27.0")
        );
        assert_eq!(plan.loader_version.as_deref(), Some("43.4.23"));
        assert_eq!(plan.mod_download_plan.items.len(), 1);
        assert!(plan.mod_download_plan.items[0]
            .destination
            .ends_with("profiles/enigmatica9expert/mods/Patchouli-1.19.2-77.jar"));

        extract_curseforge_modpack_archive(&archive_path, &plan, &directories)
            .expect("overrides should extract");

        assert_eq!(
            fs::read_to_string(data_dir.join("profiles/enigmatica9expert/config/example.toml"))
                .expect("override should write"),
            "enabled=true"
        );
        assert!(data_dir
            .join("profiles/enigmatica9expert/.theboys/curseforge/manifest.json")
            .is_file());
        assert_eq!(
            local_curseforge_loader_version_for_profile(&plan.profile, &directories)
                .expect("local manifest should parse")
                .as_deref(),
            Some("43.4.23")
        );
    }

    #[test]
    fn curseforge_archive_plan_resolves_required_files_without_download_urls() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive_path = root.path().join("NoDirectUrls.zip");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let manifest = br#"{
          "name": "NoDirectUrls",
          "minecraft": {
            "version": "1.20.1",
            "modLoaders": [{ "primary": true, "id": "forge-47.4.0" }]
          },
          "manifestVersion": 1,
          "manifestType": "minecraftModpack",
          "files": [
            {
              "projectID": 238222,
              "fileID": 4974757,
              "fileName": "jei-1.20.1-forge-15.3.0.4.jar",
              "required": true
            },
            {
              "projectID": 306770,
              "fileID": 4031402,
              "downloadUrl": "",
              "required": true
            }
          ],
          "overrides": "overrides"
        }"#;
        write_zip_archive(&archive_path, &[("manifest.json", manifest)]);

        let plan = build_curseforge_modpack_archive_install_plan(&archive_path, None, &directories)
            .expect("curseforge archive should plan without direct download URLs");

        assert_eq!(plan.mod_download_plan.items.len(), 2);
        assert_eq!(
            plan.mod_download_plan.items[0].url,
            "https://www.curseforge.com/api/v1/mods/238222/files/4974757/download"
        );
        assert!(plan.mod_download_plan.items[0]
            .destination
            .ends_with("profiles/nodirecturls/mods/jei-1.20.1-forge-15.3.0.4.jar"));
        assert_eq!(
            plan.mod_download_plan.items[1].url,
            "https://www.curseforge.com/api/v1/mods/306770/files/4031402/download"
        );
        assert!(plan.mod_download_plan.items[1]
            .destination
            .ends_with("profiles/nodirecturls/mods/curseforge-306770-4031402.jar"));
    }

    #[test]
    fn modrinth_archive_plan_reads_index_and_extracts_overrides() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive_path = root.path().join("MoreModVariants.mrpack");
        let data_dir = root.path().join("data");
        let directories = LauncherDirectories {
            data_dir: display_path(&data_dir),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let modrinth_index = br#"{
          "formatVersion": 1,
          "game": "minecraft",
          "versionId": "modrinth-version-7",
          "name": "More Mod Variants",
          "summary": "Fixture pack",
          "files": [
            {
              "path": "mods/sodium-fabric.jar",
              "hashes": {
                "sha1": "0123456789abcdef0123456789abcdef01234567",
                "sha512": "abcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcd"
              },
              "env": { "client": "required", "server": "unsupported" },
              "downloads": ["https://cdn.modrinth.com/data/example/versions/version/sodium-fabric.jar"],
              "fileSize": 12345
            },
            {
              "path": "mods/server-only.jar",
              "hashes": { "sha1": "1111111111111111111111111111111111111111" },
              "env": { "client": "unsupported", "server": "required" },
              "downloads": ["https://cdn.modrinth.com/data/example/versions/version/server-only.jar"],
              "fileSize": 10
            },
            {
              "path": "mods/optional.jar",
              "hashes": { "sha1": "2222222222222222222222222222222222222222" },
              "env": { "client": "optional", "server": "optional" },
              "downloads": ["https://cdn.modrinth.com/data/example/versions/version/optional.jar"],
              "fileSize": 10
            }
          ],
          "dependencies": {
            "minecraft": "1.20.1",
            "fabric-loader": "0.15.11"
          }
        }"#;
        write_zip_archive(
            &archive_path,
            &[
                ("modrinth.index.json", modrinth_index),
                ("overrides/config/example.toml", b"enabled=true"),
                ("client-overrides/options.txt", b"autoJump:false"),
                ("server-overrides/server.properties", b"motd=skip"),
            ],
        );

        assert!(modpack_archive_contains_modrinth_index(&archive_path)
            .expect("archive should be readable"));
        let plan = build_modrinth_modpack_archive_install_plan(&archive_path, None, &directories)
            .expect("modrinth archive should plan");

        assert_eq!(plan.profile.id, "more-mod-variants");
        assert_eq!(plan.profile.loader, ModLoader::Fabric);
        assert_eq!(plan.profile.game_version, "1.20.1");
        assert_eq!(
            plan.profile.installed_pack_version.as_deref(),
            Some("modrinth-version-7")
        );
        assert_eq!(plan.loader_version.as_deref(), Some("0.15.11"));
        assert_eq!(plan.file_download_plan.items.len(), 1);
        assert_eq!(
            plan.file_download_plan.items[0].url,
            "https://cdn.modrinth.com/data/example/versions/version/sodium-fabric.jar"
        );
        assert_eq!(
            plan.file_download_plan.items[0].sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(plan.file_download_plan.items[0].size, Some(12345));
        assert!(plan.file_download_plan.items[0]
            .destination
            .ends_with("profiles/more-mod-variants/mods/sodium-fabric.jar"));

        extract_modrinth_modpack_archive(&archive_path, &plan, &directories)
            .expect("overrides should extract");

        assert_eq!(
            fs::read_to_string(data_dir.join("profiles/more-mod-variants/config/example.toml"))
                .expect("override should write"),
            "enabled=true"
        );
        assert_eq!(
            fs::read_to_string(data_dir.join("profiles/more-mod-variants/options.txt"))
                .expect("client override should write"),
            "autoJump:false"
        );
        assert!(!data_dir
            .join("profiles/more-mod-variants/server.properties")
            .exists());
        assert!(data_dir
            .join("profiles/more-mod-variants/.theboys/modrinth/modrinth.index.json")
            .is_file());
    }

    #[test]
    fn curseforge_archive_extract_rejects_escaping_overrides() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let archive_path = root.path().join("BadPack.zip");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let manifest = br#"{
          "name": "BadPack",
          "minecraft": { "version": "1.20.1", "modLoaders": [] },
          "manifestVersion": 1,
          "manifestType": "minecraftModpack",
          "files": [],
          "overrides": "overrides"
        }"#;
        write_zip_archive(
            &archive_path,
            &[
                ("manifest.json", manifest),
                ("overrides/../escape.txt", b"nope"),
            ],
        );
        let plan = build_curseforge_modpack_archive_install_plan(&archive_path, None, &directories)
            .expect("manifest should plan");

        let error = extract_curseforge_modpack_archive(&archive_path, &plan, &directories)
            .expect_err("escaping override should be rejected");

        assert!(error
            .to_string()
            .contains("CurseForge override path must be a safe relative path"));
    }

    #[test]
    fn scanner_detects_supported_launcher_roots() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let prism = root.path().join("PrismLauncher/instances/WinterPack");
        let multimc = root.path().join("MultiMC/instances/Creative Night");
        let gdlauncher = root.path().join("GDLauncher_next/instances/Sky Lab");
        let atlauncher = root.path().join("ATLauncher/instances/Quest Pack");
        let ftb_app = root.path().join(".ftba/instances/Direwolf20");
        let minecraft = root.path().join(".minecraft");

        fs::create_dir_all(&prism).expect("create prism fixture");
        fs::create_dir_all(&multimc).expect("create multimc fixture");
        fs::create_dir_all(&gdlauncher).expect("create gdlauncher fixture");
        fs::create_dir_all(&atlauncher).expect("create atlauncher fixture");
        fs::create_dir_all(&ftb_app).expect("create ftb app fixture");
        fs::create_dir_all(&minecraft).expect("create minecraft fixture");
        fs::create_dir_all(prism.join("saves/world")).expect("create prism save fixture");
        fs::write(prism.join("saves/world/level.dat"), "level").expect("write prism save");
        fs::write(prism.join("options.txt"), "fov:0.5").expect("write prism options");
        fs::create_dir_all(ftb_app.join(".minecraft/config")).expect("create ftb config fixture");
        fs::write(ftb_app.join(".minecraft/config/ftbquests.snbt"), "quest")
            .expect("write ftb config");
        fs::write(prism.join("theboys-icon.png"), "png").expect("write prism icon");
        fs::create_dir_all(multimc.join("mods")).expect("create multimc mods fixture");
        fs::write(multimc.join("mods/example.jar"), "mod").expect("write multimc mod");
        fs::write(multimc.join("logo.png"), "png").expect("write multimc icon");
        fs::write(
            prism.join("instance.cfg"),
            "name=WinterPack\nnotes=Cozy import fixture\niconKey=theboys-icon",
        )
        .expect("write prism marker");
        fs::write(
            multimc.join("mmc-pack.json"),
            r#"{
              "components": [
                { "uid": "net.minecraft", "version": "1.20.1" },
                { "uid": "net.fabricmc.fabric-loader", "version": "0.15.11" }
              ]
            }"#,
        )
        .expect("write multimc marker");
        fs::write(
            multimc.join("manifest.json"),
            r#"{
              "name": "Creative Night",
              "description": "Shared creative world import",
              "icon": "logo.png"
            }"#,
        )
        .expect("write multimc identity metadata");
        fs::write(
            gdlauncher.join("manifest.json"),
            r#"{
              "name": "Sky Lab",
              "description": "GDLauncher lab fixture",
              "minecraft": {
                "version": "1.19.4",
                "modLoaders": [
                  { "id": "forge-45.4.0", "primary": false },
                  { "id": "quilt-0.21.2", "primary": true }
                ]
              }
            }"#,
        )
        .expect("write gdlauncher metadata");
        fs::write(
            atlauncher.join("minecraftinstance.json"),
            r#"{
              "name": "Quest Pack",
              "summary": "ATLauncher quest fixture",
              "modLoader": "forge",
              "gameVersion": "1.18.2"
            }"#,
        )
        .expect("write atlauncher metadata");
        fs::write(
            ftb_app.join("instance.json"),
            r#"{
              "instanceName": "FTB Presents Direwolf20 1.21",
              "synopsis": "FTB App kitchen-sink fixture",
              "modLoaderType": "neoforge",
              "mcVersion": "1.21.1"
            }"#,
        )
        .expect("write ftb app metadata");
        fs::write(
            minecraft.join("launcher_profiles.json"),
            r#"{
              "selectedProfile": "snapshot-night",
              "profiles": {
                "release": {
                  "name": "Latest Release",
                  "lastVersionId": "1.21.8"
                },
                "snapshot-night": {
                  "name": "Snapshot Night",
                  "lastVersionId": "25w31a"
                }
              }
            }"#,
        )
        .expect("write minecraft marker");

        let candidates =
            scan_imports_in_roots([root.path().to_path_buf()]).expect("scan should pass");

        assert_eq!(candidates.len(), 6);
        assert!(candidates
            .iter()
            .any(|candidate| candidate.kind == ImportKind::Prism
                && candidate.name == "WinterPack"
                && candidate.detected_name.as_deref() == Some("WinterPack")
                && candidate.detected_summary.as_deref() == Some("Cozy import fixture")
                && candidate
                    .detected_icon_path
                    .as_deref()
                    .is_some_and(|path| path.ends_with("/theboys-icon.png"))
                && candidate.importable_file_count == Some(2)
                && candidate.importable_total_bytes == Some(12)
                && candidate.last_modified_unix_seconds.is_some()));
        assert!(candidates
            .iter()
            .any(|candidate| candidate.kind == ImportKind::Multimc
                && candidate.name == "Creative Night"
                && candidate.detected_loader == Some(ModLoader::Fabric)
                && candidate.detected_game_version.as_deref() == Some("1.20.1")
                && candidate.detected_name.as_deref() == Some("Creative Night")
                && candidate.detected_summary.as_deref() == Some("Shared creative world import")
                && candidate
                    .detected_icon_path
                    .as_deref()
                    .is_some_and(|path| path.ends_with("/logo.png"))
                && candidate.importable_file_count == Some(1)
                && candidate.importable_total_bytes == Some(3)));
        assert!(candidates
            .iter()
            .any(|candidate| candidate.kind == ImportKind::Gdlauncher
                && candidate.name == "Sky Lab"
                && candidate.detected_loader == Some(ModLoader::Quilt)
                && candidate.detected_game_version.as_deref() == Some("1.19.4")
                && candidate.detected_summary.as_deref() == Some("GDLauncher lab fixture")));
        assert!(candidates
            .iter()
            .any(|candidate| candidate.kind == ImportKind::Atlauncher
                && candidate.name == "Quest Pack"
                && candidate.detected_loader == Some(ModLoader::Forge)
                && candidate.detected_game_version.as_deref() == Some("1.18.2")
                && candidate.detected_summary.as_deref() == Some("ATLauncher quest fixture")));
        assert!(candidates
            .iter()
            .any(|candidate| candidate.kind == ImportKind::FtbApp
                && candidate.source == "FTB App"
                && candidate.name == "Direwolf20"
                && candidate.detected_loader == Some(ModLoader::Neoforge)
                && candidate.detected_game_version.as_deref() == Some("1.21.1")
                && candidate.detected_name.as_deref() == Some("FTB Presents Direwolf20 1.21")
                && candidate.detected_summary.as_deref() == Some("FTB App kitchen-sink fixture")
                && candidate.importable_file_count == Some(1)
                && candidate.importable_total_bytes == Some(5)));
        assert!(candidates
            .iter()
            .any(|candidate| candidate.kind == ImportKind::Minecraft
                && candidate.detected_loader == Some(ModLoader::Vanilla)
                && candidate.detected_name.as_deref() == Some("Snapshot Night")
                && candidate.detected_game_version.as_deref() == Some("25w31a")
                && candidate.detected_summary.as_deref() == Some("2 launcher profiles detected")
                && candidate.importable_file_count == Some(0)
                && candidate.importable_total_bytes == Some(0)));
    }

    #[test]
    fn scanner_ignores_unmarked_instance_folders() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        fs::create_dir_all(root.path().join("PrismLauncher/instances/Empty Folder"))
            .expect("create unmarked fixture");

        let candidates =
            scan_imports_in_roots([root.path().to_path_buf()]).expect("scan should pass");

        assert!(candidates.is_empty());
    }

    #[test]
    fn year_versions_accept_official_families_and_reject_unsafe_or_nonsense_ids() {
        for version in [
            "26.1",
            "26.3",
            "26.1.2",
            "27.1",
            "99.4.2",
            "26.4-snapshot-10",
            "26.4-pre-3",
            "26.4-rc-1",
            "26.1.1-rc-1",
            "1.20.5-pre1",
            "1.21-rc1",
            "25w31a",
        ] {
            assert!(looks_like_minecraft_version(version), "{version}");
        }
        for version in [
            "",
            "2.0",
            "25.4",
            "126.3",
            "26",
            "26.",
            "26..3",
            "26.3.1.2",
            "26.+3",
            "26.3-pre",
            "26.3-pre1",
            "26.3-pre-0",
            "26.3-pre--1",
            "26.3-rc-1-extra",
            "26.3-snapshot-",
            "26.3-snapshot-foo",
            "1.21-prefix1",
            "1.21-rcfoo1",
            "../26.3",
            "26.3/../evil",
            "26.3\\evil",
            "C:/26.3",
            "26.3\0",
            "latest-release",
            "nonsense",
        ] {
            assert!(!looks_like_minecraft_version(version), "{version:?}");
        }
    }

    #[test]
    fn year_versions_java_fallback_preserves_legacy_thresholds_and_metadata_authority() {
        for version in [
            "26.3",
            "26.1.2",
            "26.4-pre-3",
            "26.4-rc-1",
            "27.1-snapshot-1",
        ] {
            assert_eq!(required_java_major_for_minecraft(version), 25, "{version}");
        }
        for (version, expected) in [
            ("1.20.4", 17),
            ("1.20.5-pre1", 21),
            ("1.20.5-rc1", 21),
            ("1.21-pre1", 21),
            ("1.21.8", 21),
            ("1.17-pre1", 16),
        ] {
            assert_eq!(
                required_java_major_for_minecraft(version),
                expected,
                "{version}"
            );
        }
        let mut details: MinecraftVersionDetails =
            serde_json::from_str(mojang_year_version_fixture_json()).unwrap();
        assert_eq!(
            required_java_major_for_profile_version("26.3", Some(&details)),
            25
        );
        details.java_version.as_mut().unwrap().major_version = 26;
        assert_eq!(
            required_java_major_for_profile_version("26.3", Some(&details)),
            26
        );
        assert_eq!(
            required_java_major_for_profile_version("26.4-snapshot-1", None),
            25
        );
    }

    #[test]
    fn year_versions_create_profile_prepares_each_loader_without_downloading() {
        let root = tempfile::tempdir().unwrap();
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        for (loader, pin) in [
            (ModLoader::Fabric, "0.18.1"),
            (ModLoader::Quilt, "0.29.1"),
            (ModLoader::Forge, "62.0.1"),
            (ModLoader::Neoforge, "26.3.0.1"),
        ] {
            let profile = create_profile_at_path(
                &root.path().join(format!("{loader:?}.json")),
                CreateProfileRequest {
                    name: format!("Minecraft {loader:?}"),
                    loader,
                    game_version: "26.3".into(),
                    memory_mb: 4096,
                },
            )
            .unwrap();
            let plan = build_modloader_download_plan_for_profile_and_version(
                &profile,
                Some(pin),
                &directories,
            )
            .unwrap();
            assert_eq!(plan.items.len(), 1);
            assert!(plan.items[0].url.contains("26.3") || profile.loader == ModLoader::Neoforge);
        }
        assert!(!Path::new(&directories.cache_dir).exists());
    }

    #[test]
    fn year_versions_official_metadata_builds_download_and_launch_plans_without_downloads() {
        let _java = JavaRuntimeDiscoveryGuard::with_runtime(25, "25.0.1");
        let root = tempfile::tempdir().unwrap();
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("data")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let profile = create_profile_at_path(
            &root.path().join("profiles.json"),
            CreateProfileRequest {
                name: "Minecraft".into(),
                loader: ModLoader::Vanilla,
                game_version: "26.3".into(),
                memory_mb: 4096,
            },
        )
        .unwrap();
        let details: MinecraftVersionDetails =
            serde_json::from_str(mojang_year_version_fixture_json()).unwrap();
        let downloads = build_download_plan(&details, &directories).unwrap();
        assert_eq!(downloads.version_id, "26.3");
        assert!(downloads
            .items
            .iter()
            .any(|item| item.kind == DownloadKind::ClientJar));
        let launch = build_launch_plan_for_profile_with_version_details(
            &profile,
            &default_settings(),
            &directories,
            None,
            None,
            Some(&details),
        )
        .unwrap();
        assert!(launch
            .arguments
            .contains(&"net.minecraft.client.main.Main".into()));
        assert_eq!(
            launch_argument_value(&launch.arguments, "--version").as_deref(),
            Some("26.3")
        );
        assert!(launch.java_executable.contains("java-25"));
        assert!(!Path::new(&directories.cache_dir).exists());
    }

    #[test]
    fn year_versions_pack_metadata_and_loader_plans_share_the_validator() {
        for version in [
            "26.3",
            "26.1.2",
            "26.4-pre-3",
            "26.4-rc-1",
            "26.4-snapshot-10",
        ] {
            let index: ModrinthModpackIndex = serde_json::from_value(serde_json::json!({
                "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
                "files": [], "dependencies": {"minecraft": version, "fabric-loader": "0.18.1"}
            }))
            .unwrap();
            assert_eq!(modrinth_minecraft_version(&index).unwrap(), version);
            let mut profile = winterpack_profile_fixture();
            profile.game_version = version.into();
            profile.loader = ModLoader::Fabric;
            let directories = LauncherDirectories {
                data_dir: "data".into(),
                config_dir: "config".into(),
                cache_dir: "cache".into(),
                log_dir: "logs".into(),
            };
            let plan = build_modloader_download_plan_for_profile_and_version(
                &profile,
                Some("0.18.1"),
                &directories,
            )
            .unwrap();
            assert!(plan.items[0].url.contains(version));
        }
    }
    // Mojang 26.3 metadata, fetched 2026-12-06. Client/libraries are never downloaded.
    fn mojang_year_version_fixture_json() -> &'static str {
        r####"{"arguments": {"default-user-jvm": [{"value": ["-Xms2G", "-Xmx4G", "-XX:+UseCompactObjectHeaders", "-XX:+AlwaysPreTouch", "-XX:+UseStringDeduplication"]}, {"rules": [{"action": "allow", "os": {"name": "osx"}}, {"action": "allow", "os": {"name": "linux"}}, {"action": "allow", "os": {"name": "windows", "versionRange": {"min": "10.0.17134"}}}], "value": ["-XX:+UseZGC"]}, {"rules": [{"action": "allow", "os": {"name": "windows", "versionRange": {"max": "10.0.17134"}}}], "value": ["-XX:+UnlockExperimentalVMOptions", "-XX:+UseG1GC", "-XX:G1NewSizePercent=20", "-XX:G1ReservePercent=20", "-XX:MaxGCPauseMillis=50", "-XX:G1HeapRegionSize=32M"]}], "game": ["--username", "${auth_player_name}", "--version", "${version_name}", "--gameDir", "${game_directory}", "--assetsDir", "${assets_root}", "--assetIndex", "${assets_index_name}", "--uuid", "${auth_uuid}", "--accessToken", "${auth_access_token}", "--clientId", "${clientid}", "--xuid", "${auth_xuid}", "--versionType", "${version_type}", {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "--demo"}, {"rules": [{"action": "allow", "features": {"has_custom_resolution": true}}], "value": ["--width", "${resolution_width}", "--height", "${resolution_height}"]}, {"rules": [{"action": "allow", "features": {"has_quick_plays_support": true}}], "value": ["--quickPlayPath", "${quickPlayPath}"]}, {"rules": [{"action": "allow", "features": {"is_quick_play_singleplayer": true}}], "value": ["--quickPlaySingleplayer", "${quickPlaySingleplayer}"]}, {"rules": [{"action": "allow", "features": {"is_quick_play_multiplayer": true}}], "value": ["--quickPlayMultiplayer", "${quickPlayMultiplayer}"]}, {"rules": [{"action": "allow", "features": {"is_quick_play_realms": true}}], "value": ["--quickPlayRealms", "${quickPlayRealms}"]}], "jvm": [{"rules": [{"action": "allow", "os": {"name": "osx"}}], "value": ["-XstartOnFirstThread"]}, {"rules": [{"action": "allow", "os": {"name": "windows"}}], "value": "-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump"}, {"rules": [{"action": "allow", "os": {"arch": "x86"}}], "value": ["-Xss1M", "-XX:+UnlockDiagnosticVMOptions", "-XX:-UseBASE64Intrinsics"]}, "-XX:StackShadowPages=32", "--enable-native-access=ALL-UNNAMED", "--add-exports", "java.base/jdk.internal.misc=ALL-UNNAMED", "-Djava.library.path=${natives_directory}/java", "-Djna.tmpdir=${natives_directory}/jna", "-Dorg.lwjgl.system.SharedLibraryExtractPath=${natives_directory}/lwjgl", "-Dio.netty.native.workdir=${natives_directory}/netty", "-Dminecraft.launcher.brand=${launcher_name}", "-Dminecraft.launcher.version=${launcher_version}", "-cp", "${classpath}"]}, "assetIndex": {"id": "34", "sha1": "5f17bbc481450244cde803db58ecfc9c7fae2bc1", "size": 597235, "totalSize": 487896637, "url": "https://piston-meta.mojang.com/v1/packages/5f17bbc481450244cde803db58ecfc9c7fae2bc1/34.json"}, "assets": "34", "complianceLevel": 1, "downloads": {"client": {"sha1": "e877b6a07acd633fb3bb475002175cec036e7b87", "size": 41483720, "url": "https://piston-data.mojang.com/v1/objects/e877b6a07acd633fb3bb475002175cec036e7b87/client.jar"}, "server": {"sha1": "33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c", "size": 62294556, "url": "https://piston-data.mojang.com/v1/objects/33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c/server.jar"}}, "id": "26.3", "javaVersion": {"component": "java-runtime-epsilon", "majorVersion": 25}, "libraries": [{"downloads": {"artifact": {"path": "at/yawk/lz4/lz4-java/1.10.1/lz4-java-1.10.1.jar", "sha1": "f541d7f910fe3d76f38f799c507c48cc81b12ecb", "size": 910232, "url": "https://libraries.minecraft.net/at/yawk/lz4/lz4-java/1.10.1/lz4-java-1.10.1.jar"}}, "name": "at.yawk.lz4:lz4-java:1.10.1"}, {"downloads": {"artifact": {"path": "ca/weblite/java-objc-bridge/1.1/java-objc-bridge-1.1.jar", "sha1": "1227f9e0666314f9de41477e3ec277e542ed7f7b", "size": 1330045, "url": "https://libraries.minecraft.net/ca/weblite/java-objc-bridge/1.1/java-objc-bridge-1.1.jar"}}, "name": "ca.weblite:java-objc-bridge:1.1", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "com/azure/azure-json/1.4.0/azure-json-1.4.0.jar", "sha1": "fcc1d354dbc3e0300e5276b1bf124d0247799cd8", "size": 325945, "url": "https://libraries.minecraft.net/com/azure/azure-json/1.4.0/azure-json-1.4.0.jar"}}, "name": "com.azure:azure-json:1.4.0"}, {"downloads": {"artifact": {"path": "com/github/oshi/oshi-core/6.9.0/oshi-core-6.9.0.jar", "sha1": "03224870731860cfcd7744581a05b559e94291e7", "size": 1022125, "url": "https://libraries.minecraft.net/com/github/oshi/oshi-core/6.9.0/oshi-core-6.9.0.jar"}}, "name": "com.github.oshi:oshi-core:6.9.0"}, {"downloads": {"artifact": {"path": "com/google/code/gson/gson/2.14.0/gson-2.14.0.jar", "sha1": "efc0e34ede4e3204eaefb84a00e55e8c86634382", "size": 313604, "url": "https://libraries.minecraft.net/com/google/code/gson/gson/2.14.0/gson-2.14.0.jar"}}, "name": "com.google.code.gson:gson:2.14.0"}, {"downloads": {"artifact": {"path": "com/google/guava/failureaccess/1.0.3/failureaccess-1.0.3.jar", "sha1": "aeaffd00d57023a2c947393ed251f0354f0985fc", "size": 10763, "url": "https://libraries.minecraft.net/com/google/guava/failureaccess/1.0.3/failureaccess-1.0.3.jar"}}, "name": "com.google.guava:failureaccess:1.0.3"}, {"downloads": {"artifact": {"path": "com/google/guava/guava/33.6.0-jre/guava-33.6.0-jre.jar", "sha1": "c376b13067cc99a5774403530953f7b05a91e218", "size": 3064793, "url": "https://libraries.minecraft.net/com/google/guava/guava/33.6.0-jre/guava-33.6.0-jre.jar"}}, "name": "com.google.guava:guava:33.6.0-jre"}, {"downloads": {"artifact": {"path": "com/ibm/icu/icu4j/78.3/icu4j-78.3.jar", "sha1": "6a851a53bb1f25689fc418dcc8935b0d93580adf", "size": 15156073, "url": "https://libraries.minecraft.net/com/ibm/icu/icu4j/78.3/icu4j-78.3.jar"}}, "name": "com.ibm.icu:icu4j:78.3"}, {"downloads": {"artifact": {"path": "com/microsoft/azure/msal4j/1.24.1/msal4j-1.24.1.jar", "sha1": "c233f2d047b9755f7041adf21a858c680e4c9242", "size": 396486, "url": "https://libraries.minecraft.net/com/microsoft/azure/msal4j/1.24.1/msal4j-1.24.1.jar"}}, "name": "com.microsoft.azure:msal4j:1.24.1"}, {"downloads": {"artifact": {"path": "com/mojang/authlib/10.0.77/authlib-10.0.77.jar", "sha1": "add8754cda96cf0cd840441632875648836f8a71", "size": 152645, "url": "https://libraries.minecraft.net/com/mojang/authlib/10.0.77/authlib-10.0.77.jar"}}, "name": "com.mojang:authlib:10.0.77"}, {"downloads": {"artifact": {"path": "com/mojang/blocklist/1.0.10/blocklist-1.0.10.jar", "sha1": "5c685c5ffa94c4cd39496c7184c1d122e515ecef", "size": 964, "url": "https://libraries.minecraft.net/com/mojang/blocklist/1.0.10/blocklist-1.0.10.jar"}}, "name": "com.mojang:blocklist:1.0.10"}, {"downloads": {"artifact": {"path": "com/mojang/brigadier/1.3.11/brigadier-1.3.11.jar", "sha1": "3373d1e7bf00c8b99bed1ea4efb8c47344e4a887", "size": 80151, "url": "https://libraries.minecraft.net/com/mojang/brigadier/1.3.11/brigadier-1.3.11.jar"}}, "name": "com.mojang:brigadier:1.3.11"}, {"downloads": {"artifact": {"path": "com/mojang/datafixerupper/10.0.21/datafixerupper-10.0.21.jar", "sha1": "b6b2ae770c02e0c1eb90f9985b151e9085a38d0b", "size": 753612, "url": "https://libraries.minecraft.net/com/mojang/datafixerupper/10.0.21/datafixerupper-10.0.21.jar"}}, "name": "com.mojang:datafixerupper:10.0.21"}, {"downloads": {"artifact": {"path": "com/mojang/jtracy/1.14.38/jtracy-1.14.38.jar", "sha1": "cc2ad81342001b4281c305a298d7f50332354058", "size": 14292, "url": "https://libraries.minecraft.net/com/mojang/jtracy/1.14.38/jtracy-1.14.38.jar"}}, "name": "com.mojang:jtracy:1.14.38"}, {"downloads": {"artifact": {"path": "com/mojang/jtracy/1.14.38/jtracy-1.14.38-natives-linux.jar", "sha1": "d2433300f8a4e99595d513546d19ecddc3eaa15e", "size": 256636, "url": "https://libraries.minecraft.net/com/mojang/jtracy/1.14.38/jtracy-1.14.38-natives-linux.jar"}}, "name": "com.mojang:jtracy:1.14.38:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "com/mojang/jtracy/1.14.38/jtracy-1.14.38-natives-macos.jar", "sha1": "5ef8d24352733e915e35e8c39efb099520bcabcf", "size": 228428, "url": "https://libraries.minecraft.net/com/mojang/jtracy/1.14.38/jtracy-1.14.38-natives-macos.jar"}}, "name": "com.mojang:jtracy:1.14.38:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "com/mojang/jtracy/1.14.38/jtracy-1.14.38-natives-macos-arm64.jar", "sha1": "e5cad241e2c018c39d2b5e767e201ead40f93309", "size": 230827, "url": "https://libraries.minecraft.net/com/mojang/jtracy/1.14.38/jtracy-1.14.38-natives-macos-arm64.jar"}}, "name": "com.mojang:jtracy:1.14.38:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "com/mojang/jtracy/1.14.38/jtracy-1.14.38-natives-windows.jar", "sha1": "3e26b44141ba853b45f734f643a6a8ac8b8fc259", "size": 49885, "url": "https://libraries.minecraft.net/com/mojang/jtracy/1.14.38/jtracy-1.14.38-natives-windows.jar"}}, "name": "com.mojang:jtracy:1.14.38:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "com/mojang/logging/1.7.12/logging-1.7.12.jar", "sha1": "351cea64a5233361327d8d54c44277041beed97f", "size": 19540, "url": "https://libraries.minecraft.net/com/mojang/logging/1.7.12/logging-1.7.12.jar"}}, "name": "com.mojang:logging:1.7.12"}, {"downloads": {"artifact": {"path": "com/mojang/patchy/2.2.10/patchy-2.2.10.jar", "sha1": "da05971b07cbb379d002cf7eaec6a2048211fefc", "size": 4439, "url": "https://libraries.minecraft.net/com/mojang/patchy/2.2.10/patchy-2.2.10.jar"}}, "name": "com.mojang:patchy:2.2.10"}, {"downloads": {"artifact": {"path": "com/mojang/text2speech/1.19.12/text2speech-1.19.12.jar", "sha1": "2e517a75c79d34d32de2b5d68422150836c2133e", "size": 14009, "url": "https://libraries.minecraft.net/com/mojang/text2speech/1.19.12/text2speech-1.19.12.jar"}}, "name": "com.mojang:text2speech:1.19.12"}, {"downloads": {"artifact": {"path": "commons-codec/commons-codec/1.22.0/commons-codec-1.22.0.jar", "sha1": "6b3eb4beb7058c2a638f5f17bcb388649fd339dd", "size": 420480, "url": "https://libraries.minecraft.net/commons-codec/commons-codec/1.22.0/commons-codec-1.22.0.jar"}}, "name": "commons-codec:commons-codec:1.22.0"}, {"downloads": {"artifact": {"path": "commons-io/commons-io/2.20.0/commons-io-2.20.0.jar", "sha1": "36f3474daec2849c149e877614e7f979b2082cd2", "size": 563971, "url": "https://libraries.minecraft.net/commons-io/commons-io/2.20.0/commons-io-2.20.0.jar"}}, "name": "commons-io:commons-io:2.20.0"}, {"downloads": {"artifact": {"path": "io/netty/netty-buffer/4.2.16.Final/netty-buffer-4.2.16.Final.jar", "sha1": "05397ef65dcb60670e0e0dba4854522873af3070", "size": 378032, "url": "https://libraries.minecraft.net/io/netty/netty-buffer/4.2.16.Final/netty-buffer-4.2.16.Final.jar"}}, "name": "io.netty:netty-buffer:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-codec-base/4.2.16.Final/netty-codec-base-4.2.16.Final.jar", "sha1": "01a01d45a9efc228c6d747525848b065e0656b5f", "size": 155355, "url": "https://libraries.minecraft.net/io/netty/netty-codec-base/4.2.16.Final/netty-codec-base-4.2.16.Final.jar"}}, "name": "io.netty:netty-codec-base:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-codec-compression/4.2.16.Final/netty-codec-compression-4.2.16.Final.jar", "sha1": "bdbbcfcdbe217b95c14a04df4fc5d31213d5c27c", "size": 183349, "url": "https://libraries.minecraft.net/io/netty/netty-codec-compression/4.2.16.Final/netty-codec-compression-4.2.16.Final.jar"}}, "name": "io.netty:netty-codec-compression:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-codec-http/4.2.16.Final/netty-codec-http-4.2.16.Final.jar", "sha1": "b5e0715df90047ee5a0138c8f704f43c751009e4", "size": 678387, "url": "https://libraries.minecraft.net/io/netty/netty-codec-http/4.2.16.Final/netty-codec-http-4.2.16.Final.jar"}}, "name": "io.netty:netty-codec-http:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-common/4.2.16.Final/netty-common-4.2.16.Final.jar", "sha1": "c2bc7fa5acfa2afc777e944d84f0aa65559cc81e", "size": 819965, "url": "https://libraries.minecraft.net/io/netty/netty-common/4.2.16.Final/netty-common-4.2.16.Final.jar"}}, "name": "io.netty:netty-common:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-handler/4.2.16.Final/netty-handler-4.2.16.Final.jar", "sha1": "cc82873ae4b6d14effe480740ad838de09add70d", "size": 587814, "url": "https://libraries.minecraft.net/io/netty/netty-handler/4.2.16.Final/netty-handler-4.2.16.Final.jar"}}, "name": "io.netty:netty-handler:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-resolver/4.2.16.Final/netty-resolver-4.2.16.Final.jar", "sha1": "fcea6d64273b59ab9127b68c16ae98af34642139", "size": 32975, "url": "https://libraries.minecraft.net/io/netty/netty-resolver/4.2.16.Final/netty-resolver-4.2.16.Final.jar"}}, "name": "io.netty:netty-resolver:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-transport-classes-epoll/4.2.16.Final/netty-transport-classes-epoll-4.2.16.Final.jar", "sha1": "cf90c7b892e284ba9f1545dce170168369b3b9d6", "size": 159935, "url": "https://libraries.minecraft.net/io/netty/netty-transport-classes-epoll/4.2.16.Final/netty-transport-classes-epoll-4.2.16.Final.jar"}}, "name": "io.netty:netty-transport-classes-epoll:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-transport-classes-kqueue/4.2.16.Final/netty-transport-classes-kqueue-4.2.16.Final.jar", "sha1": "0fa2bcf8c71626510f6fae173f78182117b70f7a", "size": 116819, "url": "https://libraries.minecraft.net/io/netty/netty-transport-classes-kqueue/4.2.16.Final/netty-transport-classes-kqueue-4.2.16.Final.jar"}}, "name": "io.netty:netty-transport-classes-kqueue:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-transport-native-epoll/4.2.16.Final/netty-transport-native-epoll-4.2.16.Final-linux-aarch_64.jar", "sha1": "eed34f3b37b4c46a0cbb49456ccc4e3bd7195e4c", "size": 43899, "url": "https://libraries.minecraft.net/io/netty/netty-transport-native-epoll/4.2.16.Final/netty-transport-native-epoll-4.2.16.Final-linux-aarch_64.jar"}}, "name": "io.netty:netty-transport-native-epoll:4.2.16.Final:linux-aarch_64", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "io/netty/netty-transport-native-epoll/4.2.16.Final/netty-transport-native-epoll-4.2.16.Final-linux-x86_64.jar", "sha1": "439c24f5c27c220deb042b42e4048d606edeb78d", "size": 42393, "url": "https://libraries.minecraft.net/io/netty/netty-transport-native-epoll/4.2.16.Final/netty-transport-native-epoll-4.2.16.Final-linux-x86_64.jar"}}, "name": "io.netty:netty-transport-native-epoll:4.2.16.Final:linux-x86_64", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "io/netty/netty-transport-native-kqueue/4.2.16.Final/netty-transport-native-kqueue-4.2.16.Final-osx-aarch_64.jar", "sha1": "ddb942cad6c0e978caa2215757512b36c5ffacec", "size": 27482, "url": "https://libraries.minecraft.net/io/netty/netty-transport-native-kqueue/4.2.16.Final/netty-transport-native-kqueue-4.2.16.Final-osx-aarch_64.jar"}}, "name": "io.netty:netty-transport-native-kqueue:4.2.16.Final:osx-aarch_64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "io/netty/netty-transport-native-kqueue/4.2.16.Final/netty-transport-native-kqueue-4.2.16.Final-osx-x86_64.jar", "sha1": "dd9d41b06355a6a1815d902ee087a693aab83755", "size": 26737, "url": "https://libraries.minecraft.net/io/netty/netty-transport-native-kqueue/4.2.16.Final/netty-transport-native-kqueue-4.2.16.Final-osx-x86_64.jar"}}, "name": "io.netty:netty-transport-native-kqueue:4.2.16.Final:osx-x86_64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "io/netty/netty-transport-native-unix-common/4.2.16.Final/netty-transport-native-unix-common-4.2.16.Final.jar", "sha1": "3cf32390f1b80af890ac44aa0698c2ff58c2a4d7", "size": 46877, "url": "https://libraries.minecraft.net/io/netty/netty-transport-native-unix-common/4.2.16.Final/netty-transport-native-unix-common-4.2.16.Final.jar"}}, "name": "io.netty:netty-transport-native-unix-common:4.2.16.Final"}, {"downloads": {"artifact": {"path": "io/netty/netty-transport/4.2.16.Final/netty-transport-4.2.16.Final.jar", "sha1": "ae87a3bec51d503475a19fbd718bf777f2fc06c6", "size": 549855, "url": "https://libraries.minecraft.net/io/netty/netty-transport/4.2.16.Final/netty-transport-4.2.16.Final.jar"}}, "name": "io.netty:netty-transport:4.2.16.Final"}, {"downloads": {"artifact": {"path": "it/unimi/dsi/fastutil/8.5.18/fastutil-8.5.18.jar", "sha1": "a6cff377eecc19c2037bf31568a6d7106b50ba1f", "size": 23965563, "url": "https://libraries.minecraft.net/it/unimi/dsi/fastutil/8.5.18/fastutil-8.5.18.jar"}}, "name": "it.unimi.dsi:fastutil:8.5.18"}, {"downloads": {"artifact": {"path": "net/java/dev/jna/jna-platform/5.17.0/jna-platform-5.17.0.jar", "sha1": "a4934c44d25a9d8c2ddf4203affd20330cb3426f", "size": 1378617, "url": "https://libraries.minecraft.net/net/java/dev/jna/jna-platform/5.17.0/jna-platform-5.17.0.jar"}}, "name": "net.java.dev.jna:jna-platform:5.17.0"}, {"downloads": {"artifact": {"path": "net/java/dev/jna/jna/5.17.0/jna-5.17.0.jar", "sha1": "33d12735bef894440780fce64f9758d420c7bae2", "size": 2002589, "url": "https://libraries.minecraft.net/net/java/dev/jna/jna/5.17.0/jna-5.17.0.jar"}}, "name": "net.java.dev.jna:jna:5.17.0"}, {"downloads": {"artifact": {"path": "net/sf/jopt-simple/jopt-simple/5.0.4/jopt-simple-5.0.4.jar", "sha1": "4fdac2fbe92dfad86aa6e9301736f6b4342a3f5c", "size": 78146, "url": "https://libraries.minecraft.net/net/sf/jopt-simple/jopt-simple/5.0.4/jopt-simple-5.0.4.jar"}}, "name": "net.sf.jopt-simple:jopt-simple:5.0.4"}, {"downloads": {"artifact": {"path": "org/apache/commons/commons-compress/1.28.0/commons-compress-1.28.0.jar", "sha1": "e482f2c7a88dac3c497e96aa420b6a769f59c8d7", "size": 1117221, "url": "https://libraries.minecraft.net/org/apache/commons/commons-compress/1.28.0/commons-compress-1.28.0.jar"}}, "name": "org.apache.commons:commons-compress:1.28.0"}, {"downloads": {"artifact": {"path": "org/apache/commons/commons-lang3/3.20.0/commons-lang3-3.20.0.jar", "sha1": "65897b3e5731220962e659e001904af3c3cbeba9", "size": 713862, "url": "https://libraries.minecraft.net/org/apache/commons/commons-lang3/3.20.0/commons-lang3-3.20.0.jar"}}, "name": "org.apache.commons:commons-lang3:3.20.0"}, {"downloads": {"artifact": {"path": "org/apache/logging/log4j/log4j-api/2.26.0/log4j-api-2.26.0.jar", "sha1": "ad52af0ecf054a7e3f275a2e180ee06d9c490951", "size": 351126, "url": "https://libraries.minecraft.net/org/apache/logging/log4j/log4j-api/2.26.0/log4j-api-2.26.0.jar"}}, "name": "org.apache.logging.log4j:log4j-api:2.26.0"}, {"downloads": {"artifact": {"path": "org/apache/logging/log4j/log4j-core/2.26.0/log4j-core-2.26.0.jar", "sha1": "d267ca60b27ddb075e0b4e75e7875859717bf85f", "size": 2015101, "url": "https://libraries.minecraft.net/org/apache/logging/log4j/log4j-core/2.26.0/log4j-core-2.26.0.jar"}}, "name": "org.apache.logging.log4j:log4j-core:2.26.0"}, {"downloads": {"artifact": {"path": "org/apache/logging/log4j/log4j-slf4j2-impl/2.26.0/log4j-slf4j2-impl-2.26.0.jar", "sha1": "668c0f0e813d83f00a7182533aa658ec7e7a0a0d", "size": 30211, "url": "https://libraries.minecraft.net/org/apache/logging/log4j/log4j-slf4j2-impl/2.26.0/log4j-slf4j2-impl-2.26.0.jar"}}, "name": "org.apache.logging.log4j:log4j-slf4j2-impl:2.26.0"}, {"downloads": {"artifact": {"path": "org/jcraft/jorbis/0.0.17/jorbis-0.0.17.jar", "sha1": "8872d22b293e8f5d7d56ff92be966e6dc28ebdc6", "size": 99701, "url": "https://libraries.minecraft.net/org/jcraft/jorbis/0.0.17/jorbis-0.0.17.jar"}}, "name": "org.jcraft:jorbis:0.0.17"}, {"downloads": {"artifact": {"path": "org/joml/joml/1.10.9/joml-1.10.9.jar", "sha1": "438e036486bad66b189bff385dd07dea4f74a146", "size": 814581, "url": "https://libraries.minecraft.net/org/joml/joml/1.10.9/joml-1.10.9.jar"}}, "name": "org.joml:joml:1.10.9"}, {"downloads": {"artifact": {"path": "org/jspecify/jspecify/1.0.0/jspecify-1.0.0.jar", "sha1": "7425a601c1c7ec76645a78d22b8c6a627edee507", "size": 3819, "url": "https://libraries.minecraft.net/org/jspecify/jspecify/1.0.0/jspecify-1.0.0.jar"}}, "name": "org.jspecify:jspecify:1.0.0"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0.jar", "sha1": "134bc57b83e78a7f954a0f078093e319739d42ea", "size": 469281, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0.jar"}}, "name": "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-linux.jar", "sha1": "f20ae220999240d484896d839694b02c2a655608", "size": 1423204, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-macos.jar", "sha1": "6a46815640d9ce43533200986a330642a96e9590", "size": 1225020, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-macos-arm64.jar", "sha1": "95ef1d3420179187f0b5e1ba947329b539e73412", "size": 1125234, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-windows.jar", "sha1": "f85d0f5acaa594f9e93d657f8feff85d6a427b6a", "size": 1190826, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-windows-arm64.jar", "sha1": "5f475c76490bb368f235017985d8d9dc6b5b5121", "size": 1043884, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3.jar", "sha1": "350f317eaf5295b1e53f6664ef5fdeeaaa7dcbf0", "size": 48061, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-jemalloc:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-linux.jar", "sha1": "ca21b4b4c6d223907de645a18436ef6f677a5d4f", "size": 224040, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-jemalloc:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-macos.jar", "sha1": "ea839adbed91b7423f7e0cbe7dfaabcb922f1a64", "size": 146288, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-jemalloc:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-macos-arm64.jar", "sha1": "e3b0e4bb74f9ff9c9165638cebe8efb49af3d599", "size": 136030, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-jemalloc:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-windows.jar", "sha1": "d329f1d23bdb18e504f2f5900a93d24b2454bd05", "size": 184467, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-jemalloc:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-windows-arm64.jar", "sha1": "7362dcccaf4ee997e9af3e267d5beacb4771e93e", "size": 157515, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-jemalloc/3.4.3/lwjgl-jemalloc-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-jemalloc:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3.jar", "sha1": "32b52cda5af6937a4e4bd321bdb83082025cb332", "size": 154573, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-openal:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-linux.jar", "sha1": "7daa62f9f7b38b30e8a3d3bc7069e9b2e3cd52f0", "size": 1159799, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-openal:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-macos.jar", "sha1": "7aaf1d333ee024867c7a55790d568f1435d9c3f2", "size": 689297, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-openal:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-macos-arm64.jar", "sha1": "12ab2b7de803ea315a56f39aebfcf148823ffe01", "size": 646627, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-openal:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-windows.jar", "sha1": "097c14cc0c264d64e4200fc319d86f559f8a6931", "size": 992735, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-openal:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-windows-arm64.jar", "sha1": "6198ef79d4c7a220fb65689b584e8e3a148c81b7", "size": 897409, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-openal/3.4.3/lwjgl-openal-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-openal:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3.jar", "sha1": "b81769ee48050f8c71e70839505f350bf9219d90", "size": 953649, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-opengl:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-linux.jar", "sha1": "ec6fb42167943e94f7f0b14707c1737653c4044b", "size": 82244, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-opengl:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-macos.jar", "sha1": "fa2d57d9983c89503ee63d6d508f87c25e40a1cd", "size": 54960, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-opengl:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-macos-arm64.jar", "sha1": "102115f47189fbdaecce4f6e1bbff60f0435284b", "size": 43491, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-opengl:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-windows.jar", "sha1": "8f46f873190aa1d89f0f59818afcf125bd88adde", "size": 98282, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-opengl:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-windows-arm64.jar", "sha1": "f49d3b795fb4ea9b33c2b8403411eab8620879a1", "size": 84838, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-opengl/3.4.3/lwjgl-opengl-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-opengl:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3.jar", "sha1": "c02146735d6ff70d070c73532b435e5c893a346b", "size": 989769, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-sdl:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-linux.jar", "sha1": "6ed1b80b7c211a491612c70e43f27ba1f42cccd0", "size": 1665811, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-sdl:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-macos.jar", "sha1": "ac6ff9cd41e8c819f69ea7c9569e58cfae3a7c75", "size": 1178217, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-sdl:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-macos-arm64.jar", "sha1": "9165eaef243de41f544decabda5553181667a44d", "size": 983982, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-sdl:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-windows.jar", "sha1": "b91110fdb7a3c09feaac07ee06e0757a8ac33d03", "size": 1241055, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-sdl:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-windows-arm64.jar", "sha1": "7ab134eaab451560b2248b89d2836214f4ce4f6b", "size": 1102920, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-sdl/3.4.3/lwjgl-sdl-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-sdl:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3.jar", "sha1": "ba9fbc8fc4d50b3e4b436cc958ddb4abdb05867c", "size": 153441, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-shaderc:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-linux.jar", "sha1": "037faa5824f75901f4961e56805aedf68e13cf8b", "size": 3872753, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-shaderc:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-macos.jar", "sha1": "c3c180935dbc3fd2301c4195c1d0eb265537c836", "size": 2547039, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-shaderc:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-macos-arm64.jar", "sha1": "89bf79fc7200f1fa73563c9ab25316723145b4ba", "size": 2293240, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-shaderc:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-windows.jar", "sha1": "44266572b8b8b5bbb05e71f13471337ac0d62aba", "size": 2541979, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-shaderc:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-windows-arm64.jar", "sha1": "bb28dabb8b7d8bea1a35de1a2be6aeade0e565d2", "size": 2359649, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-shaderc/3.4.3/lwjgl-shaderc-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-shaderc:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3.jar", "sha1": "98e5b5ef5159100b26a169a9aed6c24e820e3eaa", "size": 150189, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-spvc:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-linux.jar", "sha1": "709eb01deec4bdafb7634b125a63fd8de172fc50", "size": 1265592, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-spvc:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-macos.jar", "sha1": "82fd32526a143282a6fdc8d1f51cc95ea2e23f5a", "size": 1035398, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-spvc:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-macos-arm64.jar", "sha1": "4b8d46f798f3d5d5185450ce1125f99eb3bf62dd", "size": 973350, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-spvc:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-windows.jar", "sha1": "996d1baf778567a6d8d6970a9eda5c4c18957386", "size": 966671, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-spvc:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-windows-arm64.jar", "sha1": "220ef902b26215f0f4718e4cdf9aa49005e33f93", "size": 950153, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-spvc/3.4.3/lwjgl-spvc-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-spvc:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3.jar", "sha1": "cdce54785bd3758e44a81f345d6260774d921c78", "size": 143041, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-stb:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-linux.jar", "sha1": "3878e44ce27c12791e570b5c8754ef3b68401dd3", "size": 286507, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-stb:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-macos.jar", "sha1": "3b4a6438e19f79f4a065f231731fcd37263e7296", "size": 221810, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-stb:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-macos-arm64.jar", "sha1": "fbbcc42d384898287f92689e65c35e8969d820c0", "size": 191327, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-stb:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-windows.jar", "sha1": "0ada47b3ce6917bd113759f5caad20f2cca06d4c", "size": 293076, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-stb:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-windows-arm64.jar", "sha1": "094ff1f4b128a8224fbef93d4b8b9b503c65b402", "size": 241161, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-stb/3.4.3/lwjgl-stb-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-stb:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3.jar", "sha1": "816a6ac87f1e447e5346ca0e7a1078353f51fbd6", "size": 110265, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-vma:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-linux.jar", "sha1": "3a9a95d3e83f7fc49c6ed8d0e1c853b77662d90e", "size": 64034, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl-vma:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-macos.jar", "sha1": "cf46adfca6794642ed89658a28c13bdf58b87017", "size": 74414, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-vma:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-macos-arm64.jar", "sha1": "cf3e7dec8869e955ba4d7cc47699823dd139a461", "size": 65971, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-vma:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-windows.jar", "sha1": "ccdda5496cb9c1d77e7a7c94a3284ca44b5e3176", "size": 129345, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl-vma:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-windows-arm64.jar", "sha1": "f895ba1ad2811d1461e5b46e5057ddcbfd65841e", "size": 111851, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vma/3.4.3/lwjgl-vma-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl-vma:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vulkan/3.4.3/lwjgl-vulkan-3.4.3.jar", "sha1": "ffdaf1898192059f059d66f9fa37e3debcac10e0", "size": 8866042, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vulkan/3.4.3/lwjgl-vulkan-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl-vulkan:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vulkan/3.4.3/lwjgl-vulkan-3.4.3-natives-macos.jar", "sha1": "437e39098c91fe33d5e6683920fafe4a9fafd27a", "size": 1483125, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vulkan/3.4.3/lwjgl-vulkan-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl-vulkan:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl-vulkan/3.4.3/lwjgl-vulkan-3.4.3-natives-macos-arm64.jar", "sha1": "5793efc9c640ee0a615f5e45d42eeec686e12704", "size": 1381890, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-vulkan/3.4.3/lwjgl-vulkan-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl-vulkan:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3.jar", "sha1": "7ab5265a73d8a959ed62332d546536ae6be2f0d5", "size": 1255440, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3.jar"}}, "name": "org.lwjgl:lwjgl:3.4.3"}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-linux.jar", "sha1": "2800e134537db1a175eba41c430b1018eddc48f0", "size": 137717, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-linux.jar"}}, "name": "org.lwjgl:lwjgl:3.4.3:natives-linux", "rules": [{"action": "allow", "os": {"name": "linux"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-macos.jar", "sha1": "ca43c26e86ed9805f3b3e2ffdb9ccb965aabd083", "size": 84421, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-macos.jar"}}, "name": "org.lwjgl:lwjgl:3.4.3:natives-macos", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-macos-arm64.jar", "sha1": "9e41227b9e0aca9510f3196d45b3c6dd4048bd78", "size": 54330, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-macos-arm64.jar"}}, "name": "org.lwjgl:lwjgl:3.4.3:natives-macos-arm64", "rules": [{"action": "allow", "os": {"name": "osx"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-windows.jar", "sha1": "27e3d2f08b2bcf4fb56a58b836d9437419b980d7", "size": 178848, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-windows.jar"}}, "name": "org.lwjgl:lwjgl:3.4.3:natives-windows", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-windows-arm64.jar", "sha1": "cedd8fc68a4955a26e9ffdf3dc7d4d31c35e5194", "size": 152235, "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-windows-arm64.jar"}}, "name": "org.lwjgl:lwjgl:3.4.3:natives-windows-arm64", "rules": [{"action": "allow", "os": {"name": "windows"}}]}, {"downloads": {"artifact": {"path": "org/slf4j/slf4j-api/2.0.17/slf4j-api-2.0.17.jar", "sha1": "d9e58ac9c7779ba3bf8142aff6c830617a7fe60f", "size": 69908, "url": "https://libraries.minecraft.net/org/slf4j/slf4j-api/2.0.17/slf4j-api-2.0.17.jar"}}, "name": "org.slf4j:slf4j-api:2.0.17"}], "logging": {"client": {"argument": "-Dlog4j.configurationFile=${path}", "file": {"id": "client-1.21.2.xml", "sha1": "39384bd14c0606d812afec88d8aff595b2587dd9", "size": 1073, "url": "https://piston-data.mojang.com/v1/objects/39384bd14c0606d812afec88d8aff595b2587dd9/client-1.21.2.xml"}, "type": "log4j2-xml"}}, "mainClass": "net.minecraft.client.main.Main", "minimumLauncherVersion": 21, "releaseTime": "2026-09-15T11:23:02+00:00", "time": "2026-09-15T11:23:02+00:00", "type": "release"}"####
    }

    #[test]
    fn minecraft_version_detector_accepts_releases_snapshots_and_prereleases() {
        assert!(looks_like_minecraft_version("1.21.8"));
        assert!(looks_like_minecraft_version("1.5.2"));
        assert!(looks_like_minecraft_version("1.4.7"));
        assert!(looks_like_minecraft_version("25w31a"));
        assert!(looks_like_minecraft_version("1.21-pre1"));
        assert!(looks_like_minecraft_version("1.21-rc1"));
        assert!(!looks_like_minecraft_version("2.0"));
        assert!(!looks_like_minecraft_version("1.21-pre"));
        assert!(!looks_like_minecraft_version("profile-latest"));
    }

    #[test]
    fn import_plan_reports_copy_candidates_without_mutating() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("PrismLauncher/instances/WinterPack");
        fs::create_dir_all(source.join("saves/world-one")).expect("saves fixture");
        fs::write(source.join("saves/world-one/level.dat"), "level").expect("save fixture");
        fs::write(source.join("saves/world-one/session.lock"), "lock").expect("save lock fixture");
        fs::create_dir_all(source.join("resourcepacks")).expect("resource packs fixture");
        fs::write(source.join("resourcepacks/pack.zip"), "pack").expect("resource pack fixture");
        fs::write(source.join("options.txt"), "fov:0.5").expect("options fixture");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("TheBoysLauncher")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };

        let plan = build_import_plan(
            ImportPlanRequest {
                name: "WinterPack".to_owned(),
                source_path: display_path(&source),
            },
            &directories,
        )
        .expect("import plan should build");

        assert_eq!(plan.profile_id, "winterpack");
        assert!(plan.destination_path.ends_with("/profiles/winterpack"));
        assert!(plan.items.iter().any(|item| {
            item.kind == ImportPlanItemKind::Saves
                && item.exists
                && item.destination.ends_with("/profiles/winterpack/saves")
                && item.file_count == Some(2)
                && item.total_bytes == Some(9)
        }));
        assert!(plan.items.iter().any(|item| {
            item.kind == ImportPlanItemKind::Options
                && item.exists
                && item
                    .destination
                    .ends_with("/profiles/winterpack/options.txt")
                && item.file_count == Some(1)
                && item.total_bytes == Some(7)
        }));
        assert!(plan.items.iter().any(|item| {
            item.kind == ImportPlanItemKind::ResourcePacks
                && item.exists
                && item.file_count == Some(1)
                && item.total_bytes == Some(4)
        }));
        assert!(plan
            .items
            .iter()
            .any(|item| { item.kind == ImportPlanItemKind::Mods && !item.exists }));
        assert!(!Path::new(&plan.destination_path).exists());
    }

    #[test]
    fn import_plan_uses_nested_minecraft_data_folder_when_present() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("PrismLauncher/instances/WinterPack");
        fs::create_dir_all(&source).expect("create source fixture");
        fs::write(
            source.join("instance.cfg"),
            "name=WinterPack\nnotes=Nested Minecraft data fixture",
        )
        .expect("write metadata marker");
        fs::create_dir_all(source.join(".minecraft/saves/world-one")).expect("saves fixture");
        fs::write(source.join(".minecraft/saves/world-one/level.dat"), "level")
            .expect("save fixture");
        fs::write(source.join(".minecraft/options.txt"), "fov:0.5").expect("options fixture");
        fs::write(source.join("options.txt"), "launcher-root-options")
            .expect("root options should be ignored");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("TheBoysLauncher")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };

        let plan = build_import_plan(
            ImportPlanRequest {
                name: "WinterPack".to_owned(),
                source_path: display_path(&source),
            },
            &directories,
        )
        .expect("import plan should build");

        assert_eq!(plan.source_path, display_path(&source));
        assert!(plan.items.iter().any(|item| {
            item.kind == ImportPlanItemKind::Saves
                && item.exists
                && item.source.ends_with("/.minecraft/saves")
                && item.destination.ends_with("/profiles/winterpack/saves")
                && item.file_count == Some(1)
                && item.total_bytes == Some(5)
        }));
        assert!(plan.items.iter().any(|item| {
            item.kind == ImportPlanItemKind::Options
                && item.exists
                && item.source.ends_with("/.minecraft/options.txt")
                && item.total_bytes == Some(7)
        }));
    }

    #[test]
    fn import_plan_rejects_missing_source_directory() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("TheBoysLauncher")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };

        assert!(build_import_plan(
            ImportPlanRequest {
                name: "Missing".to_owned(),
                source_path: display_path(&root.path().join("missing")),
            },
            &directories,
        )
        .is_err());
    }

    #[test]
    fn import_plan_execution_copies_existing_items_without_mutating_source() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("PrismLauncher/instances/WinterPack");
        let save = source.join("saves/world-one");
        fs::create_dir_all(&save).expect("save fixture");
        fs::write(save.join("level.dat"), "world").expect("world fixture");
        fs::write(source.join("options.txt"), "fov:0.5").expect("options fixture");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("TheBoysLauncher")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let plan = build_import_plan(
            ImportPlanRequest {
                name: "WinterPack".to_owned(),
                source_path: display_path(&source),
            },
            &directories,
        )
        .expect("import plan should build");

        let events = execute_import_plan(&plan).expect("import should execute");

        assert_eq!(events.operation, LauncherOperation::ImportProfile);
        assert_eq!(events.subject_id, "winterpack");
        assert!(Path::new(&plan.destination_path)
            .join("saves/world-one/level.dat")
            .is_file());
        assert!(Path::new(&plan.destination_path)
            .join("options.txt")
            .is_file());
        assert!(source.join("saves/world-one/level.dat").is_file());
        assert_eq!(
            events.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
    }

    #[test]
    fn import_plan_execution_copies_nested_minecraft_data_items() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("PrismLauncher/instances/WinterPack");
        let save = source.join(".minecraft/saves/world-one");
        fs::create_dir_all(&save).expect("save fixture");
        fs::write(save.join("level.dat"), "world").expect("world fixture");
        fs::write(source.join(".minecraft/options.txt"), "fov:0.5").expect("options fixture");
        fs::write(source.join("options.txt"), "root").expect("root fixture");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("TheBoysLauncher")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let plan = build_import_plan(
            ImportPlanRequest {
                name: "WinterPack".to_owned(),
                source_path: display_path(&source),
            },
            &directories,
        )
        .expect("import plan should build");

        execute_import_plan(&plan).expect("import should execute");

        assert!(Path::new(&plan.destination_path)
            .join("saves/world-one/level.dat")
            .is_file());
        assert_eq!(
            fs::read_to_string(Path::new(&plan.destination_path).join("options.txt"))
                .expect("imported options should read"),
            "fov:0.5"
        );
        assert!(source
            .join(".minecraft/saves/world-one/level.dat")
            .is_file());
        assert!(source.join("options.txt").is_file());
    }

    #[test]
    fn import_plan_execution_rejects_out_of_bounds_destination() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("source");
        fs::create_dir_all(&source).expect("source fixture");
        fs::write(source.join("options.txt"), "fov:0.5").expect("options fixture");
        let mut plan = ImportPlan {
            profile_id: "winterpack".to_owned(),
            profile_name: "WinterPack".to_owned(),
            source_path: display_path(&source),
            destination_path: display_path(&root.path().join("target")),
            detected_loader: None,
            detected_game_version: None,
            items: vec![ImportPlanItem {
                kind: ImportPlanItemKind::Options,
                source: display_path(&source.join("options.txt")),
                destination: display_path(&root.path().join("outside/options.txt")),
                exists: true,
                destination_exists: false,
                resolution: None,
                file_count: Some(1),
                total_bytes: Some(7),
            }],
        };

        assert!(execute_import_plan(&plan).is_err());

        plan.items[0].destination = display_path(&root.path().join("target/options.txt"));
        assert!(execute_import_plan(&plan).is_ok());
    }

    #[test]
    fn import_plan_execution_rejects_existing_destinations() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("source");
        let destination = root.path().join("target/profiles/winterpack/options.txt");
        fs::create_dir_all(&source).expect("source fixture");
        fs::create_dir_all(destination.parent().expect("destination parent"))
            .expect("target fixture");
        fs::write(source.join("options.txt"), "new").expect("source options");
        fs::write(&destination, "existing").expect("destination options");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("target")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let plan = build_import_plan(
            ImportPlanRequest {
                name: "WinterPack".to_owned(),
                source_path: display_path(&source),
            },
            &directories,
        )
        .expect("import plan should build");

        assert!(plan
            .items
            .iter()
            .any(|item| { item.kind == ImportPlanItemKind::Options && item.destination_exists }));
        assert!(execute_import_plan(&plan).is_err());
        assert_eq!(
            fs::read_to_string(&destination).expect("destination reads"),
            "existing"
        );
    }

    #[test]
    fn import_plan_execution_can_skip_existing_destinations() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("source");
        let destination = root.path().join("target/profiles/winterpack/options.txt");
        fs::create_dir_all(&source).expect("source fixture");
        fs::create_dir_all(destination.parent().expect("destination parent"))
            .expect("target fixture");
        fs::write(source.join("options.txt"), "new").expect("source options");
        fs::write(&destination, "existing").expect("destination options");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("target")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let mut plan = build_import_plan(
            ImportPlanRequest {
                name: "WinterPack".to_owned(),
                source_path: display_path(&source),
            },
            &directories,
        )
        .expect("import plan should build");
        let item = plan
            .items
            .iter_mut()
            .find(|item| item.kind == ImportPlanItemKind::Options)
            .expect("options item exists");
        item.resolution = Some(ImportConflictResolution::Skip);

        let operation = execute_import_plan(&plan).expect("skip should execute");

        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Skipped existing options."));
        assert_eq!(
            fs::read_to_string(&destination).expect("destination reads"),
            "existing"
        );
    }

    #[test]
    fn import_plan_execution_can_overwrite_existing_destinations() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("source");
        let destination = root.path().join("target/profiles/winterpack/options.txt");
        fs::create_dir_all(&source).expect("source fixture");
        fs::create_dir_all(destination.parent().expect("destination parent"))
            .expect("target fixture");
        fs::write(source.join("options.txt"), "new").expect("source options");
        fs::write(&destination, "existing").expect("destination options");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("target")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let mut plan = build_import_plan(
            ImportPlanRequest {
                name: "WinterPack".to_owned(),
                source_path: display_path(&source),
            },
            &directories,
        )
        .expect("import plan should build");
        let item = plan
            .items
            .iter_mut()
            .find(|item| item.kind == ImportPlanItemKind::Options)
            .expect("options item exists");
        item.resolution = Some(ImportConflictResolution::Overwrite);

        execute_import_plan(&plan).expect("overwrite should execute");

        assert_eq!(
            fs::read_to_string(&destination).expect("destination reads"),
            "new"
        );
    }

    #[test]
    fn import_plan_execution_can_rename_existing_destinations() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let source = root.path().join("source");
        let destination = root.path().join("target/profiles/winterpack/options.txt");
        let renamed_destination = root
            .path()
            .join("target/profiles/winterpack/options-imported.txt");
        fs::create_dir_all(&source).expect("source fixture");
        fs::create_dir_all(destination.parent().expect("destination parent"))
            .expect("target fixture");
        fs::write(source.join("options.txt"), "new").expect("source options");
        fs::write(&destination, "existing").expect("destination options");
        let directories = LauncherDirectories {
            data_dir: display_path(&root.path().join("target")),
            config_dir: display_path(&root.path().join("config")),
            cache_dir: display_path(&root.path().join("cache")),
            log_dir: display_path(&root.path().join("logs")),
        };
        let mut plan = build_import_plan(
            ImportPlanRequest {
                name: "WinterPack".to_owned(),
                source_path: display_path(&source),
            },
            &directories,
        )
        .expect("import plan should build");
        let item = plan
            .items
            .iter_mut()
            .find(|item| item.kind == ImportPlanItemKind::Options)
            .expect("options item exists");
        item.resolution = Some(ImportConflictResolution::Rename);

        let operation = execute_import_plan(&plan).expect("rename should execute");

        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Copied options to renamed destination."));
        assert_eq!(
            fs::read_to_string(&destination).expect("destination reads"),
            "existing"
        );
        assert_eq!(
            fs::read_to_string(&renamed_destination).expect("renamed destination reads"),
            "new"
        );
    }

    #[test]
    fn settings_round_trip_to_json() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let path = root.path().join("settings.json");
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: true,
            java_runtime_override_path: None,
        };

        save_settings_to_path(&path, &settings).expect("settings should save");
        let loaded = load_settings_from_path(&path).expect("settings should load");

        assert_eq!(loaded, settings);
    }

    #[test]
    fn settings_validation_rejects_invalid_memory_ranges() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let path = root.path().join("settings.json");
        let settings = LauncherSettings {
            max_memory_mb: 1024,
            min_memory_mb: 2048,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };

        assert!(save_settings_to_path(&path, &settings).is_err());
    }

    fn minecraft_manifest_fixture() -> MinecraftVersionManifest {
        serde_json::from_str(
            r#"{
              "latest": {
                "release": "1.21.8",
                "snapshot": "25w31a"
              },
              "versions": [
                {
                  "id": "1.21.8",
                  "type": "release",
                  "url": "https://example.invalid/1.21.8.json",
                  "sha1": "version-sha",
                  "time": "2025-07-17T12:00:00+00:00",
                  "releaseTime": "2025-07-17T12:00:00+00:00"
                },
                {
                  "id": "25w31a",
                  "type": "snapshot",
                  "url": "https://example.invalid/25w31a.json",
                  "time": "2025-07-30T12:00:00+00:00",
                  "releaseTime": "2025-07-30T12:00:00+00:00"
                }
              ]
            }"#,
        )
        .expect("fixture should deserialize")
    }

    fn minecraft_details_fixture() -> MinecraftVersionDetails {
        serde_json::from_str(
            r#"{
              "id": "1.21.8",
              "arguments": {
                "game": [
                  "--username",
                  "${auth_player_name}",
                  "--version",
                  "${version_name}",
                  "--gameDir",
                  "${game_directory}",
                  "--assetsDir",
                  "${assets_root}",
                  "--assetIndex",
                  "${assets_index_name}",
                  "--uuid",
                  "${auth_uuid}",
                  "--accessToken",
                  "${auth_access_token}",
                  {
                    "rules": [
                      {
                        "action": "allow",
                        "features": {
                          "has_custom_resolution": true
                        }
                      }
                    ],
                    "value": [
                      "--width",
                      "${resolution_width}",
                      "--height",
                      "${resolution_height}"
                    ]
                  }
                ],
                "jvm": [
                  {
                    "rules": [
                      {
                        "action": "allow",
                        "os": { "name": "windows" }
                      }
                    ],
                    "value": "-Djava.library.path=${natives_directory}"
                  },
                  "-cp",
                  "${classpath}"
                ]
              },
              "assetIndex": {
                "id": "17",
                "sha1": "asset-sha",
                "size": 123,
                "url": "https://example.invalid/assets.json"
              },
              "downloads": {
                "client": {
                  "sha1": "client-sha",
                  "size": 456,
                  "url": "https://example.invalid/client.jar"
                }
              },
              "libraries": [
                {
                  "name": "com.example:core:1.0.0",
                  "downloads": {
                    "artifact": {
                      "path": "com/example/core/1.0.0/core-1.0.0.jar",
                      "sha1": "core-sha",
                      "size": 789,
                      "url": "https://example.invalid/core.jar"
                    }
                  }
                },
                {
                  "name": "com.example:windows-only:1.0.0",
                  "rules": [
                    {
                      "action": "allow",
                      "os": { "name": "windows" }
                    }
                  ],
                  "downloads": {
                    "artifact": {
                      "path": "com/example/windows-only/1.0.0/windows-only-1.0.0.jar",
                      "sha1": "windows-sha",
                      "size": 111,
                      "url": "https://example.invalid/windows.jar"
                    }
                  }
                },
                {
                  "name": "com.example:native:1.0.0",
                  "natives": {
                    "windows": "natives-windows"
                  },
                  "downloads": {
                    "classifiers": {
                      "natives-windows": {
                        "path": "com/example/native/1.0.0/native-1.0.0-natives-windows.jar",
                        "sha1": "native-sha",
                        "size": 222,
                        "url": "https://example.invalid/native-windows.jar"
                      }
                    }
                  }
                },
                {
                  "name": "org.lwjgl:lwjgl-glfw:3.3.1:natives-windows",
                  "rules": [
                    {
                      "action": "allow",
                      "os": { "name": "windows" }
                    }
                  ],
                  "downloads": {
                    "artifact": {
                      "path": "org/lwjgl/lwjgl-glfw/3.3.1/lwjgl-glfw-3.3.1-natives-windows.jar",
                      "sha1": "lwjgl-native-sha",
                      "size": 333,
                      "url": "https://example.invalid/lwjgl-glfw-natives-windows.jar"
                    }
                  }
                }
              ],
              "mainClass": "com.example.minecraft.Main"
            }"#,
        )
        .expect("fixture should deserialize")
    }

    fn minecraft_asset_index_fixture() -> MinecraftAssetIndexObjects {
        serde_json::from_str(
            r#"{
              "objects": {
                "minecraft/sounds/random/pop.ogg": {
                  "hash": "abcdef1234567890",
                  "size": 20
                },
                "minecraft/lang/en_us.json": {
                  "hash": "1234567890abcdef",
                  "size": 10
                }
              }
            }"#,
        )
        .expect("fixture should deserialize")
    }

    fn fabric_loader_metadata_fixture() -> &'static str {
        r#"[
          {
            "loader": {
              "maven": "net.fabricmc:fabric-loader:0.19.3",
              "version": "0.19.3"
            },
            "intermediary": {
              "maven": "net.fabricmc:intermediary:1.21.8",
              "version": "1.21.8"
            },
            "launcherMeta": {
              "libraries": {
                "client": [],
                "common": [
                  {
                    "name": "org.ow2.asm:asm:9.10.1",
                    "url": "https://maven.fabricmc.net/",
                    "sha1": "ada2141c0cc52ee8f5c48cd5fa4ce0e794f22236",
                    "sha256": "ed825d10ab1399c8c0cb669e688cf0c8c82629b4c8399b58352b68e92ca10fcb",
                    "size": 126151
                  }
                ]
              },
              "mainClass": {
                "client": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "server": "net.fabricmc.loader.impl.launch.knot.KnotServer"
              }
            }
          }
        ]"#
    }

    fn generated_forge_version_json_fixture() -> &'static str {
        r#"{
          "id": "1.21.8-forge-52.0.1",
          "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": {
              "jvm": [
              "-Dforge.logging.console.level=info",
              "-DlibraryDirectory=${library_directory}",
              "-DlegacyClassPath=${library_directory}/example/example.jar${classpath_separator}${library_directory}/other/other.jar"
            ],
            "game": [
              "--launchTarget",
              "forgeclient",
              "--fml.mcVersion",
              "${version_name}"
            ]
          },
          "libraries": [
            {
              "name": "net.minecraftforge:forge:1.21.8-52.0.1",
              "downloads": {
                "artifact": {
                  "path": "net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar",
                  "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "size": 1234,
                  "url": "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar"
                }
              }
            },
            {
              "name": "cpw.mods:bootstraplauncher:2.0.0",
              "downloads": {
                "artifact": {
                  "path": "cpw/mods/bootstraplauncher/2.0.0/bootstraplauncher-2.0.0.jar",
                  "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                  "size": 2345,
                  "url": "https://maven.minecraftforge.net/cpw/mods/bootstraplauncher/2.0.0/bootstraplauncher-2.0.0.jar"
                }
              }
            }
          ]
        }"#
    }

    fn generated_forge_install_profile_json_fixture() -> &'static str {
        r#"{
          "versionInfo": {
            "id": "1.21.8-forge-52.0.1",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": {
              "jvm": [
                "-Dforge.logging.console.level=info"
              ],
              "game": [
                "--launchTarget",
                "forgeclient",
                "--fml.mcVersion",
                "${version_name}"
              ]
            },
            "libraries": [
              {
                "name": "net.minecraftforge:forge:1.21.8-52.0.1",
                "downloads": {
                  "artifact": {
                    "path": "net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar",
                    "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "size": 1234,
                    "url": "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar"
                  }
                }
              },
              {
                "name": "cpw.mods:bootstraplauncher:2.0.0",
                "downloads": {
                  "artifact": {
                    "path": "cpw/mods/bootstraplauncher/2.0.0/bootstraplauncher-2.0.0.jar",
                    "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "size": 2345,
                    "url": "https://maven.minecraftforge.net/cpw/mods/bootstraplauncher/2.0.0/bootstraplauncher-2.0.0.jar"
                  }
                }
              }
            ]
          },
          "processors": [
            {
              "jar": "net.minecraftforge:installertools:1.4.0",
              "classpath": ["net.minecraftforge:installertools:1.4.0"],
              "args": ["--task", "extract", "--input", "{MINECRAFT_JAR}"]
            },
            {
              "sides": ["client"],
              "jar": "net.minecraftforge:binarypatcher:1.1.1",
              "classpath": ["net.minecraftforge:binarypatcher:1.1.1"],
              "args": ["--clean", "{MINECRAFT_JAR}", "--output", "{BINPATCHED}"],
              "outputs": {
                "{BINPATCHED}": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
              }
            },
            {
              "sides": ["server"],
              "jar": "net.minecraftforge:server-only:1.0.0",
              "args": ["--server-only"]
            }
          ]
        }"#
    }

    fn generated_neoforge_version_json_fixture() -> &'static str {
        r#"{
          "id": "neoforge-21.1.1",
          "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
          "arguments": {
            "jvm": [
              "-DlibraryDirectory=${library_directory}"
            ],
            "game": [
              "--fml.neoForgeVersion",
              "21.1.1",
              "--launchTarget",
              "forgeclient"
            ]
          },
          "libraries": [
            {
              "name": "cpw.mods:bootstraplauncher:2.0.2",
              "downloads": {
                "artifact": {
                  "path": "cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar",
                  "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                  "size": 2345,
                  "url": "https://maven.neoforged.net/releases/cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar"
                }
              }
            }
          ]
        }"#
    }

    fn generated_neoforge_install_profile_with_top_level_libraries_fixture() -> &'static str {
        r#"{
          "data": {},
          "processors": [],
          "libraries": [
            {
              "name": "net.neoforged:neoforge:21.1.1:universal",
              "downloads": {
                "artifact": {
                  "path": "net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar",
                  "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "size": 2873474,
                  "url": "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar"
                }
              }
            }
          ]
        }"#
    }
}
