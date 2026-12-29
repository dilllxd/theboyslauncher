//! Shared launcher API. Desktop and terminal callers use the re-exports here.
//! Provider modules own their wire formats. Installation plans are separate
//! from game launch arguments, loader processors and process supervision.

mod accounts;
mod atlauncher;
mod auth;
mod curseforge;
mod discovery;
mod downloads;
mod events;
mod ftb;
pub mod imports;
mod java;
mod launch;
mod loaders;
mod migration;
mod minecraft;
mod modrinth;
pub mod multiplayer;
mod operations;
mod packwiz;
mod paths;
mod processes;
mod processors;
mod profiles;
mod runtime;
mod settings;
mod storage;
mod technic;

pub use atlauncher::{
    build_atlauncher_modpack_install_plan_from_config_json, extract_atlauncher_archives,
    fetch_atlauncher_modpack_install_plan, search_atlauncher_modpacks,
    AtlauncherExtractArchivePlan, AtlauncherModpackInstallPlan,
};

pub use curseforge::{
    build_curseforge_modpack_archive_install_plan, extract_curseforge_modpack_archive,
    fetch_curseforge_modpack_download_plan, resolve_curseforge_modpack_mod_download_plan,
    search_curseforge_modpacks, CurseForgeModpackArchiveInstallPlan, CurseForgeModpackDownloadPlan,
};
pub use discovery::{search_all_discover_modpacks, search_discover_modpacks};
pub use ftb::{
    build_ftb_legacy_modpack_archive_install_plan,
    build_ftb_modpack_install_plan_from_version_json, extract_ftb_legacy_modpack_archive,
    fetch_ftb_legacy_modpack_download_plan, fetch_ftb_modpack_install_plan,
    search_ftb_legacy_modpacks, search_ftb_modpacks, search_ftb_private_modpacks,
    FtbLegacyModpackArchiveInstallPlan, FtbLegacyModpackDownloadPlan, FtbModpackInstallPlan,
};
use launch::server_launch_arguments;
pub use launch::{
    build_authenticated_launch_plan, build_offline_launch_plan,
    build_offline_launch_plan_with_server, build_stored_authenticated_launch_plan,
    desktop_launch_plan,
};
pub use loaders::{
    build_modloader_dependency_download_plan, build_modloader_dependency_download_plan_for_profile,
    build_modloader_download_plan, build_modloader_download_plan_for_profile_with_loader_version,
    profile_loader_metadata_path,
};
use migration::default_import_roots;
use migration::find_import_icon_path;
use migration::parse_mod_loader;
use migration::read_mmc_pack;
pub use migration::{
    build_import_plan, execute_import_plan, execute_import_plan_and_persist_profile,
    plan_profile_import, scan_imports, scan_imports_in_roots,
};
use minecraft::looks_like_minecraft_version;
pub use minecraft::{
    build_download_plan, build_vanilla_download_plan, extend_download_plan_with_assets,
    extract_native_libraries_from_download_plan, fetch_minecraft_asset_index,
    fetch_minecraft_version_details, fetch_minecraft_version_manifest, minecraft_version_summaries,
    resolve_minecraft_version, MinecraftArgument, MinecraftArgumentObject, MinecraftArgumentValue,
    MinecraftAssetIndex, MinecraftAssetIndexObjects, MinecraftAssetObject, MinecraftClientDownload,
    MinecraftDownloadArtifact, MinecraftJavaVersion, MinecraftLatestVersions, MinecraftLibrary,
    MinecraftLibraryDownloads, MinecraftRule, MinecraftRuleAction, MinecraftRuleFeatures,
    MinecraftRuleOs, MinecraftVersionArguments, MinecraftVersionDetails, MinecraftVersionDownloads,
    MinecraftVersionManifest, MinecraftVersionManifestEntry,
};
use modrinth::build_modrinth_modpack_file_download_plan;
use modrinth::read_modrinth_modpack_index_from_archive;
pub use modrinth::{
    build_modrinth_modpack_archive_install_plan, extract_modrinth_modpack_archive,
    modpack_archive_contains_modrinth_index, resolve_modrinth_modpack_archive,
    resolve_modrinth_modpack_archive_version, search_modrinth_modpacks,
    ModrinthModpackArchiveInstallPlan,
};
pub use operations::{
    build_install_auxiliary_download_plan, build_install_auxiliary_download_plan_for_pack_profile,
    build_install_auxiliary_download_plan_from_catalog, build_install_operation_plan,
    build_launch_failed_operation_plan, build_launch_operation_plan,
    build_launch_planning_failed_operation_plan, build_repair_auxiliary_download_plan,
    build_repair_operation_plan, fetch_pack_install_profile,
    fetch_pack_install_profile_from_catalog_entry, fetch_pack_install_profile_with_remote_catalog,
    managed_process_lifecycle_event, pack_install_game_version,
    pack_install_game_version_from_catalog, plan_install_pack, plan_install_pack_from_catalog,
    plan_install_pack_from_catalog_with_profiles, plan_install_pack_with_remote_catalog,
    plan_repair_profile, profile_game_version_from_profiles, profile_repair_game_version,
};
pub use packwiz::{
    build_curated_pack_file_download_plan, direct_pack_file_download_plan,
    fetch_install_auxiliary_download_plan_for_catalog_entry_profile,
    fetch_install_auxiliary_download_plan_for_pack_profile,
    fetch_install_auxiliary_download_plan_for_pack_profile_with_remote_catalog,
    fetch_packwiz_client_mods, fetch_packwiz_metafile_download_plan,
    fetch_packwiz_pack_file_download_plan,
    fetch_packwiz_pack_file_download_plan_with_remote_catalog, fetch_packwiz_pack_info,
    fetch_repair_auxiliary_download_plan_for_profile_with_catalog,
    fetch_repair_auxiliary_download_plan_for_profile_with_remote_catalog, resolve_packwiz_install,
    PackwizClientMod, PackwizPackInfo,
};
use paths::launcher_config_dir;
use paths::launcher_data_dir;
pub use paths::prepare_launcher_directories;
use processors::apply_windowless_child_process;
use processors::extract_modloader_installer_metadata;
pub use processors::{
    build_modloader_installer_processor_command_spec,
    build_modloader_installer_processor_command_specs_for_profile,
    build_modloader_installer_processor_plan_for_profile,
    execute_modloader_installer_processor_plans,
    execute_modloader_installer_processor_plans_with_event_callback,
    execute_modloader_installer_processors_for_profile,
    execute_modloader_installer_processors_for_profile_with_event_callback,
    extract_modloader_installer_metadata_for_profile, ModloaderInstallerProcessorPlan,
};
pub use runtime::{
    build_managed_java_runtime_download_plan, execute_managed_java_runtime_install,
    plan_managed_java_runtime_install,
};
use settings::default_settings;
pub use settings::{load_settings, save_settings};
use storage::write_private_file_atomic;
use technic::technic_modloader_from_legacy_modpack_jar;
use technic::technic_modloader_from_version_json;
pub use technic::{
    build_technic_modpack_archive_install_plan, extract_technic_modpack_archive,
    fetch_technic_modpack_download_plan, search_technic_modpacks, TechnicModpackArchiveInstallPlan,
    TechnicModpackDownloadKind, TechnicModpackDownloadPlan,
};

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
    execute_download_plan_with_event_callback, execute_install_downloads, plan_download_artifacts,
    write_download_item_bytes, DownloadOutcome,
};
pub use events::LauncherEventLog;
pub use java::{
    available_profile_java_path, discover_java_runtimes, fetch_recommended_java_runtime_manifest,
    has_compatible_java, inspect_java_runtime, java_runtime_from_version_output,
    java_runtime_request_from_manifest_entry, parse_java_version,
    recommended_java_runtime_manifest, required_java_major_for_minecraft, select_java_runtime,
};
pub use processes::{
    build_process_command_spec, export_process_log, prepare_process_working_dir, spawn_process,
    ProcessRegistry,
};

use downloads::{download_http_client, validate_http_download_url};
pub use profiles::recovery;
pub use profiles::{
    archive_profile, create_profile, create_profile_with_loader_version, delete_profile,
    duplicate_profile, load_profiles, mark_profile_launched, persist_installed_pack_profile,
    update_profile, MAX_MEMORY_MB, MIN_MEMORY_MB,
};
use profiles::{profile_data_dir, validate_profiles};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use shared::{
    bundled_modpack_catalog, bundled_pack_summaries, pack_summary_from_catalog_entry,
    parse_modpack_catalog_json, ActionReceipt, ActionStatus, AppSnapshot, ImportCandidate,
    LauncherAction, LauncherDirectories, LauncherEvent, LauncherEventKind, LauncherSettings,
    ModLoader, ModpackCatalogEntry, PackStatus, PackSummary, ProfileSummary,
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

fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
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

fn display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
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
