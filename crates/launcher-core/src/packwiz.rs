use crate::curseforge::curseforge_download_url;
use crate::downloads::{validate_download_bytes, validate_http_download_url};
use crate::modrinth::fetch_modrinth_packwiz_metafile_download_item;
use crate::operations::{
    append_modloader_items_for_pack_info, build_repair_auxiliary_download_plan_for_profile,
};
use crate::{
    display_path, ensure_safe_relative_path, fetch_modpack_catalog_with_fallback,
    metadata_http_client, modpack_catalog_entry, pack_profile_from_catalog_entry_and_pack_info,
    profile_id_from_name, trimmed_optional,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use shared::{
    DownloadItem, DownloadKind, DownloadPlan, LauncherDirectories, ModLoader, ModpackCatalogEntry,
    ProfileSummary,
};
use std::path::{Path, PathBuf};

pub fn build_curated_pack_file_download_plan(
    pack_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let entry = modpack_catalog_entry(pack_id)?;
    build_curated_pack_file_download_plan_from_entry(&entry, directories)
}

pub(super) fn build_curated_pack_file_download_plan_from_entry(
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

pub(super) fn repair_catalog_entry_for_profile<'a>(
    profile: &ProfileSummary,
    catalog: &'a [ModpackCatalogEntry],
) -> Option<&'a ModpackCatalogEntry> {
    profile.installed_pack_version.as_ref()?;
    catalog.iter().find(|pack| pack.id == profile.id)
}

pub(super) fn build_packwiz_pack_file_download_plan_from_index(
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
pub(super) fn packwiz_metafile_download_item(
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

pub(super) fn packwiz_metafile_local_resolution(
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

pub(super) fn packwiz_metafile_resolved_id(metafile_item: &DownloadItem) -> String {
    format!(
        "{}-resolved",
        metafile_item.id.trim_end_matches("-metafile")
    )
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

pub(super) fn packwiz_metafile_destination(
    metafile_item: &DownloadItem,
    filename: &str,
) -> Result<String> {
    let destination = PathBuf::from(&metafile_item.destination);
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow!("packwiz metafile destination must have a parent directory"))?;
    let resolved = parent.join(filename);
    ensure!(
        resolved.starts_with(parent),
        "packwiz metafile filename escapes the metafile directory"
    );
    Ok(display_path(&resolved))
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
pub(super) struct PackwizMetafileToml {
    #[serde(default)]
    pub(super) name: Option<String>,
    pub(super) filename: String,
    #[serde(default)]
    pub(super) side: Option<String>,
    #[serde(default)]
    download: Option<PackwizMetafileDownloadToml>,
    #[serde(default)]
    pub(super) update: Option<PackwizMetafileUpdateToml>,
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
pub(super) struct PackwizMetafileUpdateToml {
    #[serde(default)]
    curseforge: Option<PackwizMetafileCurseForgeUpdateToml>,
    #[serde(default)]
    pub(super) modrinth: Option<PackwizMetafileModrinthUpdateToml>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
struct PackwizMetafileCurseForgeUpdateToml {
    project_id: u64,
    file_id: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(super) struct PackwizMetafileModrinthUpdateToml {
    #[serde(default)]
    pub(super) mod_id: Option<String>,
    pub(super) version: String,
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
pub(super) struct PackwizIndexInfo {
    pub(super) hash_format: String,
    pub(super) files: Vec<PackwizIndexEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PackwizIndexEntry {
    pub(super) file: String,
    pub(super) hash: String,
    pub(super) alias: Option<String>,
    pub(super) metafile: bool,
    pub(super) preserve: bool,
}

pub(super) fn parse_packwiz_pack_toml(toml_text: &str) -> Result<PackwizPackInfo> {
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

pub(super) fn parse_packwiz_index_toml(toml_text: &str) -> Result<PackwizIndexInfo> {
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

pub(super) fn parse_packwiz_metafile_toml(toml_text: &str) -> Result<PackwizMetafileToml> {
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

pub(super) fn ensure_modrinth_identifier(value: &str, label: &str) -> Result<()> {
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

pub(super) async fn fetch_packwiz_index(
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CuratedPackFile {
    pub(super) id: String,
    pub(super) url: String,
    pub(super) sha1: Option<String>,
    pub(super) sha256: Option<String>,
    pub(super) sha512: Option<String>,
    pub(super) md5: Option<String>,
    pub(super) murmur2: Option<String>,
    pub(super) size: Option<u64>,
    pub(super) target_path: String,
    pub(super) preserve: bool,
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

pub(super) fn pack_file_download_item(
    profile_root: &Path,
    file: CuratedPackFile,
) -> Result<DownloadItem> {
    ensure!(!file.id.trim().is_empty(), "pack file id is required");
    validate_http_download_url(&file.url)?;
    ensure_safe_relative_path(&file.target_path, "pack file target path")?;
    let destination = profile_root.join(&file.target_path);
    ensure!(
        destination.starts_with(profile_root),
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
