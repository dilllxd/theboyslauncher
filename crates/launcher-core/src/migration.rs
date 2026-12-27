use crate::minecraft::looks_like_minecraft_version;
use crate::paths::prepare_launcher_directories;
use crate::profiles::{persist_imported_profile_at_path, profiles_path};
use crate::{display_path, imports, operation_event, profile_id_from_name};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::Value;
use shared::{
    ImportCandidate, ImportConflictResolution, ImportKind, ImportPlan, ImportPlanItem,
    ImportPlanItemKind, ImportPlanRequest, LauncherDirectories, LauncherEventKind,
    LauncherOperation, ModLoader, OperationPlan,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use uuid::Uuid;

const IMPORTABLE_PROFILE_PATHS: &[(ImportPlanItemKind, &str)] = &[
    (ImportPlanItemKind::Saves, "saves"),
    (ImportPlanItemKind::Options, "options.txt"),
    (ImportPlanItemKind::ResourcePacks, "resourcepacks"),
    (ImportPlanItemKind::ShaderPacks, "shaderpacks"),
    (ImportPlanItemKind::Screenshots, "screenshots"),
    (ImportPlanItemKind::Config, "config"),
    (ImportPlanItemKind::Mods, "mods"),
];

pub fn scan_imports() -> Result<Vec<ImportCandidate>> {
    scan_imports_in_roots(default_import_roots())
}

pub fn scan_imports_in_roots(
    roots: impl IntoIterator<Item = PathBuf>,
) -> Result<Vec<ImportCandidate>> {
    let mut candidates = BTreeMap::new();

    for root in roots {
        scan_prism_like_instances(
            &root.join("PrismLauncher").join("instances"),
            ImportKind::Prism,
            "Prism Launcher",
            &mut candidates,
        )?;
        scan_prism_like_instances(
            &root.join("MultiMC").join("instances"),
            ImportKind::Multimc,
            "MultiMC",
            &mut candidates,
        )?;
        scan_prism_like_instances(
            &root.join("GDLauncher_next").join("instances"),
            ImportKind::Gdlauncher,
            "GDLauncher",
            &mut candidates,
        )?;
        scan_prism_like_instances(
            &root.join("ATLauncher").join("instances"),
            ImportKind::Atlauncher,
            "ATLauncher",
            &mut candidates,
        )?;
        scan_prism_like_instances(
            &root.join(".ftba").join("instances"),
            ImportKind::FtbApp,
            "FTB App",
            &mut candidates,
        )?;
        scan_official_minecraft(&root.join(".minecraft"), &mut candidates)?;
    }

    Ok(candidates.into_values().collect())
}

pub fn plan_profile_import(request: ImportPlanRequest) -> Result<ImportPlan> {
    let directories = prepare_launcher_directories()?;
    build_import_plan(request, &directories)
}

pub fn build_import_plan(
    request: ImportPlanRequest,
    directories: &LauncherDirectories,
) -> Result<ImportPlan> {
    let source_path = PathBuf::from(request.source_path.trim());
    ensure!(!request.name.trim().is_empty(), "import name is required");
    ensure!(
        !request.source_path.trim().is_empty(),
        "import source path is required"
    );
    ensure!(
        source_path.is_dir(),
        "import source path must be a directory"
    );

    let profile_id = profile_id_from_name(&request.name);
    let destination_path = PathBuf::from(&directories.data_dir)
        .join("profiles")
        .join(&profile_id);
    let mut items = Vec::new();

    let source_data_path = import_data_root(&source_path);
    for (kind, relative_path) in IMPORTABLE_PROFILE_PATHS {
        let source = source_data_path.join(relative_path);
        let destination = destination_path.join(relative_path);
        let (mut file_count, mut total_bytes) = (0, 0);
        collect_import_path_metadata(&source, &mut file_count, &mut total_bytes, &mut None);
        items.push(ImportPlanItem {
            kind: kind.clone(),
            source: display_path(&source),
            destination: display_path(&destination),
            exists: source.exists(),
            destination_exists: destination.exists(),
            resolution: None,
            file_count: Some(file_count),
            total_bytes: Some(total_bytes),
        });
    }

    Ok(ImportPlan {
        profile_id,
        profile_name: request.name,
        source_path: display_path(&source_path),
        destination_path: display_path(&destination_path),
        detected_loader: detect_import_loader(&source_path),
        detected_game_version: detect_import_game_version(&source_path),
        items,
    })
}

pub fn execute_import_plan(plan: &ImportPlan) -> Result<OperationPlan> {
    ensure!(!plan.profile_id.trim().is_empty(), "profile_id is required");
    ensure!(
        !plan.destination_path.trim().is_empty(),
        "import destination path is required"
    );
    let source_root = PathBuf::from(&plan.source_path);
    let destination_root = PathBuf::from(&plan.destination_path);
    ensure!(
        source_root.is_dir(),
        "import source path must be a directory"
    );

    let source_data = import_data_root(&source_root);
    ensure!(
        fs::symlink_metadata(&source_data)?.is_dir()
            && !fs::symlink_metadata(&destination_root).is_ok_and(|m| m.is_symlink()),
        "Linked instance folders are not supported."
    );
    let from = source_root.canonicalize()?;
    let to = imports::absolute_resolved(&destination_root)?;
    ensure!(
        !to.starts_with(&from) && !from.starts_with(&to),
        "Choose a separate folder for the imported pack."
    );

    let operation_id = Uuid::new_v4();
    let mut events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("Import queued for {}", plan.profile_name),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            "Validated import plan boundaries.",
            Some(20),
        ),
    ];

    let copyable_items = plan
        .items
        .iter()
        .filter(|item| item.exists)
        .collect::<Vec<_>>();
    let total = copyable_items.len().max(1);
    for (index, item) in copyable_items.iter().enumerate() {
        let source = PathBuf::from(&item.source);
        let mut destination = PathBuf::from(&item.destination);
        ensure!(
            IMPORTABLE_PROFILE_PATHS
                .iter()
                .any(|(kind, name)| kind == &item.kind
                    && source == source_data.join(name)
                    && destination == destination_root.join(name)),
            "The import source has changed. Preview the pack again."
        );
        let destination_conflicts = item.destination_exists || destination.try_exists()?;
        let resolution = item.resolution.as_ref().filter(|_| destination_conflicts);
        let skipped = matches!(resolution, Some(ImportConflictResolution::Skip));
        match resolution {
            Some(ImportConflictResolution::Skip) => {}
            Some(ImportConflictResolution::Overwrite) => {
                replace_import_item(&source, &destination)?
            }
            Some(ImportConflictResolution::Rename) => {
                destination = next_available_import_destination(&destination)?;
                copy_path_recursively(&source, &destination)?;
            }
            _ if destination_conflicts => bail!(
                "import item destination already exists: {}",
                item.destination
            ),
            _ => copy_path_recursively(&source, &destination)?,
        }
        let progress = 25 + (((index + 1) * 60) / total) as u8;
        let message = if skipped {
            format!("Skipped existing {}.", import_plan_item_label(&item.kind))
        } else if matches!(resolution, Some(ImportConflictResolution::Rename)) {
            format!(
                "Copied {} to renamed destination.",
                import_plan_item_label(&item.kind)
            )
        } else {
            format!("Copied {}.", import_plan_item_label(&item.kind))
        };
        events.push(operation_event(
            operation_id,
            LauncherEventKind::Downloading,
            message,
            Some(progress.min(85)),
        ));
    }

    events.push(operation_event(
        operation_id,
        LauncherEventKind::Verifying,
        "Verified imported profile files are staged in the new launcher directory.",
        Some(90),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        "Import completed without modifying the source profile.",
        Some(100),
    ));

    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::ImportProfile,
        subject_id: plan.profile_id.clone(),
        events,
    })
}

