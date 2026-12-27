//! Profile catalog persistence, validation and managed pack directories.
use crate::{
    current_unix_seconds, default_settings, demo_profiles, display_path, ensure_safe_path_segment,
    launcher_config_dir, path_starts_with, prepare_launcher_directories, profile_id_from_name,
    server_launch_arguments, storage::write_private_file_atomic,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use shared::{
    ArchiveProfileRequest, CreateProfileRequest, DeleteProfileRequest, DuplicateProfileRequest,
    ImportPlan, LauncherDirectories, ModLoader, ProfileResolution, ProfileSummary,
    UpdateProfileRequest,
};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

pub fn load_profiles() -> Result<Vec<ProfileSummary>> {
    load_profiles_from_path(&profiles_path()?)
}

pub fn create_profile(request: CreateProfileRequest) -> Result<ProfileSummary> {
    create_profile_with_loader_version(request, None)
}

/// Reserve a new folder and save its loader pin before advertising the pack in the library.
pub fn create_profile_with_loader_version(
    request: CreateProfileRequest,
    loader_version: Option<&str>,
) -> Result<ProfileSummary> {
    let catalog = profiles_path()?;
    let directories = prepare_launcher_directories()?;
    let id = profile_id_from_name(&request.name);
    let dir = profile_data_dir(&directories, &id)?;
    if let Some(version) = loader_version {
        ensure_safe_path_segment(version, "loader version")?;
    }
    fs::create_dir_all(profile_data_root(&directories))?;
    // A previous installation may still have worlds here, even without a catalog entry.
    fs::create_dir(&dir).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => {
            anyhow!("A folder for this pack already exists. Choose a different pack name.")
        }
        _ => anyhow!(e).context("Could not create the pack folder"),
    })?;

    let metadata = dir.join("import-metadata.json");
    let mut wrote_pin = false;
    let result = (|| {
        if let Some(version) = loader_version {
            let mut pin = tempfile::NamedTempFile::new_in(&dir)?;
            serde_json::to_writer_pretty(
                &mut pin,
                &serde_json::json!({
                    "loader": request.loader,
                    "gameVersion": request.game_version.trim(),
                    "loaderVersion": version,
                }),
            )?;
            pin.persist_noclobber(&metadata)
                .context("Could not save the loader version")?;
            wrote_pin = true;
        }
        create_profile_at_path(&catalog, request)
    })();
    if result.is_err() {
        if wrote_pin {
            let _ = fs::remove_file(metadata);
        }
        // Never recursively delete a folder that another process could have populated.
        let _ = fs::remove_dir(dir);
    }
    result
}

pub fn update_profile(request: UpdateProfileRequest) -> Result<ProfileSummary> {
    update_profile_at_path(&profiles_path()?, request)
}

pub fn mark_profile_launched(profile_id: &str) -> Result<ProfileSummary> {
    mark_profile_launched_at_path(&profiles_path()?, profile_id, &launch_last_played_marker())
}

fn launch_last_played_marker() -> String {
    format!("unix:{}", current_unix_seconds())
}

pub fn archive_profile(request: ArchiveProfileRequest) -> Result<ProfileSummary> {
    archive_profile_at_path(&profiles_path()?, request)
}

pub fn duplicate_profile(request: DuplicateProfileRequest) -> Result<ProfileSummary> {
    let directories = prepare_launcher_directories()?;
    duplicate_profile_at_path(&profiles_path()?, request, &directories)
}

pub fn delete_profile(request: DeleteProfileRequest) -> Result<ProfileSummary> {
    let directories = prepare_launcher_directories()?;
    delete_profile_at_path(&profiles_path()?, request, &directories)
}

pub fn persist_installed_pack_profile(profile: ProfileSummary) -> Result<ProfileSummary> {
    persist_installed_pack_profile_at_path(&profiles_path()?, profile)
}

pub(super) fn profiles_path() -> Result<PathBuf> {
    let config_dir = launcher_config_dir()?;
    fs::create_dir_all(&config_dir)?;
    Ok(config_dir.join("profiles.json"))
}

