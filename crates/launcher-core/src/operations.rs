use crate::loaders::{
    build_modloader_download_plan_for_profile,
    build_modloader_download_plan_for_profile_and_version,
};
use crate::minecraft::looks_like_minecraft_version;
use crate::packwiz::{
    build_curated_pack_file_download_plan, fetch_packwiz_pack_info, PackwizPackInfo,
};
use crate::profiles::{load_profiles, validate_profiles};
use crate::{
    current_unix_seconds, demo_packs, demo_profiles, fetch_modpack_catalog_with_fallback,
    modpack_catalog_entry, operation_event, pack_profile_from_catalog_entry_and_pack_info,
    pack_summaries_from_catalog_with_packwiz_versions, pack_summaries_with_profile_status,
};
use anyhow::{anyhow, ensure, Result};
use shared::{
    bundled_pack_summaries, pack_summary_from_catalog_entry, DownloadPlan, LaunchPlan,
    LauncherDirectories, LauncherEvent, LauncherEventKind, LauncherOperation, ManagedProcessState,
    ManagedProcessSummary, ModLoader, ModpackCatalogEntry, OperationPlan, PackStatus, PackSummary,
    ProfileSummary,
};
use uuid::Uuid;

pub fn plan_install_pack(pack_id: &str) -> Result<OperationPlan> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let pack = bundled_pack_summaries()
        .into_iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let pack = pack_summaries_with_profile_status(vec![pack], &demo_profiles())
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    Ok(build_install_operation_plan(&pack))
}

pub fn plan_install_pack_from_catalog(
    pack_id: &str,
    catalog: &[ModpackCatalogEntry],
) -> Result<OperationPlan> {
    plan_install_pack_from_catalog_with_profiles(pack_id, catalog, &[])
}

pub fn plan_install_pack_from_catalog_with_profiles(
    pack_id: &str,
    catalog: &[ModpackCatalogEntry],
    profiles: &[ProfileSummary],
) -> Result<OperationPlan> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let pack = catalog
        .iter()
        .find(|pack| pack.id == pack_id)
        .cloned()
        .map(pack_summary_from_catalog_entry)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let pack = pack_summaries_with_profile_status(vec![pack], profiles)
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    Ok(build_install_operation_plan(&pack))
}

pub async fn plan_install_pack_with_remote_catalog(pack_id: &str) -> Result<OperationPlan> {
    let catalog = fetch_modpack_catalog_with_fallback().await;
    let profiles = load_profiles()?;
    let packs = pack_summaries_from_catalog_with_packwiz_versions(catalog).await;
    let pack = packs
        .into_iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let pack = pack_summaries_with_profile_status(vec![pack], &profiles)
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    Ok(build_install_operation_plan(&pack))
}

pub fn pack_install_game_version(pack_id: &str) -> Result<String> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    pack_install_game_version_from_catalog(pack_id, &demo_packs(), &demo_profiles())
}

pub fn profile_repair_game_version(profile_id: &str) -> Result<String> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    profile_game_version_from_profiles(profile_id, &load_profiles()?)
}

pub fn build_install_auxiliary_download_plan(
    pack_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let packs = demo_packs();
    let profiles = demo_profiles();
    build_install_auxiliary_download_plan_from_catalog(pack_id, &packs, &profiles, directories)
}

pub fn build_install_auxiliary_download_plan_for_pack_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!profile.id.trim().is_empty(), "profile id is required");
    let mut plan = build_curated_pack_file_download_plan(&profile.id, directories)?;
    if profile.loader != ModLoader::Vanilla {
        append_modloader_items_for_profile(&mut plan, profile, directories)?;
    }
    Ok(plan)
}

pub fn build_repair_auxiliary_download_plan(
    profile_id: &str,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    let profile = load_profiles()?
        .into_iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    build_repair_auxiliary_download_plan_for_profile(&profile, directories)
}

pub fn pack_install_game_version_from_catalog(
    pack_id: &str,
    packs: &[PackSummary],
    profiles: &[ProfileSummary],
) -> Result<String> {
    let pack = packs
        .iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    if let Some(profile) = profiles.iter().find(|profile| profile.id == pack.id) {
        return Ok(profile.game_version.clone());
    }
    ensure!(
        looks_like_minecraft_version(&pack.version),
        "pack '{}' does not declare a Minecraft game version yet",
        pack.id
    );
    Ok(pack.version.clone())
}

pub fn build_install_auxiliary_download_plan_from_catalog(
    pack_id: &str,
    packs: &[PackSummary],
    profiles: &[ProfileSummary],
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let pack = packs
        .iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    let profile = profiles.iter().find(|profile| profile.id == pack.id);
    let mut plan = build_curated_pack_file_download_plan(&pack.id, directories)?;
    if let Some(profile) = profile {
        append_modloader_items_for_profile(&mut plan, profile, directories)?;
    }
    Ok(plan)
}