pub fn execute_import_plan_and_persist_profile(plan: &ImportPlan) -> Result<OperationPlan> {
    let operation = execute_import_plan(plan)?;
    persist_imported_profile_at_path(&profiles_path()?, plan)?;
    Ok(operation)
}

pub(super) fn default_import_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        roots.push(PathBuf::from(home));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(appdata));
    }
    if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local_appdata));
    }

    roots
}

fn scan_prism_like_instances(
    instances_dir: &Path,
    kind: ImportKind,
    source: &str,
    candidates: &mut BTreeMap<String, ImportCandidate>,
) -> Result<()> {
    if !instances_dir.is_dir() {
        return Ok(());
    }

    for entry in fs::read_dir(instances_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };

        if has_import_marker(&path) {
            let id = import_id(&kind, &path);
            let detected_loader = detect_import_loader(&path);
            let detected_game_version = detect_import_game_version(&path);
            let metadata = inspect_import_candidate_metadata(&path);
            let identity = detect_import_identity(&path);
            candidates.insert(
                id.clone(),
                ImportCandidate {
                    id,
                    source: source.to_owned(),
                    name: name.to_owned(),
                    path: display_path(&path),
                    kind: kind.clone(),
                    detected_loader,
                    detected_game_version,
                    detected_name: identity.name,
                    detected_summary: identity.summary,
                    detected_icon_path: identity.icon_path,
                    importable_file_count: metadata.file_count,
                    importable_total_bytes: metadata.total_bytes,
                    last_modified_unix_seconds: metadata.last_modified_unix_seconds,
                },
            );
        }
    }

    Ok(())
}

