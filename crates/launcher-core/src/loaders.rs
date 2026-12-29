use crate::curseforge::local_curseforge_loader_version_for_profile;
use crate::downloads::validate_http_download_url;
use crate::minecraft::{
    library_allowed_on_current_os, looks_like_minecraft_version, MinecraftArgument,
    MinecraftArgumentValue,
};
use crate::processors::{
    modloader_processor_maven_argument_references, GeneratedModloaderVersionJson,
    ModloaderInstallerProcessor,
};
use crate::profiles::load_profiles;
use crate::{
    ensure_safe_path_segment, ensure_safe_relative_path, imports, profile_id_from_name,
    trimmed_optional,
};
use anyhow::{anyhow, ensure, Result};
use serde::Deserialize;
use shared::{
    DownloadItem, DownloadKind, DownloadPlan, LauncherDirectories, ModLoader, ProfileSummary,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ModloaderLaunchMetadata {
    pub(super) main_class: String,
    pub(super) classpath_entries: Vec<String>,
    pub(super) jvm_arguments: Vec<MinecraftArgument>,
    pub(super) game_arguments: Vec<MinecraftArgument>,
}

pub fn profile_loader_metadata_path(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<Option<PathBuf>> {
    modloader_metadata_loader_id(&profile.loader)
        .map(|id| modloader_metadata_path(id, &profile.game_version, &profile.id, directories))
        .transpose()
}

pub(super) fn load_cached_modloader_launch_metadata(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<Option<ModloaderLaunchMetadata>> {
    let Some(path) = profile_loader_metadata_path(profile, directories)? else {
        return Ok(None);
    };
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

pub(super) fn modloader_metadata_loader_id(loader: &ModLoader) -> Option<&'static str> {
    match loader {
        ModLoader::Fabric => Some("fabric-loader"),
        ModLoader::Quilt => Some("quilt-loader"),
        ModLoader::Forge => Some("forge"),
        ModLoader::Neoforge => Some("neoforge"),
        _ => None,
    }
}

// Loader versions are pinned per pack. Never use the old shared metadata.json
// here, even during migration: it may belong to a different pack.
pub(super) fn modloader_metadata_path(
    loader_id: &str,
    game_version: &str,
    profile_id: &str,
    directories: &LauncherDirectories,
) -> Result<PathBuf> {
    ensure_safe_path_segment(loader_id, "modloader id")?;
    ensure_safe_path_segment(game_version, "modloader Minecraft version")?;
    ensure_safe_path_segment(profile_id, "modloader profile id")?;
    Ok(PathBuf::from(&directories.cache_dir)
        .join("modloaders")
        .join(loader_id)
        .join(game_version)
        .join("profiles")
        .join(profile_id)
        .join("metadata.json"))
}

pub(super) fn parse_modloader_launch_metadata(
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

pub(super) fn parse_generated_modloader_launch_metadata(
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
    for lib in &version.legacy_libraries {
        classpath_entries.push(maven_coordinate_cache_path(cache_dir, &lib.name)?);
    }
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
    // Vanilla already supplies standard game arguments. Older Forge adds
    // the LaunchWrapper tweaker through the legacy argument string.
    if main_class == "net.minecraft.launchwrapper.Launch" && arguments.game.is_empty() {
        if let Some(raw) = version.minecraft_arguments {
            let words = shell_words::split(&raw)?;
            for pair in words.windows(2).filter(|p| p[0] == "--tweakClass") {
                arguments
                    .game
                    .extend(pair.iter().cloned().map(MinecraftArgument::String));
            }
        }
    }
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

pub(super) fn build_modloader_dependency_download_plan_from_metadata(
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
    for lib in &version.legacy_libraries {
        let base = match lib.url.as_deref() {
            None | Some("https://libraries.minecraft.net/") => "https://libraries.minecraft.net/",
            Some(
                "https://maven.minecraftforge.net/" | "http://files.minecraftforge.net/maven/",
            ) => "https://maven.minecraftforge.net/",
            _ => return Err(anyhow!("Unsupported legacy Forge library source")),
        };
        push_maven_download_item(
            &mut items,
            &lib.name,
            base,
            lib.sha1(),
            None,
            None,
            &directories.cache_dir,
        )?;
    }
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
        if artifact.url.is_empty() && library.name.starts_with("net.minecraftforge:forge:") {
            let path = Path::new(&directories.cache_dir)
                .join("libraries")
                .join(&artifact.path);
            ensure!(path.is_file(), "Bundled Forge library is missing");
            continue;
        }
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

pub(super) fn maven_coordinate_cache_path(cache_dir: &str, coordinate: &str) -> Result<String> {
    let artifact_path = maven_coordinate_artifact_path(coordinate)?;
    Ok(format!("{cache_dir}/libraries/{artifact_path}"))
}

pub(super) fn maven_coordinate_artifact_path(coordinate: &str) -> Result<String> {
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
    let path = modloader_metadata_path(loader_id, &profile.game_version, &profile.id, directories)?;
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

pub(super) fn build_modloader_download_plan_for_profile(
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

pub(super) fn build_modloader_download_plan_for_profile_and_version(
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
        destination: crate::display_path(&modloader_metadata_path(
            loader_id,
            &profile.game_version,
            &profile.id,
            directories,
        )?),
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
            match (profile.game_version.as_str(), loader_version) {
                ("1.8.9", "11.15.1.2318") => "1.8.9-11.15.1.2318-1.8.9".into(),
                _ => format!("{}-{loader_version}", profile.game_version),
            }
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

pub(super) fn modloader_slug(loader: &ModLoader) -> &'static str {
    match loader {
        ModLoader::Vanilla => "vanilla",
        ModLoader::Fabric => "fabric",
        ModLoader::Quilt => "quilt",
        ModLoader::Forge => "forge",
        ModLoader::Neoforge => "neoforge",
    }
}
