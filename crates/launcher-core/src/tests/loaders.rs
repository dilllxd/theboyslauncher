use super::*;
use crate::downloads::sha1_hex;
use crate::launch::{
    build_launch_plan_for_profile, cached_minecraft_version_details_path,
    deduplicate_classpath_entries, minecraft_classpath,
};
use crate::loaders::{
    build_modloader_dependency_download_plan_from_metadata, load_cached_modloader_launch_metadata,
    modloader_metadata_path, parse_modloader_launch_metadata, ModloaderLaunchMetadata,
};
use crate::processors::{
    execute_modloader_installer_processor_plans_with_runner,
    execute_modloader_installer_processor_plans_with_runner_and_events,
    GeneratedModloaderVersionJson, ProcessCompletion,
};
use shared::{DownloadItem, DownloadKind, DownloadPlan, LauncherOperation};
use std::collections::HashMap;

#[test]
fn modloader_classpath_deduplicates_vanilla_library_entries() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let details = minecraft_details_fixture();
    let duplicate_library = "cache/libraries/com/example/core/1.0.0/core-1.0.0.jar";
    let metadata = ModloaderLaunchMetadata {
        main_class: "cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned(),
        classpath_entries: vec![
            duplicate_library.to_owned(),
            "cache/libraries/cpw/mods/bootstraplauncher/1.1.2/bootstraplauncher-1.1.2.jar"
                .to_owned(),
        ],
        jvm_arguments: Vec::new(),
        game_arguments: Vec::new(),
    };

    let classpath = minecraft_classpath(&details, &directories, Some(&metadata))
        .expect("classpath should build");
    let duplicate_count = classpath_entries(&classpath)
        .into_iter()
        .filter(|entry| *entry == duplicate_library)
        .count();

    assert_eq!(duplicate_count, 1);
}

#[test]
fn modloader_classpath_prefers_later_maven_artifact_versions() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let mut details = minecraft_details_fixture();
    details.libraries.push(MinecraftLibrary {
            name: "org.apache.logging.log4j:log4j-slf4j2-impl:2.22.1".to_owned(),
            downloads: MinecraftLibraryDownloads {
                artifact: Some(MinecraftDownloadArtifact {
                    path: "org/apache/logging/log4j/log4j-slf4j2-impl/2.22.1/log4j-slf4j2-impl-2.22.1.jar".to_owned(),
                    sha1: "sha1".to_owned(),
                    size: 1,
                    url: "https://libraries.minecraft.net/org/apache/logging/log4j/log4j-slf4j2-impl/2.22.1/log4j-slf4j2-impl-2.22.1.jar".to_owned(),
                }),
                classifiers: HashMap::new(),
            },
            natives: None,
            rules: Vec::new(),
        });
    let metadata = ModloaderLaunchMetadata {
            main_class: "cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned(),
            classpath_entries: vec![
                "C:/cache/libraries/org/apache/logging/log4j/log4j-slf4j2-impl/2.19.0/log4j-slf4j2-impl-2.19.0.jar"
                    .to_owned(),
            ],
            jvm_arguments: Vec::new(),
            game_arguments: Vec::new(),
        };

    let classpath = minecraft_classpath(&details, &directories, Some(&metadata))
        .expect("classpath should build");

    assert!(!classpath.contains("log4j-slf4j2-impl-2.19.0.jar"));
    assert!(classpath.contains("log4j-slf4j2-impl-2.22.1.jar"));
}

#[test]
fn modloader_classpath_keeps_classified_maven_artifacts() {
    let mut entries = vec![
        "C:/cache/libraries/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar".to_owned(),
        "C:/cache/libraries/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar".to_owned(),
    ];

    deduplicate_classpath_entries(&mut entries);

    assert!(entries
        .iter()
        .any(|entry| entry.ends_with("lwjgl-3.3.3.jar")));
    assert!(entries
        .iter()
        .any(|entry| entry.ends_with("lwjgl-3.3.3-natives-windows.jar")));
}

