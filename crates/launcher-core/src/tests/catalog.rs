use super::*;
use crate::packwiz::build_curated_pack_file_download_plan_from_entry;
use shared::{LauncherOperation, ServerLaunchTarget};

#[test]
fn snapshot_contains_local_launcher_data_without_demo_friends() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    seed_profiles_for_current_env(&demo_profiles());

    let snapshot = bootstrap_snapshot().expect("snapshot should build");

    assert_eq!(snapshot.settings.max_memory_mb, 6144);
    assert_eq!(
        snapshot.directories.data_dir,
        display_path(&root.path().join("data"))
    );
    assert!(snapshot.friends.is_empty());
    assert!(snapshot.packs.iter().any(|pack| pack.id == "winterpack"));
    assert!(snapshot
        .profiles
        .iter()
        .any(|profile| profile.id == "latest-release" && profile.loader == ModLoader::Vanilla));
}

#[test]
fn launcher_root_env_override_is_used_for_all_local_directories() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());

    let directories = prepare_launcher_directories().expect("directories should prepare");

    assert_eq!(
        directories.data_dir,
        display_path(&root.path().join("data"))
    );
    assert_eq!(
        directories.config_dir,
        display_path(&root.path().join("config"))
    );
    assert_eq!(
        directories.cache_dir,
        display_path(&root.path().join("cache"))
    );
    assert_eq!(directories.log_dir, display_path(&root.path().join("logs")));
    assert!(root.path().join("data").is_dir());
    assert!(root.path().join("config").is_dir());
    assert!(root.path().join("cache").is_dir());
    assert!(root.path().join("logs").is_dir());

    save_settings(&default_settings()).expect("settings should save under override");
    assert!(root.path().join("config/settings.json").is_file());

    load_profiles().expect("profiles should load under override");
    assert!(root.path().join("config/profiles.json").is_file());

    clear_minecraft_session().expect("session clear should use override");
    assert_eq!(
        minecraft_session_path().expect("session path should resolve"),
        root.path().join("config/minecraft-session.json")
    );
}

#[test]
fn launcher_specific_directory_env_overrides_win_over_root() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    let explicit = tempfile::tempdir().expect("tempdir should be available");
    let data = explicit.path().join("portable-data");
    let config = explicit.path().join("portable-config");
    let cache = explicit.path().join("portable-cache");
    let logs = explicit.path().join("portable-logs");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    env::set_var("THEBOYS_LAUNCHER_DATA_DIR", &data);
    env::set_var("THEBOYS_LAUNCHER_CONFIG_DIR", &config);
    env::set_var("THEBOYS_LAUNCHER_CACHE_DIR", &cache);
    env::set_var("THEBOYS_LAUNCHER_LOG_DIR", &logs);

    let directories = prepare_launcher_directories().expect("directories should prepare");

    assert_eq!(directories.data_dir, display_path(&data));
    assert_eq!(directories.config_dir, display_path(&config));
    assert_eq!(directories.cache_dir, display_path(&cache));
    assert_eq!(directories.log_dir, display_path(&logs));
    assert!(data.is_dir());
    assert!(config.is_dir());
    assert!(cache.is_dir());
    assert!(logs.is_dir());
}

