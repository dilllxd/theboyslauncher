use super::*;
use crate::launch::{
    build_launch_plan_for_profile, build_launch_plan_for_profile_with_version_details,
    cached_minecraft_version_details_path, offline_uuid_seed,
};
use crate::loaders::modloader_metadata_path;
use crate::minecraft::prepend_version_json_download_item;
use crate::profiles::profiles_path;
use shared::{
    DownloadKind, LaunchPlan, LauncherOperation, ManagedProcessState, ManagedProcessSummary,
    MinecraftSession, ProcessCommandSpec, ServerLaunchTarget,
};

#[test]
fn offline_launch_plan_uses_profile_settings_and_directories() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/Users/test/AppData/Roaming/TheBoysLauncher".to_owned(),
        config_dir: "C:/Users/test/AppData/Roaming/TheBoysLauncher/config".to_owned(),
        cache_dir: "C:/Users/test/AppData/Local/TheBoysLauncher/cache".to_owned(),
        log_dir: "C:/Users/test/AppData/Roaming/TheBoysLauncher/logs".to_owned(),
    };

    let plan =
        build_offline_launch_plan("winterpack", &settings, &directories).expect("plan builds");

    assert_eq!(plan.profile_name, "WinterPack");
    assert_eq!(plan.memory_mb, 6144);
    assert!(plan.arguments.contains(&"--username".to_owned()));
    assert!(plan.arguments.contains(&"Builder".to_owned()));
    assert!(plan.working_dir.ends_with("/profiles/winterpack"));
    assert_eq!(
        launch_plan_argument_value(&plan.arguments, "--gameDir").as_deref(),
        Some("C:/Users/test/AppData/Roaming/TheBoysLauncher/profiles/winterpack")
    );
    assert_eq!(
        launch_plan_argument_value(&plan.arguments, "--assetsDir").as_deref(),
        Some("C:/Users/test/AppData/Local/TheBoysLauncher/cache/assets")
    );
    let classpath = launch_plan_argument_value(&plan.arguments, "-cp").expect("classpath exists");
    assert!(classpath
        .contains("C:/Users/test/AppData/Local/TheBoysLauncher/cache/versions/1.20.1/client.jar"));
    assert!(classpath.contains("C:/Users/test/AppData/Local/TheBoysLauncher/cache/libraries/*"));
}

#[test]
fn launch_plan_uses_profile_jvm_args_resolution_and_default_server() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: None,
        last_played: Some("Yesterday".to_owned()),
        memory_mb: 6144,
        jvm_args: vec!["-Dtheboyslauncher.pack=winterpack".to_owned()],
        resolution: Some(ProfileResolution {
            width: 1280,
            height: 720,
        }),
        default_server: Some(ServerLaunchTarget {
            name: Some("The Cabin".to_owned()),
            address: "play.theboys.example".to_owned(),
            port: Some(25565),
        }),
        java_runtime_override_path: None,
    };

    let plan = build_launch_plan_for_profile(&profile, &settings, &directories, None, None)
        .expect("plan builds");

    assert!(plan
        .arguments
        .contains(&"-Dtheboyslauncher.pack=winterpack".to_owned()));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--width" && pair[1] == "1280"));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--height" && pair[1] == "720"));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--server" && pair[1] == "play.theboys.example"));
}

#[test]
fn launch_plan_can_use_minecraft_version_json_arguments_and_main_class() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "vanilla-1218".to_owned(),
        name: "Vanilla 1.21.8".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: vec!["-Dcustom=true".to_owned()],
        resolution: Some(ProfileResolution {
            width: 1280,
            height: 720,
        }),
        default_server: None,
        java_runtime_override_path: None,
    };
    let details = minecraft_details_fixture();

    let plan = build_launch_plan_for_profile_with_version_details(
        &profile,
        &settings,
        &directories,
        None,
        None,
        Some(&details),
    )
    .expect("metadata launch plan should build");

    assert!(plan.arguments.contains(&"-Dcustom=true".to_owned()));
    assert!(plan
        .arguments
        .contains(&"com.example.minecraft.Main".to_owned()));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--username" && pair[1] == "Builder"));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--gameDir" && pair[1] == "C:/data/profiles/vanilla-1218"));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--width" && pair[1] == "1280"));
    let classpath = launch_plan_argument_value(&plan.arguments, "-cp").expect("classpath exists");
    assert!(classpath.contains("C:/cache/libraries/com/example/core/1.0.0/core-1.0.0.jar"));
    assert!(!classpath.contains("lwjgl-glfw-3.3.1-natives-windows.jar"));
    assert!(classpath.contains("C:/cache/versions/1.21.8/client.jar"));
    assert!(!classpath.contains("libraries/*"));
    let has_windows_native_path = plan
        .arguments
        .iter()
        .any(|argument| argument == "-Djava.library.path=C:/cache/natives/1.21.8");
    assert_eq!(has_windows_native_path, cfg!(windows));
}