#[test]
fn forge_installer_metadata_feeds_dependencies_and_launch_plan() {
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
    let installer_path = root
        .path()
        .join("cache")
        .join("modloaders")
        .join("forge")
        .join("1.21.8-52.0.1")
        .join("forge-installer.jar");
    fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
        .expect("installer dir should create");
    write_zip_archive(
        &installer_path,
        &[(
            "version.json",
            generated_forge_version_json_fixture().as_bytes(),
        )],
    );
    let profile = ProfileSummary {
        id: "forge-1218".to_owned(),
        name: "Forge 1.21.8".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let installer_plan = DownloadPlan {
            version_id: "forge-1218-forge".to_owned(),
            items: vec![DownloadItem {
                id: "forge-installer-1.21.8-52.0.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };

    let extraction =
        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
            .expect("installer metadata should extract")
            .expect("forge installer should produce metadata operation");
    assert!(extraction
        .events
        .iter()
        .any(|event| event.message.contains("Cached forge launch metadata")));

    let dependency_plan =
        build_modloader_dependency_download_plan_for_profile(&profile, &directories)
            .expect("dependency plan should build")
            .expect("forge dependencies should exist");
    assert!(dependency_plan.items.iter().any(|item| {
            item.url == "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar"
                && item.destination.ends_with("cache/libraries/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar")
        }));

    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    let plan = build_launch_plan_for_profile(&profile, &settings, &directories, None, None)
        .expect("cached Forge launch plan should build");

    assert!(plan
        .arguments
        .contains(&"cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned()));
    assert!(plan.arguments.contains(&"--launchTarget".to_owned()));
    assert!(plan.arguments.contains(&"forgeclient".to_owned()));
    assert!(plan
        .arguments
        .contains(&"-Dforge.logging.console.level=info".to_owned()));
    assert!(plan
        .arguments
        .iter()
        .any(|arg| arg.ends_with("cache/libraries") && arg.starts_with("-DlibraryDirectory=")));
    let classpath_separator = if cfg!(windows) { ";" } else { ":" };
    assert!(plan.arguments.iter().any(|arg| {
        arg.starts_with("-DlegacyClassPath=")
            && arg.contains(&format!("example/example.jar{classpath_separator}"))
            && arg.ends_with("cache/libraries/other/other.jar")
            && !arg.contains("${")
    }));
    assert!(plan
        .arguments
        .windows(2)
        .any(|pair| pair[0] == "--fml.mcVersion" && pair[1] == "1.21.8"));
    let classpath = launch_plan_argument_value(&plan.arguments, "-cp").expect("classpath exists");
    assert!(classpath.contains(
        "cache/libraries/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar"
    ));
}

#[test]
fn forge_install_profile_preserves_client_processors_in_cached_metadata() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let installer_path = root
        .path()
        .join("cache")
        .join("modloaders")
        .join("forge")
        .join("1.21.8-52.0.1")
        .join("forge-installer.jar");
    fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
        .expect("installer dir should create");
    write_zip_archive(
        &installer_path,
        &[(
            "install_profile.json",
            generated_forge_install_profile_json_fixture().as_bytes(),
        )],
    );
    let profile = ProfileSummary {
        id: "forge-1218".to_owned(),
        name: "Forge 1.21.8".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let installer_plan = DownloadPlan {
            version_id: "forge-1218-forge".to_owned(),
            items: vec![DownloadItem {
                id: "forge-installer-1.21.8-52.0.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };

    let extraction =
        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
            .expect("installer metadata should extract")
            .expect("forge installer should produce metadata operation");

    assert!(extraction.events.iter().any(|event| event
        .message
        .contains("Discovered 2 client forge installer processors")));
    let metadata_path = modloader_metadata_path("forge", "1.21.8", &profile.id, &directories)
        .expect("metadata path should build");
    let metadata = fs::read_to_string(metadata_path).expect("metadata should write");
    let cached =
        serde_json::from_str::<GeneratedModloaderVersionJson>(&metadata).expect("metadata parses");
    assert_eq!(cached.installer_processors.len(), 2);
    assert!(cached
        .installer_processors
        .iter()
        .any(|processor| processor.jar.as_deref()
            == Some("net.minecraftforge:installertools:1.4.0")
            && processor.sides.is_empty()));
    assert!(cached
        .installer_processors
        .iter()
        .any(|processor| processor.jar.as_deref()
            == Some("net.minecraftforge:binarypatcher:1.1.1")
            && processor
                .sides
                .iter()
                .any(|side| side.eq_ignore_ascii_case("client"))));
    assert!(!cached
        .installer_processors
        .iter()
        .any(|processor| processor.jar.as_deref() == Some("net.minecraftforge:server-only:1.0.0")));
    let launch_metadata = load_cached_modloader_launch_metadata(&profile, &directories)
        .expect("cached Forge launch metadata should read")
        .expect("Forge launch metadata should exist");
    assert!(!launch_metadata
        .classpath_entries
        .iter()
        .any(|entry| entry.contains("installertools")));
    assert!(!launch_metadata
        .classpath_entries
        .iter()
        .any(|entry| entry.contains("binarypatcher")));
    let dependency_plan =
        build_modloader_dependency_download_plan_for_profile(&profile, &directories)
            .expect("dependency plan should build")
            .expect("forge dependencies should exist");
    assert!(dependency_plan.items.iter().any(|item| {
            item.url == "https://maven.minecraftforge.net/net/minecraftforge/installertools/1.4.0/installertools-1.4.0.jar"
                && item.destination.ends_with(
                    "cache/libraries/net/minecraftforge/installertools/1.4.0/installertools-1.4.0.jar",
                )
        }));
    assert!(dependency_plan.items.iter().any(|item| {
            item.url == "https://maven.minecraftforge.net/net/minecraftforge/binarypatcher/1.1.1/binarypatcher-1.1.1.jar"
                && item.destination.ends_with(
                    "cache/libraries/net/minecraftforge/binarypatcher/1.1.1/binarypatcher-1.1.1.jar",
                )
        }));
    assert!(!dependency_plan.items.iter().any(|item| {
        item.url.contains("server-only") || item.destination.contains("server-only")
    }));
}

#[test]
fn installer_with_version_json_preserves_top_level_install_profile_libraries() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let installer_path = root
        .path()
        .join("cache")
        .join("modloaders")
        .join("neoforge")
        .join("21.1.1")
        .join("neoforge-installer.jar");
    fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
        .expect("installer dir should create");
    write_zip_archive(
        &installer_path,
        &[
            (
                "version.json",
                generated_neoforge_version_json_fixture().as_bytes(),
            ),
            (
                "install_profile.json",
                generated_neoforge_install_profile_with_top_level_libraries_fixture().as_bytes(),
            ),
        ],
    );
    let profile = ProfileSummary {
        id: "neoforge-1211".to_owned(),
        name: "NeoForge 1.21.1".to_owned(),
        loader: ModLoader::Neoforge,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let installer_plan = DownloadPlan {
            version_id: "neoforge-1211-neoforge".to_owned(),
            items: vec![DownloadItem {
                id: "neoforge-installer-21.1.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };

    extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
        .expect("installer metadata should extract")
        .expect("neoforge installer should produce metadata operation");
    let metadata_path = modloader_metadata_path("neoforge", "1.21.1", &profile.id, &directories)
        .expect("metadata path should build");
    let metadata = fs::read_to_string(metadata_path).expect("metadata should write");
    let cached =
        serde_json::from_str::<GeneratedModloaderVersionJson>(&metadata).expect("metadata parses");
    assert!(cached
        .libraries
        .iter()
        .any(|library| library.name == "net.neoforged:neoforge:21.1.1:universal"));
    let launch_metadata = load_cached_modloader_launch_metadata(&profile, &directories)
        .expect("cached NeoForge launch metadata should read")
        .expect("NeoForge launch metadata should exist");
    assert_eq!(
        launch_metadata.main_class,
        "cpw.mods.bootstraplauncher.BootstrapLauncher"
    );
    assert!(
        !launch_metadata.classpath_entries.iter().any(|entry| {
            entry.ends_with("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar")
        }),
        "NeoForge universal jar must be downloaded but excluded from the runtime classpath"
    );
    assert!(!launch_metadata
        .jvm_arguments
        .iter()
        .any(|argument| match argument {
            MinecraftArgument::String(value) => {
                value.contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar")
            }
            MinecraftArgument::Object(object) => match &object.value {
                MinecraftArgumentValue::String(value) =>
                    value.contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar"),
                MinecraftArgumentValue::List(values) => values.iter().any(|value| {
                    value.contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar")
                }),
            },
        }));
    assert!(launch_metadata
        .jvm_arguments
        .iter()
        .any(|argument| matches!(
            argument,
            MinecraftArgument::String(value)
                if value == "-DignoreList=neoforge-21.1.1-universal.jar"
        )));

    let dependency_plan =
        build_modloader_dependency_download_plan_for_profile(&profile, &directories)
            .expect("dependency plan should build")
            .expect("neoforge dependencies should exist");
    assert!(dependency_plan.items.iter().any(|item| {
            item.url == "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar"
                && item.destination.ends_with(
                    "cache/libraries/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar",
                )
        }));
}

#[test]
fn forge_installer_processor_plan_substitutes_client_arguments() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let installer_path = root
        .path()
        .join("cache")
        .join("modloaders")
        .join("forge")
        .join("1.21.8-52.0.1")
        .join("forge-installer.jar");
    fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
        .expect("installer dir should create");
    write_zip_archive(
        &installer_path,
        &[(
            "install_profile.json",
            generated_forge_install_profile_json_fixture().as_bytes(),
        )],
    );
    let profile = ProfileSummary {
        id: "forge-1218".to_owned(),
        name: "Forge 1.21.8".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let installer_plan = DownloadPlan {
            version_id: "forge-1218-forge".to_owned(),
            items: vec![DownloadItem {
                id: "forge-installer-1.21.8-52.0.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };
    extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
        .expect("installer metadata should extract")
        .expect("forge installer should produce metadata operation");
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };

    let processors =
        build_modloader_installer_processor_plan_for_profile(&profile, &settings, &directories)
            .expect("processor plan should build")
            .expect("forge processor plan should exist");

    assert_eq!(processors.len(), 2);
    assert!(processors.iter().all(|processor| !processor
        .args
        .iter()
        .any(|arg| arg.contains('{') || arg.contains('}'))));
    assert!(processors[0].executable_jar.ends_with(
        "cache/libraries/net/minecraftforge/installertools/1.4.0/installertools-1.4.0.jar"
    ));
    assert!(processors[0]
        .args
        .iter()
        .any(|arg| arg.ends_with("cache/versions/1.21.8/client.jar")));
    let binary_patcher = &processors[1];
    assert!(binary_patcher.classpath.iter().any(|entry| entry.ends_with(
        "cache/libraries/net/minecraftforge/binarypatcher/1.1.1/binarypatcher-1.1.1.jar"
    )));
    assert!(binary_patcher.args.iter().any(|arg| {
        arg.ends_with("cache/modloaders/forge/1.21.8/processor-outputs/binpatched.jar")
    }));
    assert_eq!(
        binary_patcher
            .expected_outputs
            .values()
            .next()
            .map(String::as_str),
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    );
}

#[test]
fn forge_installer_processor_command_specs_read_cached_jar_main_classes() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let installer_path = root
        .path()
        .join("cache")
        .join("modloaders")
        .join("forge")
        .join("1.21.8-52.0.1")
        .join("forge-installer.jar");
    fs::create_dir_all(installer_path.parent().expect("installer path has parent"))
        .expect("installer dir should create");
    write_zip_archive(
        &installer_path,
        &[(
            "install_profile.json",
            generated_forge_install_profile_json_fixture().as_bytes(),
        )],
    );
    write_jar_with_main_class(
        &root.path().join(
            "cache/libraries/net/minecraftforge/installertools/1.4.0/installertools-1.4.0.jar",
        ),
        "net.minecraftforge.installertools.ConsoleTool",
    );
    write_jar_with_main_class(
        &root
            .path()
            .join("cache/libraries/net/minecraftforge/binarypatcher/1.1.1/binarypatcher-1.1.1.jar"),
        "net.minecraftforge.binarypatcher.ConsoleTool",
    );
    let profile = ProfileSummary {
        id: "forge-1218".to_owned(),
        name: "Forge 1.21.8".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let installer_plan = DownloadPlan {
            version_id: "forge-1218-forge".to_owned(),
            items: vec![DownloadItem {
                id: "forge-installer-1.21.8-52.0.1".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1-installer.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&installer_path),
            }],
        };
    extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
        .expect("installer metadata should extract")
        .expect("forge installer should produce metadata operation");
    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };

    let specs = build_modloader_installer_processor_command_specs_for_profile(
        &profile,
        &settings,
        &directories,
    )
    .expect("processor command specs should build")
    .expect("forge processor command specs should exist");

    assert_eq!(specs.len(), 2);
    assert_eq!(specs[0].args[0], "-cp");
    assert!(specs[0].args[1].contains("installertools-1.4.0.jar"));
    assert_eq!(
        specs[0].args[2],
        "net.minecraftforge.installertools.ConsoleTool"
    );
    assert!(specs[0].args.iter().any(|arg| arg == "--task"));
    assert_eq!(
        specs[1].args[2],
        "net.minecraftforge.binarypatcher.ConsoleTool"
    );
    assert!(specs[1].args.iter().any(|arg| {
        arg.ends_with("cache/modloaders/forge/1.21.8/processor-outputs/binpatched.jar")
    }));
    assert_eq!(specs[0].env[0].key, "THEBOYSLAUNCHER_MODLOADER_PROCESSOR");
}

#[test]
fn modloader_processor_command_spec_rejects_missing_main_class() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let jar_path = root.path().join("processor.jar");
    write_zip_archive(
        &jar_path,
        &[(
            "META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\r\n".as_slice(),
        )],
    );
    let processor = ModloaderInstallerProcessorPlan {
        executable: "java".to_owned(),
        executable_jar: display_path(&jar_path),
        classpath: vec![display_path(&jar_path)],
        args: Vec::new(),
        working_dir: display_path(root.path()),
        expected_outputs: BTreeMap::new(),
    };

    let error = build_modloader_installer_processor_command_spec(&processor)
        .expect_err("missing Main-Class should fail");

    assert!(error.to_string().contains("Main-Class"));
}

#[test]
fn modloader_processor_command_spec_rejects_missing_classpath_entries() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let jar_path = root.path().join("processor.jar");
    let missing_classpath = root.path().join("missing-dependency.jar");
    write_jar_with_main_class(&jar_path, "example.Processor");
    let processor = ModloaderInstallerProcessorPlan {
        executable: "java".to_owned(),
        executable_jar: display_path(&jar_path),
        classpath: vec![display_path(&jar_path), display_path(&missing_classpath)],
        args: Vec::new(),
        working_dir: display_path(root.path()),
        expected_outputs: BTreeMap::new(),
    };

    let error = build_modloader_installer_processor_command_spec(&processor)
        .expect_err("missing classpath dependency should fail");

    assert!(error
        .to_string()
        .contains("modloader processor classpath entry"));
    assert!(error
        .to_string()
        .contains("Set up the profile files before running installer processors"));
}

#[test]
fn modloader_processor_command_spec_accepts_existing_classpath_entries() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let jar_path = root.path().join("processor.jar");
    let dependency_path = root.path().join("dependency.jar");
    write_jar_with_main_class(&jar_path, "example.Processor");
    write_jar_with_main_class(&dependency_path, "example.Dependency");
    let processor = ModloaderInstallerProcessorPlan {
        executable: "java".to_owned(),
        executable_jar: display_path(&jar_path),
        classpath: vec![display_path(&jar_path), display_path(&dependency_path)],
        args: Vec::new(),
        working_dir: display_path(root.path()),
        expected_outputs: BTreeMap::new(),
    };

    let spec = build_modloader_installer_processor_command_spec(&processor)
        .expect("complete classpath should build");

    assert_eq!(spec.args[0], "-cp");
    assert!(spec.args[1].contains("processor.jar"));
    assert!(spec.args[1].contains("dependency.jar"));
    assert_eq!(spec.args[2], "example.Processor");
}

#[test]
fn modloader_processor_executor_runs_in_order_and_verifies_outputs() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let first_jar = root.path().join("first.jar");
    let second_jar = root.path().join("second.jar");
    write_jar_with_main_class(&first_jar, "example.First");
    write_jar_with_main_class(&second_jar, "example.Second");
    let first_output = root.path().join("first-output.jar");
    let second_output = root.path().join("second-output.jar");
    let first_bytes = b"first processor output";
    let second_bytes = b"second processor output";
    let processors = vec![
        ModloaderInstallerProcessorPlan {
            executable: "java".to_owned(),
            executable_jar: display_path(&first_jar),
            classpath: vec![display_path(&first_jar)],
            args: vec!["--first".to_owned()],
            working_dir: display_path(root.path()),
            expected_outputs: BTreeMap::from([(
                display_path(&first_output),
                sha1_hex(first_bytes),
            )]),
        },
        ModloaderInstallerProcessorPlan {
            executable: "java".to_owned(),
            executable_jar: display_path(&second_jar),
            classpath: vec![display_path(&second_jar)],
            args: vec!["--second".to_owned()],
            working_dir: display_path(root.path()),
            expected_outputs: BTreeMap::from([(
                display_path(&second_output),
                sha1_hex(second_bytes),
            )]),
        },
    ];
    let mut seen_main_classes = Vec::new();

    let operation = execute_modloader_installer_processor_plans_with_runner(
        "forge-1218",
        &processors,
        |spec| {
            seen_main_classes.push(spec.args[2].clone());
            if spec.args[2] == "example.First" {
                fs::write(&first_output, first_bytes).expect("first output should write");
            } else {
                fs::write(&second_output, second_bytes).expect("second output should write");
            }
            Ok(ProcessCompletion::success())
        },
    )
    .expect("processors should execute");

    assert_eq!(seen_main_classes, vec!["example.First", "example.Second"]);
    assert_eq!(operation.operation, LauncherOperation::DownloadArtifacts);
    assert_eq!(operation.subject_id, "forge-1218");
    assert_eq!(
        operation.events.last().map(|event| &event.kind),
        Some(&LauncherEventKind::Completed)
    );
    assert!(operation
        .events
        .iter()
        .all(|event| event.operation == Some(LauncherOperation::DownloadArtifacts)));
}

#[test]
fn modloader_processor_executor_streams_events_as_processors_run() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let jar_path = root.path().join("processor.jar");
    write_jar_with_main_class(&jar_path, "example.Processor");
    let output_path = root.path().join("output.jar");
    let output_bytes = b"processor output";
    let processors = vec![ModloaderInstallerProcessorPlan {
        executable: "java".to_owned(),
        executable_jar: display_path(&jar_path),
        classpath: vec![display_path(&jar_path)],
        args: Vec::new(),
        working_dir: display_path(root.path()),
        expected_outputs: BTreeMap::from([(display_path(&output_path), sha1_hex(output_bytes))]),
    }];
    let streamed = std::cell::RefCell::new(Vec::new());

    let operation = execute_modloader_installer_processor_plans_with_runner_and_events(
        "forge-1218",
        &processors,
        |_spec| {
            assert_eq!(
                streamed
                    .borrow()
                    .last()
                    .map(|event: &LauncherEvent| &event.kind),
                Some(&LauncherEventKind::Planning)
            );
            fs::write(&output_path, output_bytes).expect("output should write");
            Ok(ProcessCompletion::success())
        },
        |event| {
            streamed.borrow_mut().push(event);
            Ok(())
        },
    )
    .expect("processors should execute");

    let streamed = streamed.into_inner();
    assert_eq!(operation.events, streamed);
    assert_eq!(
        streamed.iter().map(|event| &event.kind).collect::<Vec<_>>(),
        vec![
            &LauncherEventKind::Queued,
            &LauncherEventKind::Planning,
            &LauncherEventKind::Verifying,
            &LauncherEventKind::Completed,
        ]
    );
}

#[test]
fn modloader_processor_executor_rejects_output_hash_mismatch() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let jar_path = root.path().join("processor.jar");
    write_jar_with_main_class(&jar_path, "example.Processor");
    let output_path = root.path().join("output.jar");
    let processors = vec![ModloaderInstallerProcessorPlan {
        executable: "java".to_owned(),
        executable_jar: display_path(&jar_path),
        classpath: vec![display_path(&jar_path)],
        args: Vec::new(),
        working_dir: display_path(root.path()),
        expected_outputs: BTreeMap::from([(
            display_path(&output_path),
            "0000000000000000000000000000000000000000".to_owned(),
        )]),
    }];

    let error = execute_modloader_installer_processor_plans_with_runner(
        "forge-1218",
        &processors,
        |_spec| {
            fs::write(&output_path, b"unexpected bytes").expect("output should write");
            Ok(ProcessCompletion::success())
        },
    )
    .expect_err("hash mismatch should fail");

    assert!(error.to_string().contains("sha1 mismatch"));
}

#[test]
fn modloader_processor_executor_streams_failed_event_before_error() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let jar_path = root.path().join("processor.jar");
    write_jar_with_main_class(&jar_path, "example.Processor");
    let processors = vec![ModloaderInstallerProcessorPlan {
        executable: "java".to_owned(),
        executable_jar: display_path(&jar_path),
        classpath: vec![display_path(&jar_path)],
        args: Vec::new(),
        working_dir: display_path(root.path()),
        expected_outputs: BTreeMap::new(),
    }];
    let mut streamed = Vec::new();

    let error = execute_modloader_installer_processor_plans_with_runner_and_events(
        "forge-1218",
        &processors,
        |_spec| {
            Ok(ProcessCompletion::failure(
                42,
                "processor stdout line",
                "processor stderr line",
            ))
        },
        |event| {
            streamed.push(event);
            Ok(())
        },
    )
    .expect_err("non-zero exit should fail");

    assert!(error.to_string().contains("exited with code 42"));
    assert!(error.to_string().contains("processor stderr line"));
    assert!(error.to_string().contains("processor stdout line"));
    assert_eq!(
        streamed.last().map(|event| &event.kind),
        Some(&LauncherEventKind::Failed)
    );
    assert_eq!(
        streamed
            .last()
            .and_then(|event| event.subject_id.as_deref()),
        Some("forge-1218")
    );
    let failed_message = streamed
        .last()
        .map(|event| event.message.as_str())
        .unwrap_or_default();
    assert!(failed_message.contains("exited with code 42"));
    assert!(failed_message.contains("processor stderr line"));
    assert!(failed_message.contains("processor stdout line"));
}

#[test]
fn modloader_metadata_builds_dependency_download_plan() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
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

    let plan = build_modloader_dependency_download_plan_from_metadata(
        &profile,
        fabric_loader_metadata_fixture(),
        &directories,
    )
    .expect("dependency plan should build");

    assert_eq!(plan.version_id, "fabric-1218-fabric-dependencies");
    assert!(plan.items.iter().any(|item| item.id
            == "modloader-library-net-fabricmc-fabric-loader-0-19-3"
            && item.kind == DownloadKind::Library
            && item.url
                == "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar"
            && item.destination
                == "C:/cache/libraries/net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar"));
    assert!(plan.items.iter().any(|item| {
        item.url
            == "https://maven.fabricmc.net/net/fabricmc/intermediary/1.21.8/intermediary-1.21.8.jar"
    }));
    assert!(plan.items.iter().any(|item| item.url
        == "https://maven.fabricmc.net/org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"
        && item.sha1.as_deref() == Some("ada2141c0cc52ee8f5c48cd5fa4ce0e794f22236")
        && item.sha256.as_deref()
            == Some("ed825d10ab1399c8c0cb669e688cf0c8c82629b4c8399b58352b68e92ca10fcb")
        && item.size == Some(126151)));
}

#[test]
fn quilt_coordinate_metadata_uses_maven_artifacts_without_stale_metadata_hashes() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "quilt-1201".to_owned(),
        name: "Quilt 1.20.1".to_owned(),
        loader: ModLoader::Quilt,
        game_version: "1.20.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };

    let plan = build_modloader_dependency_download_plan_from_metadata(
        &profile,
        r#"{
              "loader": {
                "maven": "org.quiltmc:quilt-loader:0.26.0",
                "file_size": 1857031,
                "hashes": { "sha1": "4ea3d451fe820745b3e993cc53b3164035ff2ba1" }
              },
              "hashed": {
                "maven": "org.quiltmc:hashed:1.20.1",
                "file_size": 798778,
                "hashes": {
                  "sha1": "24d6332c2ed45545c8c8622ecb14ccc3022cb873",
                  "sha256": "d330b9d6bc63d865667c51346a8a7ead0a42b71ab47c8a7257a2b257af652881"
                }
              },
              "intermediary": { "maven": "net.fabricmc:intermediary:1.20.1" },
              "launcherMeta": {
                "libraries": { "client": [], "common": [] },
                "mainClass": {
                  "client": "org.quiltmc.loader.impl.launch.knot.KnotClient"
                }
              }
            }"#,
        &directories,
    )
    .expect("Quilt dependency plan should build");

    let hashed = plan
        .items
        .iter()
        .find(|item| item.id == "modloader-library-org-quiltmc-hashed-1-20-1")
        .expect("hashed jar should be planned");
    assert_eq!(hashed.sha1, None);
    assert_eq!(hashed.sha256, None);
    assert_eq!(
        hashed.url,
        "https://maven.quiltmc.org/repository/release/org/quiltmc/hashed/1.20.1/hashed-1.20.1.jar"
    );
    let loader = plan
        .items
        .iter()
        .find(|item| item.id == "modloader-library-org-quiltmc-quilt-loader-0-26-0")
        .expect("Quilt loader jar should be planned");
    assert_eq!(loader.sha1, None);
    assert_eq!(loader.sha256, None);
    assert_eq!(
            loader.url,
            "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-loader/0.26.0/quilt-loader-0.26.0.jar"
        );
}

#[test]
fn modloader_metadata_accepts_string_main_class() {
    let metadata = parse_modloader_launch_metadata(
        &ModLoader::Fabric,
        r#"[
              {
                "loader": { "maven": "net.fabricmc:fabric-loader:0.16.14" },
                "intermediary": { "maven": "net.fabricmc:intermediary:1.21.1" },
                "launcherMeta": {
                  "libraries": { "client": [], "common": [] },
                  "mainClass": "net.minecraft.launchwrapper.Launch"
                }
              }
            ]"#,
        "C:/cache",
    )
    .expect("string mainClass metadata should parse");

    assert_eq!(metadata.main_class, "net.minecraft.launchwrapper.Launch");
}

#[test]
fn modloader_metadata_accepts_single_entry_response() {
    let metadata = parse_modloader_launch_metadata(
        &ModLoader::Quilt,
        r#"{
              "loader": {
                "maven": "org.quiltmc:quilt-loader:0.26.0",
                "file_size": 1857031,
                "hashes": { "sha1": "4ea3d451fe820745b3e993cc53b3164035ff2ba1" }
              },
              "hashed": { "maven": "org.quiltmc:hashed:1.20.1" },
              "intermediary": { "maven": "net.fabricmc:intermediary:1.20.1" },
              "launcherMeta": {
                "libraries": {
                  "client": [],
                  "common": [{ "name": "org.quiltmc:quilt-json5:1.0.4+final" }]
                },
                "mainClass": {
                  "client": "org.quiltmc.loader.impl.launch.knot.KnotClient"
                }
              }
            }"#,
        "C:/cache",
    )
    .expect("single-entry metadata should parse");

    assert_eq!(
        metadata.main_class,
        "org.quiltmc.loader.impl.launch.knot.KnotClient"
    );
    assert!(metadata.classpath_entries.iter().any(|entry| {
        entry.ends_with("org/quiltmc/quilt-loader/0.26.0/quilt-loader-0.26.0.jar")
    }));
}

