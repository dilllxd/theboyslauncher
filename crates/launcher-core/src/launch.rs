use crate::auth::{validate_minecraft_session, validate_usable_stored_minecraft_session};
use crate::java::{
    required_java_major_for_profile_version, select_java_executable_for_profile_launch,
};
use crate::loaders::{load_cached_modloader_launch_metadata, ModloaderLaunchMetadata};
use crate::minecraft::{
    library_allowed_on_current_os, minecraft_os_name,
    native_library_coordinate_classifier_for_current_os, MinecraftArgument,
    MinecraftArgumentObject, MinecraftArgumentValue, MinecraftRuleAction, MinecraftRuleFeatures,
    MinecraftVersionDetails,
};
use crate::profiles::{load_profiles, validate_profiles};
use crate::settings::validate_settings;
use crate::{
    current_unix_seconds, ensure_safe_path_segment, ensure_safe_relative_path, trimmed_optional,
    COMPAT_JNA_PATH,
};
use anyhow::{anyhow, ensure, Result};
use md5::Md5;
use sha1::Digest;
use shared::{
    LaunchPlan, LauncherDirectories, LauncherSettings, MinecraftSession, ProfileSummary,
    ServerLaunchTarget, StoredMinecraftSession,
};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::{env, fs};
use uuid::Uuid;

pub fn build_offline_launch_plan(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<LaunchPlan> {
    build_offline_launch_plan_with_server(profile_id, settings, directories, None)
}

pub fn build_offline_launch_plan_with_server(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    build_launch_plan(profile_id, settings, directories, None, server)
}

pub fn build_authenticated_launch_plan(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    session: &MinecraftSession,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    validate_minecraft_session(session)?;
    build_launch_plan(profile_id, settings, directories, Some(session), server)
}

pub fn build_stored_authenticated_launch_plan(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    stored_session: &StoredMinecraftSession,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    validate_usable_stored_minecraft_session(stored_session, current_unix_seconds())?;
    build_authenticated_launch_plan(
        profile_id,
        settings,
        directories,
        &stored_session.session,
        server,
    )
}

/// Desktop Play opens the menu. Only an explicit Quick Join may select a server.
pub fn desktop_launch_plan(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    stored_session: &StoredMinecraftSession,
    target: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    validate_usable_stored_minecraft_session(stored_session, current_unix_seconds())?;
    validate_minecraft_session(&stored_session.session)?;
    validate_settings(settings)?;
    // Trigger desktop preparation for an existing pack upgrading from the
    // shared cache. A missing loader must never silently start vanilla.
    if let Some(loader) = crate::loaders::modloader_metadata_loader_id(&profile.loader) {
        ensure!(
            crate::loaders::modloader_metadata_path(
                loader,
                &profile.game_version,
                &profile.id,
                directories
            )?
            .is_file(),
            "Prepare this pack before playing."
        );
    }
    let mut menu = profile.clone();
    menu.default_server = None;
    build_launch_plan_for_profile(
        &menu,
        settings,
        directories,
        Some(&stored_session.session),
        target,
    )
}

fn build_launch_plan(
    profile_id: &str,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    session: Option<&MinecraftSession>,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    validate_settings(settings)?;
    let profile = load_profiles()?
        .into_iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| anyhow!("profile '{profile_id}' was not found"))?;
    build_launch_plan_for_profile(&profile, settings, directories, session, server)
}

pub(super) fn build_launch_plan_for_profile(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    session: Option<&MinecraftSession>,
    server: Option<&ServerLaunchTarget>,
) -> Result<LaunchPlan> {
    let cached_version_details =
        load_cached_minecraft_version_details(&profile.game_version, directories)?;
    build_launch_plan_for_profile_with_version_details(
        profile,
        settings,
        directories,
        session,
        server,
        cached_version_details.as_ref(),
    )
}

