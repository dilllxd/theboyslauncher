use crate::downloads::sha1_hex;
use crate::java::{required_java_major_for_minecraft, select_java_executable_for_launch};
use crate::loaders::{
    maven_coordinate_artifact_path, maven_coordinate_cache_path, modloader_metadata_loader_id,
    modloader_metadata_path, modloader_slug, parse_generated_modloader_launch_metadata,
};
use crate::minecraft::{MinecraftLibrary, MinecraftVersionArguments};
use crate::processes::{prepare_process_working_dir, process_spawn_args};
use crate::profiles::validate_profiles;
use crate::settings::validate_settings;
use crate::{
    display_path, ensure_safe_path_segment, ensure_safe_relative_path, operation_event,
    profile_id_from_name, trimmed_optional,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shared::{
    DownloadKind, DownloadPlan, LauncherDirectories, LauncherEvent, LauncherEventKind,
    LauncherOperation, LauncherSettings, ModLoader, OperationPlan, ProcessCommandSpec,
    ProcessEnvVar, ProfileSummary,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use uuid::Uuid;

pub fn extract_modloader_installer_metadata_for_profile(
    profile: &ProfileSummary,
    plan: &DownloadPlan,
    directories: &LauncherDirectories,
) -> Result<Option<OperationPlan>> {
    if !matches!(profile.loader, ModLoader::Forge | ModLoader::Neoforge) {
        return Ok(None);
    }
    let installer = plan
        .items
        .iter()
        .find(|item| item.kind == DownloadKind::ModLoaderInstaller);
    let Some(installer) = installer else {
        return Ok(None);
    };
    let installer_path = PathBuf::from(&installer.destination);
    ensure!(
        installer_path.is_file(),
        "modloader installer '{}' has not been downloaded",
        installer.destination
    );
    let mut archive =
        zip::ZipArchive::new(std::io::BufReader::new(fs::File::open(&installer_path)?))?;
    let mut extracted = extract_modloader_installer_metadata(&mut archive)?;
    extract_bundled_forge_libraries(&mut archive, &extracted.version, directories)?;
    extracted.version.installer_path = Some(installer.destination.clone());
    extract_modloader_installer_data_files_for_profile(
        &mut archive,
        profile,
        &extracted.version.installer_data,
        directories,
    )?;
    let client_processors = client_modloader_installer_processors(&extracted.processors)
        .cloned()
        .collect::<Vec<_>>();
    extracted.version.installer_processors = client_processors.clone();
    let generated_json = serde_json::to_string_pretty(&extracted.version)?;
    parse_generated_modloader_launch_metadata(&generated_json, &directories.cache_dir)?;

    let loader_id = modloader_metadata_loader_id(&profile.loader)
        .ok_or_else(|| anyhow!("profile loader does not support installer metadata"))?;
    let metadata_path =
        modloader_metadata_path(loader_id, &profile.game_version, &profile.id, directories)?;
    if let Some(parent) = metadata_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&metadata_path, generated_json)?;

    let operation_id = Uuid::new_v4();
    let mut events = vec![operation_event(
        operation_id,
        LauncherEventKind::Planning,
        format!(
            "Reading {} installer metadata.",
            modloader_slug(&profile.loader)
        ),
        Some(25),
    )];
    if !client_processors.is_empty() {
        events.push(operation_event(
            operation_id,
            LauncherEventKind::Planning,
            format!(
                "Discovered {} client {} installer processor{}.",
                client_processors.len(),
                modloader_slug(&profile.loader),
                if client_processors.len() == 1 {
                    ""
                } else {
                    "s"
                }
            ),
            Some(65),
        ));
    }
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        format!(
            "Cached {} launch metadata for {}.",
            modloader_slug(&profile.loader),
            profile.game_version
        ),
        Some(100),
    ));
    Ok(Some(OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: profile.id.clone(),
        events,
    }))
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModloaderInstallerProcessorPlan {
    pub executable: String,
    pub executable_jar: String,
    pub classpath: Vec<String>,
    pub args: Vec<String>,
    pub working_dir: String,
    pub expected_outputs: BTreeMap<String, String>,
}