#[test]
fn direct_pack_file_plan_skips_packwiz_metafiles() {
    let source = DownloadPlan {
        version_id: "winterpack".to_owned(),
        items: vec![
            DownloadItem {
                id: "packwiz-manifest".to_owned(),
                kind: DownloadKind::PackFile,
                url: "https://packs.example/winterpack/pack.toml".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: "C:/data/profiles/winterpack/pack.toml".to_owned(),
            },
            DownloadItem {
                id: "packwiz-index".to_owned(),
                kind: DownloadKind::PackFile,
                url: "https://packs.example/winterpack/index.toml".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: "C:/data/profiles/winterpack/index.toml".to_owned(),
            },
            DownloadItem {
                id: "direct-config".to_owned(),
                kind: DownloadKind::PackFile,
                url: "https://packs.example/winterpack/config/example.toml".to_owned(),
                sha1: None,
                sha256: Some(
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                ),
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: "C:/data/profiles/winterpack/config/example.toml".to_owned(),
            },
            DownloadItem {
                id: "modrinth-metafile".to_owned(),
                kind: DownloadKind::PackFile,
                url: "https://packs.example/winterpack/mods/example.pw.toml".to_owned(),
                sha1: None,
                sha256: Some(
                    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
                ),
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: "C:/data/profiles/winterpack/mods/example.jar".to_owned(),
            },
            DownloadItem {
                id: "fabric-loader".to_owned(),
                kind: DownloadKind::ModLoaderMetadata,
                url: "https://meta.fabricmc.net/v2/versions/loader/1.21.8".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: "C:/cache/modloaders/fabric-loader/1.21.8/metadata.json".to_owned(),
            },
        ],
    };

    let direct = direct_pack_file_download_plan(&source)
        .expect("direct plan should build")
        .expect("direct pack files exist");

    assert_eq!(direct.version_id, "winterpack-direct-pack-files");
    assert_eq!(direct.items.len(), 3);
    assert!(direct
        .items
        .iter()
        .any(|item| item.id == "packwiz-manifest"));
    assert!(direct.items.iter().any(|item| item.id == "packwiz-index"));
    assert!(direct.items.iter().any(|item| item.id == "direct-config"));
    assert!(!direct
        .items
        .iter()
        .any(|item| item.id == "modrinth-metafile"));
}