fn has_import_marker(path: &Path) -> bool {
    [
        "instance.cfg",
        "mmc-pack.json",
        "manifest.json",
        "minecraftinstance.json",
        "instance.json",
    ]
    .iter()
    .any(|marker| path.join(marker).is_file())
}

fn import_data_root(source_path: &Path) -> PathBuf {
    let minecraft_dir = source_path.join(".minecraft");
    if minecraft_dir.is_dir() && importable_profile_path_exists(&minecraft_dir) {
        return minecraft_dir;
    }
    source_path.to_path_buf()
}

fn importable_profile_path_exists(source_path: &Path) -> bool {
    IMPORTABLE_PROFILE_PATHS
        .iter()
        .any(|(_, relative_path)| source_path.join(relative_path).exists())
}

fn scan_official_minecraft(
    minecraft_dir: &Path,
    candidates: &mut BTreeMap<String, ImportCandidate>,
) -> Result<()> {
    if !minecraft_dir.join("launcher_profiles.json").is_file() {
        return Ok(());
    }

    let id = import_id(&ImportKind::Minecraft, minecraft_dir);
    let metadata = inspect_import_candidate_metadata(minecraft_dir);
    let identity = detect_official_minecraft_identity(minecraft_dir);
    candidates.insert(
        id.clone(),
        ImportCandidate {
            id,
            source: "Minecraft Launcher".to_owned(),
            name: "Official Minecraft".to_owned(),
            path: display_path(minecraft_dir),
            kind: ImportKind::Minecraft,
            detected_loader: Some(ModLoader::Vanilla),
            detected_game_version: identity.game_version,
            detected_name: identity.name,
            detected_summary: identity.summary,
            detected_icon_path: find_import_icon_path(minecraft_dir),
            importable_file_count: metadata.file_count,
            importable_total_bytes: metadata.total_bytes,
            last_modified_unix_seconds: metadata.last_modified_unix_seconds,
        },
    );
    Ok(())
}

fn import_id(kind: &ImportKind, path: &Path) -> String {
    let kind = match kind {
        ImportKind::Prism => "prism",
        ImportKind::Multimc => "multimc",
        ImportKind::Minecraft => "minecraft",
        ImportKind::Gdlauncher => "gdlauncher",
        ImportKind::Atlauncher => "atlauncher",
        ImportKind::FtbApp => "ftb-app",
    };
    let path = display_path(path).to_ascii_lowercase();
    let slug = path
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    format!("{kind}-{slug}")
}

fn detect_import_loader(source_path: &Path) -> Option<ModLoader> {
    if let Some(loader) = detect_import_loader_from_mmc_pack(source_path) {
        return Some(loader);
    }
    detect_import_loader_from_json_metadata(source_path)
}

fn detect_import_loader_from_mmc_pack(source_path: &Path) -> Option<ModLoader> {
    let pack = read_mmc_pack(source_path)?;
    let components = pack.get("components")?.as_array()?;
    let mut loader = ModLoader::Vanilla;

    for component in components {
        let uid = component
            .get("uid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        loader = match uid {
            "net.fabricmc.fabric-loader" => ModLoader::Fabric,
            "org.quiltmc.quilt-loader" => ModLoader::Quilt,
            "net.minecraftforge" => ModLoader::Forge,
            "net.neoforged" => ModLoader::Neoforge,
            _ => loader,
        };
    }

    Some(loader)
}