#[test]
fn snapshot_from_catalog_uses_supplied_pack_metadata() {
    let catalog = vec![ModpackCatalogEntry {
        id: "remote-winterpack".to_owned(),
        display_name: Some("Remote WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/remote-winterpack/pack.toml".to_owned(),
        instance_name: "Remote WinterPack".to_owned(),
        description: Some("Fresh remote metadata".to_owned()),
        author: Some("Dylan".to_owned()),
        tags: vec!["featured".to_owned()],
        last_updated: Some("10/30/2025".to_owned()),
        category: Some("themed".to_owned()),
        min_ram: Some(4096),
        recommended_ram: Some(6144),
        default_server: None,
        changelog: Some("Version 2.0.2".to_owned()),
        default: true,
    }];
    let snapshot = snapshot_from_parts(
        default_settings(),
        LauncherDirectories {
            data_dir: "C:/data".to_owned(),
            config_dir: "C:/config".to_owned(),
            cache_dir: "C:/cache".to_owned(),
            log_dir: "C:/logs".to_owned(),
        },
        None,
        pack_summaries_from_catalog(catalog),
        Vec::new(),
        Vec::new(),
    )
    .expect("snapshot should build");

    assert_eq!(snapshot.packs.len(), 1);
    assert_eq!(snapshot.packs[0].id, "remote-winterpack");
    assert_eq!(snapshot.packs[0].name, "Remote WinterPack");
    assert_eq!(snapshot.packs[0].version, "10/30/2025");
    assert_eq!(snapshot.packs[0].status, PackStatus::NotInstalled);
}

#[test]
fn native_actions_validate_required_subjects() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

    assert!(launch_profile("").is_err());
    assert!(install_pack("winterpack").is_ok());
    let setup_receipt = repair_profile("winterpack").expect("profile setup should queue");
    assert_eq!(setup_receipt.message, "Profile setup planned and queued.");
}

#[test]
fn install_pack_plan_has_ordered_progress_events() {
    let plan = plan_install_pack("winterpack").expect("install plan should build");

    assert_eq!(plan.operation, LauncherOperation::InstallPack);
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
    assert!(plan.events.windows(2).all(|pair| {
        pair[0].progress_percent.unwrap_or(0) <= pair[1].progress_percent.unwrap_or(0)
    }));
}

