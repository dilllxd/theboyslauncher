use crate::downloads::validate_http_download_url;
use crate::minecraft::looks_like_minecraft_version;
use crate::packwiz::{
    ensure_modrinth_identifier, packwiz_metafile_destination, packwiz_metafile_resolved_id,
    PackwizMetafileToml,
};
use crate::profiles::{profile_data_dir, validate_profiles};
use crate::settings::default_settings;
use crate::{
    display_path, ensure_safe_path_segment, ensure_safe_relative_path, metadata_http_client,
    operation_event, profile_id_from_name, THEBOYS_USER_AGENT,
};
use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use shared::{
    DiscoverModpackSearchResult, DownloadItem, DownloadKind, DownloadPlan, LauncherDirectories,
    LauncherEventKind, LauncherOperation, ModLoader, ModrinthModpackArchiveResolution,
    ModrinthModpackSearchResult, OperationPlan, ProfileSummary,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use uuid::Uuid;

const MODRINTH_SEARCH_URL: &str = "https://api.modrinth.com/v2/search";
const MODRINTH_PROJECT_API_URL: &str = "https://api.modrinth.com/v2/project";
const MODRINTH_INDEX_FILE: &str = "modrinth.index.json";
const MODRINTH_PROFILE_METADATA_DIR: &str = ".theboys/modrinth";
const MODRINTH_PROFILE_INDEX_PATH: &str = ".theboys/modrinth/modrinth.index.json";

#[derive(Clone, Debug)]
pub struct ModrinthModpackArchiveInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub file_download_plan: DownloadPlan,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModrinthModpackIndex {
    pub(super) format_version: u32,
    pub(super) game: String,
    pub(super) name: String,
    pub(super) version_id: String,
    #[serde(default)]
    pub(super) summary: Option<String>,
    #[serde(default)]
    files: Vec<ModrinthIndexFile>,
    pub(super) dependencies: BTreeMap<String, String>,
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

pub(super) fn read_modrinth_modpack_index_from_archive(
    archive_path: &Path,
) -> Result<ModrinthModpackIndex> {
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

pub(super) fn modrinth_minecraft_version(index: &ModrinthModpackIndex) -> Result<String> {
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

pub(super) fn build_modrinth_modpack_file_download_plan(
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
            destination.starts_with(profile_root),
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
            destination.starts_with(profile_root),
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

pub(super) fn modrinth_search_results_from_json(
    json_text: &str,
) -> Result<Vec<ModrinthModpackSearchResult>> {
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

pub(super) fn modrinth_results_into_discover_results(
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

pub(super) fn modrinth_archive_resolution_from_versions_json(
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

pub(super) fn modrinth_archive_resolution_from_version_json(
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

pub(super) async fn fetch_modrinth_packwiz_metafile_download_item(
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

pub(super) fn modrinth_version_download_item_from_json(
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

pub(super) fn modrinth_version_api_url(version_id: &str) -> Result<String> {
    let version_id = version_id.trim();
    ensure_modrinth_identifier(version_id, "Modrinth version id")?;
    Ok(format!("https://api.modrinth.com/v2/version/{version_id}"))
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
