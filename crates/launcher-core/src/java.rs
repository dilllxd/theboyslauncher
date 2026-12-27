use crate::{
    apply_windowless_child_process, display_path, download_http_client,
    prepare_launcher_directories, profile_id_from_name, validate_http_download_url,
    MinecraftVersionDetails,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::Value;
use shared::{
    JavaRuntimeDownloadRequest, JavaRuntimeManifestEntry, JavaRuntimeSource, JavaRuntimeSummary,
    LauncherSettings, ProfileSummary,
};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const JAVA_RUNTIME_MANIFEST_URL_ENV: &str = "THEBOYS_JAVA_RUNTIME_MANIFEST_URL";

pub fn discover_java_runtimes() -> Vec<JavaRuntimeSummary> {
    discover_until(None)
}

/// Check the same candidates as launch, stopping at the first exact major.
pub fn has_compatible_java(required: u32) -> bool {
    select_java_runtime(&discover_until(Some(required)), required).is_some()
}

fn discover_until(required: Option<u32>) -> Vec<JavaRuntimeSummary> {
    #[cfg(test)]
    if let Some(runtimes) = java_runtime_discovery_override() {
        return runtimes;
    }

    probe_candidates(java_candidate_paths(), required)
}

fn probe_candidates(
    candidates: Vec<(PathBuf, JavaRuntimeSource)>,
    required: Option<u32>,
) -> Vec<JavaRuntimeSummary> {
    let mut runtimes = BTreeMap::new();
    for (path, source) in candidates {
        // JAVA_HOME, PATH and system aliases often point at the same JVM.
        let Ok(key) = path.canonicalize() else {
            continue;
        };
        if runtimes.contains_key(&key) || !key.is_file() {
            continue;
        }
        if let Ok(runtime) = inspect_java_runtime(&path, source) {
            let exact = required == Some(runtime.major_version);
            runtimes.insert(key, runtime);
            if exact {
                break;
            }
        }
    }
    runtimes.into_values().collect()
}

#[cfg(test)]
pub(super) static JAVA_RUNTIME_DISCOVERY_OVERRIDE: std::sync::Mutex<
    Option<Vec<JavaRuntimeSummary>>,
> = std::sync::Mutex::new(None);

#[cfg(test)]
fn java_runtime_discovery_override() -> Option<Vec<JavaRuntimeSummary>> {
    JAVA_RUNTIME_DISCOVERY_OVERRIDE
        .lock()
        .expect("Java runtime override lock should be available")
        .clone()
}

pub async fn fetch_recommended_java_runtime_manifest() -> Result<Vec<JavaRuntimeManifestEntry>> {
    let Some(url) = env::var(JAVA_RUNTIME_MANIFEST_URL_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return Ok(recommended_java_runtime_manifest());
    };

    validate_http_download_url(&url)?;
    let response = download_http_client().get(&url).send().await?;
    let status = response.status();
    if !status.is_success() {
        return Ok(recommended_java_runtime_manifest());
    }
    let body = response.text().await?;
    parse_recommended_java_runtime_manifest_json(&body)
        .or_else(|_| Ok(recommended_java_runtime_manifest()))
}

pub fn recommended_java_runtime_manifest() -> Vec<JavaRuntimeManifestEntry> {
    let mut entries = Vec::new();
    for (platform, target, extension) in [
        ("windows-x64", "windows/x64/jdk", "zip"),
        ("linux-x64", "linux/x64/jre", "tar.gz"),
        ("macos-arm64", "mac/aarch64/jre", "tar.gz"),
    ] {
        for (major, label, notes) in [
            (
                25,
                "Temurin 25",
                "Recommended for current Minecraft versions that require Java 25.",
            ),
            (
                21,
                "Temurin 21 LTS",
                "Recommended for Minecraft 1.20.5 and newer.",
            ),
            (
                17,
                "Temurin 17 LTS",
                "Recommended for Minecraft 1.18 through 1.20.4.",
            ),
            (
                8,
                "Temurin 8 LTS",
                "Recommended for legacy Minecraft beta and alpha versions.",
            ),
        ] {
            // Adoptium has no native Java 8 JRE for Apple silicon.
            if major == 8 && platform == "macos-arm64" {
                continue;
            }
            let runtime_id = format!("temurin-{major}-{platform}");
            let url = format!(
                "https://api.adoptium.net/v3/binary/latest/{major}/ga/{target}/hotspot/normal/eclipse"
            );
            entries.push(JavaRuntimeManifestEntry {
                archive_file_name: Some(format!("{runtime_id}.{extension}")),
                runtime_id,
                label: label.into(),
                vendor: "Eclipse Adoptium".into(),
                major_version: major,
                platform: platform.into(),
                url,
                sha1: None,
                size: None,
                notes: notes.into(),
            });
        }
    }
    entries
}

fn parse_recommended_java_runtime_manifest_json(
    body: &str,
) -> Result<Vec<JavaRuntimeManifestEntry>> {
    let value = serde_json::from_str::<Value>(body)?;
    let entries_value = match value {
        Value::Array(entries) => Value::Array(entries),
        Value::Object(mut object) => object
            .remove("runtimes")
            .ok_or_else(|| anyhow!("Java runtime manifest is missing runtimes"))?,
        _ => bail!("Java runtime manifest must be an array or object"),
    };
    let entries = serde_json::from_value::<Vec<JavaRuntimeManifestEntry>>(entries_value)?;
    normalize_java_runtime_manifest_entries(entries)
}

fn normalize_java_runtime_manifest_entries(
    entries: Vec<JavaRuntimeManifestEntry>,
) -> Result<Vec<JavaRuntimeManifestEntry>> {
    ensure!(
        !entries.is_empty(),
        "Java runtime manifest must contain at least one runtime"
    );
    let mut normalized = Vec::with_capacity(entries.len());
    let mut seen_ids = BTreeMap::new();

    for entry in entries {
        let runtime_id = profile_id_from_name(&entry.runtime_id);
        ensure!(!runtime_id.is_empty(), "Java runtime id is required");
        ensure!(
            seen_ids.insert(runtime_id.clone(), ()).is_none(),
            "duplicate Java runtime id: {runtime_id}"
        );
        let label = entry.label.trim().to_owned();
        let vendor = entry.vendor.trim().to_owned();
        let platform = entry.platform.trim().to_owned();
        let url = entry.url.trim().to_owned();
        let archive_file_name = entry
            .archive_file_name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);
        let notes = entry.notes.trim().to_owned();

        ensure!(!label.is_empty(), "Java runtime label is required");
        ensure!(!vendor.is_empty(), "Java runtime vendor is required");
        ensure!(
            entry.major_version > 0,
            "Java runtime major version is required"
        );
        ensure!(!platform.is_empty(), "Java runtime platform is required");
        validate_http_download_url(&url)?;
        if let Some(archive_file_name) = archive_file_name.as_deref() {
            ensure!(
                Path::new(archive_file_name)
                    .file_name()
                    .and_then(|name| name.to_str())
                    == Some(archive_file_name),
                "Java runtime archive file name must not contain path separators"
            );
        }

        normalized.push(JavaRuntimeManifestEntry {
            runtime_id,
            label,
            vendor,
            major_version: entry.major_version,
            platform,
            url,
            sha1: entry
                .sha1
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
            size: entry.size,
            archive_file_name,
            notes,
        });
    }

    Ok(normalized)
}