#[test]
fn install_pack_plan_can_use_remote_only_catalog_entry() {
    let catalog = vec![ModpackCatalogEntry {
        id: "remote-pack".to_owned(),
        display_name: Some("Remote Pack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/remote-pack/pack.toml".to_owned(),
        instance_name: "Remote Pack".to_owned(),
        description: Some("Remote-only pack".to_owned()),
        author: Some("Dylan".to_owned()),
        tags: vec!["featured".to_owned()],
        last_updated: Some("11/01/2025".to_owned()),
        category: Some("testing".to_owned()),
        min_ram: Some(2048),
        recommended_ram: Some(4096),
        default_server: None,
        changelog: Some("Remote pack release".to_owned()),
        default: false,
    }];

    let plan = plan_install_pack_from_catalog("remote-pack", &catalog)
        .expect("remote-only pack should plan");

    assert_eq!(plan.operation, LauncherOperation::InstallPack);
    assert_eq!(plan.subject_id, "remote-pack");
    assert!(plan
        .events
        .iter()
        .any(|event| event.message.contains("Remote Pack")));
}

#[test]
fn install_pack_plan_reports_update_for_outdated_installed_profile() {
    let catalog = vec![ModpackCatalogEntry {
        id: "remote-pack".to_owned(),
        display_name: Some("Remote Pack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/remote-pack/pack.toml".to_owned(),
        instance_name: "Remote Pack".to_owned(),
        description: Some("Remote-only pack".to_owned()),
        author: Some("Dylan".to_owned()),
        tags: vec!["featured".to_owned()],
        last_updated: Some("11/01/2025".to_owned()),
        category: Some("testing".to_owned()),
        min_ram: Some(2048),
        recommended_ram: Some(4096),
        default_server: None,
        changelog: Some("Remote pack release".to_owned()),
        default: false,
    }];
    let profiles = vec![ProfileSummary {
        id: "remote-pack".to_owned(),
        name: "Remote Pack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: Some("10/01/2025".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: vec!["-Dcustom=true".to_owned()],
        resolution: Some(ProfileResolution {
            width: 1600,
            height: 900,
        }),
        default_server: Some(ServerLaunchTarget {
            name: Some("The Cabin".to_owned()),
            address: "play.theboys.example".to_owned(),
            port: Some(25565),
        }),
        java_runtime_override_path: None,
    }];

    let plan = plan_install_pack_from_catalog_with_profiles("remote-pack", &catalog, &profiles)
        .expect("outdated pack should plan as update");

    assert_eq!(plan.operation, LauncherOperation::InstallPack);
    assert_eq!(plan.subject_id, "remote-pack");
    assert!(plan
        .events
        .first()
        .expect("plan has first event")
        .message
        .contains("Update queued for Remote Pack"));
    assert!(plan
        .events
        .last()
        .expect("plan has final event")
        .message
        .contains("Update plan is ready to execute"));
}

#[test]
fn install_pack_plan_reports_prepare_for_current_installed_profile() {
    let catalog = vec![ModpackCatalogEntry {
        id: "remote-pack".to_owned(),
        display_name: Some("Remote Pack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/remote-pack/pack.toml".to_owned(),
        instance_name: "Remote Pack".to_owned(),
        description: Some("Remote-only pack".to_owned()),
        author: Some("Dylan".to_owned()),
        tags: vec!["featured".to_owned()],
        last_updated: Some("11/01/2025".to_owned()),
        category: Some("testing".to_owned()),
        min_ram: Some(2048),
        recommended_ram: Some(4096),
        default_server: None,
        changelog: Some("Remote pack release".to_owned()),
        default: false,
    }];
    let profiles = vec![ProfileSummary {
        id: "remote-pack".to_owned(),
        name: "Remote Pack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: Some("11/01/2025".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }];

    let plan = plan_install_pack_from_catalog_with_profiles("remote-pack", &catalog, &profiles)
        .expect("current pack should plan as reinstall");

    assert!(plan
        .events
        .first()
        .expect("plan has first event")
        .message
        .contains("Prepare queued for Remote Pack"));
}

#[test]
fn install_pack_plan_uses_setup_label_for_repair_needed_profiles() {
    let pack = PackSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        tagline: "Private pack".to_owned(),
        version: "2.3.7".to_owned(),
        status: PackStatus::RepairNeeded,
        accent: "#38d996".to_owned(),
        installed_players: 0,
        default_server: None,
    };

    let plan = build_install_operation_plan(&pack);

    assert!(plan
        .events
        .first()
        .expect("plan has first event")
        .message
        .contains("Set up queued for WinterPack"));
}

#[test]
fn curated_pack_file_plan_can_use_remote_only_catalog_entry() {
    let entry = ModpackCatalogEntry {
        id: "remote-pack".to_owned(),
        display_name: Some("Remote Pack".to_owned()),
        pack_url: "https://cdn.example/remote-pack/pack.toml".to_owned(),
        instance_name: "Remote Pack".to_owned(),
        description: None,
        author: Some("Dylan".to_owned()),
        tags: Vec::new(),
        last_updated: Some("11/01/2025".to_owned()),
        category: Some("testing".to_owned()),
        min_ram: Some(2048),
        recommended_ram: Some(4096),
        default_server: None,
        changelog: None,
        default: false,
    };
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    let plan = build_curated_pack_file_download_plan_from_entry(&entry, &directories)
        .expect("remote-only curated pack file plan should build");

    assert_eq!(plan.version_id, "remote-pack");
    assert_eq!(plan.items.len(), 1);
    assert_eq!(
        plan.items[0].url,
        "https://cdn.example/remote-pack/pack.toml"
    );
    assert_eq!(
        plan.items[0].destination,
        "C:/data/profiles/remote-pack/pack.toml"
    );
}

#[test]
fn pack_summaries_mark_missing_profiles_not_installed() {
    let packs = vec![PackSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        tagline: "Curated pack".to_owned(),
        version: "2026-01-01".to_owned(),
        status: PackStatus::UpdateAvailable,
        accent: "#67e8b9".to_owned(),
        installed_players: 4,
        default_server: Some("The Cabin".to_owned()),
    }];

    let packs = pack_summaries_with_profile_status(packs, &[]);

    assert_eq!(packs[0].status, PackStatus::NotInstalled);
}

#[test]
fn pack_summaries_mark_matching_installed_pack_version_ready() {
    let packs = vec![PackSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        tagline: "Curated pack".to_owned(),
        version: "2026-01-01".to_owned(),
        status: PackStatus::NotInstalled,
        accent: "#67e8b9".to_owned(),
        installed_players: 4,
        default_server: Some("The Cabin".to_owned()),
    }];
    let profiles = vec![ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: Some("2026-01-01".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }];

    let packs = pack_summaries_with_profile_status(packs, &profiles);

    assert_eq!(packs[0].status, PackStatus::Installed);
}

#[test]
fn pack_summaries_mark_mismatched_installed_pack_version_update_available() {
    let packs = vec![PackSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        tagline: "Curated pack".to_owned(),
        version: "2026-01-01".to_owned(),
        status: PackStatus::NotInstalled,
        accent: "#67e8b9".to_owned(),
        installed_players: 4,
        default_server: Some("The Cabin".to_owned()),
    }];
    let profiles = vec![ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: Some("2025-12-01".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }];

    let packs = pack_summaries_with_profile_status(packs, &profiles);

    assert_eq!(packs[0].status, PackStatus::UpdateAvailable);
}

#[test]
fn pack_summaries_treat_legacy_installed_profile_as_ready() {
    let packs = vec![PackSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        tagline: "Curated pack".to_owned(),
        version: "2026-01-01".to_owned(),
        status: PackStatus::NotInstalled,
        accent: "#67e8b9".to_owned(),
        installed_players: 4,
        default_server: Some("The Cabin".to_owned()),
    }];
    let profiles = vec![ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }];

    let packs = pack_summaries_with_profile_status(packs, &profiles);

    assert_eq!(packs[0].status, PackStatus::Installed);
}