#[test]
fn launch_plan_prepends_modern_jna_for_old_narrator_snapshots() {
    let _java = JavaRuntimeDiscoveryGuard::java_8();
    let settings = LauncherSettings {
        max_memory_mb: 4096,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "vanilla-17w17a".to_owned(),
        name: "Vanilla 17w17a".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "17w17a".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let mut details = minecraft_details_fixture();
    details.id = "17w17a".to_owned();
    details.libraries.push(
            serde_json::from_str(
                r#"{
                  "name": "net.java.dev.jna:jna:4.2.2",
                  "downloads": {
                    "artifact": {
                      "path": "net/java/dev/jna/jna/4.2.2/jna-4.2.2.jar",
                      "sha1": "old-jna-sha",
                      "size": 1137286,
                      "url": "https://libraries.minecraft.net/net/java/dev/jna/jna/4.2.2/jna-4.2.2.jar"
                    }
                  }
                }"#,
            )
            .expect("old JNA library should deserialize"),
        );

    let plan = build_launch_plan_for_profile_with_version_details(
        &profile,
        &settings,
        &directories,
        None,
        None,
        Some(&details),
    )
    .expect("launch plan should build");
    let classpath = launch_plan_argument_value(&plan.arguments, "-cp").expect("classpath exists");
    let first_entry = classpath_entries(&classpath)
        .into_iter()
        .next()
        .expect("classpath should have entries");

    assert_eq!(
        first_entry,
        "cache/libraries/net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar"
    );
}

#[test]
fn launch_plan_uses_legacy_minecraft_arguments_string() {
    let _java = JavaRuntimeDiscoveryGuard::java_8();
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "legacy-vanilla".to_owned(),
        name: "Legacy Vanilla".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "1.7.10".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 2048,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let mut details = minecraft_details_fixture();
    details.id = "1.7.10".to_owned();
    details.arguments = None;
    details.minecraft_arguments = Some(
            "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --assetsDir ${assets_root} --gameAssets ${game_assets} --assetIndex ${assets_index_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} --session ${auth_session} --userProperties ${user_properties} --userType ${user_type}".to_owned(),
        );
    details.asset_index.id = "1.7.10".to_owned();

    let plan = build_launch_plan_for_profile_with_version_details(
        &profile,
        &settings,
        &directories,
        None,
        None,
        Some(&details),
    )
    .expect("legacy launch plan should build");

    assert_eq!(
        launch_plan_argument_value(&plan.arguments, "--assetsDir").as_deref(),
        Some("C:/cache/assets")
    );
    assert_eq!(
        launch_plan_argument_value(&plan.arguments, "--assetIndex").as_deref(),
        Some("1.7.10")
    );
    assert_eq!(
        launch_plan_argument_value(&plan.arguments, "--gameAssets").as_deref(),
        Some("C:/cache/assets/virtual/legacy")
    );
    assert_eq!(
        launch_plan_argument_value(&plan.arguments, "--userProperties").as_deref(),
        Some("{}")
    );
    assert_eq!(
        launch_plan_argument_value(&plan.arguments, "--session").as_deref(),
        Some("0")
    );
    assert!(plan
        .arguments
        .iter()
        .any(|argument| argument == "-Djava.library.path=C:/cache/natives/1.7.10"));
}

