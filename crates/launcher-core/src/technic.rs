use crate::curseforge::filename_from_download_url;
use crate::downloads::validate_http_download_url;
use crate::ftb::forge_loader_version_from_maven_coordinate;
use crate::minecraft::looks_like_minecraft_version;
use crate::profiles::{profile_data_dir, validate_profiles};
use crate::settings::default_settings;
use crate::{
    display_path, ensure_safe_path_segment, ensure_safe_relative_path, metadata_http_client,
    operation_event, profile_id_from_name, THEBOYS_USER_AGENT,
};
use anyhow::{anyhow, ensure, Result};
use serde_json::Value;
use shared::{
    DiscoverModpackSearchResult, DownloadItem, DownloadKind, DownloadPlan,
    InstallDiscoveredModpackRequest, LauncherDirectories, LauncherEventKind, LauncherOperation,
    ModLoader, OperationPlan, ProfileSummary,
};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const TECHNIC_API_BASE_URL: &str = "https://api.technicpack.net";
const TECHNIC_API_BUILD: &str = "multimc";
const TECHNIC_EXACT_METADATA_CONCURRENCY: usize = 4;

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
        profile_root.starts_with(&directories.data_dir),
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

pub(super) fn technic_search_results_from_json(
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
pub(super) struct TechnicModpackMetadata {
    pub(super) slug: String,
    pub(super) name: String,
    pub(super) minecraft_version: String,
    pub(super) pack_version: Option<String>,
    pub(super) archive_url: Option<String>,
    pub(super) solder_url: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct TechnicSolderDownloadPlan {
    pub(super) name: String,
    pub(super) minecraft_version: String,
    pub(super) pack_version: String,
    pub(super) download_plan: DownloadPlan,
    pub(super) module_archive_paths: Vec<PathBuf>,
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

pub(super) fn technic_solder_download_plan_from_build_json(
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

pub(super) fn technic_modloader_from_version_json(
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

pub(super) fn technic_modloader_from_legacy_modpack_jar<R: Read + std::io::Seek>(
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

pub(super) fn extract_technic_zip_root_to_profile(
    archive_path: &Path,
    profile_root: &Path,
) -> Result<()> {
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
            destination.starts_with(profile_root),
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