#[test]
fn packs_on_the_same_minecraft_release_keep_separate_loader_versions() {
    let root = tempfile::tempdir().unwrap();
    let dirs = LauncherDirectories {
        cache_dir: display_path(root.path()),
        data_dir: String::new(),
        config_dir: String::new(),
        log_dir: String::new(),
    };
    let first = ProfileSummary {
        loader: ModLoader::Neoforge,
        game_version: "1.21.1".into(),
        ..winterpack_profile_fixture()
    };
    let second = ProfileSummary {
        id: "second".into(),
        ..first.clone()
    };
    for (p, v) in [(&first, "21.1.265"), (&second, "21.1.215")] {
        let path = modloader_metadata_path("neoforge", "1.21.1", &p.id, &dirs).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let metadata = serde_json::json!({"mainClass":"test.Main","libraries":[{"name":"example:loader","downloads":{"artifact":{"path":format!("loader/{v}.jar"),"url":"https://example.invalid","sha1":"test","size":1}}}]});
        fs::write(path, metadata.to_string()).unwrap();
    }
    for (p, v) in [(&first, "21.1.265"), (&second, "21.1.215")] {
        let entry = load_cached_modloader_launch_metadata(p, &dirs)
            .unwrap()
            .unwrap();
        let plan = build_modloader_dependency_download_plan_for_profile(p, &dirs)
            .unwrap()
            .unwrap();
        assert!(entry.classpath_entries[0].ends_with(&format!("loader/{v}.jar")));
        assert_eq!(entry.classpath_entries[0], plan.items[0].destination);
    }
}