#[test]
fn legacy_minecraft_arguments_do_not_get_modern_resolution_flags() {
    let _java = JavaRuntimeDiscoveryGuard::java_8();
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "legacy-snapshot".to_owned(),
        name: "Legacy Snapshot".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "13w23a".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 2048,
        jvm_args: Vec::new(),
        resolution: Some(ProfileResolution {
            width: 1280,
            height: 720,
        }),
        default_server: None,
        java_runtime_override_path: None,
    };
    let mut details = minecraft_details_fixture();
    details.id = "13w23a".to_owned();
    details.arguments = None;
    details.minecraft_arguments = Some(
            "--username ${auth_player_name} --session ${auth_session} --version ${version_name} --gameDir ${game_directory} --assetsDir ${game_assets}".to_owned(),
        );
    details.asset_index.id = "legacy".to_owned();

    let plan = build_launch_plan_for_profile_with_version_details(
        &profile,
        &settings,
        &directories,
        None,
        None,
        Some(&details),
    )
    .expect("legacy snapshot launch plan should build");

    assert!(!plan.arguments.contains(&"--width".to_owned()));
    assert!(!plan.arguments.contains(&"--height".to_owned()));
    assert_eq!(
        launch_plan_argument_value(&plan.arguments, "--assetsDir").as_deref(),
        Some("C:/cache/assets/virtual/legacy")
    );
}

#[test]
fn launch_plan_honors_minecraft_argument_feature_rules() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "vanilla-1218".to_owned(),
        name: "Vanilla 1.21.8".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let details = minecraft_details_fixture();

    let plan = build_launch_plan_for_profile_with_version_details(
        &profile,
        &settings,
        &directories,
        None,
        None,
        Some(&details),
    )
    .expect("metadata launch plan should build");

    assert!(!plan.arguments.contains(&"--width".to_owned()));
    assert!(!plan.arguments.contains(&"--height".to_owned()));
}

#[test]
fn launch_plan_substitutes_minecraft_version_type_from_metadata() {
    let _java = JavaRuntimeDiscoveryGuard::java_8();
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "snapshot".to_owned(),
        name: "Snapshot".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "25w31a".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let mut details = minecraft_details_fixture();
    details.id = "25w31a".to_owned();
    details.version_type = Some("snapshot".to_owned());
    details
        .arguments
        .as_mut()
        .expect("fixture has arguments")
        .game
        .extend([
            MinecraftArgument::String("--versionType".to_owned()),
            MinecraftArgument::String("${version_type}".to_owned()),
        ]);

    let plan = build_launch_plan_for_profile_with_version_details(
        &profile,
        &settings,
        &directories,
        None,
        None,
        Some(&details),
    )
    .expect("snapshot metadata launch plan should build");

    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--versionType" && pair[1] == "snapshot"));
}

#[test]
fn launch_plan_uses_cached_minecraft_version_details_when_available() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let version_path = cached_minecraft_version_details_path("1.21.8", &directories)
        .expect("version path should build");
    fs::create_dir_all(version_path.parent().expect("version path has parent"))
        .expect("version dir should create");
    fs::write(
        &version_path,
        serde_json::to_vec_pretty(&minecraft_details_fixture()).expect("fixture serializes"),
    )
    .expect("cached version details should write");
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let profile = ProfileSummary {
        id: "cached-vanilla".to_owned(),
        name: "Cached Vanilla".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };

    let plan = build_launch_plan_for_profile(&profile, &settings, &directories, None, None)
        .expect("cached metadata launch plan should build");

    assert!(plan
        .arguments
        .contains(&"com.example.minecraft.Main".to_owned()));
    let classpath = launch_plan_argument_value(&plan.arguments, "-cp").expect("classpath exists");
    assert!(classpath.contains("cache/libraries/com/example/core/1.0.0/core-1.0.0.jar"));
    assert!(!classpath.contains("libraries/*"));
}

#[test]
fn launch_plan_uses_cached_fabric_metadata_for_main_class_and_classpath() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let version_path = cached_minecraft_version_details_path("1.21.8", &directories)
        .expect("version path should build");
    fs::create_dir_all(version_path.parent().expect("version path has parent"))
        .expect("version dir should create");
    fs::write(
        &version_path,
        serde_json::to_vec_pretty(&minecraft_details_fixture()).expect("fixture serializes"),
    )
    .expect("cached version details should write");
    let metadata_path =
        modloader_metadata_path("fabric-loader", "1.21.8", "fabric-1218", &directories)
            .expect("metadata path should build");
    fs::create_dir_all(metadata_path.parent().expect("metadata path has parent"))
        .expect("metadata dir should create");
    fs::write(&metadata_path, fabric_loader_metadata_fixture())
        .expect("fabric metadata should write");
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let profile = ProfileSummary {
        id: "fabric-1218".to_owned(),
        name: "Fabric 1.21.8".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };

    let plan = build_launch_plan_for_profile(&profile, &settings, &directories, None, None)
        .expect("cached Fabric launch plan should build");

    assert!(plan
        .arguments
        .contains(&"net.fabricmc.loader.impl.launch.knot.KnotClient".to_owned()));
    assert!(!plan
        .arguments
        .contains(&"com.example.minecraft.Main".to_owned()));
    let classpath = launch_plan_argument_value(&plan.arguments, "-cp").expect("classpath exists");
    assert!(classpath
        .contains("cache/libraries/net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar"));
    assert!(classpath
        .contains("cache/libraries/net/fabricmc/intermediary/1.21.8/intermediary-1.21.8.jar"));
    assert!(classpath.contains("cache/libraries/org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"));
    assert!(classpath.contains("cache/versions/1.21.8/client.jar"));
}