pub fn java_runtime_request_from_manifest_entry(
    entry: &JavaRuntimeManifestEntry,
) -> JavaRuntimeDownloadRequest {
    JavaRuntimeDownloadRequest {
        runtime_id: entry.runtime_id.clone(),
        url: entry.url.clone(),
        sha1: entry.sha1.clone(),
        size: entry.size,
        archive_file_name: entry.archive_file_name.clone(),
    }
}

pub fn inspect_java_runtime(path: &Path, source: JavaRuntimeSource) -> Result<JavaRuntimeSummary> {
    let mut command = Command::new(path);
    apply_windowless_child_process(&mut command);
    // An interrupted extraction can leave release metadata next to a broken JVM.
    // Only use that metadata after the executable has successfully started.
    let output = command.arg("-version").output()?;
    ensure!(
        output.status.success(),
        "Java version check failed at {}",
        display_path(path)
    );
    let version_text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    java_runtime_from_version_output(path, source.clone(), &version_text).or_else(|error| {
        match source {
            JavaRuntimeSource::Bundled => java_runtime_from_release_file(path),
            _ => Err(error),
        }
    })
}

pub fn java_runtime_from_version_output(
    path: &Path,
    source: JavaRuntimeSource,
    version_output: &str,
) -> Result<JavaRuntimeSummary> {
    let (version, major_version) = parse_java_version(version_output)
        .ok_or_else(|| anyhow!("could not parse Java version output"))?;
    let path = display_path(path);

    Ok(JavaRuntimeSummary {
        id: format!("java-{major_version}-{}", profile_id_from_name(&path)),
        path,
        version,
        major_version,
        source,
    })
}