#[test]
fn saved_pack_with_missing_java_uses_automatic_runtime_for_play() {
    let _java = JavaRuntimeDiscoveryGuard::java_8();
    let root = tempfile::tempdir().unwrap();
    let profile = ProfileSummary {
        game_version: "1.8.9".into(),
        java_runtime_override_path: Some(display_path(&root.path().join("missing-java"))),
        ..winterpack_profile_fixture()
    };
    assert!(
        crate::available_profile_java_path(profile.java_runtime_override_path.as_deref()).is_none()
    );
    assert!(crate::java::select_java_executable_for_profile_launch(
        &profile,
        &crate::default_settings(),
        8
    )
    .is_ok());
}

#[test]
fn launchwrapper_forge_uses_published_coordinate_and_client_libraries() {
    let _java = JavaRuntimeDiscoveryGuard::java_21();
    let root = tempfile::tempdir().unwrap();
    let dirs = LauncherDirectories {
        cache_dir: display_path(root.path()),
        data_dir: String::new(),
        config_dir: String::new(),
        log_dir: String::new(),
    };
    let profile = ProfileSummary {
        game_version: "1.8.9".into(),
        ..winterpack_profile_fixture()
    };
    let plan = build_modloader_download_plan_for_profile_with_loader_version(
        &profile,
        Some("11.15.1.2318"),
        &dirs,
    )
    .unwrap();
    let installer = &plan.items[0];
    assert!(installer
        .url
        .ends_with("/1.8.9-11.15.1.2318-1.8.9/forge-1.8.9-11.15.1.2318-1.8.9-installer.jar"));
    let fixture = serde_json::json!({"versionInfo":{
        "mainClass":"net.minecraft.launchwrapper.Launch",
        "minecraftArguments":"--username ignored --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker",
        "libraries":[{"name":"net.minecraftforge:forge:1.8.9-11.15.1.2318-1.8.9","url":"https://maven.minecraftforge.net/"},
        {"name":"net.minecraft:launchwrapper:1.12"},{"name":"server:only:1","clientreq":false}]}});
    write_zip_archive(
        Path::new(&installer.destination),
        &[("install_profile.json", fixture.to_string().as_bytes())],
    );
    extract_modloader_installer_metadata_for_profile(&profile, &plan, &dirs).unwrap();
    let deps = build_modloader_dependency_download_plan_for_profile(&profile, &dirs)
        .unwrap()
        .unwrap();
    // LaunchWrapper needs Java 8 for Play, but has no Java setup steps.
    assert!(build_modloader_installer_processor_plan_for_profile(
        &profile,
        &crate::default_settings(),
        &dirs
    )
    .unwrap()
    .unwrap()
    .is_empty());
    assert_eq!(deps.items.len(), 2);
    assert!(deps.items[0].url.ends_with("-universal.jar"));
    assert!(deps.items[1]
        .url
        .starts_with("https://libraries.minecraft.net/"));
    let meta = load_cached_modloader_launch_metadata(&profile, &dirs)
        .unwrap()
        .unwrap();
    assert_eq!(meta.classpath_entries[0], deps.items[0].destination);
    assert_eq!(
        meta.game_arguments,
        vec![
            MinecraftArgument::String("--tweakClass".into()),
            MinecraftArgument::String("net.minecraftforge.fml.common.launcher.FMLTweaker".into())
        ]
    );
}