#[test]
fn vanilla_download_plan_can_cache_version_metadata_json() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let mut plan = build_download_plan(&minecraft_details_fixture(), &directories)
        .expect("download plan should build");
    let version = resolve_minecraft_version(&minecraft_manifest_fixture(), Some("1.21.8"))
        .expect("version resolves");

    prepend_version_json_download_item(&mut plan, &version, &directories)
        .expect("version metadata item should prepend");

    let item = &plan.items[0];
    assert_eq!(item.kind, DownloadKind::VersionJson);
    assert_eq!(item.id, "version-json-1.21.8");
    assert_eq!(item.url, "https://example.invalid/1.21.8.json");
    assert_eq!(item.sha1.as_deref(), Some("version-sha"));
    assert_eq!(item.destination, "C:/cache/versions/1.21.8/1.21.8.json");
}

#[test]
fn offline_launch_plan_can_include_server_quick_join() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let settings = default_settings();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let server = ServerLaunchTarget {
        name: Some("The Cabin".to_owned()),
        address: "play.theboys.example".to_owned(),
        port: Some(25565),
    };

    let plan =
        build_offline_launch_plan_with_server("winterpack", &settings, &directories, Some(&server))
            .expect("plan builds");

    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| { pair[0] == "--server" && pair[1] == "play.theboys.example" }));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--port" && pair[1] == "25565"));
}

#[test]
fn explicit_server_quick_join_overrides_profile_default_server() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let settings = default_settings();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let server = ServerLaunchTarget {
        name: Some("Creative".to_owned()),
        address: "creative.theboys.example".to_owned(),
        port: Some(25566),
    };
    let profile = ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: None,
        last_played: Some("Yesterday".to_owned()),
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: Some(ServerLaunchTarget {
            name: Some("The Cabin".to_owned()),
            address: "play.theboys.example".to_owned(),
            port: Some(25565),
        }),
        java_runtime_override_path: None,
    };

    let plan =
        build_launch_plan_for_profile(&profile, &settings, &directories, None, Some(&server))
            .expect("plan builds");

    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--server" && pair[1] == "creative.theboys.example"));
    assert!(!plan
        .arguments
        .iter()
        .any(|argument| argument == "play.theboys.example"));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--port" && pair[1] == "25566"));
}

#[test]
fn offline_launch_plan_rejects_invalid_server_targets() {
    let settings = default_settings();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let server = ServerLaunchTarget {
        name: None,
        address: "bad address".to_owned(),
        port: Some(25565),
    };

    assert!(build_offline_launch_plan_with_server(
        "winterpack",
        &settings,
        &directories,
        Some(&server)
    )
    .is_err());
}

#[test]
fn server_quick_join_rejects_url_like_addresses() {
    let invalid_addresses = [
        "https://play.theboys.example",
        "play.theboys.example/lobby",
        "play.theboys.example?token=secret",
        "play.theboys.example#spawn",
        "player@play.theboys.example",
        "play.theboys.example%0A--demo",
        "play.theboys.example\n--demo",
    ];

    for address in invalid_addresses {
        let server = ServerLaunchTarget {
            name: None,
            address: address.to_owned(),
            port: Some(25565),
        };

        assert!(
            server_launch_arguments(&server).is_err(),
            "{address} should be rejected"
        );
    }
}

#[test]
fn server_quick_join_allows_common_host_forms() {
    let valid_addresses = [
        "play.theboys.example",
        "localhost",
        "127.0.0.1",
        "mc_server.internal",
        "[::1]",
    ];

    for address in valid_addresses {
        let server = ServerLaunchTarget {
            name: None,
            address: address.to_owned(),
            port: Some(25565),
        };

        let args = server_launch_arguments(&server).expect("server should be valid");
        assert_eq!(args[0], "--server");
        assert_eq!(args[1], address);
    }
}