pub(super) fn build_launch_plan_for_profile_with_version_details(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    session: Option<&MinecraftSession>,
    server: Option<&ServerLaunchTarget>,
    version_details: Option<&MinecraftVersionDetails>,
) -> Result<LaunchPlan> {
    validate_profiles(std::slice::from_ref(profile))?;
    ensure_safe_path_segment(&profile.game_version, "Minecraft version id")?;
    let memory_mb = profile
        .memory_mb
        .min(settings.max_memory_mb)
        .max(settings.min_memory_mb);
    let working_dir = format!("{}/profiles/{}", directories.data_dir, profile.id);
    let assets_dir = format!("{}/assets", directories.cache_dir);
    let libraries_dir = format!("{}/libraries", directories.cache_dir);
    let client_jar = format!(
        "{}/versions/{}/client.jar",
        directories.cache_dir, profile.game_version
    );
    let modloader_metadata = load_cached_modloader_launch_metadata(profile, directories)?;
    let classpath_separator = if cfg!(windows) { ";" } else { ":" };
    let classpath = version_details
        .map(|details| minecraft_classpath(details, directories, modloader_metadata.as_ref()))
        .transpose()?
        .unwrap_or_else(|| format!("{client_jar}{classpath_separator}{libraries_dir}/*"));
    let required_java =
        required_java_major_for_profile_version(&profile.game_version, version_details);
    let java_executable =
        select_java_executable_for_profile_launch(profile, settings, required_java)?;
    let (username, uuid, access_token) = match session {
        Some(session) => (
            session.username.trim().to_owned(),
            session.uuid.simple().to_string(),
            session.access_token.trim().to_owned(),
        ),
        None => (
            settings.offline_username.clone(),
            offline_uuid_seed(&settings.offline_username),
            "0".to_owned(),
        ),
    };
    let mut launch_context = MinecraftLaunchContext {
        profile,
        settings,
        memory_mb,
        working_dir: &working_dir,
        assets_dir: &assets_dir,
        asset_index_id: profile.game_version.clone(),
        version_type: "release".to_owned(),
        cache_dir: &directories.cache_dir,
        classpath: &classpath,
        modloader_metadata: modloader_metadata.as_ref(),
        username: &username,
        uuid: &uuid,
        access_token: &access_token,
    };
    let mut arguments = match version_details {
        Some(details) => minecraft_launch_arguments_from_details(details, &mut launch_context)?,
        None => fallback_minecraft_launch_arguments(&mut launch_context)?,
    };
    if version_details.is_none() {
        if let Some(resolution) = profile.resolution.as_ref() {
            arguments.extend([
                "--width".to_owned(),
                resolution.width.to_string(),
                "--height".to_owned(),
                resolution.height.to_string(),
            ]);
        }
    }
    if let Some(server) = server.or(profile.default_server.as_ref()) {
        arguments.extend(join_arguments(server, version_details)?);
    }

    Ok(LaunchPlan {
        profile_id: profile.id.clone(),
        profile_name: profile.name.clone(),
        java_executable,
        working_dir: working_dir.clone(),
        arguments,
        memory_mb,
        offline_username: username,
    })
}

struct MinecraftLaunchContext<'a> {
    profile: &'a ProfileSummary,
    settings: &'a LauncherSettings,
    memory_mb: u32,
    working_dir: &'a str,
    assets_dir: &'a str,
    asset_index_id: String,
    version_type: String,
    cache_dir: &'a str,
    classpath: &'a str,
    modloader_metadata: Option<&'a ModloaderLaunchMetadata>,
    username: &'a str,
    uuid: &'a str,
    access_token: &'a str,
}

fn fallback_minecraft_launch_arguments(
    context: &mut MinecraftLaunchContext<'_>,
) -> Result<Vec<String>> {
    let main_class = context
        .modloader_metadata
        .map(|metadata| metadata.main_class.as_str())
        .unwrap_or("net.minecraft.client.main.Main");
    let mut arguments = base_jvm_arguments(context);
    if let Some(metadata) = context.modloader_metadata {
        arguments.extend(expand_minecraft_arguments(
            &metadata.jvm_arguments,
            context,
        )?);
    }
    arguments.extend([
        "-cp".to_owned(),
        context.classpath.to_owned(),
        main_class.to_owned(),
        "--username".to_owned(),
        context.username.to_owned(),
        "--version".to_owned(),
        context.profile.game_version.clone(),
        "--gameDir".to_owned(),
        context.working_dir.to_owned(),
        "--assetsDir".to_owned(),
        context.assets_dir.to_owned(),
        "--uuid".to_owned(),
        context.uuid.to_owned(),
        "--accessToken".to_owned(),
        context.access_token.to_owned(),
    ]);
    if let Some(metadata) = context.modloader_metadata {
        arguments.extend(expand_minecraft_arguments(
            &metadata.game_arguments,
            context,
        )?);
    }
    Ok(arguments)
}