fn read_profiles(path: &Path) -> Result<Option<Vec<ProfileSummary>>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let profiles = serde_json::from_slice::<Vec<ProfileSummary>>(&bytes)?;
    validate_profiles(&profiles)?;
    Ok(Some(profiles))
}

// Atomic saves replace the catalog itself. Lock a stable sibling for the full
// read-modify-write cycle, including the first launch when the catalog is absent.
fn lock_catalog(path: &Path) -> Result<fs::File> {
    fs::create_dir_all(path.parent().context("Missing profile catalog directory")?)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock().context("Could not lock the pack library")?;
    Ok(lock)
}

fn begin_profile_edit(path: &Path) -> Result<(fs::File, Vec<ProfileSummary>)> {
    let lock = lock_catalog(path)?;
    let profiles = read_profiles(path)?.unwrap_or_else(demo_profiles);
    Ok((lock, profiles))
}

pub(super) fn load_profiles_from_path(path: &Path) -> Result<Vec<ProfileSummary>> {
    if let Some(profiles) = read_profiles(path)? {
        return Ok(profiles);
    }
    let _lock = lock_catalog(path)?;
    if let Some(profiles) = read_profiles(path)? {
        return Ok(profiles);
    }
    let profiles = demo_profiles();
    save_profiles_to_path(path, &profiles)?;
    Ok(profiles)
}

pub(super) fn save_profiles_to_path(path: &Path, profiles: &[ProfileSummary]) -> Result<()> {
    validate_profiles(profiles)?;
    write_private_file_atomic(path, &serde_json::to_vec_pretty(profiles)?)
}

pub(super) fn create_profile_at_path(
    path: &Path,
    request: CreateProfileRequest,
) -> Result<ProfileSummary> {
    validate_create_profile_request(&request)?;
    let (_lock, mut profiles) = begin_profile_edit(path)?;
    let id = profile_id_from_name(&request.name);
    ensure!(
        !profiles.iter().any(|profile| profile.id == id),
        "profile '{}' already exists",
        request.name
    );

    let profile = ProfileSummary {
        id,
        name: request.name.trim().to_owned(),
        loader: request.loader,
        game_version: request.game_version.trim().to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: request.memory_mb,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    profiles.push(profile.clone());
    profiles.sort_by_cached_key(|profile| profile.name.to_lowercase());
    save_profiles_to_path(path, &profiles)?;
    Ok(profile)
}

fn update_profile_at_path(path: &Path, request: UpdateProfileRequest) -> Result<ProfileSummary> {
    validate_update_profile_request(&request)?;
    let (_lock, mut profiles) = begin_profile_edit(path)?;
    let profile = profiles
        .iter_mut()
        .find(|profile| profile.id == request.id)
        .ok_or_else(|| anyhow!("profile '{}' was not found", request.id))?;

    if let Some(name) = request.name {
        profile.name = name.trim().to_owned();
    }
    if let Some(loader) = request.loader {
        profile.loader = loader;
    }
    if let Some(game_version) = request.game_version {
        profile.game_version = game_version.trim().to_owned();
    }
    if let Some(memory_mb) = request.memory_mb {
        profile.memory_mb = memory_mb;
    }
    if let Some(jvm_args) = request.jvm_args {
        profile.jvm_args = normalize_jvm_args(jvm_args);
    }
    if request.clear_resolution {
        profile.resolution = None;
    } else if let Some(resolution) = request.resolution {
        profile.resolution = Some(resolution);
    }
    if request.clear_default_server {
        profile.default_server = None;
    } else if let Some(default_server) = request.default_server {
        profile.default_server = Some(default_server);
    }
    if request.clear_java_runtime_override {
        profile.java_runtime_override_path = None;
    } else if let Some(java_runtime_override_path) = request.java_runtime_override_path {
        profile.java_runtime_override_path = normalize_optional_string(java_runtime_override_path);
    }

    let updated = profile.clone();
    profiles.sort_by_cached_key(|profile| profile.name.to_lowercase());
    save_profiles_to_path(path, &profiles)?;
    Ok(updated)
}

fn mark_profile_launched_at_path(
    path: &Path,
    profile_id: &str,
    last_played: &str,
) -> Result<ProfileSummary> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    ensure!(!last_played.trim().is_empty(), "last_played is required");
    let (_lock, mut profiles) = begin_profile_edit(path)?;
    let profile = profiles
        .iter_mut()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    profile.last_played = Some(last_played.trim().to_owned());
    let updated = profile.clone();

    save_profiles_to_path(path, &profiles)?;
    Ok(updated)
}

