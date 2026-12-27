use crate::discovery::discover_result_matches_query;
use crate::downloads::validate_http_download_url;
use crate::minecraft::looks_like_minecraft_version;
use crate::profiles::{profile_data_dir, validate_profiles};
use crate::settings::default_settings;
use crate::{
    display_path, ensure_safe_path_segment, ensure_safe_relative_path, metadata_http_client,
    operation_event, profile_id_from_name, THEBOYS_USER_AGENT,
};
use anyhow::{anyhow, ensure, Result};

use quick_xml::events::Event as XmlEvent;
use quick_xml::Reader as XmlReader;
use serde::Deserialize;
use serde_json::Value;

use shared::DiscoverModpackSearchResult;
use shared::DownloadItem;
use shared::DownloadKind;
use shared::DownloadPlan;
use shared::InstallDiscoveredModpackRequest;
use shared::LauncherDirectories;
use shared::LauncherEventKind;
use shared::LauncherOperation;
use shared::ModLoader;
use shared::OperationPlan;
use shared::ProfileSummary;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use uuid::Uuid;

const FTB_LEGACY_CDN_BASE_URL: &str = "https://dist.creeper.host/FTB2";
const FTB_PUBLIC_PACK_IDS_URL: &str = "https://api.modpacks.ch/public/modpack/all";
const FTB_PUBLIC_PACK_API_URL: &str = "https://api.modpacks.ch/public/modpack";
const FTB_PUBLIC_PACK_SEARCH_API_URL: &str = "https://api.modpacks.ch/public/modpack/search";
const FTB_PACK_DETAIL_CONCURRENCY: usize = 6;

#[derive(Clone, Debug)]
pub struct FtbModpackInstallPlan {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub file_download_plan: DownloadPlan,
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

pub(super) fn ftb_modpack_ids_from_index_json(json_text: &str) -> Result<Vec<u64>> {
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
        profile_root.starts_with(&directories.data_dir),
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

pub(super) fn ftb_search_result_from_pack_json(
    json_text: &str,
) -> Result<DiscoverModpackSearchResult> {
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

pub(super) fn latest_ftb_version_id_from_pack_json(json_text: &str) -> Result<String> {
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

pub(super) fn ftb_legacy_search_results_from_xml(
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FtbLegacyModpackMetadata {
    pub(super) name: String,
    pub(super) feed_kind: String,
    pub(super) directory: String,
    pub(super) file_name: String,
    pub(super) minecraft_version: String,
    pub(super) pack_version: String,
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

pub(super) fn ftb_legacy_metadata_from_xml(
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

pub(super) fn forge_loader_version_from_maven_coordinate(coordinate: &str) -> Option<String> {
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
            destination.starts_with(profile_root),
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

pub(super) fn ftb_install_plan_from_version_json(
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
            destination.starts_with(profile_root),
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