fn minecraft_launch_arguments_from_details(
    details: &MinecraftVersionDetails,
    context: &mut MinecraftLaunchContext<'_>,
) -> Result<Vec<String>> {
    ensure!(
        details.id == context.profile.game_version,
        "version details '{}' do not match profile game version '{}'",
        details.id,
        context.profile.game_version
    );
    let main_class = context
        .modloader_metadata
        .map(|metadata| metadata.main_class.as_str())
        .or_else(|| {
            details
                .main_class
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("net.minecraft.client.main.Main");
    context.asset_index_id = details.asset_index.id.clone();
    context.version_type =
        trimmed_optional(details.version_type.clone()).unwrap_or_else(|| "release".to_owned());
    let mut arguments = base_jvm_arguments(context);

    if let Some(version_arguments) = details.arguments.as_ref() {
        arguments.extend(expand_minecraft_arguments(&version_arguments.jvm, context)?);
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.jvm_arguments,
                context,
            )?);
        }
        arguments.push(main_class.to_owned());
        arguments.extend(expand_minecraft_arguments(
            &version_arguments.game,
            context,
        )?);
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.game_arguments,
                context,
            )?);
        }
    } else if let Some(minecraft_arguments) = details
        .minecraft_arguments
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        arguments.push(legacy_native_library_path_argument(context));
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.jvm_arguments,
                context,
            )?);
        }
        arguments.extend([
            "-cp".to_owned(),
            context.classpath.to_owned(),
            main_class.to_owned(),
        ]);
        arguments.extend(expand_minecraft_argument_string(
            minecraft_arguments,
            context,
        )?);
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.game_arguments,
                context,
            )?);
        }
    } else {
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.jvm_arguments,
                context,
            )?);
        }
        arguments.extend([
            "-cp".to_owned(),
            context.classpath.to_owned(),
            main_class.to_owned(),
            "--username".to_owned(),
            context.username.to_owned(),
            "--version".to_owned(),
            context.profile.game_version.clone(),
            "--gameDir".to_owned(),
            context.working_dir.to_owned(),
            "--assetsDir".to_owned(),
            context.assets_dir.to_owned(),
            "--uuid".to_owned(),
            context.uuid.to_owned(),
            "--accessToken".to_owned(),
            context.access_token.to_owned(),
        ]);
        if let Some(metadata) = context.modloader_metadata {
            arguments.extend(expand_minecraft_arguments(
                &metadata.game_arguments,
                context,
            )?);
        }
    }

    Ok(arguments)
}

fn legacy_native_library_path_argument(context: &MinecraftLaunchContext<'_>) -> String {
    format!(
        "-Djava.library.path={}/natives/{}",
        context.cache_dir, context.profile.game_version
    )
}

fn expand_minecraft_argument_string(
    arguments: &str,
    context: &MinecraftLaunchContext<'_>,
) -> Result<Vec<String>> {
    split_minecraft_argument_string(arguments)?
        .into_iter()
        .map(|argument| substitute_minecraft_argument(&argument, context))
        .collect()
}

fn split_minecraft_argument_string(arguments: &str) -> Result<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in arguments.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(active_quote) = quote {
            if ch == active_quote {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }

    ensure!(
        quote.is_none(),
        "Minecraft argument string has an unclosed quote"
    );
    ensure!(!escaped, "Minecraft argument string has a trailing escape");
    if !current.is_empty() {
        parts.push(current);
    }
    Ok(parts)
}

fn base_jvm_arguments(context: &MinecraftLaunchContext<'_>) -> Vec<String> {
    let java_temp_dir = format!("{}/tmp", context.working_dir);
    let mut arguments = vec![
        format!("-Xms{}M", context.settings.min_memory_mb),
        format!("-Xmx{}M", context.memory_mb),
        format!("-Djava.io.tmpdir={java_temp_dir}"),
        format!("-Djna.tmpdir={java_temp_dir}/jna"),
    ];
    arguments.extend(
        context
            .profile
            .jvm_args
            .iter()
            .map(|argument| argument.trim().to_owned()),
    );
    arguments.push(format!("-Dtheboyslauncher.profile={}", context.profile.id));
    arguments
}