fn detect_import_game_version(source_path: &Path) -> Option<String> {
    detect_import_game_version_from_mmc_pack(source_path)
        .or_else(|| detect_import_game_version_from_json_metadata(source_path))
}

fn detect_import_game_version_from_mmc_pack(source_path: &Path) -> Option<String> {
    let pack = read_mmc_pack(source_path)?;
    let components = pack.get("components")?.as_array()?;

    components.iter().find_map(|component| {
        let uid = component.get("uid").and_then(Value::as_str)?;
        if uid == "net.minecraft" {
            component
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            None
        }
    })
}

fn detect_import_loader_from_json_metadata(source_path: &Path) -> Option<ModLoader> {
    for metadata in read_import_json_metadata(source_path) {
        for key in [
            "loader",
            "modLoader",
            "modloader",
            "loaderType",
            "modLoaderType",
        ] {
            if let Some(loader) = metadata.get(key).and_then(Value::as_str) {
                if let Some(loader) = parse_mod_loader(loader) {
                    return Some(loader);
                }
            }
        }
        if let Some(loader) = detect_import_loader_from_nested_minecraft_metadata(&metadata) {
            return Some(loader);
        }
    }
    None
}

fn detect_import_game_version_from_json_metadata(source_path: &Path) -> Option<String> {
    for metadata in read_import_json_metadata(source_path) {
        for key in ["gameVersion", "minecraftVersion", "mcVersion", "version"] {
            if let Some(version) = metadata.get(key).and_then(Value::as_str) {
                if looks_like_minecraft_version(version) {
                    return Some(version.to_owned());
                }
            }
        }
        if let Some(version) = metadata
            .get("minecraft")
            .and_then(|minecraft| minecraft.get("version"))
            .and_then(Value::as_str)
            .filter(|version| looks_like_minecraft_version(version))
        {
            return Some(version.to_owned());
        }
    }
    None
}