pub async fn fetch_pack_install_profile(pack_id: &str) -> Result<ProfileSummary> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let catalog_entry = modpack_catalog_entry(pack_id)?;
    fetch_pack_install_profile_from_catalog_entry(&catalog_entry).await
}

pub async fn fetch_pack_install_profile_with_remote_catalog(
    pack_id: &str,
) -> Result<ProfileSummary> {
    ensure!(!pack_id.trim().is_empty(), "pack_id is required");
    let catalog = fetch_modpack_catalog_with_fallback().await;
    let catalog_entry = catalog
        .iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| anyhow!("pack '{pack_id}' was not found"))?;
    fetch_pack_install_profile_from_catalog_entry(catalog_entry).await
}

pub async fn fetch_pack_install_profile_from_catalog_entry(
    catalog_entry: &ModpackCatalogEntry,
) -> Result<ProfileSummary> {
    let pack_info = fetch_packwiz_pack_info(&catalog_entry.pack_url).await?;
    pack_profile_from_catalog_entry_and_pack_info(catalog_entry, &pack_info)
}

pub(super) fn build_repair_auxiliary_download_plan_for_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let mut plan = DownloadPlan {
        version_id: format!("{}-auxiliary", profile.id),
        items: Vec::new(),
    };
    append_modloader_items_for_profile(&mut plan, profile, directories)?;
    Ok(plan)
}

fn append_modloader_items_for_profile(
    plan: &mut DownloadPlan,
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<()> {
    if profile.loader == ModLoader::Vanilla {
        return Ok(());
    }
    let mut modloader_plan = build_modloader_download_plan_for_profile(profile, directories)?;
    plan.items.append(&mut modloader_plan.items);
    Ok(())
}

pub(super) fn append_modloader_items_for_pack_info(
    plan: &mut DownloadPlan,
    profile: &ProfileSummary,
    pack_info: &PackwizPackInfo,
    directories: &LauncherDirectories,
) -> Result<()> {
    if pack_info.loader == ModLoader::Vanilla {
        return Ok(());
    }
    let mut pack_profile = profile.clone();
    pack_profile.loader = pack_info.loader.clone();
    pack_profile.game_version = pack_info.minecraft_version.clone();
    let mut modloader_plan = build_modloader_download_plan_for_profile_and_version(
        &pack_profile,
        pack_info.loader_version.as_deref(),
        directories,
    )?;
    plan.items.append(&mut modloader_plan.items);
    Ok(())
}

pub fn profile_game_version_from_profiles(
    profile_id: &str,
    profiles: &[ProfileSummary],
) -> Result<String> {
    profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .map(|profile| profile.game_version.clone())
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))
}

pub fn build_install_operation_plan(pack: &PackSummary) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let mut events = Vec::new();
    let action = pack_install_action_label(pack.status.clone());

    events.push(operation_event(
        operation_id,
        LauncherEventKind::Queued,
        format!("{action} queued for {}", pack.name),
        Some(0),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Planning,
        format!(
            "Resolved curated pack metadata for {action_lower} profile defaults.",
            action_lower = pack_install_action_phrase(pack.status.clone())
        ),
        Some(20),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Downloading,
        format!(
            "File downloader is ready for {action_lower} pack files and vanilla dependencies.",
            action_lower = pack_install_action_phrase(pack.status.clone())
        ),
        Some(50),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Verifying,
        format!("{action} will verify files before marking the pack ready."),
        Some(80),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        format!("{action} plan is ready to execute."),
        Some(100),
    ));

    OperationPlan {
        operation_id,
        operation: LauncherOperation::InstallPack,
        subject_id: pack.id.clone(),
        events,
    }
}

fn pack_install_action_label(status: PackStatus) -> &'static str {
    match status {
        PackStatus::UpdateAvailable => "Update",
        PackStatus::Installed => "Prepare",
        PackStatus::RepairNeeded => "Set up",
        PackStatus::NotInstalled => "Install",
    }
}

fn pack_install_action_phrase(status: PackStatus) -> &'static str {
    match status {
        PackStatus::UpdateAvailable => "updating",
        PackStatus::Installed => "preparing",
        PackStatus::RepairNeeded => "setting up",
        PackStatus::NotInstalled => "installing",
    }
}

pub fn plan_repair_profile(profile_id: &str) -> Result<OperationPlan> {
    ensure!(!profile_id.trim().is_empty(), "profile_id is required");
    let profile = load_profiles()?
        .into_iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    validate_profiles(std::slice::from_ref(&profile))?;
    Ok(build_repair_operation_plan_for_profile(
        profile_id,
        &profile.name,
    ))
}