pub(super) fn minecraft_classpath(
    details: &MinecraftVersionDetails,
    directories: &LauncherDirectories,
    modloader_metadata: Option<&ModloaderLaunchMetadata>,
) -> Result<String> {
    ensure_safe_path_segment(&details.id, "Minecraft version id")?;
    let mut entries = Vec::new();
    if let Some(metadata) = modloader_metadata {
        entries.extend(metadata.classpath_entries.clone());
    }
    let use_modern_jna_override = minecraft_version_needs_modern_jna_override(details);
    if use_modern_jna_override {
        entries.push(format!(
            "{}/libraries/{}",
            directories.cache_dir, COMPAT_JNA_PATH
        ));
    }
    for library in &details.libraries {
        if !library_allowed_on_current_os(library) {
            continue;
        }
        if use_modern_jna_override && library.name == "net.java.dev.jna:jna:4.2.2" {
            continue;
        }
        if let Some(artifact) = library.downloads.artifact.as_ref() {
            if native_library_coordinate_classifier_for_current_os(library).is_some() {
                continue;
            }
            ensure_safe_relative_path(&artifact.path, "library artifact path")?;
            entries.push(format!(
                "{}/libraries/{}",
                directories.cache_dir, artifact.path
            ));
        }
    }
    if !modloader_metadata_replaces_client_jar(modloader_metadata) {
        entries.push(format!(
            "{}/versions/{}/client.jar",
            directories.cache_dir, details.id
        ));
    }
    deduplicate_classpath_entries(&mut entries);
    let separator = if cfg!(windows) { ";" } else { ":" };
    Ok(entries.join(separator))
}

pub(super) fn minecraft_version_needs_modern_jna_override(
    details: &MinecraftVersionDetails,
) -> bool {
    details
        .libraries
        .iter()
        .any(|library| library.name == "net.java.dev.jna:jna:4.2.2")
}

pub(super) fn deduplicate_classpath_entries(entries: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    let mut duplicate_artifacts = BTreeSet::new();
    for entry in entries.iter().rev() {
        if let Some(key) = maven_layout_artifact_key(entry) {
            duplicate_artifacts.insert(key);
        }
    }
    entries.reverse();
    entries.retain(|entry| {
        if let Some(key) = maven_layout_artifact_key(entry) {
            return duplicate_artifacts.remove(&key);
        }
        seen.insert(classpath_entry_key(entry))
    });
    entries.reverse();
}