fn detect_import_loader_from_nested_minecraft_metadata(metadata: &Value) -> Option<ModLoader> {
    let mod_loaders = metadata
        .get("minecraft")
        .and_then(|minecraft| minecraft.get("modLoaders"))
        .and_then(Value::as_array)?;

    mod_loaders
        .iter()
        .filter(|loader| {
            loader
                .get("primary")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .chain(mod_loaders.iter())
        .find_map(|loader| {
            loader
                .get("id")
                .and_then(Value::as_str)
                .and_then(parse_mod_loader)
        })
}

pub(super) fn parse_mod_loader(loader: &str) -> Option<ModLoader> {
    let loader = loader.trim().to_ascii_lowercase();
    match loader.as_str() {
        "vanilla" | "minecraft" => Some(ModLoader::Vanilla),
        "fabric" | "fabric-loader" => Some(ModLoader::Fabric),
        "quilt" | "quilt-loader" => Some(ModLoader::Quilt),
        "forge" | "minecraftforge" => Some(ModLoader::Forge),
        "neoforge" | "neo_forge" | "neo-forge" => Some(ModLoader::Neoforge),
        _ if loader.starts_with("fabric-") => Some(ModLoader::Fabric),
        _ if loader.starts_with("quilt-") => Some(ModLoader::Quilt),
        _ if loader.starts_with("neoforge-") || loader.starts_with("neo-forge-") => {
            Some(ModLoader::Neoforge)
        }
        _ if loader.starts_with("forge-") => Some(ModLoader::Forge),
        _ => None,
    }
}

fn read_import_json_metadata(source_path: &Path) -> Vec<Value> {
    ["manifest.json", "minecraftinstance.json", "instance.json"]
        .into_iter()
        .filter_map(|relative_path| {
            serde_json::from_slice(&fs::read(source_path.join(relative_path)).ok()?).ok()
        })
        .collect()
}

pub(super) fn read_mmc_pack(source_path: &Path) -> Option<Value> {
    let path = source_path.join("mmc-pack.json");
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

struct OfficialMinecraftIdentity {
    name: Option<String>,
    game_version: Option<String>,
    summary: Option<String>,
}

fn detect_official_minecraft_identity(minecraft_dir: &Path) -> OfficialMinecraftIdentity {
    let mut identity = OfficialMinecraftIdentity {
        name: None,
        game_version: None,
        summary: None,
    };
    let path = minecraft_dir.join("launcher_profiles.json");
    let Ok(value) = serde_json::from_slice::<Value>(&fs::read(path).unwrap_or_default()) else {
        return identity;
    };
    let Some(profiles) = value.get("profiles").and_then(Value::as_object) else {
        return identity;
    };

    let selected_profile_id = value.get("selectedProfile").and_then(Value::as_str);
    let selected_profile = selected_profile_id
        .and_then(|id| profiles.get(id))
        .or_else(|| profiles.values().next());

    if let Some(profile) = selected_profile {
        identity.name = profile
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        identity.game_version = profile
            .get("lastVersionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|version| looks_like_minecraft_version(version))
            .map(str::to_owned);
    }

    let profile_count = profiles.len();
    if profile_count > 0 {
        identity.summary = Some(if profile_count == 1 {
            "1 launcher profile detected".to_owned()
        } else {
            format!("{profile_count} launcher profiles detected")
        });
    }

    identity
}

struct ImportIdentityMetadata {
    name: Option<String>,
    summary: Option<String>,
    icon_path: Option<String>,
}

fn detect_import_identity(source_path: &Path) -> ImportIdentityMetadata {
    let mut identity = ImportIdentityMetadata {
        name: None,
        summary: None,
        icon_path: None,
    };

    apply_instance_cfg_identity(source_path, &mut identity);
    apply_json_identity(source_path, "manifest.json", &mut identity);
    apply_json_identity(source_path, "minecraftinstance.json", &mut identity);
    apply_json_identity(source_path, "instance.json", &mut identity);
    if identity.icon_path.is_none() {
        identity.icon_path = find_import_icon_path(source_path);
    }
    identity
}

fn apply_instance_cfg_identity(source_path: &Path, identity: &mut ImportIdentityMetadata) {
    let Ok(content) = fs::read_to_string(source_path.join("instance.cfg")) else {
        return;
    };
    for line in content.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "name" | "Name" => set_if_empty(&mut identity.name, value),
            "notes" | "Notes" | "description" | "Description" => {
                set_if_empty(&mut identity.summary, value)
            }
            "iconKey" | "icon" | "Icon" if identity.icon_path.is_none() => {
                identity.icon_path = resolve_import_icon_reference(source_path, value);
            }
            _ => {}
        }
    }
}

fn apply_json_identity(
    source_path: &Path,
    relative_path: &str,
    identity: &mut ImportIdentityMetadata,
) {
    let Ok(bytes) = fs::read(source_path.join(relative_path)) else {
        return;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    for key in [
        "name",
        "displayName",
        "title",
        "instanceName",
        "modpackName",
    ] {
        if let Some(name) = value.get(key).and_then(Value::as_str) {
            set_if_empty(&mut identity.name, name);
        }
    }
    for key in ["summary", "description", "synopsis", "notes"] {
        if let Some(summary) = value.get(key).and_then(Value::as_str) {
            set_if_empty(&mut identity.summary, summary);
        }
    }
    for key in ["icon", "iconPath", "logo", "image"] {
        if let Some(icon) = value.get(key).and_then(Value::as_str) {
            if identity.icon_path.is_none() {
                identity.icon_path = resolve_import_icon_reference(source_path, icon);
            }
        }
    }
}

fn set_if_empty(target: &mut Option<String>, value: &str) {
    let value = value.trim();
    if target.is_none() && !value.is_empty() {
        *target = Some(value.to_owned());
    }
}

fn resolve_import_icon_reference(source_path: &Path, value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.starts_with("http://") || value.starts_with("https://") {
        return None;
    }
    let direct = source_path.join(value);
    if direct.is_file() {
        return Some(display_path(&direct));
    }
    for extension in ["png", "jpg", "jpeg", "ico"] {
        let candidate = source_path.join(format!("{value}.{extension}"));
        if candidate.is_file() {
            return Some(display_path(&candidate));
        }
    }
    None
}

pub(super) fn find_import_icon_path(source_path: &Path) -> Option<String> {
    for relative_path in [
        "icon.png",
        "icon.jpg",
        "icon.jpeg",
        "icon.ico",
        "instance.png",
        "logo.png",
    ] {
        let path = source_path.join(relative_path);
        if path.is_file() {
            return Some(display_path(&path));
        }
    }
    None
}

struct ImportCandidateMetadata {
    file_count: Option<u64>,
    total_bytes: Option<u64>,
    last_modified_unix_seconds: Option<u64>,
}

fn inspect_import_candidate_metadata(source_path: &Path) -> ImportCandidateMetadata {
    let mut file_count = 0;
    let mut total_bytes = 0;
    let mut newest = None;
    let source_data_path = import_data_root(source_path);

    for (_, relative_path) in IMPORTABLE_PROFILE_PATHS {
        collect_import_path_metadata(
            &source_data_path.join(relative_path),
            &mut file_count,
            &mut total_bytes,
            &mut newest,
        );
    }

    ImportCandidateMetadata {
        file_count: Some(file_count),
        total_bytes: Some(total_bytes),
        last_modified_unix_seconds: newest,
    }
}

fn collect_import_path_metadata(
    path: &Path,
    file_count: &mut u64,
    total_bytes: &mut u64,
    newest: &mut Option<u64>,
) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    update_newest_modified(metadata.modified().ok(), newest);
    if metadata.is_file() {
        *file_count += 1;
        *total_bytes += metadata.len();
        return;
    }
    if !metadata.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        collect_import_path_metadata(&entry.path(), file_count, total_bytes, newest);
    }
}

fn update_newest_modified(modified: Option<SystemTime>, newest: &mut Option<u64>) {
    let Some(modified) = modified else {
        return;
    };
    let Ok(seconds) = modified.duration_since(SystemTime::UNIX_EPOCH) else {
        return;
    };
    let seconds = seconds.as_secs();
    if newest.map(|current| seconds > current).unwrap_or(true) {
        *newest = Some(seconds);
    }
}

fn copy_path_recursively(source: &Path, destination: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)
        .context("The import source changed. Preview the pack again.")?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    if metadata.is_file() {
        let mut input = fs::File::open(source)?;
        let mut output = fs::File::create_new(destination)?;
        std::io::copy(&mut input, &mut output)?;
        return Ok(());
    }
    ensure!(
        metadata.is_dir(),
        "Linked or special files cannot be imported."
    );
    fs::create_dir(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let child_source = entry.path();
        let child_destination = destination.join(entry.file_name());
        copy_path_recursively(&child_source, &child_destination)?;
    }
    Ok(())
}