#[test]
fn profile_default_server_rejects_url_like_addresses() {
    let mut profile = ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: Some(ServerLaunchTarget {
            name: Some("Bad".to_owned()),
            address: "https://play.theboys.example".to_owned(),
            port: Some(25565),
        }),
        java_runtime_override_path: None,
    };

    assert!(validate_profiles(std::slice::from_ref(&profile)).is_err());

    profile.default_server = Some(ServerLaunchTarget {
        name: Some("Good".to_owned()),
        address: "play.theboys.example".to_owned(),
        port: Some(25565),
    });
    validate_profiles(std::slice::from_ref(&profile)).expect("valid profile should pass");
}

#[test]
fn authenticated_launch_plan_uses_session_identity_and_token() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let settings = default_settings();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let session = MinecraftSession {
        username: "Builder".to_owned(),
        uuid: Uuid::parse_str("12345678-1234-5678-1234-567812345678").expect("uuid fixture"),
        access_token: "token-123".to_owned(),
    };

    let plan =
        build_authenticated_launch_plan("winterpack", &settings, &directories, &session, None)
            .expect("plan builds");

    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--username" && pair[1] == "Builder"));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| { pair[0] == "--uuid" && pair[1] == "12345678123456781234567812345678" }));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--accessToken" && pair[1] == "token-123"));
    assert_eq!(plan.offline_username, "Builder");
}

#[test]
fn authenticated_launch_plan_rejects_invalid_session() {
    let settings = default_settings();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let session = MinecraftSession {
        username: "bad name".to_owned(),
        uuid: Uuid::nil(),
        access_token: String::new(),
    };

    assert!(
        build_authenticated_launch_plan("winterpack", &settings, &directories, &session, None)
            .is_err()
    );
}

#[test]
fn stored_authenticated_launch_plan_uses_persisted_session_identity() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let settings = default_settings();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let now = current_unix_seconds();
    let stored_session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-123".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(now + 3600),
        microsoft_refresh_token: None,
        microsoft_client_id: None,
        microsoft_user_id: None,
        microsoft_scopes: None,
        stored_at_unix_seconds: now,
    };

    let plan = build_stored_authenticated_launch_plan(
        "winterpack",
        &settings,
        &directories,
        &stored_session,
        None,
    )
    .expect("stored session launch should build");

    // A saved Quick Join shortcut must never make normal desktop Play auto-connect.
    let mut profile = winterpack_profile_fixture();
    profile.default_server = Some(crate::multiplayer::parse("example.org:25570").unwrap());
    let directories = prepare_launcher_directories().unwrap();
    assert!(
        crate::desktop_launch_plan(&profile, &settings, &directories, &stored_session, None)
            .is_err()
    );
    let path =
        modloader_metadata_path("forge", &profile.game_version, &profile.id, &directories).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, generated_forge_version_json_fixture()).unwrap();
    let desktop = |server| {
        crate::desktop_launch_plan(&profile, &settings, &directories, &stored_session, server)
            .unwrap()
    };
    let menu = desktop(None);
    assert!(!menu
        .arguments
        .iter()
        .any(|a| a == "--server" || a == "--quickPlayMultiplayer"));
    let joined = desktop(profile.default_server.as_ref());
    assert!(joined
        .arguments
        .windows(2)
        .any(|args| args == ["--server", "example.org"]));
    assert!(joined
        .arguments
        .windows(2)
        .any(|args| args == ["--port", "25570"]));

    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--username" && pair[1] == "Builder"));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--accessToken" && pair[1] == "token-123"));
}

#[test]
fn stored_authenticated_launch_plan_rejects_expired_session() {
    let settings = default_settings();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let now = current_unix_seconds();
    let stored_session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-123".to_owned(),
        },
        account_id: None,
        expires_at_unix_seconds: Some(now.saturating_sub(1)),
        microsoft_refresh_token: None,
        microsoft_client_id: None,
        microsoft_user_id: None,
        microsoft_scopes: None,
        stored_at_unix_seconds: now.saturating_sub(3600),
    };

    assert!(build_stored_authenticated_launch_plan(
        "winterpack",
        &settings,
        &directories,
        &stored_session,
        None,
    )
    .is_err());
}

