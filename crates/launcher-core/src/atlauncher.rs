use crate::curseforge::default_true;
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
use serde::Deserialize;
use shared::{
    DiscoverModpackSearchResult, DownloadItem, DownloadKind, DownloadPlan,
    InstallDiscoveredModpackRequest, LauncherDirectories, LauncherEventKind, LauncherOperation,
    ModLoader, OperationPlan, ProfileSummary,
};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const ATLAUNCHER_PUBLIC_PACKS_URL: &str = "https://api.atlauncher.com/v1/packs/full/public";
const ATLAUNCHER_DOWNLOAD_BASE_URL: &str = "https://download.nodecdn.net/containers/atl";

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

pub(super) fn atlauncher_search_results_from_json(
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

pub(super) fn latest_atlauncher_version_id_from_packs_json(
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

pub(super) fn atlauncher_install_plan_from_config_json(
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
            destination.starts_with(profile_root),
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
        profile_root.starts_with(&directories.data_dir),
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
        destination_root.starts_with(profile_root),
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
            destination.starts_with(&destination_root),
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