pub fn build_repair_operation_plan(profile_id: &str, launch_plan: &LaunchPlan) -> OperationPlan {
    build_repair_operation_plan_for_profile(profile_id, &launch_plan.profile_name)
}

fn build_repair_operation_plan_for_profile(profile_id: &str, profile_name: &str) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let mut events = Vec::new();

    events.push(operation_event(
        operation_id,
        LauncherEventKind::Queued,
        format!("Setup queued for {profile_name}"),
        Some(0),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Planning,
        "Validated profile settings and launch plan.",
        Some(20),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Downloading,
        "Download planner is ready for vanilla artifacts.",
        Some(45),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Verifying,
        "Checksum verification will run before replacing files.",
        Some(75),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        "Setup is ready to start.",
        Some(100),
    ));

    OperationPlan {
        operation_id,
        operation: LauncherOperation::RepairProfile,
        subject_id: profile_id.to_owned(),
        events,
    }
}

pub fn build_launch_operation_plan(launch_plan: &LaunchPlan, process_id: u32) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("Launch queued for {}", launch_plan.profile_name),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            "Validated launch profile, Java runtime, and arguments.",
            Some(35),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Completed,
            format!(
                "Launch process started with pid {process_id} using {}.",
                launch_plan.java_executable
            ),
            Some(100),
        ),
    ];

    OperationPlan {
        operation_id,
        operation: LauncherOperation::LaunchProfile,
        subject_id: launch_plan.profile_id.clone(),
        events,
    }
}

pub fn build_launch_failed_operation_plan(
    launch_plan: &LaunchPlan,
    error: impl Into<String>,
) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let error = error.into();
    let events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("Launch queued for {}", launch_plan.profile_name),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            "Validated launch profile, Java runtime, and arguments.",
            Some(35),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Failed,
            format!(
                "Launch process failed to start using {}: {error}",
                launch_plan.java_executable
            ),
            Some(100),
        ),
    ];

    OperationPlan {
        operation_id,
        operation: LauncherOperation::LaunchProfile,
        subject_id: launch_plan.profile_id.clone(),
        events,
    }
}

pub fn build_launch_planning_failed_operation_plan(
    profile_id: &str,
    profile_name: Option<&str>,
    error: impl Into<String>,
) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let error = error.into();
    let display_name = profile_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(profile_id);
    let events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("Launch queued for {display_name}"),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            "Validating launch profile, Java runtime, and arguments.",
            Some(35),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Failed,
            format!("Launch planning failed: {error}"),
            Some(100),
        ),
    ];

    OperationPlan {
        operation_id,
        operation: LauncherOperation::LaunchProfile,
        subject_id: profile_id.to_owned(),
        events,
    }
}

pub fn managed_process_lifecycle_event(summary: &ManagedProcessSummary) -> Option<LauncherEvent> {
    let (kind, progress_percent, message) = match summary.state {
        ManagedProcessState::Running => return None,
        ManagedProcessState::StopRequested => (
            LauncherEventKind::Verifying,
            Some(75),
            format!(
                "Stop requested for pid {} ({})",
                summary.process_id, summary.command.executable
            ),
        ),
        ManagedProcessState::Exited => {
            if summary.stop_requested {
                return Some(LauncherEvent {
                    id: Uuid::new_v4(),
                    operation_id: summary.id,
                    operation: Some(LauncherOperation::ManagedProcess),
                    subject_id: Some(summary.id.to_string()),
                    kind: LauncherEventKind::Completed,
                    message: format!(
                        "Process pid {} stopped after {}s",
                        summary.process_id, summary.runtime_seconds
                    ),
                    progress_percent: Some(100),
                    occurred_at_unix_seconds: current_unix_seconds(),
                });
            }
            let exit_detail = summary
                .exit_code
                .map(|code| format!(" with exit code {code}"))
                .unwrap_or_default();
            let kind = if summary.exit_code == Some(0) || summary.exit_code.is_none() {
                LauncherEventKind::Completed
            } else {
                LauncherEventKind::Failed
            };
            (
                kind,
                Some(100),
                format!(
                    "Process pid {} exited{} after {}s",
                    summary.process_id, exit_detail, summary.runtime_seconds
                ),
            )
        }
    };

    Some(LauncherEvent {
        id: Uuid::new_v4(),
        operation_id: summary.id,
        operation: Some(LauncherOperation::ManagedProcess),
        subject_id: Some(summary.id.to_string()),
        kind,
        message,
        progress_percent,
        occurred_at_unix_seconds: current_unix_seconds(),
    })
}
