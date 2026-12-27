use crate::discovery::{
    provider_slug_from_search_query, provider_slug_to_search_name, url_path_segment_encode,
};
use crate::downloads::validate_http_download_url;
use crate::minecraft::looks_like_minecraft_version;
use crate::profiles::{profile_data_dir, validate_profiles};
use crate::settings::default_settings;
use crate::{
    display_path, ensure_safe_path_segment, ensure_safe_relative_path, metadata_http_client,
    operation_event, profile_id_from_name, THEBOYS_USER_AGENT,
};
use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use shared::{
    DiscoverModpackSearchResult, DownloadItem, DownloadKind, DownloadPlan,
    InstallDiscoveredModpackRequest, LauncherDirectories, LauncherEventKind, LauncherOperation,
    ModLoader, OperationPlan, ProfileSummary,
};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const CURSEFORGE_API_BASE_URL: &str = "https://api.curseforge.com/v1";
const CURSEFORGE_API_KEY_ENV: &str = "THEBOYS_CURSEFORGE_API_KEY";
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
const CURSEFORGE_MANIFEST_FILE: &str = "manifest.json";
const CURSEFORGE_PROFILE_METADATA_DIR: &str = ".theboys/curseforge";
const CURSEFORGE_PROFILE_MANIFEST_PATH: &str = ".theboys/curseforge/manifest.json";

#[derive(Clone, Debug)]
pub struct CurseForgeModpackArchiveInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub overrides_dir: String,
    pub mod_download_plan: DownloadPlan,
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
pub(super) struct CurseForgeManifestFile {
    #[serde(alias = "projectID")]
    pub(super) project_id: u64,
    #[serde(alias = "fileID")]
    pub(super) file_id: u64,
    #[serde(default, alias = "fileName")]
    pub(super) file_name: Option<String>,
    #[serde(default)]
    pub(super) download_url: Option<String>,
    #[serde(default = "default_true")]
    pub(super) required: bool,
}

pub(super) fn default_true() -> bool {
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
            destination.starts_with(profile_root),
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

pub(super) fn curseforge_manifest_download_item_from_resolved_file(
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
        destination.starts_with(profile_root),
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

pub(super) fn filename_from_download_url(url: &str) -> Result<String> {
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
            destination.starts_with(profile_root),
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

pub(super) fn local_curseforge_loader_version_for_profile(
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

pub(super) fn curseforge_exact_project_file_download_plan(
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

pub(super) fn curseforge_slug_file_download_plan(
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

pub(super) fn curseforge_slug_latest_download_plan(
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

pub(super) fn curseforge_keyless_search_results(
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

pub(super) fn curseforge_search_results_from_json(
    json_text: &str,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let response = serde_json::from_str::<CurseForgeSearchResponse>(json_text)?;
    Ok(response
        .data
        .into_iter()
        .map(curseforge_mod_response_to_discover_result)
        .collect())
}

pub(super) fn curseforge_exact_project_id_query(query: &str) -> Result<Option<u64>> {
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

pub(super) fn curseforge_search_result_from_project_json(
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

pub(super) fn curseforge_project_id_from_search_json(json_text: &str, slug: &str) -> Result<u64> {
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

pub(super) fn curseforge_file_from_file_json(json_text: &str) -> Result<CurseForgeFileResponse> {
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

pub(super) fn curseforge_download_plan_from_file(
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

pub(super) fn curseforge_download_url(
    project_id: u64,
    file_id: u64,
    filename: &str,
) -> Result<String> {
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
pub(super) struct CurseForgeFileResponse {
    pub(super) id: u64,
    #[serde(default)]
    pub(super) display_name: Option<String>,
    #[serde(default)]
    pub(super) file_name: Option<String>,
    #[serde(default)]
    pub(super) file_length: Option<u64>,
    #[serde(default)]
    pub(super) download_url: Option<String>,
    #[serde(default)]
    pub(super) game_versions: Vec<String>,
    #[serde(default)]
    pub(super) hashes: Vec<CurseForgeFileHashResponse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(super) struct CurseForgeFileHashResponse {
    pub(super) value: String,
    #[serde(default)]
    pub(super) algo: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CurseForgeLatestFileIndex {
    #[serde(default)]
    game_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CurseForgeKeylessDiscoverPack {
    pub(super) slug: &'static str,
    pub(super) title: &'static str,
    pub(super) description: &'static str,
    pub(super) author: &'static str,
    pub(super) game_versions: &'static [&'static str],
    pub(super) loaders: &'static [&'static str],
}