#[tokio::test]
async fn metadata_http_client_times_out_slow_metadata_endpoints() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("test server should bind");
    let address = listener
        .local_addr()
        .expect("test server should expose local address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("test server should accept");
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer);
        thread::sleep(Duration::from_millis(250));
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nversion='1'",
        );
    });

    let client = metadata_http_client_with_timeout(Duration::from_millis(50))
        .expect("metadata client should build");
    let error = client
        .get(format!("http://{address}/pack.toml"))
        .send()
        .await
        .expect_err("slow metadata endpoint should time out");
    server.join().expect("test server should finish");

    assert!(error.is_timeout(), "expected timeout error, got {error}");
}

#[test]
fn offline_uuid_seed_is_valid_deterministic_uuid() {
    let uuid = offline_uuid_seed("Player");

    assert_eq!(uuid, offline_uuid_seed("Player"));
    assert_eq!(uuid.len(), 32);
    assert!(Uuid::parse_str(&uuid).is_ok());
    assert_ne!(uuid, offline_uuid_seed("Builder"));
}

#[test]
fn offline_launch_plan_rejects_unknown_profiles() {
    let settings = default_settings();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    assert!(build_offline_launch_plan("missing", &settings, &directories).is_err());
}

#[test]
fn repair_operation_plan_has_ordered_progress_events() {
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: Vec::new(),
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let plan = build_repair_operation_plan("winterpack", &launch_plan);

    assert_eq!(plan.operation, LauncherOperation::RepairProfile);
    assert_eq!(plan.subject_id, "winterpack");
    assert_eq!(plan.events.len(), 5);
    assert_eq!(
        plan.events.first().map(|event| &event.kind),
        Some(&LauncherEventKind::Queued)
    );
    assert_eq!(
        plan.events.last().map(|event| &event.kind),
        Some(&LauncherEventKind::Completed)
    );
    assert_eq!(
        plan.events.last().and_then(|event| event.progress_percent),
        Some(100)
    );
    assert!(plan.events.windows(2).all(|pair| {
        pair[0].progress_percent.unwrap_or(0) <= pair[1].progress_percent.unwrap_or(0)
    }));
}

#[test]
fn launch_operation_plan_records_started_process() {
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: Vec::new(),
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let plan = build_launch_operation_plan(&launch_plan, 42);

    assert_eq!(plan.operation, LauncherOperation::LaunchProfile);
    assert_eq!(plan.subject_id, "winterpack");
    assert_eq!(plan.events.len(), 3);
    assert_eq!(
        plan.events.first().map(|event| &event.kind),
        Some(&LauncherEventKind::Queued)
    );
    assert_eq!(
        plan.events.last().map(|event| &event.kind),
        Some(&LauncherEventKind::Completed)
    );
    assert!(plan
        .events
        .last()
        .map(|event| event.message.contains("pid 42"))
        .unwrap_or(false));
    assert!(plan
        .events
        .last()
        .map(|event| event.message.contains("using java"))
        .unwrap_or(false));
    assert!(plan.events.windows(2).all(|pair| {
        pair[0].progress_percent.unwrap_or(0) <= pair[1].progress_percent.unwrap_or(0)
    }));
}