fn archive_profile_at_path(path: &Path, request: ArchiveProfileRequest) -> Result<ProfileSummary> {
    validate_archive_profile_request(&request)?;
    let (_lock, mut profiles) = begin_profile_edit(path)?;
    let index = profiles
        .iter()
        .position(|profile| profile.id == request.id)
        .ok_or_else(|| anyhow!("profile '{}' was not found", request.id))?;
    let archived = profiles.remove(index);

    save_profiles_to_path(path, &profiles)?;
    Ok(archived)
}

fn duplicate_profile_at_path(
    path: &Path,
    request: DuplicateProfileRequest,
    directories: &LauncherDirectories,
) -> Result<ProfileSummary> {
    validate_duplicate_profile_request(&request)?;
    let (_lock, mut profiles) = begin_profile_edit(path)?;
    let source = profiles
        .iter()
        .find(|profile| profile.id == request.id)
        .cloned()
        .ok_or_else(|| anyhow!("profile '{}' was not found", request.id))?;
    let existing_names = profiles
        .iter()
        .map(|profile| profile.name.as_str())
        .collect::<Vec<_>>();
    let requested_name = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let name = unique_profile_name(
        requested_name
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} Copy", source.name)),
        &existing_names,
    );
    let existing_ids = profiles
        .iter()
        .map(|profile| profile.id.as_str())
        .collect::<Vec<_>>();
    let id = unique_profile_id_from_name(&name, &existing_ids);
    let mut duplicate = source.clone();
    duplicate.id = id;
    duplicate.name = name;
    duplicate.installed_pack_version = None;
    duplicate.last_played = None;

    let copied_data_dir = copy_profile_data_dir(directories, &source.id, &duplicate.id)?;
    profiles.push(duplicate.clone());
    profiles.sort_by_cached_key(|profile| profile.name.to_lowercase());
    if let Err(error) = save_profiles_to_path(path, &profiles) {
        if copied_data_dir {
            let _ = remove_profile_data_dir(directories, &duplicate.id);
        }
        return Err(error);
    }
    Ok(duplicate)
}

fn delete_profile_at_path(
    path: &Path,
    request: DeleteProfileRequest,
    directories: &LauncherDirectories,
) -> Result<ProfileSummary> {
    validate_delete_profile_request(&request)?;
    let (_lock, mut profiles) = begin_profile_edit(path)?;
    let index = profiles
        .iter()
        .position(|profile| profile.id == request.id)
        .ok_or_else(|| anyhow!("profile '{}' was not found", request.id))?;
    let deleted = profiles.remove(index);
    remove_profile_data_dir(directories, &deleted.id)?;

    save_profiles_to_path(path, &profiles)?;
    Ok(deleted)
}

fn copy_profile_data_dir(
    directories: &LauncherDirectories,
    source_profile_id: &str,
    destination_profile_id: &str,
) -> Result<bool> {
    let source_dir = profile_data_dir(directories, source_profile_id)?;
    let destination_dir = profile_data_dir(directories, destination_profile_id)?;
    if !source_dir.exists() {
        return Ok(false);
    }
    ensure!(
        source_dir.is_dir(),
        "profile data path is not a directory: {}",
        display_path(&source_dir)
    );
    ensure!(
        !destination_dir.exists(),
        "duplicate profile data directory already exists: {}",
        display_path(&destination_dir)
    );
    let profile_root = profile_data_root(directories);
    fs::create_dir_all(&profile_root)?;
    let canonical_profile_root = profile_root.canonicalize().with_context(|| {
        format!(
            "profile data root is missing: {}",
            display_path(&profile_root)
        )
    })?;
    let canonical_source_dir = source_dir.canonicalize().with_context(|| {
        format!(
            "profile data directory could not be resolved safely: {}",
            display_path(&source_dir)
        )
    })?;
    ensure!(
        canonical_source_dir != canonical_profile_root
            && path_starts_with(&canonical_source_dir, &canonical_profile_root),
        "profile data directory is outside the managed profiles root"
    );
    copy_dir_recursive(&canonical_source_dir, &destination_dir)?;
    Ok(true)
}