#[test]
fn forge_bundled_runtime_is_verified_and_never_requested_over_http() {
    let root = tempfile::tempdir().unwrap();
    let dirs = LauncherDirectories {
        cache_dir: display_path(root.path()),
        data_dir: String::new(),
        config_dir: String::new(),
        log_dir: String::new(),
    };
    let profile = ProfileSummary {
        game_version: "1.12.2".into(),
        ..winterpack_profile_fixture()
    };
    let plan = build_modloader_download_plan_for_profile_with_loader_version(
        &profile,
        Some("14.23.5.2860"),
        &dirs,
    )
    .unwrap();
    let path = "net/minecraftforge/forge/1.12.2-14.23.5.2860/forge-1.12.2-14.23.5.2860.jar";
    let dest = root.path().join("libraries").join(path);
    let fixture = serde_json::json!({"mainClass":"net.minecraft.launchwrapper.Launch","libraries":[
        {"name":"net.minecraftforge:forge:1.12.2-14.23.5.2860","downloads":{"artifact":{"path":path,"url":"","size":4,"sha1":sha1_hex(b"good")}}},
        {"name":"example:other:1","downloads":{"artifact":{"path":"other.jar","url":"https://example.invalid/other.jar","size":4,"sha1":"test"}}}
    ]});
    for bytes in [b"good", b"nope"] {
        write_zip_archive(
            Path::new(&plan.items[0].destination),
            &[
                ("version.json", fixture.to_string().as_bytes()),
                (&format!("maven/{path}"), bytes),
            ],
        );
        let result = extract_modloader_installer_metadata_for_profile(&profile, &plan, &dirs);
        assert_eq!(result.is_ok(), bytes == b"good");
        assert_eq!(fs::read(&dest).unwrap(), b"good");
    }
    let deps = build_modloader_dependency_download_plan_for_profile(&profile, &dirs)
        .unwrap()
        .unwrap();
    assert_eq!(deps.items.len(), 1);
    assert_eq!(deps.items[0].url, "https://example.invalid/other.jar");
}