#[test]
fn launch_failed_operation_plan_records_spawn_error() {
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "missing-java".to_owned(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: Vec::new(),
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let plan = build_launch_failed_operation_plan(&launch_plan, "program not found");

    assert_eq!(plan.operation, LauncherOperation::LaunchProfile);
    assert_eq!(plan.subject_id, "winterpack");
    assert_eq!(plan.events.len(), 3);
    assert_eq!(
        plan.events.first().map(|event| &event.kind),
        Some(&LauncherEventKind::Queued)
    );
    assert_eq!(
        plan.events.last().map(|event| &event.kind),
        Some(&LauncherEventKind::Failed)
    );
    assert!(plan
        .events
        .last()
        .map(|event| event.message.contains("program not found"))
        .unwrap_or(false));
    assert!(plan
        .events
        .last()
        .map(|event| event.message.contains("using missing-java"))
        .unwrap_or(false));
    assert_eq!(
        plan.events.last().and_then(|event| event.progress_percent),
        Some(100)
    );
}

#[test]
fn launch_planning_failed_operation_plan_records_java_error() {
    let plan = build_launch_planning_failed_operation_plan(
        "modern-vanilla",
        Some("Modern Vanilla"),
        "Minecraft requires Java 21 or newer",
    );

    assert_eq!(plan.operation, LauncherOperation::LaunchProfile);
    assert_eq!(plan.subject_id, "modern-vanilla");
    assert_eq!(plan.events.len(), 3);
    assert!(plan
        .events
        .iter()
        .any(|event| event.message == "Launch queued for Modern Vanilla"));
    assert!(plan.events.iter().any(|event| {
        event.kind == LauncherEventKind::Failed
            && event
                .message
                .contains("Minecraft requires Java 21 or newer")
    }));
}

#[test]
fn managed_process_lifecycle_event_skips_running_output_updates() {
    let summary = ManagedProcessSummary {
        id: Uuid::new_v4(),
        process_id: 42,
        command: ProcessCommandSpec {
            executable: "java".to_owned(),
            args: Vec::new(),
            working_dir: "C:/data/profiles/winterpack".to_owned(),
            env: Vec::new(),
        },
        state: ManagedProcessState::Running,
        stop_requested: false,
        exit_code: None,
        started_at_unix_seconds: 10,
        exited_at_unix_seconds: None,
        runtime_seconds: 3,
        total_output_line_count: 1,
        dropped_output_line_count: 0,
        output: Vec::new(),
    };

    assert_eq!(managed_process_lifecycle_event(&summary), None);
}

#[test]
fn managed_process_lifecycle_event_records_exits() {
    let summary = ManagedProcessSummary {
        id: Uuid::new_v4(),
        process_id: 42,
        command: ProcessCommandSpec {
            executable: "java".to_owned(),
            args: Vec::new(),
            working_dir: "C:/data/profiles/winterpack".to_owned(),
            env: Vec::new(),
        },
        state: ManagedProcessState::Exited,
        stop_requested: false,
        exit_code: Some(7),
        started_at_unix_seconds: 10,
        exited_at_unix_seconds: Some(15),
        runtime_seconds: 5,
        total_output_line_count: 2,
        dropped_output_line_count: 0,
        output: Vec::new(),
    };

    let event = managed_process_lifecycle_event(&summary).expect("exit should record");

    assert_eq!(event.operation_id, summary.id);
    assert_eq!(event.operation, Some(LauncherOperation::ManagedProcess));
    assert_eq!(
        event.subject_id.as_deref(),
        Some(summary.id.to_string().as_str())
    );
    assert_eq!(event.kind, LauncherEventKind::Failed);
    assert!(event.message.contains("exit code 7"));
    assert_eq!(event.progress_percent, Some(100));
}

#[test]
fn managed_process_lifecycle_event_records_requested_stops_as_completed() {
    let summary = ManagedProcessSummary {
        id: Uuid::new_v4(),
        process_id: 42,
        command: ProcessCommandSpec {
            executable: "java".to_owned(),
            args: Vec::new(),
            working_dir: "C:/data/profiles/winterpack".to_owned(),
            env: Vec::new(),
        },
        state: ManagedProcessState::Exited,
        stop_requested: true,
        exit_code: Some(1),
        started_at_unix_seconds: 10,
        exited_at_unix_seconds: Some(15),
        runtime_seconds: 5,
        total_output_line_count: 2,
        dropped_output_line_count: 0,
        output: Vec::new(),
    };

    let event = managed_process_lifecycle_event(&summary).expect("stop should record");

    assert_eq!(event.kind, LauncherEventKind::Completed);
    assert!(event.message.contains("stopped after 5s"));
    assert!(!event.message.contains("exit code 1"));
}

#[test]
fn repair_profile_rejects_unknown_profiles() {
    assert!(repair_profile("missing-profile").is_err());
}

#[test]
fn repair_plan_does_not_require_java_runtime_selection() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    let profiles_path = profiles_path().expect("profiles path should resolve");
    save_profiles_to_path(
        &profiles_path,
        &[ProfileSummary {
            id: "modern-vanilla".to_owned(),
            name: "Modern Vanilla".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "1.21.8".to_owned(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }],
    )
    .expect("profile should save");

    let plan = plan_repair_profile("modern-vanilla")
        .expect("repair planning should not require Java runtime selection");

    assert_eq!(plan.operation, LauncherOperation::RepairProfile);
    assert_eq!(plan.subject_id, "modern-vanilla");
    assert_eq!(
        plan.events
            .first()
            .expect("setup plan should contain events")
            .message,
        "Setup queued for Modern Vanilla"
    );
    assert_eq!(
        plan.events
            .last()
            .expect("setup plan should contain events")
            .message,
        "Setup is ready to start."
    );
}