fn copy_dir_recursive(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        ensure!(
            !file_type.is_symlink(),
            "profile data copy does not support symbolic links: {}",
            display_path(&entry.path())
        );
        let target = destination.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), target)?;
        } else {
            bail!(
                "profile data copy does not support special file: {}",
                display_path(&entry.path())
            );
        }
    }
    Ok(())
}

fn remove_profile_data_dir(directories: &LauncherDirectories, profile_id: &str) -> Result<bool> {
    let profile_dir = profile_data_dir(directories, profile_id)?;
    if !profile_dir.exists() {
        return Ok(false);
    }
    ensure!(
        profile_dir.is_dir(),
        "profile data path is not a directory: {}",
        display_path(&profile_dir)
    );
    let profile_root = profile_data_root(directories);
    let canonical_profile_root = profile_root.canonicalize().with_context(|| {
        format!(
            "profile data root is missing: {}",
            display_path(&profile_root)
        )
    })?;
    let canonical_profile_dir = profile_dir.canonicalize().with_context(|| {
        format!(
            "profile data directory could not be resolved safely: {}",
            display_path(&profile_dir)
        )
    })?;
    ensure!(
        canonical_profile_dir != canonical_profile_root
            && path_starts_with(&canonical_profile_dir, &canonical_profile_root),
        "profile data directory is outside the managed profiles root"
    );
    fs::remove_dir_all(&canonical_profile_dir)?;
    Ok(true)
}

pub(super) fn profile_data_dir(
    directories: &LauncherDirectories,
    profile_id: &str,
) -> Result<PathBuf> {
    ensure_safe_path_segment(profile_id, "profile id")?;
    let profile_root = profile_data_root(directories);
    let profile_dir = profile_root.join(profile_id);
    ensure!(
        path_starts_with(&profile_dir, &profile_root),
        "profile data directory is outside the managed profiles root"
    );
    Ok(profile_dir)
}

pub(super) fn profile_data_root(directories: &LauncherDirectories) -> PathBuf {
    PathBuf::from(&directories.data_dir).join("profiles")
}

pub(super) fn persist_imported_profile_at_path(
    path: &Path,
    plan: &ImportPlan,
) -> Result<ProfileSummary> {
    ensure!(!plan.profile_id.trim().is_empty(), "profile_id is required");
    ensure!(
        !plan.profile_name.trim().is_empty(),
        "profile name is required"
    );
    let (_lock, mut profiles) = begin_profile_edit(path)?;
    let profile = imported_profile_from_plan(plan);

    if let Some(existing) = profiles
        .iter_mut()
        .find(|existing| existing.id == profile.id)
    {
        existing.name = profile.name.clone();
        existing.loader = profile.loader.clone();
        existing.game_version = profile.game_version.clone();
        existing.installed_pack_version = profile.installed_pack_version.clone();
        existing.memory_mb = profile.memory_mb;
        existing.java_runtime_override_path = profile.java_runtime_override_path.clone();
    } else {
        profiles.push(profile.clone());
    }

    profiles.sort_by_cached_key(|profile| profile.name.to_lowercase());
    save_profiles_to_path(path, &profiles)?;
    Ok(profile)
}

fn persist_installed_pack_profile_at_path(
    path: &Path,
    profile: ProfileSummary,
) -> Result<ProfileSummary> {
    validate_profiles(std::slice::from_ref(&profile))?;
    let (_lock, mut profiles) = begin_profile_edit(path)?;
    let saved_profile;

    if let Some(existing) = profiles
        .iter_mut()
        .find(|existing| existing.id == profile.id)
    {
        existing.name = profile.name.clone();
        existing.loader = profile.loader.clone();
        existing.game_version = profile.game_version.clone();
        existing.installed_pack_version = profile.installed_pack_version.clone();
        existing.memory_mb = profile.memory_mb;
        existing.java_runtime_override_path = existing
            .java_runtime_override_path
            .clone()
            .or_else(|| profile.java_runtime_override_path.clone());
        saved_profile = existing.clone();
    } else {
        profiles.push(profile.clone());
        saved_profile = profile.clone();
    }

    profiles.sort_by_cached_key(|profile| profile.name.to_lowercase());
    save_profiles_to_path(path, &profiles)?;
    Ok(saved_profile)
}

