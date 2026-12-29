use crate::downloads::{minecraft_json, validate_http_download_url};
use crate::launch::{
    cached_minecraft_version_details_path, minecraft_version_needs_modern_jna_override,
};
use crate::runtime::ensure_safe_archive_path;
use crate::{
    display_path, ensure_safe_path_segment, ensure_safe_relative_path, COMPAT_JNA_COORDINATE,
    COMPAT_JNA_PATH, COMPAT_JNA_SHA1, COMPAT_JNA_SIZE, COMPAT_JNA_URL, VERSION_MANIFEST_URL,
};
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use shared::{
    DownloadItem, DownloadKind, DownloadPlan, LauncherDirectories, MinecraftVersionSummary,
    MinecraftVersionType,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub async fn fetch_minecraft_version_manifest() -> Result<MinecraftVersionManifest> {
    minecraft_json(VERSION_MANIFEST_URL, "Minecraft version list", None).await
}

pub async fn fetch_minecraft_version_details(url: &str) -> Result<MinecraftVersionDetails> {
    minecraft_json(url, "Minecraft version details", None).await
}

pub async fn fetch_minecraft_asset_index(url: &str) -> Result<MinecraftAssetIndexObjects> {
    minecraft_json(url, "Minecraft asset index", None).await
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

pub(super) fn prepend_version_json_download_item(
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
            destination.starts_with(&natives_root),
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
    let log = Some(Path::new(&directories.log_dir));
    let manifest = minecraft_json(VERSION_MANIFEST_URL, "Minecraft version list", log).await?;
    let version = resolve_minecraft_version(&manifest, version_id)?;
    let details = minecraft_json(&version.url, "Minecraft version details", log).await?;
    let mut plan = build_download_plan(&details, directories)?;
    prepend_version_json_download_item(&mut plan, &version, directories)?;
    let asset_index =
        minecraft_json(&details.asset_index.url, "Minecraft asset index", log).await?;
    extend_download_plan_with_assets(&mut plan, &asset_index, directories)?;
    Ok(plan)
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

pub(super) fn library_allowed_on_current_os(library: &MinecraftLibrary) -> bool {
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

pub(super) fn native_library_coordinate_classifier_for_current_os(
    library: &MinecraftLibrary,
) -> Option<&str> {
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

pub(super) fn minecraft_os_name() -> &'static str {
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

pub(super) fn looks_like_minecraft_version(version: &str) -> bool {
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