pub fn build_modloader_installer_processor_plan_for_profile(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<Option<Vec<ModloaderInstallerProcessorPlan>>> {
    if !matches!(profile.loader, ModLoader::Forge | ModLoader::Neoforge) {
        return Ok(None);
    }
    validate_profiles(std::slice::from_ref(profile))?;
    validate_settings(settings)?;

    let loader_id = modloader_metadata_loader_id(&profile.loader)
        .ok_or_else(|| anyhow!("profile loader does not support installer processors"))?;
    let metadata_path =
        modloader_metadata_path(loader_id, &profile.game_version, &profile.id, directories)?;
    if !metadata_path.is_file() {
        return Ok(None);
    }
    let generated = fs::read_to_string(&metadata_path)?;
    let version = serde_json::from_str::<GeneratedModloaderVersionJson>(&generated)?;
    let processors = client_modloader_installer_processors(&version.installer_processors)
        .cloned()
        .collect::<Vec<_>>();
    if processors.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let required_java = required_java_major_for_minecraft(&profile.game_version);
    let executable = select_java_executable_for_launch(required_java)?;
    let working_dir = format!("{}/profiles/{}", directories.data_dir, profile.id);

    processors
        .iter()
        .map(|processor| {
            build_modloader_installer_processor_plan(
                profile,
                processor,
                &version.installer_data,
                version.installer_path.as_deref(),
                &executable,
                &working_dir,
                directories,
            )
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

pub fn build_modloader_installer_processor_command_specs_for_profile(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<Option<Vec<ProcessCommandSpec>>> {
    let Some(processors) =
        build_modloader_installer_processor_plan_for_profile(profile, settings, directories)?
    else {
        return Ok(None);
    };
    processors
        .iter()
        .map(build_modloader_installer_processor_command_spec)
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

pub fn build_modloader_installer_processor_command_spec(
    processor: &ModloaderInstallerProcessorPlan,
) -> Result<ProcessCommandSpec> {
    ensure!(
        !processor.executable.trim().is_empty(),
        "modloader processor Java executable is required"
    );
    ensure!(
        !processor.working_dir.trim().is_empty(),
        "modloader processor working directory is required"
    );
    ensure!(
        Path::new(&processor.executable_jar).is_file(),
        "modloader processor jar '{}' has not been downloaded",
        processor.executable_jar
    );
    for classpath_entry in &processor.classpath {
        ensure!(
            Path::new(classpath_entry).is_file(),
            "modloader processor classpath entry '{}' has not been downloaded. Set up the profile files before running installer processors.",
            classpath_entry
        );
    }
    let main_class = read_jar_main_class(&processor.executable_jar)?;
    let classpath_separator = if cfg!(windows) { ";" } else { ":" };
    let mut args = vec![
        "-cp".to_owned(),
        processor.classpath.join(classpath_separator),
        main_class,
    ];
    args.extend(processor.args.clone());

    Ok(ProcessCommandSpec {
        executable: processor.executable.clone(),
        args,
        working_dir: processor.working_dir.clone(),
        env: vec![ProcessEnvVar {
            key: "THEBOYSLAUNCHER_MODLOADER_PROCESSOR".to_owned(),
            value: processor.executable_jar.clone(),
        }],
    })
}

pub fn execute_modloader_installer_processors_for_profile(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<Option<OperationPlan>> {
    let Some(processors) =
        build_modloader_installer_processor_plan_for_profile(profile, settings, directories)?
    else {
        return Ok(None);
    };
    if processors.is_empty() {
        return Ok(None);
    }
    execute_modloader_installer_processor_plans(&profile.id, &processors).map(Some)
}

pub fn execute_modloader_installer_processors_for_profile_with_event_callback<F>(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    on_event: F,
) -> Result<Option<OperationPlan>>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    let Some(processors) =
        build_modloader_installer_processor_plan_for_profile(profile, settings, directories)?
    else {
        return Ok(None);
    };
    if processors.is_empty() {
        return Ok(None);
    }
    execute_modloader_installer_processor_plans_with_event_callback(
        &profile.id,
        &processors,
        on_event,
    )
    .map(Some)
}

pub fn execute_modloader_installer_processor_plans(
    profile_id: &str,
    processors: &[ModloaderInstallerProcessorPlan],
) -> Result<OperationPlan> {
    execute_modloader_installer_processor_plans_with_runner_and_events(
        profile_id,
        processors,
        run_process_command_spec_to_completion,
        |_| Ok(()),
    )
}

pub fn execute_modloader_installer_processor_plans_with_event_callback<F>(
    profile_id: &str,
    processors: &[ModloaderInstallerProcessorPlan],
    on_event: F,
) -> Result<OperationPlan>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    execute_modloader_installer_processor_plans_with_runner_and_events(
        profile_id,
        processors,
        run_process_command_spec_to_completion,
        on_event,
    )
}

#[cfg(test)]
pub(super) fn execute_modloader_installer_processor_plans_with_runner<F>(
    profile_id: &str,
    processors: &[ModloaderInstallerProcessorPlan],
    runner: F,
) -> Result<OperationPlan>
where
    F: FnMut(&ProcessCommandSpec) -> Result<ProcessCompletion>,
{
    execute_modloader_installer_processor_plans_with_runner_and_events(
        profile_id,
        processors,
        runner,
        |_| Ok(()),
    )
}

pub(super) fn execute_modloader_installer_processor_plans_with_runner_and_events<F, E>(
    profile_id: &str,
    processors: &[ModloaderInstallerProcessorPlan],
    mut runner: F,
    mut on_event: E,
) -> Result<OperationPlan>
where
    F: FnMut(&ProcessCommandSpec) -> Result<ProcessCompletion>,
    E: FnMut(LauncherEvent) -> Result<()>,
{
    ensure!(
        !processors.is_empty(),
        "modloader installer processor plan is empty"
    );
    let operation_id = Uuid::new_v4();
    let mut events = Vec::new();
    push_processor_event(
        &mut events,
        &mut on_event,
        processor_operation_event(
            operation_id,
            profile_id,
            LauncherEventKind::Queued,
            format!(
                "Queued {} modloader installer processor{}.",
                processors.len(),
                if processors.len() == 1 { "" } else { "s" }
            ),
            Some(0),
        ),
    )?;

    for (index, processor) in processors.iter().enumerate() {
        let ordinal = index + 1;
        let progress = processor_progress(ordinal, processors.len());
        let spec = match build_modloader_installer_processor_command_spec(processor) {
            Ok(spec) => spec,
            Err(error) => {
                let detail = format!(
                    "Modloader installer processor {ordinal}/{} could not be prepared: {error}",
                    processors.len()
                );
                push_processor_failure_event(
                    &mut events,
                    &mut on_event,
                    operation_id,
                    profile_id,
                    progress.saturating_sub(10),
                    detail,
                )?;
                return Err(error).with_context(|| {
                    format!(
                        "modloader installer processor {ordinal}/{} could not be prepared",
                        processors.len()
                    )
                });
            }
        };
        push_processor_event(
            &mut events,
            &mut on_event,
            processor_operation_event(
                operation_id,
                profile_id,
                LauncherEventKind::Planning,
                format!(
                    "Prepared modloader installer processor {ordinal}/{}.",
                    processors.len()
                ),
                Some(progress.saturating_sub(10)),
            ),
        )?;
        let completion = match runner(&spec) {
            Ok(completion) => completion,
            Err(error) => {
                let detail = format!(
                    "Modloader installer processor {ordinal}/{} failed: {error}",
                    processors.len()
                );
                push_processor_failure_event(
                    &mut events,
                    &mut on_event,
                    operation_id,
                    profile_id,
                    progress,
                    detail,
                )?;
                return Err(error).with_context(|| {
                    format!(
                        "modloader installer processor {ordinal}/{} failed",
                        processors.len()
                    )
                });
            }
        };
        if completion.exit_code != 0 {
            let detail = processor_completion_error_message(ordinal, processors.len(), &completion);
            push_processor_failure_event(
                &mut events,
                &mut on_event,
                operation_id,
                profile_id,
                progress,
                detail.clone(),
            )?;
            return Err(anyhow!(detail));
        }
        if let Err(error) = verify_modloader_processor_outputs(processor) {
            let detail = format!(
                "Modloader installer processor {ordinal}/{} output verification failed: {error}",
                processors.len()
            );
            push_processor_failure_event(
                &mut events,
                &mut on_event,
                operation_id,
                profile_id,
                progress,
                detail,
            )?;
            return Err(error);
        }
        push_processor_event(
            &mut events,
            &mut on_event,
            processor_operation_event(
                operation_id,
                profile_id,
                LauncherEventKind::Verifying,
                format!(
                    "Verified modloader installer processor {ordinal}/{} outputs.",
                    processors.len()
                ),
                Some(progress),
            ),
        )?;
    }

    push_processor_event(
        &mut events,
        &mut on_event,
        processor_operation_event(
            operation_id,
            profile_id,
            LauncherEventKind::Completed,
            "Modloader installer processors completed.",
            Some(100),
        ),
    )?;

    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: profile_id.to_owned(),
        events,
    })
}

pub(super) struct ProcessCompletion {
    pub(super) exit_code: i32,
    pub(super) stdout_tail: String,
    pub(super) stderr_tail: String,
}

impl ProcessCompletion {
    #[cfg(test)]
    pub(super) fn success() -> Self {
        Self {
            exit_code: 0,
            stdout_tail: String::new(),
            stderr_tail: String::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn failure(
        exit_code: i32,
        stdout_tail: impl Into<String>,
        stderr_tail: impl Into<String>,
    ) -> Self {
        Self {
            exit_code,
            stdout_tail: stdout_tail.into(),
            stderr_tail: stderr_tail.into(),
        }
    }
}

fn run_process_command_spec_to_completion(spec: &ProcessCommandSpec) -> Result<ProcessCompletion> {
    ensure!(!spec.executable.trim().is_empty(), "executable is required");
    prepare_process_working_dir(spec)?;
    let spawn_args = process_spawn_args(spec)?;
    let mut command = Command::new(&spec.executable);
    command
        .args(&spawn_args)
        .current_dir(&spec.working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for env_var in &spec.env {
        command.env(&env_var.key, &env_var.value);
    }
    apply_windowless_child_process(&mut command);
    let output = command.output()?;
    Ok(ProcessCompletion {
        exit_code: output.status.code().unwrap_or(1),
        stdout_tail: process_output_tail(&output.stdout),
        stderr_tail: process_output_tail(&output.stderr),
    })
}

fn process_output_tail(bytes: &[u8]) -> String {
    const MAX_OUTPUT_TAIL_LINES: usize = 20;
    let text = String::from_utf8_lossy(bytes);
    let lines = text.lines().collect::<Vec<_>>();
    let start = lines.len().saturating_sub(MAX_OUTPUT_TAIL_LINES);
    lines[start..].join("\n")
}

#[cfg(windows)]
pub(super) fn apply_windowless_child_process(command: &mut Command) {
    use std::os::windows::process::CommandExt;

    command.creation_flags(crate::WINDOWS_WINDOWLESS_PROCESS_FLAGS);
}

#[cfg(not(windows))]
pub(super) fn apply_windowless_child_process(_command: &mut Command) {}

fn processor_completion_error_message(
    ordinal: usize,
    total: usize,
    completion: &ProcessCompletion,
) -> String {
    let mut message = format!(
        "modloader installer processor {ordinal}/{total} exited with code {}",
        completion.exit_code
    );
    if !completion.stderr_tail.trim().is_empty() {
        message.push_str("; stderr tail: ");
        message.push_str(completion.stderr_tail.trim());
    }
    if !completion.stdout_tail.trim().is_empty() {
        message.push_str("; stdout tail: ");
        message.push_str(completion.stdout_tail.trim());
    }
    message
}

fn verify_modloader_processor_outputs(processor: &ModloaderInstallerProcessorPlan) -> Result<()> {
    for (path, expected_sha1) in &processor.expected_outputs {
        let expected_sha1 = expected_sha1.trim().to_ascii_lowercase();
        ensure!(
            expected_sha1.len() == 40
                && expected_sha1
                    .chars()
                    .all(|character| character.is_ascii_hexdigit()),
            "modloader processor output '{}' declares an invalid SHA-1 hash",
            path
        );
        let bytes = fs::read(path)
            .with_context(|| format!("modloader processor output '{}' was not written", path))?;
        ensure!(
            sha1_hex(&bytes) == expected_sha1,
            "modloader processor output '{}' sha1 mismatch",
            path
        );
    }
    Ok(())
}

fn processor_progress(ordinal: usize, total: usize) -> u8 {
    let total = total.max(1);
    let progress = 20 + ((ordinal * 70) / total);
    progress.min(95) as u8
}

fn push_processor_event<F>(
    events: &mut Vec<LauncherEvent>,
    on_event: &mut F,
    event: LauncherEvent,
) -> Result<()>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    on_event(event.clone())?;
    events.push(event);
    Ok(())
}

fn push_processor_failure_event<F>(
    events: &mut Vec<LauncherEvent>,
    on_event: &mut F,
    operation_id: Uuid,
    profile_id: &str,
    progress_percent: u8,
    message: String,
) -> Result<()>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    push_processor_event(
        events,
        on_event,
        processor_operation_event(
            operation_id,
            profile_id,
            LauncherEventKind::Failed,
            message,
            Some(progress_percent.min(99)),
        ),
    )
}

fn processor_operation_event(
    operation_id: Uuid,
    profile_id: &str,
    kind: LauncherEventKind,
    message: impl Into<String>,
    progress_percent: Option<u8>,
) -> LauncherEvent {
    let mut event = operation_event(operation_id, kind, message, progress_percent);
    event.operation = Some(LauncherOperation::DownloadArtifacts);
    event.subject_id = Some(profile_id.to_owned());
    event
}

fn build_modloader_installer_processor_plan(
    profile: &ProfileSummary,
    processor: &ModloaderInstallerProcessor,
    installer_data: &BTreeMap<String, ModloaderInstallerDataValue>,
    installer_path: Option<&str>,
    executable: &str,
    working_dir: &str,
    directories: &LauncherDirectories,
) -> Result<ModloaderInstallerProcessorPlan> {
    let jar = trimmed_optional(processor.jar.clone())
        .ok_or_else(|| anyhow!("modloader installer processor jar is required"))?;
    let executable_jar = maven_coordinate_cache_path(&directories.cache_dir, &jar)?;
    let mut classpath = vec![executable_jar.clone()];
    for coordinate in &processor.classpath {
        let Some(coordinate) = trimmed_optional(Some(coordinate.clone())) else {
            continue;
        };
        let entry = maven_coordinate_cache_path(&directories.cache_dir, &coordinate)?;
        if !classpath.contains(&entry) {
            classpath.push(entry);
        }
    }

    let mut placeholders = modloader_installer_processor_placeholders(
        profile,
        directories,
        installer_data,
        installer_path,
    )?;
    let mut expected_outputs = BTreeMap::new();
    for (placeholder, expected_hash) in &processor.outputs {
        let token = modloader_processor_placeholder_token(placeholder)?;
        let path =
            placeholders
                .get(placeholder)
                .cloned()
                .unwrap_or(modloader_processor_output_path(
                    profile,
                    &token,
                    directories,
                )?);
        placeholders.insert(placeholder.clone(), path.clone());
        if let Some(expected_hash) = expected_hash.as_str().map(str::trim) {
            if !expected_hash.is_empty() {
                expected_outputs.insert(
                    path,
                    substitute_modloader_processor_placeholders(
                        expected_hash,
                        &placeholders,
                        &directories.cache_dir,
                    )?,
                );
            }
        }
    }

    let mut args = Vec::new();
    for arg in &processor.args {
        push_modloader_processor_arg_values(&mut args, arg, &placeholders, &directories.cache_dir)?;
    }

    Ok(ModloaderInstallerProcessorPlan {
        executable: executable.to_owned(),
        executable_jar,
        classpath,
        args,
        working_dir: working_dir.to_owned(),
        expected_outputs,
    })
}

fn modloader_installer_processor_placeholders(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
    installer_data: &BTreeMap<String, ModloaderInstallerDataValue>,
    installer_path: Option<&str>,
) -> Result<BTreeMap<String, String>> {
    let client_jar = format!(
        "{}/versions/{}/client.jar",
        directories.cache_dir, profile.game_version
    );
    let working_dir = format!("{}/profiles/{}", directories.data_dir, profile.id);
    let mut placeholders = BTreeMap::new();
    placeholders.insert("{CACHE_DIR}".to_owned(), directories.cache_dir.clone());
    placeholders.insert(
        "{LIBRARY_DIR}".to_owned(),
        format!("{}/libraries", directories.cache_dir),
    );
    placeholders.insert("{MINECRAFT_JAR}".to_owned(), client_jar);
    placeholders.insert(
        "{MINECRAFT_VERSION}".to_owned(),
        profile.game_version.clone(),
    );
    placeholders.insert("{ROOT}".to_owned(), working_dir.clone());
    placeholders.insert("{SIDE}".to_owned(), "client".to_owned());
    placeholders.insert("{WORKING_DIR}".to_owned(), working_dir);
    if let Some(installer_path) = installer_path {
        placeholders.insert("{INSTALLER}".to_owned(), installer_path.to_owned());
    }
    for (key, value) in installer_data {
        let Some(raw_value) = value.client.as_ref() else {
            continue;
        };
        let value = modloader_installer_data_value(raw_value, profile, directories)?;
        placeholders.insert(format!("{{{key}}}"), value);
    }
    Ok(placeholders)
}

fn modloader_installer_data_value(
    value: &Value,
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<String> {
    let raw = match value {
        Value::String(value) => value.trim(),
        Value::Number(number) => return Ok(number.to_string()),
        Value::Bool(value) => return Ok(value.to_string()),
        Value::Null => return Ok(String::new()),
        Value::Array(_) | Value::Object(_) => {
            bail!("modloader installer data values must be scalars")
        }
    };
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        return Ok(raw[1..raw.len() - 1].to_owned());
    }
    if raw.starts_with('[') && raw.ends_with(']') && raw.len() >= 2 {
        return maven_coordinate_cache_path(&directories.cache_dir, &raw[1..raw.len() - 1]);
    }
    if let Some(relative) = raw.strip_prefix('/') {
        ensure_safe_relative_path(relative, "modloader installer data path")?;
        return Ok(format!(
            "{}/modloaders/{}/{}/installer-data/{}",
            directories.cache_dir,
            modloader_slug(&profile.loader),
            profile.game_version,
            relative
        ));
    }
    Ok(raw.to_owned())
}

fn modloader_processor_placeholder_token(placeholder: &str) -> Result<String> {
    let trimmed = placeholder.trim();
    ensure!(
        trimmed.starts_with('{') && trimmed.ends_with('}') && trimmed.len() > 2,
        "modloader installer output placeholder must use braces: {trimmed}"
    );
    let token = &trimmed[1..trimmed.len() - 1];
    ensure_safe_path_segment(
        &profile_id_from_name(token),
        "modloader processor output token",
    )?;
    Ok(token.to_owned())
}

fn modloader_processor_output_path(
    profile: &ProfileSummary,
    token: &str,
    directories: &LauncherDirectories,
) -> Result<String> {
    let filename = format!("{}.jar", profile_id_from_name(token));
    ensure_safe_path_segment(&filename, "modloader processor output filename")?;
    Ok(format!(
        "{}/modloaders/{}/{}/processor-outputs/{}",
        directories.cache_dir,
        modloader_slug(&profile.loader),
        profile.game_version,
        filename
    ))
}

fn push_modloader_processor_arg_values(
    args: &mut Vec<String>,
    value: &Value,
    placeholders: &BTreeMap<String, String>,
    cache_dir: &str,
) -> Result<()> {
    match value {
        Value::String(raw) => args.push(substitute_modloader_processor_placeholders(
            raw,
            placeholders,
            cache_dir,
        )?),
        Value::Number(number) => args.push(number.to_string()),
        Value::Bool(value) => args.push(value.to_string()),
        Value::Array(values) => {
            for value in values {
                push_modloader_processor_arg_values(args, value, placeholders, cache_dir)?;
            }
        }
        Value::Null => {}
        Value::Object(_) => return Err(anyhow!("modloader processor arguments cannot be objects")),
    }
    Ok(())
}

pub(super) fn modloader_processor_maven_argument_references(args: &[Value]) -> Result<Vec<String>> {
    let mut references = Vec::new();
    for arg in args {
        collect_modloader_processor_maven_argument_references(arg, &mut references)?;
    }
    Ok(references)
}

fn collect_modloader_processor_maven_argument_references(
    value: &Value,
    references: &mut Vec<String>,
) -> Result<()> {
    match value {
        Value::String(raw) => {
            let trimmed = raw.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
                let coordinate = trimmed[1..trimmed.len() - 1].to_owned();
                maven_coordinate_artifact_path(&coordinate)?;
                references.push(coordinate);
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_modloader_processor_maven_argument_references(value, references)?;
            }
        }
        Value::Number(_) | Value::Bool(_) | Value::Null => {}
        Value::Object(_) => return Err(anyhow!("modloader processor arguments cannot be objects")),
    }
    Ok(())
}

fn substitute_modloader_processor_placeholders(
    value: &str,
    placeholders: &BTreeMap<String, String>,
    cache_dir: &str,
) -> Result<String> {
    let mut substituted = value.to_owned();
    for (placeholder, replacement) in placeholders {
        substituted = substituted.replace(placeholder, replacement);
    }
    ensure!(
        !substituted.contains('{') && !substituted.contains('}'),
        "unsupported modloader processor placeholder in argument '{value}'"
    );
    if substituted.starts_with('[') && substituted.ends_with(']') && substituted.len() >= 2 {
        return maven_coordinate_cache_path(cache_dir, &substituted[1..substituted.len() - 1]);
    }
    Ok(substituted)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExtractedModloaderInstallerMetadata {
    version: GeneratedModloaderVersionJson,
    processors: Vec<ModloaderInstallerProcessor>,
}

pub(super) fn extract_modloader_installer_metadata<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<ExtractedModloaderInstallerMetadata> {
    let mut version = None;
    if let Ok(mut version_file) = archive.by_name("version.json") {
        let mut json = String::new();
        version_file.read_to_string(&mut json)?;
        version = Some(serde_json::from_str::<GeneratedModloaderVersionJson>(
            &json,
        )?);
    }
    if let Ok(mut profile_file) = archive.by_name("install_profile.json") {
        let mut json = String::new();
        profile_file.read_to_string(&mut json)?;
        let profile = serde_json::from_str::<ModloaderInstallerProfileJson>(&json)?;
        let info = profile
            .version_info
            .map(parse_installer_version)
            .transpose()?;
        let mut version = match (version, info) {
            (Some(mut version), Some(profile_version)) => {
                merge_generated_modloader_libraries(&mut version, profile_version.libraries);
                version
            }
            (Some(version), None) => version,
            (None, Some(profile_version)) => profile_version,
            (None, None) => {
                return Err(anyhow!(
                    "installer did not include version.json or install_profile.json versionInfo"
                ));
            }
        };
        merge_generated_modloader_libraries(&mut version, profile.libraries);
        version.installer_data = profile.data;
        return Ok(ExtractedModloaderInstallerMetadata {
            version,
            processors: profile.processors,
        });
    }
    if let Some(version) = version {
        return Ok(ExtractedModloaderInstallerMetadata {
            version,
            processors: Vec::new(),
        });
    }
    Err(anyhow!(
        "modloader installer did not include version.json or install_profile.json versionInfo"
    ))
}

// LaunchWrapper installers predate Mojang's downloads.artifact format.
// Retain their coordinates separately so normal Minecraft manifests still
// require full download metadata.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct LegacyLibrary {
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    checksums: Vec<String>,
    #[serde(default)]
    clientreq: Option<bool>,
}

impl LegacyLibrary {
    pub fn sha1(&self) -> Option<String> {
        self.checksums.first().cloned()
    }
}

fn parse_installer_version(mut info: Value) -> Result<GeneratedModloaderVersionJson> {
    if info["mainClass"] == "net.minecraft.launchwrapper.Launch"
        && info["libraries"]
            .as_array()
            .is_some_and(|libs| libs.iter().all(|l| l.get("downloads").is_none()))
    {
        let mut libs: Vec<LegacyLibrary> = serde_json::from_value(info["libraries"].take())?;
        libs.retain(|l| l.clientreq != Some(false));
        for lib in &mut libs {
            if lib.name.starts_with("net.minecraftforge:forge:")
                && lib.name.matches(':').count() == 2
            {
                lib.name.push_str(":universal");
            }
        }
        info["libraries"] = serde_json::json!([]);
        info["legacyLibraries"] = serde_json::to_value(libs)?;
    }
    Ok(serde_json::from_value(info)?)
}

// Forge 1.12.2 ships its runtime inside the installer with an empty URL.
// Only extract the declared Forge coordinate and verify it before publishing.
fn extract_bundled_forge_libraries<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    version: &GeneratedModloaderVersionJson,
    dirs: &LauncherDirectories,
) -> Result<()> {
    for lib in &version.libraries {
        let Some(a) = lib.downloads.artifact.as_ref().filter(|a| a.url.is_empty()) else {
            continue;
        };
        ensure!(
            lib.name.starts_with("net.minecraftforge:forge:")
                && a.path == maven_coordinate_artifact_path(&lib.name)?
                && a.path.ends_with(".jar"),
            "Invalid bundled Forge library"
        );
        ensure!(
            (1..=64 * 1024 * 1024).contains(&a.size),
            "Invalid bundled library size"
        );
        let mut entry = archive.by_name(&format!("maven/{}", a.path))?;
        ensure!(entry.size() == a.size, "Bundled library size mismatch");
        let mut bytes = Vec::new();
        (&mut entry).take(a.size + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == a.size && sha1_hex(&bytes).eq_ignore_ascii_case(&a.sha1),
            "Bundled library checksum mismatch"
        );
        let path = Path::new(&dirs.cache_dir).join("libraries").join(&a.path);
        crate::storage::write_file_atomic(&path, &bytes)?;
    }
    Ok(())
}

fn merge_generated_modloader_libraries(
    version: &mut GeneratedModloaderVersionJson,
    libraries: Vec<MinecraftLibrary>,
) {
    for library in libraries {
        if version
            .libraries
            .iter()
            .any(|existing| existing.name == library.name)
        {
            continue;
        }
        version.libraries.push(library);
    }
}

fn extract_modloader_installer_data_files_for_profile<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    profile: &ProfileSummary,
    installer_data: &BTreeMap<String, ModloaderInstallerDataValue>,
    directories: &LauncherDirectories,
) -> Result<usize> {
    let mut required_paths = Vec::new();
    for value in installer_data.values() {
        let Some(Value::String(raw)) = value.client.as_ref() else {
            continue;
        };
        let Some(relative) = raw.trim().strip_prefix('/') else {
            continue;
        };
        ensure_safe_relative_path(relative, "modloader installer data path")?;
        if !required_paths.iter().any(|path| path == relative) {
            required_paths.push(relative.to_owned());
        }
    }
    if required_paths.is_empty() {
        return Ok(0);
    }

    let data_root = PathBuf::from(&directories.cache_dir)
        .join("modloaders")
        .join(modloader_slug(&profile.loader))
        .join(&profile.game_version)
        .join("installer-data");
    let mut extracted = 0usize;
    for relative in required_paths {
        let mut entry = archive.by_name(&relative).with_context(|| {
            format!("modloader installer did not include data file /{relative}")
        })?;
        if entry.is_dir() {
            continue;
        }
        let destination = data_root.join(&relative);
        ensure!(
            destination.starts_with(&data_root),
            "modloader installer data file escapes the data directory"
        );
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination).map_err(|error| {
            anyhow!(
                "failed to create modloader installer data file {}: {error}",
                display_path(&destination)
            )
        })?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            anyhow!("failed to extract modloader installer data file /{relative}: {error}")
        })?;
        extracted += 1;
    }
    Ok(extracted)
}