fn imported_profile_from_plan(plan: &ImportPlan) -> ProfileSummary {
    ProfileSummary {
        id: plan.profile_id.trim().to_owned(),
        name: plan.profile_name.trim().to_owned(),
        loader: plan.detected_loader.clone().unwrap_or(ModLoader::Vanilla),
        game_version: plan
            .detected_game_version
            .as_deref()
            .filter(|version| !version.trim().is_empty())
            .unwrap_or("1.21.8")
            .to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: default_settings().max_memory_mb,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }
}

pub const MIN_MEMORY_MB: u32 = 512;
pub const MAX_MEMORY_MB: u32 = 32 * 1024;

fn validate_profile_memory(memory_mb: u32) -> Result<()> {
    ensure!(
        memory_mb >= MIN_MEMORY_MB,
        "profile memory must be at least {MIN_MEMORY_MB} MB"
    );
    ensure!(
        memory_mb <= MAX_MEMORY_MB,
        "profile memory must be {MAX_MEMORY_MB} MB or lower"
    );
    Ok(())
}

pub(super) fn validate_profiles(profiles: &[ProfileSummary]) -> Result<()> {
    let mut ids = BTreeSet::new();
    for profile in profiles {
        ensure!(!profile.id.trim().is_empty(), "profile id is required");
        ensure_safe_path_segment(&profile.id, "profile id")?;
        ensure!(!profile.name.trim().is_empty(), "profile name is required");
        ensure!(
            !profile.game_version.trim().is_empty(),
            "profile game version is required"
        );
        validate_profile_memory(profile.memory_mb)?;
        validate_jvm_args(&profile.jvm_args)?;
        if let Some(resolution) = profile.resolution.as_ref() {
            validate_profile_resolution(resolution)?;
        }
        if let Some(default_server) = profile.default_server.as_ref() {
            server_launch_arguments(default_server)?;
        }
        if let Some(path) = profile.java_runtime_override_path.as_deref() {
            ensure!(
                !path.trim().is_empty(),
                "profile Java runtime override path must not be empty"
            );
        }
        ensure!(
            ids.insert(profile.id.as_str()),
            "duplicate profile id '{}'",
            profile.id
        );
    }
    Ok(())
}

fn validate_create_profile_request(request: &CreateProfileRequest) -> Result<()> {
    ensure!(!request.name.trim().is_empty(), "profile name is required");
    ensure!(
        !request.game_version.trim().is_empty(),
        "profile game version is required"
    );
    validate_profile_memory(request.memory_mb)?;
    Ok(())
}

fn validate_update_profile_request(request: &UpdateProfileRequest) -> Result<()> {
    ensure!(!request.id.trim().is_empty(), "profile id is required");
    ensure!(
        request.name.is_some()
            || request.loader.is_some()
            || request.game_version.is_some()
            || request.memory_mb.is_some()
            || request.jvm_args.is_some()
            || request.resolution.is_some()
            || request.clear_resolution
            || request.default_server.is_some()
            || request.clear_default_server
            || request.java_runtime_override_path.is_some()
            || request.clear_java_runtime_override,
        "profile update must include at least one change"
    );
    if let Some(name) = request.name.as_ref() {
        ensure!(!name.trim().is_empty(), "profile name is required");
    }
    if let Some(game_version) = request.game_version.as_ref() {
        ensure!(
            !game_version.trim().is_empty(),
            "profile game version is required"
        );
    }
    if let Some(memory_mb) = request.memory_mb {
        validate_profile_memory(memory_mb)?;
    }
    if let Some(jvm_args) = request.jvm_args.as_ref() {
        validate_jvm_args(jvm_args)?;
    }
    if let Some(resolution) = request.resolution.as_ref() {
        ensure!(
            !request.clear_resolution,
            "profile resolution cannot be set and cleared in the same update"
        );
        validate_profile_resolution(resolution)?;
    }
    if let Some(default_server) = request.default_server.as_ref() {
        ensure!(
            !request.clear_default_server,
            "profile default server cannot be set and cleared in the same update"
        );
        server_launch_arguments(default_server)?;
    }
    if let Some(path) = request.java_runtime_override_path.as_ref() {
        ensure!(
            !request.clear_java_runtime_override,
            "profile Java runtime override cannot be set and cleared in the same update"
        );
        ensure!(
            !path.trim().is_empty(),
            "profile Java runtime override path must not be empty"
        );
    }
    Ok(())
}