pub fn parse_java_version(version_output: &str) -> Option<(String, u32)> {
    let quoted = version_output
        .split('"')
        .nth(1)
        .map(str::to_owned)
        .or_else(|| {
            version_output
                .split_whitespace()
                .find(|part| part.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
                .map(str::to_owned)
        })?;
    let major = java_major_from_version(&quoted)?;
    Some((quoted, major))
}

fn java_runtime_from_release_file(path: &Path) -> Result<JavaRuntimeSummary> {
    let runtime_root = managed_runtime_root_for_java_path(path)
        .ok_or_else(|| anyhow!("managed Java runtime path is not under a runtime root"))?;
    let release_path = runtime_root.join("release");
    let release = fs::read_to_string(&release_path).map_err(|error| {
        anyhow!(
            "failed to read managed Java runtime release file {}: {error}",
            display_path(&release_path)
        )
    })?;
    let version = parse_java_release_version(&release)
        .ok_or_else(|| anyhow!("managed Java runtime release file is missing JAVA_VERSION"))?;
    let major_version = java_major_from_version(&version)
        .ok_or_else(|| anyhow!("managed Java runtime release file has invalid JAVA_VERSION"))?;
    let path = display_path(path);

    Ok(JavaRuntimeSummary {
        id: format!("java-{major_version}-{}", profile_id_from_name(&path)),
        path,
        version,
        major_version,
        source: JavaRuntimeSource::Bundled,
    })
}

fn managed_runtime_root_for_java_path(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    if parent.file_name().and_then(|name| name.to_str()) == Some("bin") {
        parent.parent().map(Path::to_path_buf)
    } else {
        Some(parent.to_path_buf())
    }
}

fn parse_java_release_version(release: &str) -> Option<String> {
    release.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if key.trim() != "JAVA_VERSION" {
            return None;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'').trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

pub fn select_java_runtime(
    runtimes: &[JavaRuntimeSummary],
    minimum_major_version: u32,
) -> Option<JavaRuntimeSummary> {
    let mut candidates = runtimes
        .iter()
        .filter(|runtime| java_runtime_compatible(runtime.major_version, minimum_major_version))
        .cloned()
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| {
        left.major_version
            .cmp(&right.major_version)
            .then_with(|| left.path.cmp(&right.path))
    });
    candidates.into_iter().next()
}

fn java_runtime_compatible(runtime_major_version: u32, required_major_version: u32) -> bool {
    if required_major_version <= 8 {
        return runtime_major_version == 8;
    }
    runtime_major_version >= required_major_version
}

fn java_requirement_label(required_major_version: u32) -> String {
    if required_major_version <= 8 {
        "Java 8".to_owned()
    } else {
        format!("Java {required_major_version} or newer")
    }
}

pub(super) fn select_java_executable_for_launch(required_major_version: u32) -> Result<String> {
    select_java_executable_from_runtimes(
        &discover_until(Some(required_major_version)),
        required_major_version,
    )
}

pub(super) fn select_java_executable_for_profile_launch(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    required_major_version: u32,
) -> Result<String> {
    if let Some(path) = profile
        .java_runtime_override_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        return validate_java_runtime_override(path, required_major_version, "profile");
    }
    if let Some(path) = settings
        .java_runtime_override_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        return validate_java_runtime_override(path, required_major_version, "global");
    }
    select_java_executable_for_launch(required_major_version)
}

fn validate_java_runtime_override(
    path: &str,
    required_major_version: u32,
    scope: &str,
) -> Result<String> {
    let runtime = inspect_java_runtime(Path::new(path), JavaRuntimeSource::Path).with_context(|| {
        format!(
            "configured {scope} Java override could not be inspected at {path}. Choose a valid java executable or use Automatic."
        )
    })?;
    ensure!(
        java_runtime_compatible(runtime.major_version, required_major_version),
        "Minecraft requires {}, but the configured {} Java override is Java {} at {}. Choose Automatic or a compatible Java executable.",
        java_requirement_label(required_major_version),
        scope,
        runtime.major_version,
        runtime.path
    );
    Ok(runtime.path)
}

fn select_java_executable_from_runtimes(
    runtimes: &[JavaRuntimeSummary],
    required_major_version: u32,
) -> Result<String> {
    if let Some(runtime) = select_java_runtime(runtimes, required_major_version) {
        return Ok(runtime.path);
    }

    let discovered = runtimes
        .iter()
        .map(|runtime| format!("Java {} at {}", runtime.major_version, runtime.path))
        .collect::<Vec<_>>();
    let discovered_message = if discovered.is_empty() {
        "no Java runtimes were discovered".to_owned()
    } else {
        format!("discovered {}", discovered.join(", "))
    };
    bail!(
        "Minecraft requires {}, but {}. Install a managed Java runtime from Settings before launching.",
        java_requirement_label(required_major_version),
        discovered_message
    )
}