#[test]
fn pack_install_version_prefers_matching_profile_game_version() {
    let packs = vec![PackSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        tagline: "Curated pack".to_owned(),
        version: "1.0.3".to_owned(),
        status: PackStatus::UpdateAvailable,
        accent: "#67e8b9".to_owned(),
        installed_players: 4,
        default_server: Some("The Cabin".to_owned()),
    }];
    let profiles = vec![ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }];

    let version = pack_install_game_version_from_catalog("winterpack", &packs, &profiles).unwrap();

    assert_eq!(version, "1.21.1");
}

#[test]
fn pack_install_version_can_fall_back_to_minecraft_versioned_pack() {
    let packs = vec![PackSummary {
        id: "vanilla-plus".to_owned(),
        name: "Vanilla Plus".to_owned(),
        tagline: "Curated pack".to_owned(),
        version: "1.21.8".to_owned(),
        status: PackStatus::Installed,
        accent: "#7dd3fc".to_owned(),
        installed_players: 2,
        default_server: Some("Survival".to_owned()),
    }];

    let version = pack_install_game_version_from_catalog("vanilla-plus", &packs, &[]).unwrap();

    assert_eq!(version, "1.21.8");
}

#[test]
fn pack_install_version_rejects_unknown_game_version() {
    let packs = vec![PackSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        tagline: "Curated pack".to_owned(),
        version: "4.0.0".to_owned(),
        status: PackStatus::UpdateAvailable,
        accent: "#67e8b9".to_owned(),
        installed_players: 4,
        default_server: Some("The Cabin".to_owned()),
    }];

    assert!(pack_install_game_version_from_catalog("winterpack", &packs, &[]).is_err());
}

#[test]
fn modpack_catalog_parses_legacy_remote_shape() {
    let catalog = parse_modpack_catalog_json(
        r#"[
              {
                "id": " winterpack ",
                "displayName": " WinterPack ",
                "packUrl": " https://modpacks.dylan.lol/winterpack-modpack/pack.toml ",
                "instanceName": " WinterPack ",
                "description": " Official WinterPack release ",
                "author": " Dylan ",
                "tags": [" winter ", "", "featured"],
                "lastUpdated": "10/30/2025",
                "category": "themed",
                "default": true,
                "minRam": 4096,
                "recommendedRam": 6144,
                "changelog": "Version 2.0.2"
              }
            ]"#,
    )
    .expect("catalog should parse");

    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].id, "winterpack");
    assert_eq!(catalog[0].display_name.as_deref(), Some("WinterPack"));
    assert_eq!(
        catalog[0].pack_url,
        "https://modpacks.dylan.lol/winterpack-modpack/pack.toml"
    );
    assert_eq!(catalog[0].tags, vec!["winter", "featured"]);
    assert_eq!(catalog[0].recommended_ram, Some(6144));
    assert!(catalog[0].default);
}