fn validate_archive_profile_request(request: &ArchiveProfileRequest) -> Result<()> {
    ensure!(!request.id.trim().is_empty(), "profile id is required");
    ensure_safe_path_segment(&request.id, "profile id")?;
    Ok(())
}

fn validate_duplicate_profile_request(request: &DuplicateProfileRequest) -> Result<()> {
    ensure!(!request.id.trim().is_empty(), "profile id is required");
    ensure_safe_path_segment(&request.id, "profile id")?;
    if let Some(name) = request.name.as_ref() {
        ensure!(!name.trim().is_empty(), "profile name is required");
    }
    Ok(())
}

fn validate_delete_profile_request(request: &DeleteProfileRequest) -> Result<()> {
    ensure!(!request.id.trim().is_empty(), "profile id is required");
    ensure_safe_path_segment(&request.id, "profile id")?;
    Ok(())
}

fn normalize_jvm_args(args: Vec<String>) -> Vec<String> {
    args.into_iter()
        .map(|argument| argument.trim().to_owned())
        .filter(|argument| !argument.is_empty())
        .collect()
}

fn normalize_optional_string(value: String) -> Option<String> {
    let value = value.trim().to_owned();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn validate_jvm_args(args: &[String]) -> Result<()> {
    ensure!(
        args.len() <= 32,
        "profile JVM args are limited to 32 entries"
    );
    for argument in args {
        let trimmed = argument.trim();
        ensure!(!trimmed.is_empty(), "profile JVM args cannot be blank");
        ensure!(
            !trimmed.contains('\0'),
            "profile JVM args cannot contain null bytes"
        );
        ensure!(
            !trimmed.starts_with("-Xmx") && !trimmed.starts_with("-Xms"),
            "profile JVM args cannot override launcher memory flags"
        );
    }
    Ok(())
}

fn validate_profile_resolution(resolution: &ProfileResolution) -> Result<()> {
    ensure!(
        resolution.width >= 320,
        "profile resolution width must be at least 320"
    );
    ensure!(
        resolution.height >= 240,
        "profile resolution height must be at least 240"
    );
    ensure!(
        resolution.width <= 7680,
        "profile resolution width must be 7680 or lower"
    );
    ensure!(
        resolution.height <= 4320,
        "profile resolution height must be 4320 or lower"
    );
    Ok(())
}

fn unique_profile_name(base_name: String, existing_names: &[&str]) -> String {
    let base_name = base_name.trim();
    let base_name = if base_name.is_empty() {
        "Profile Copy"
    } else {
        base_name
    };
    let existing = existing_names
        .iter()
        .map(|name| name.trim().to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    if !existing.contains(&base_name.to_ascii_lowercase()) {
        return base_name.to_owned();
    }
    for index in 2..10_000 {
        let candidate = format!("{base_name} {index}");
        if !existing.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    format!("{base_name} {}", current_unix_seconds())
}

fn unique_profile_id_from_name(name: &str, existing_ids: &[&str]) -> String {
    let base_id = profile_id_from_name(name);
    let existing = existing_ids.iter().copied().collect::<BTreeSet<_>>();
    if !existing.contains(base_id.as_str()) {
        return base_id;
    }
    for index in 2..10_000 {
        let candidate = format!("{base_id}-{index}");
        if !existing.contains(candidate.as_str()) {
            return candidate;
        }
    }
    format!("{base_id}-{}", current_unix_seconds())
}