fn read_jar_main_class(path: impl AsRef<Path>) -> Result<String> {
    let path = path.as_ref();
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(fs::File::open(path)?))?;
    let mut manifest = archive.by_name("META-INF/MANIFEST.MF").with_context(|| {
        format!(
            "jar '{}' does not include META-INF/MANIFEST.MF",
            path.display()
        )
    })?;
    let mut manifest_text = String::new();
    manifest.read_to_string(&mut manifest_text)?;
    manifest_main_class(&manifest_text).ok_or_else(|| {
        anyhow!(
            "jar '{}' manifest does not declare Main-Class",
            path.display()
        )
    })
}

fn manifest_main_class(manifest: &str) -> Option<String> {
    let mut unfolded: Vec<String> = Vec::new();
    for line in manifest.lines() {
        if let Some(continued) = line.strip_prefix(' ') {
            if let Some(last) = unfolded.last_mut() {
                last.push_str(continued);
            }
        } else {
            unfolded.push(line.trim_end_matches('\r').to_owned());
        }
    }

    unfolded.into_iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.eq_ignore_ascii_case("Main-Class") {
            let main_class = value.trim();
            if !main_class.is_empty() {
                return Some(main_class.to_owned());
            }
        }
        None
    })
}

fn client_modloader_installer_processors(
    processors: &[ModloaderInstallerProcessor],
) -> impl Iterator<Item = &ModloaderInstallerProcessor> {
    processors.iter().filter(|processor| {
        processor.sides.is_empty()
            || processor
                .sides
                .iter()
                .any(|side| side.eq_ignore_ascii_case("client"))
    })
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeneratedModloaderVersionJson {
    #[serde(default)]
    pub(super) id: Option<String>,
    pub(super) main_class: String,
    #[serde(default)]
    pub(super) arguments: Option<MinecraftVersionArguments>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) minecraft_arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) legacy_libraries: Vec<LegacyLibrary>,
    #[serde(default)]
    pub(super) libraries: Vec<MinecraftLibrary>,
    #[serde(
        default,
        rename = "installerProcessors",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(super) installer_processors: Vec<ModloaderInstallerProcessor>,
    #[serde(
        default,
        rename = "installerData",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    installer_data: BTreeMap<String, ModloaderInstallerDataValue>,
    #[serde(
        default,
        rename = "installerPath",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) installer_path: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ModloaderInstallerProfileJson {
    #[serde(default)]
    version_info: Option<Value>,
    #[serde(default)]
    libraries: Vec<MinecraftLibrary>,
    #[serde(default)]
    data: BTreeMap<String, ModloaderInstallerDataValue>,
    #[serde(default)]
    processors: Vec<ModloaderInstallerProcessor>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct ModloaderInstallerDataValue {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModloaderInstallerProcessor {
    #[serde(default)]
    pub(super) sides: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) jar: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) classpath: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) args: Vec<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) outputs: BTreeMap<String, Value>,
}