fn classpath_entry_key(entry: &str) -> String {
    let normalized = entry.replace('\\', "/");
    if cfg!(windows) {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn maven_layout_artifact_key(entry: &str) -> Option<String> {
    let normalized = entry.replace('\\', "/");
    let path = normalized.strip_suffix(".jar")?;
    let path = path
        .split_once("/libraries/")
        .map(|(_, artifact_path)| artifact_path)
        .unwrap_or(path);
    let segments = path.split('/').collect::<Vec<_>>();
    if segments.len() < 4 {
        return None;
    }
    let artifact = segments[segments.len() - 3];
    let version = segments[segments.len() - 2];
    let filename = segments[segments.len() - 1];
    let expected_filename = format!("{artifact}-{version}");
    if filename != expected_filename {
        return None;
    }
    let group_segments = &segments[..segments.len() - 3];
    if group_segments.is_empty()
        || group_segments
            .iter()
            .any(|segment| segment.is_empty() || segment == &".." || segment.contains(':'))
    {
        return None;
    }
    let group = group_segments.join("/");
    let key = format!("{group}/{artifact}");
    if cfg!(windows) {
        Some(key.to_ascii_lowercase())
    } else {
        Some(key)
    }
}

fn modloader_metadata_replaces_client_jar(
    modloader_metadata: Option<&ModloaderLaunchMetadata>,
) -> bool {
    modloader_metadata.is_some_and(|metadata| {
        metadata
            .main_class
            .eq_ignore_ascii_case("cpw.mods.bootstraplauncher.BootstrapLauncher")
    })
}

pub(super) fn cached_minecraft_version_details_path(
    version_id: &str,
    directories: &LauncherDirectories,
) -> Result<PathBuf> {
    ensure_safe_path_segment(version_id, "Minecraft version id")?;
    Ok(PathBuf::from(&directories.cache_dir)
        .join("versions")
        .join(version_id)
        .join(format!("{version_id}.json")))
}

pub(super) fn load_cached_minecraft_version_details(
    version_id: &str,
    directories: &LauncherDirectories,
) -> Result<Option<MinecraftVersionDetails>> {
    let path = cached_minecraft_version_details_path(version_id, directories)?;
    if !path.is_file() {
        return Ok(None);
    }
    let details = serde_json::from_slice::<MinecraftVersionDetails>(&fs::read(&path)?)?;
    ensure!(
        details.id == version_id,
        "cached Minecraft version details '{}' do not match requested version '{}'",
        details.id,
        version_id
    );
    Ok(Some(details))
}

fn expand_minecraft_arguments(
    arguments: &[MinecraftArgument],
    context: &MinecraftLaunchContext<'_>,
) -> Result<Vec<String>> {
    let mut expanded = Vec::new();
    for argument in arguments {
        match argument {
            MinecraftArgument::String(value) => {
                expanded.push(substitute_minecraft_argument(value, context)?);
            }
            MinecraftArgument::Object(object)
                if minecraft_argument_rules_allow(object, context) =>
            {
                match &object.value {
                    MinecraftArgumentValue::String(value) => {
                        expanded.push(substitute_minecraft_argument(value, context)?);
                    }
                    MinecraftArgumentValue::List(values) => {
                        for value in values {
                            expanded.push(substitute_minecraft_argument(value, context)?);
                        }
                    }
                }
            }
            MinecraftArgument::Object(_) => {}
        }
    }
    Ok(expanded)
}

fn minecraft_argument_rules_allow(
    argument: &MinecraftArgumentObject,
    context: &MinecraftLaunchContext<'_>,
) -> bool {
    if argument.rules.is_empty() {
        return true;
    }
    let current_os = minecraft_os_name();
    let mut allowed = false;
    for rule in &argument.rules {
        let os_matches = rule
            .os
            .as_ref()
            .and_then(|os| os.name.as_deref())
            .map(|name| name == current_os)
            .unwrap_or(true);
        let features_match = rule
            .features
            .as_ref()
            .map(|features| minecraft_rule_features_match(features, context))
            .unwrap_or(true);
        if os_matches && features_match {
            allowed = matches!(rule.action, MinecraftRuleAction::Allow);
        }
    }
    allowed
}

fn minecraft_rule_features_match(
    features: &MinecraftRuleFeatures,
    context: &MinecraftLaunchContext<'_>,
) -> bool {
    let known_features_match = features
        .has_custom_resolution
        .map(|expected| expected == context.profile.resolution.is_some())
        .unwrap_or(true)
        && features
            .is_demo_user
            .map(|expected| !expected)
            .unwrap_or(true)
        && features
            .has_quick_plays_support
            .map(|expected| !expected)
            .unwrap_or(true)
        && features
            .is_quick_play_singleplayer
            .map(|expected| !expected)
            .unwrap_or(true)
        && features
            .is_quick_play_multiplayer
            .map(|expected| !expected)
            .unwrap_or(true)
        && features
            .is_quick_play_realms
            .map(|expected| !expected)
            .unwrap_or(true);

    known_features_match && features.extra.values().all(|expected| !*expected)
}

fn substitute_minecraft_argument(
    value: &str,
    context: &MinecraftLaunchContext<'_>,
) -> Result<String> {
    let resolution_width = context
        .profile
        .resolution
        .as_ref()
        .map(|resolution| resolution.width)
        .unwrap_or(854)
        .to_string();
    let resolution_height = context
        .profile
        .resolution
        .as_ref()
        .map(|resolution| resolution.height)
        .unwrap_or(480)
        .to_string();
    let natives_dir = format!(
        "{}/natives/{}",
        context.cache_dir, context.profile.game_version
    );
    let game_assets = format!("{}/virtual/legacy", context.assets_dir);
    let library_dir = format!("{}/libraries", context.cache_dir);
    let classpath_separator = if cfg!(windows) { ";" } else { ":" };
    let replacements = [
        ("${auth_player_name}", context.username),
        ("${version_name}", context.profile.game_version.as_str()),
        ("${game_directory}", context.working_dir),
        ("${assets_root}", context.assets_dir),
        ("${game_assets}", game_assets.as_str()),
        ("${assets_index_name}", context.asset_index_id.as_str()),
        ("${auth_uuid}", context.uuid),
        ("${auth_access_token}", context.access_token),
        ("${auth_session}", context.access_token),
        ("${user_properties}", "{}"),
        ("${clientid}", ""),
        ("${auth_xuid}", ""),
        ("${user_type}", "msa"),
        ("${version_type}", context.version_type.as_str()),
        ("${natives_directory}", natives_dir.as_str()),
        ("${library_directory}", library_dir.as_str()),
        ("${classpath_separator}", classpath_separator),
        ("${launcher_name}", "TheBoysLauncher"),
        ("${launcher_version}", env!("CARGO_PKG_VERSION")),
        ("${classpath}", context.classpath),
        ("${resolution_width}", resolution_width.as_str()),
        ("${resolution_height}", resolution_height.as_str()),
    ];
    let mut substituted = value.to_owned();
    for (placeholder, replacement) in replacements {
        substituted = substituted.replace(placeholder, replacement);
    }
    ensure!(
        !substituted.contains("${"),
        "unsupported Minecraft launch argument placeholder in '{value}'"
    );
    Ok(substituted)
}

pub(super) fn server_launch_arguments(server: &ServerLaunchTarget) -> Result<Vec<String>> {
    let address = server.address.trim();
    ensure!(!address.is_empty(), "server address is required");
    validate_server_address(address)?;
    if let Some(port) = server.port {
        ensure!(port > 0, "server port must be greater than zero");
    }

    let mut arguments = vec!["--server".to_owned(), address.to_owned()];
    if let Some(port) = server.port {
        arguments.push("--port".to_owned());
        arguments.push(port.to_string());
    }
    Ok(arguments)
}

fn validate_server_address(address: &str) -> Result<()> {
    ensure!(
        address.len() <= 253,
        "server address must be 253 characters or fewer"
    );
    ensure!(
        !address.contains("://"),
        "server address must be a host, not a URL"
    );
    ensure!(
        !address.chars().any(char::is_control),
        "server address cannot contain control characters"
    );
    ensure!(
        !address.chars().any(char::is_whitespace),
        "server address cannot contain whitespace"
    );
    ensure!(
        !address
            .chars()
            .any(|character| matches!(character, '/' | '\\' | '?' | '#' | '@' | '%')),
        "server address cannot contain URL path, query, fragment, userinfo, or escape characters"
    );
    ensure!(
        address
            .chars()
            .all(|character| character.is_ascii_alphanumeric()
                || matches!(character, '.' | '-' | '_' | ':' | '[' | ']')),
        "server address contains unsupported characters"
    );
    Ok(())
}

pub(super) fn offline_uuid_seed(username: &str) -> String {
    let seed = format!("OfflinePlayer:{}", username.trim());
    let mut digest: [u8; 16] = Md5::digest(seed.as_bytes()).into();
    digest[6] = (digest[6] & 0x0f) | 0x30;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    Uuid::from_bytes(digest).simple().to_string()
}

fn join_arguments(
    server: &ServerLaunchTarget,
    details: Option<&MinecraftVersionDetails>,
) -> Result<Vec<String>> {
    let legacy = server_launch_arguments(server)?;
    // Use the game's declared capability so snapshots and year-based versions work.
    let modern=details.and_then(|d|d.arguments.as_ref()).is_some_and(|a| a.game.iter().any(|arg|
        matches!(arg,MinecraftArgument::Object(obj) if obj.rules.iter().any(|rule|
            rule.action==MinecraftRuleAction::Allow && rule.features.as_ref().and_then(|f|f.is_quick_play_multiplayer)==Some(true)
        ))));
    if modern {
        Ok(vec![
            "--quickPlayMultiplayer".into(),
            crate::multiplayer::address(server),
        ])
    } else {
        Ok(legacy)
    }
}

#[cfg(test)]
mod multiplayer_tests {
    use super::*;
    #[test]
    fn quick_join_respects_version_capabilities() {
        let details: MinecraftVersionDetails =
            serde_json::from_str(include_str!("tests/mojang-year-version.json")).unwrap();
        let server = crate::multiplayer::parse("play.example:25566").unwrap();
        assert_eq!(
            join_arguments(&server, Some(&details)).unwrap(),
            ["--quickPlayMultiplayer", "play.example:25566"]
        );
        assert_eq!(
            join_arguments(&server, None).unwrap(),
            ["--server", "play.example", "--port", "25566"]
        );
    }
}