// Copy before touching the old destination. An interrupted or full-disk copy
// must not discard a player's existing world or settings.
fn replace_import_item(source: &Path, destination: &Path) -> Result<()> {
    let parent = destination.parent().context("Missing import folder")?;
    fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    let replacement = stage.path().join("new");
    copy_path_recursively(source, &replacement)?;
    let backup = stage.path().join("previous");
    let has_backup = destination.try_exists()?;
    if has_backup {
        fs::rename(destination, &backup)?;
    }
    if let Err(error) = fs::rename(replacement, destination) {
        if has_backup && fs::rename(&backup, destination).is_err() {
            let saved = stage.keep();
            bail!(
                "Could not restore the original files. The backup is in {}",
                saved.display()
            );
        }
        return Err(error.into());
    }
    Ok(())
}

fn next_available_import_destination(destination: &Path) -> Result<PathBuf> {
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow!("import destination must have a parent directory"))?;
    let stem = destination
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| anyhow!("import destination must have a file name"))?;
    let extension = destination
        .extension()
        .and_then(|extension| extension.to_str());

    for index in 1..=1000 {
        let suffix = if index == 1 {
            "-imported".to_owned()
        } else {
            format!("-imported-{index}")
        };
        let file_name = match extension {
            Some(extension) => format!("{stem}{suffix}.{extension}"),
            None => format!("{stem}{suffix}"),
        };
        let candidate = parent.join(file_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }

    Err(anyhow!(
        "could not find an available renamed import destination for {}",
        display_path(destination)
    ))
}

fn import_plan_item_label(kind: &ImportPlanItemKind) -> &'static str {
    match kind {
        ImportPlanItemKind::Saves => "saves",
        ImportPlanItemKind::Options => "options",
        ImportPlanItemKind::ResourcePacks => "resource packs",
        ImportPlanItemKind::ShaderPacks => "shader packs",
        ImportPlanItemKind::Screenshots => "screenshots",
        ImportPlanItemKind::Config => "config",
        ImportPlanItemKind::Mods => "mods",
    }
}