pub fn required_java_major_for_minecraft(game_version: &str) -> u32 {
    if game_version
        .split_once('w')
        .and_then(|(year, _week)| year.parse::<u32>().ok())
        .is_some_and(|year| year >= 26)
    {
        return 25;
    }

    let base = game_version.split('-').next().unwrap_or(game_version);
    let parts = base.split('.').collect::<Vec<_>>();
    let major = parts.first().and_then(|value| value.parse::<u32>().ok());
    let minor = parts.get(1).and_then(|value| value.parse::<u32>().ok());
    let patch = parts
        .get(2)
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);

    match (major, minor, patch) {
        (Some(26..), _, _) => 25,
        (Some(1), Some(21..), _) => 21,
        (Some(1), Some(20), patch) if patch >= 5 => 21,
        (Some(1), Some(18..), _) => 17,
        (Some(1), Some(17), _) => 16,
        _ => 8,
    }
}

pub(super) fn required_java_major_for_profile_version(
    game_version: &str,
    details: Option<&MinecraftVersionDetails>,
) -> u32 {
    details
        .and_then(|details| details.java_version.as_ref())
        .map(|java| java.major_version)
        .unwrap_or_else(|| required_java_major_for_minecraft(game_version))
}

fn java_candidate_paths() -> Vec<(PathBuf, JavaRuntimeSource)> {
    let mut candidates = Vec::new();

    candidates.extend(managed_java_candidate_paths());

    if let Some(java_home) = env::var_os("JAVA_HOME") {
        candidates.push((
            PathBuf::from(java_home)
                .join("bin")
                .join(java_executable_name()),
            JavaRuntimeSource::JavaHome,
        ));
    }

    if let Some(path_var) = env::var_os("PATH") {
        for path in env::split_paths(&path_var) {
            candidates.push((path.join(java_executable_name()), JavaRuntimeSource::Path));
        }
    }

    // A system may have multiple JDKs with only one exported on PATH.
    #[cfg(target_os = "linux")]
    candidates.extend(system_java_paths(Path::new("/usr/lib/jvm"), "bin/java"));
    #[cfg(target_os = "macos")]
    candidates.extend(system_java_paths(
        Path::new("/Library/Java/JavaVirtualMachines"),
        "Contents/Home/bin/java",
    ));
    #[cfg(windows)]
    if let Some(dir) = env::var_os("ProgramFiles") {
        for vendor in ["Java", "Eclipse Adoptium", "Microsoft"] {
            candidates.extend(system_java_paths(
                &Path::new(&dir).join(vendor),
                "bin/java.exe",
            ));
        }
    }
    candidates
}

#[cfg(any(test, target_os = "linux", target_os = "macos", windows))]
fn system_java_paths(root: &Path, executable: &str) -> Vec<(PathBuf, JavaRuntimeSource)> {
    let mut paths = Vec::new();
    if let Ok(dirs) = fs::read_dir(root) {
        for dir in dirs.flatten() {
            let path = dir.path().join(executable);
            if path.is_file() {
                paths.push((path, JavaRuntimeSource::Path));
            }
        }
    }
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    paths
}

fn managed_java_candidate_paths() -> Vec<(PathBuf, JavaRuntimeSource)> {
    prepare_launcher_directories()
        .map(|directories| {
            managed_java_candidate_paths_from_root(
                Path::new(&directories.data_dir).join("runtimes"),
            )
        })
        .unwrap_or_default()
}

fn managed_java_candidate_paths_from_root(root: PathBuf) -> Vec<(PathBuf, JavaRuntimeSource)> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        candidates.push((
            path.join("bin").join(java_executable_name()),
            JavaRuntimeSource::Bundled,
        ));
        candidates.push((
            path.join(java_executable_name()),
            JavaRuntimeSource::Bundled,
        ));
        if let Ok(children) = fs::read_dir(&path) {
            for child in children.flatten() {
                let child_path = child.path();
                if !child_path.is_dir() {
                    continue;
                }
                if child_path.join("Contents/Home").is_dir() {
                    candidates.push((
                        child_path
                            .join("Contents/Home/bin")
                            .join(java_executable_name()),
                        JavaRuntimeSource::Bundled,
                    ));
                }
                candidates.push((
                    child_path.join("bin").join(java_executable_name()),
                    JavaRuntimeSource::Bundled,
                ));
            }
        }
    }
    candidates
}

fn java_executable_name() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

fn java_major_from_version(version: &str) -> Option<u32> {
    let mut parts = version.split('.');
    let first = parts.next()?.parse::<u32>().ok()?;
    if first == 1 {
        parts.next()?.parse::<u32>().ok()
    } else {
        Some(first)
    }
}

#[cfg(test)]
mod tests;
