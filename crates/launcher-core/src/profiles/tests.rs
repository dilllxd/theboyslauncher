use super::*;
use crate::{
    build_import_plan, display_path, execute_import_plan, imports,
    tests::{seed_profiles_for_current_env, winterpack_profile_fixture, LauncherDirEnvGuard},
};
use shared::{ImportPlanItem, ImportPlanItemKind, ImportPlanRequest, ServerLaunchTarget};
use std::env;

pub(super) fn test_directories(root: &Path) -> LauncherDirectories {
    LauncherDirectories {
        data_dir: display_path(&root.join("data")),
        config_dir: display_path(root),
        cache_dir: display_path(root),
        log_dir: display_path(root),
    }
}

#[test]
fn profiles_seed_to_json_when_missing() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");

    let profiles = load_profiles_from_path(&path).expect("profiles should seed");

    assert!(path.is_file());
    assert!(!profiles.iter().any(|profile| profile.id == "winterpack"));
    assert!(profiles
        .iter()
        .any(|profile| profile.id == "latest-release"));
}

#[test]
fn legacy_profiles_load_with_default_launch_metadata() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    fs::write(
        &path,
        r#"[
          {
            "id": "legacy",
            "name": "Legacy",
            "loader": "vanilla",
            "gameVersion": "1.21.8",
            "lastPlayed": null,
            "memoryMb": 4096
          }
        ]"#,
    )
    .expect("legacy profile fixture should write");

    let profiles = load_profiles_from_path(&path).expect("legacy profiles should load");

    assert_eq!(profiles[0].id, "legacy");
    assert!(profiles[0].jvm_args.is_empty());
    assert_eq!(profiles[0].resolution, None);
    assert_eq!(profiles[0].default_server, None);
    assert_eq!(profiles[0].java_runtime_override_path, None);
}

#[test]
fn create_profile_preserves_unregistered_world_folder() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().unwrap();
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    let existing = root.path().join("data/profiles/creative-night");
    fs::create_dir_all(existing.join("saves")).unwrap();
    let world = existing.join("saves/world.dat");
    fs::write(&world, b"existing world").unwrap();
    let before = load_profiles().unwrap();
    let request = CreateProfileRequest {
        name: "Creative Night".into(),
        loader: ModLoader::Fabric,
        game_version: "1.21.8".into(),
        memory_mb: 4096,
    };
    assert!(create_profile(request).is_err());
    assert_eq!(load_profiles().unwrap(), before);
    assert_eq!(fs::read(world).unwrap(), b"existing world");
}

#[test]
fn create_profile_pins_loader_and_discards_only_failed_reservations() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().unwrap();
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    let dirs = prepare_launcher_directories().unwrap();
    let request = CreateProfileRequest {
        name: "Fresh Pack".into(),
        loader: ModLoader::Fabric,
        game_version: "1.21.8".into(),
        memory_mb: 4096,
    };
    let catalog = profiles_path().unwrap();
    fs::write(&catalog, b"damaged").unwrap();
    assert!(create_profile_with_loader_version(request.clone(), Some("0.16.10")).is_err());
    assert!(!root.path().join("data/profiles/fresh-pack").exists());
    assert_eq!(fs::read(&catalog).unwrap(), b"damaged");
    fs::write(&catalog, b"[]").unwrap();
    let pack = create_profile_with_loader_version(request, Some("0.16.10")).unwrap();
    assert_eq!(
        imports::imported_loader_version(&pack, &dirs)
            .unwrap()
            .as_deref(),
        Some("0.16.10")
    );
}

#[test]
fn create_profile_persists_sorted_profile() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");

    let profile = create_profile_at_path(
        &path,
        CreateProfileRequest {
            name: "Creative Night".to_owned(),
            loader: ModLoader::Vanilla,
            game_version: "1.21.8".to_owned(),
            memory_mb: 4096,
        },
    )
    .expect("profile should create");
    let profiles = load_profiles_from_path(&path).expect("profiles should load");

    assert_eq!(profile.id, "creative-night");
    assert!(profiles
        .iter()
        .any(|profile| profile.id == "creative-night"));
    assert_eq!(profiles[0].name, "Creative Night");
}

#[test]
fn create_profile_rejects_duplicate_slug() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    let request = CreateProfileRequest {
        name: "Creative Night".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "1.21.8".to_owned(),
        memory_mb: 4096,
    };

    create_profile_at_path(&path, request.clone()).expect("first profile should create");

    assert!(create_profile_at_path(&path, request).is_err());
}

#[test]
fn update_profile_persists_selected_fields() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    save_profiles_to_path(
        &path,
        &[ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: None,
            last_played: Some("Yesterday".to_owned()),
            memory_mb: 4096,
            jvm_args: Vec::new(),
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }],
    )
    .expect("profiles should save");

    let updated = update_profile_at_path(
        &path,
        UpdateProfileRequest {
            id: "winterpack".to_owned(),
            name: Some("WinterPack Plus".to_owned()),
            loader: Some(ModLoader::Quilt),
            game_version: Some("1.21.8".to_owned()),
            memory_mb: Some(8192),
            jvm_args: Some(vec![" -Dcustom.flag=true ".to_owned()]),
            resolution: Some(ProfileResolution {
                width: 1600,
                height: 900,
            }),
            clear_resolution: false,
            default_server: Some(ServerLaunchTarget {
                name: Some("Creative".to_owned()),
                address: "creative.theboys.example".to_owned(),
                port: Some(25566),
            }),
            clear_default_server: false,
            java_runtime_override_path: None,
            clear_java_runtime_override: false,
        },
    )
    .expect("profile should update");
    let profiles = load_profiles_from_path(&path).expect("profiles should load");

    assert_eq!(updated.name, "WinterPack Plus");
    assert_eq!(updated.loader, ModLoader::Quilt);
    assert_eq!(updated.game_version, "1.21.8");
    assert_eq!(updated.memory_mb, 8192);
    assert_eq!(updated.jvm_args, vec!["-Dcustom.flag=true"]);
    assert_eq!(
        updated.resolution,
        Some(ProfileResolution {
            width: 1600,
            height: 900,
        })
    );
    assert_eq!(
        updated.default_server,
        Some(ServerLaunchTarget {
            name: Some("Creative".to_owned()),
            address: "creative.theboys.example".to_owned(),
            port: Some(25566),
        })
    );
    assert_eq!(updated.last_played, Some("Yesterday".to_owned()));
    assert_eq!(profiles[0], updated);
}

#[test]
fn update_profile_can_clear_optional_launch_customizations() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    save_profiles_to_path(
        &path,
        &[ProfileSummary {
            id: "winterpack".to_owned(),
            name: "WinterPack".to_owned(),
            loader: ModLoader::Forge,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: None,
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
        }],
    )
    .expect("profiles should save");

    let updated = update_profile_at_path(
        &path,
        UpdateProfileRequest {
            id: "winterpack".to_owned(),
            name: None,
            loader: None,
            game_version: None,
            memory_mb: None,
            jvm_args: Some(Vec::new()),
            resolution: None,
            clear_resolution: true,
            default_server: None,
            clear_default_server: true,
            java_runtime_override_path: None,
            clear_java_runtime_override: false,
        },
    )
    .expect("profile should clear launch customizations");

    assert!(updated.jvm_args.is_empty());
    assert_eq!(updated.resolution, None);
    assert_eq!(updated.default_server, None);
}

#[test]
fn mark_profile_launched_updates_last_played_without_reordering() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    save_profiles_to_path(
        &path,
        &[
            ProfileSummary {
                id: "alpha".to_owned(),
                name: "Alpha".to_owned(),
                loader: ModLoader::Vanilla,
                game_version: "1.21.8".to_owned(),
                installed_pack_version: None,
                last_played: Some("Earlier".to_owned()),
                memory_mb: 2048,
                jvm_args: Vec::new(),
                resolution: None,
                default_server: None,
                java_runtime_override_path: None,
            },
            ProfileSummary {
                id: "winterpack".to_owned(),
                name: "WinterPack".to_owned(),
                loader: ModLoader::Forge,
                game_version: "1.20.1".to_owned(),
                installed_pack_version: Some("2.3.7".to_owned()),
                last_played: None,
                memory_mb: 4096,
                jvm_args: vec!["-Dcustom=true".to_owned()],
                resolution: Some(ProfileResolution {
                    width: 1280,
                    height: 720,
                }),
                default_server: Some(ServerLaunchTarget {
                    name: Some("Cabin".to_owned()),
                    address: "play.theboys.example".to_owned(),
                    port: Some(25565),
                }),
                java_runtime_override_path: None,
            },
        ],
    )
    .expect("profiles should save");

    let updated = mark_profile_launched_at_path(&path, "winterpack", "Just now")
        .expect("profile launch timestamp should update");
    let profiles = load_profiles_from_path(&path).expect("profiles should load");

    assert_eq!(updated.id, "winterpack");
    assert_eq!(updated.last_played.as_deref(), Some("Just now"));
    assert_eq!(updated.installed_pack_version.as_deref(), Some("2.3.7"));
    assert_eq!(updated.jvm_args, vec!["-Dcustom=true"]);
    assert_eq!(
        profiles
            .iter()
            .map(|profile| profile.id.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "winterpack"]
    );
    assert_eq!(
        profiles
            .iter()
            .find(|profile| profile.id == "alpha")
            .and_then(|profile| profile.last_played.as_deref()),
        Some("Earlier")
    );
}

#[test]
fn mark_profile_launched_uses_unix_timestamp_marker() {
    let _env = LauncherDirEnvGuard::isolated();
    let root = tempfile::tempdir().expect("tempdir should be available");
    env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
    seed_profiles_for_current_env(&[winterpack_profile_fixture()]);

    let before = current_unix_seconds();
    let updated =
        mark_profile_launched("winterpack").expect("profile launch timestamp should update");
    let after = current_unix_seconds();
    let marker = updated
        .last_played
        .as_deref()
        .expect("last played should be set")
        .strip_prefix("unix:")
        .expect("last played should use unix marker")
        .parse::<u64>()
        .expect("unix marker should parse");

    assert!(marker >= before);
    assert!(marker <= after);
}

#[test]
fn mark_profile_launched_rejects_missing_or_blank_values() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    load_profiles_from_path(&path).expect("profiles should seed");

    assert!(mark_profile_launched_at_path(&path, "", "Just now").is_err());
    assert!(mark_profile_launched_at_path(&path, "winterpack", "").is_err());
    assert!(mark_profile_launched_at_path(&path, "missing", "Just now").is_err());
}

#[test]
fn installed_pack_profile_persists_new_profile() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    let profile = ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.20.1".to_owned(),
        installed_pack_version: Some("10/30/2025".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };

    let saved = persist_installed_pack_profile_at_path(&path, profile.clone())
        .expect("installed profile should persist");
    let profiles = load_profiles_from_path(&path).expect("profiles should load");
    let stored = profiles
        .iter()
        .find(|profile| profile.id == "winterpack")
        .expect("winterpack profile should exist");

    assert_eq!(saved, profile);
    assert_eq!(stored.name, "WinterPack");
    assert_eq!(stored.loader, ModLoader::Forge);
    assert_eq!(stored.game_version, "1.20.1");
    assert_eq!(stored.installed_pack_version.as_deref(), Some("10/30/2025"));
    assert_eq!(stored.memory_mb, 6144);
}

#[test]
fn installed_pack_profile_updates_metadata_and_keeps_launch_customizations() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    save_profiles_to_path(
        &path,
        &[ProfileSummary {
            id: "winterpack".to_owned(),
            name: "Old WinterPack".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.21.1".to_owned(),
            installed_pack_version: Some("10/01/2025".to_owned()),
            last_played: Some("Yesterday".to_owned()),
            memory_mb: 4096,
            jvm_args: vec!["-Dtheboys.custom=true".to_owned()],
            resolution: Some(ProfileResolution {
                width: 1600,
                height: 900,
            }),
            default_server: Some(ServerLaunchTarget {
                name: Some("Cabin".to_owned()),
                address: "play.example.test".to_owned(),
                port: Some(25565),
            }),
            java_runtime_override_path: None,
        }],
    )
    .expect("seed profile should save");
    let profile = ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.20.1".to_owned(),
        installed_pack_version: Some("10/30/2025".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };

    persist_installed_pack_profile_at_path(&path, profile)
        .expect("installed profile should update");
    let profiles = load_profiles_from_path(&path).expect("profiles should load");
    let stored = profiles
        .iter()
        .find(|profile| profile.id == "winterpack")
        .expect("winterpack profile should exist");

    assert_eq!(stored.name, "WinterPack");
    assert_eq!(stored.loader, ModLoader::Forge);
    assert_eq!(stored.game_version, "1.20.1");
    assert_eq!(stored.installed_pack_version.as_deref(), Some("10/30/2025"));
    assert_eq!(stored.memory_mb, 6144);
    assert_eq!(stored.last_played.as_deref(), Some("Yesterday"));
    assert_eq!(stored.jvm_args, vec!["-Dtheboys.custom=true"]);
    assert_eq!(
        stored.resolution.as_ref().map(|value| value.width),
        Some(1600)
    );
    assert_eq!(
        stored
            .default_server
            .as_ref()
            .map(|value| value.address.as_str()),
        Some("play.example.test")
    );
}

#[test]
fn update_profile_rejects_invalid_or_empty_changes() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    let pack = winterpack_profile_fixture();
    save_profiles_to_path(&path, std::slice::from_ref(&pack)).unwrap();
    let empty = UpdateProfileRequest {
        id: pack.id.clone(),
        name: None,
        loader: None,
        game_version: None,
        memory_mb: None,
        jvm_args: None,
        resolution: None,
        clear_resolution: false,
        default_server: None,
        clear_default_server: false,
        java_runtime_override_path: None,
        clear_java_runtime_override: false,
    };
    for request in [
        empty.clone(),
        UpdateProfileRequest {
            name: Some(" ".into()),
            ..empty.clone()
        },
        UpdateProfileRequest {
            memory_mb: Some(256),
            ..empty.clone()
        },
        UpdateProfileRequest {
            jvm_args: Some(vec!["-Xmx16G".into()]),
            ..empty.clone()
        },
        UpdateProfileRequest {
            resolution: Some(ProfileResolution {
                width: 100,
                height: 100,
            }),
            ..empty.clone()
        },
        UpdateProfileRequest {
            default_server: Some(ServerLaunchTarget {
                name: None,
                address: "bad address".into(),
                port: Some(25565),
            }),
            ..empty.clone()
        },
        UpdateProfileRequest {
            resolution: Some(ProfileResolution {
                width: 1280,
                height: 720,
            }),
            clear_resolution: true,
            ..empty.clone()
        },
        UpdateProfileRequest {
            default_server: Some(ServerLaunchTarget {
                name: Some("Cabin".into()),
                address: "play.example.test".into(),
                port: Some(25565),
            }),
            clear_default_server: true,
            ..empty
        },
    ] {
        assert!(
            update_profile_at_path(&path, request.clone()).is_err(),
            "accepted {request:?}"
        );
    }
    assert_eq!(load_profiles_from_path(&path).unwrap(), [pack]);
}

#[test]
fn archive_profile_removes_catalog_entry_and_returns_profile() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    save_profiles_to_path(
        &path,
        &[
            ProfileSummary {
                id: "winterpack".to_owned(),
                name: "WinterPack".to_owned(),
                loader: ModLoader::Fabric,
                game_version: "1.21.1".to_owned(),
                installed_pack_version: None,
                last_played: Some("Yesterday".to_owned()),
                memory_mb: 4096,
                jvm_args: Vec::new(),
                resolution: None,
                default_server: None,
                java_runtime_override_path: None,
            },
            ProfileSummary {
                id: "latest-release".to_owned(),
                name: "Latest Release".to_owned(),
                loader: ModLoader::Vanilla,
                game_version: "1.21.8".to_owned(),
                installed_pack_version: None,
                last_played: None,
                memory_mb: 4096,
                jvm_args: Vec::new(),
                resolution: None,
                default_server: None,
                java_runtime_override_path: None,
            },
        ],
    )
    .expect("profiles should save");

    let archived = archive_profile_at_path(
        &path,
        ArchiveProfileRequest {
            id: "winterpack".to_owned(),
        },
    )
    .expect("profile should archive");
    let profiles = load_profiles_from_path(&path).expect("profiles should load");

    assert_eq!(archived.id, "winterpack");
    assert_eq!(archived.last_played, Some("Yesterday".to_owned()));
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].id, "latest-release");
}

#[test]
fn archive_profile_rejects_blank_or_missing_ids() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("profiles.json");
    load_profiles_from_path(&path).expect("profiles should seed");

    assert!(archive_profile_at_path(&path, ArchiveProfileRequest { id: " ".to_owned() },).is_err());
    assert!(archive_profile_at_path(
        &path,
        ArchiveProfileRequest {
            id: "missing-profile".to_owned(),
        },
    )
    .is_err());
}

#[test]
fn duplicate_profile_copies_managed_data_as_independent_profile() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let profiles_path = root.path().join("profiles.json");
    let data_dir = root.path().join("data");
    let source_profile_dir = data_dir.join("profiles/winterpack");
    fs::create_dir_all(source_profile_dir.join("config")).expect("profile dir should create");
    fs::write(source_profile_dir.join("config/options.txt"), b"copied")
        .expect("profile file should write");
    save_profiles_to_path(
        &profiles_path,
        &[
            ProfileSummary {
                id: "winterpack".to_owned(),
                name: "WinterPack".to_owned(),
                loader: ModLoader::Fabric,
                game_version: "1.21.1".to_owned(),
                installed_pack_version: Some("2.3.7".to_owned()),
                last_played: Some("unix:1780000000".to_owned()),
                memory_mb: 6144,
                jvm_args: vec!["-Dexample=true".to_owned()],
                resolution: Some(ProfileResolution {
                    width: 1280,
                    height: 720,
                }),
                default_server: Some(ServerLaunchTarget {
                    name: Some("Friends".to_owned()),
                    address: "play.example.test".to_owned(),
                    port: Some(25565),
                }),
                java_runtime_override_path: Some("C:/Java/bin/java.exe".to_owned()),
            },
            ProfileSummary {
                id: "winterpack-copy".to_owned(),
                name: "WinterPack Copy".to_owned(),
                loader: ModLoader::Vanilla,
                game_version: "1.21.8".to_owned(),
                installed_pack_version: None,
                last_played: None,
                memory_mb: 4096,
                jvm_args: Vec::new(),
                resolution: None,
                default_server: None,
                java_runtime_override_path: None,
            },
        ],
    )
    .expect("profiles should save");

    let duplicate = duplicate_profile_at_path(
        &profiles_path,
        DuplicateProfileRequest {
            id: "winterpack".to_owned(),
            name: None,
        },
        &test_directories(root.path()),
    )
    .expect("profile should duplicate");
    let profiles = load_profiles_from_path(&profiles_path).expect("profiles should load");
    let duplicate_profile_dir = data_dir.join("profiles").join(&duplicate.id);

    assert_eq!(duplicate.id, "winterpack-copy-2");
    assert_eq!(duplicate.name, "WinterPack Copy 2");
    assert_eq!(duplicate.loader, ModLoader::Fabric);
    assert_eq!(duplicate.game_version, "1.21.1");
    assert_eq!(duplicate.installed_pack_version, None);
    assert_eq!(duplicate.last_played, None);
    assert_eq!(duplicate.memory_mb, 6144);
    assert_eq!(duplicate.jvm_args, vec!["-Dexample=true".to_owned()]);
    assert_eq!(
        fs::read(duplicate_profile_dir.join("config/options.txt"))
            .expect("copied file should read"),
        b"copied"
    );
    assert!(source_profile_dir.join("config/options.txt").is_file());
    assert!(profiles.iter().any(|profile| profile.id == "winterpack"));
    assert!(profiles.iter().any(|profile| profile.id == duplicate.id));
}

#[test]
fn duplicate_profile_rejects_blank_missing_or_unsafe_ids() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let profiles_path = root.path().join("profiles.json");
    let directories = test_directories(root.path());
    load_profiles_from_path(&profiles_path).expect("profiles should seed");

    assert!(duplicate_profile_at_path(
        &profiles_path,
        DuplicateProfileRequest {
            id: " ".to_owned(),
            name: None,
        },
        &directories,
    )
    .is_err());
    assert!(duplicate_profile_at_path(
        &profiles_path,
        DuplicateProfileRequest {
            id: "../winterpack".to_owned(),
            name: None,
        },
        &directories,
    )
    .is_err());
    assert!(duplicate_profile_at_path(
        &profiles_path,
        DuplicateProfileRequest {
            id: "missing-profile".to_owned(),
            name: None,
        },
        &directories,
    )
    .is_err());
}

#[test]
fn delete_profile_removes_catalog_entry_and_managed_profile_directory_only() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let profiles_path = root.path().join("profiles.json");
    let data_dir = root.path().join("data");
    let deleted_profile_dir = data_dir.join("profiles/winterpack");
    let sibling_profile_dir = data_dir.join("profiles/latest-release");
    fs::create_dir_all(deleted_profile_dir.join("mods")).expect("profile dir should create");
    fs::write(deleted_profile_dir.join("mods/example.jar"), b"mod")
        .expect("profile file should write");
    fs::create_dir_all(&sibling_profile_dir).expect("sibling profile dir should create");
    fs::write(sibling_profile_dir.join("options.txt"), b"keep").expect("sibling file should write");
    save_profiles_to_path(
        &profiles_path,
        &[
            ProfileSummary {
                id: "winterpack".to_owned(),
                name: "WinterPack".to_owned(),
                loader: ModLoader::Fabric,
                game_version: "1.21.1".to_owned(),
                installed_pack_version: Some("2.3.7".to_owned()),
                last_played: Some("Yesterday".to_owned()),
                memory_mb: 4096,
                jvm_args: Vec::new(),
                resolution: None,
                default_server: None,
                java_runtime_override_path: None,
            },
            ProfileSummary {
                id: "latest-release".to_owned(),
                name: "Latest Release".to_owned(),
                loader: ModLoader::Vanilla,
                game_version: "1.21.8".to_owned(),
                installed_pack_version: None,
                last_played: None,
                memory_mb: 4096,
                jvm_args: Vec::new(),
                resolution: None,
                default_server: None,
                java_runtime_override_path: None,
            },
        ],
    )
    .expect("profiles should save");

    let deleted = delete_profile_at_path(
        &profiles_path,
        DeleteProfileRequest {
            id: "winterpack".to_owned(),
        },
        &test_directories(root.path()),
    )
    .expect("profile should delete");
    let profiles = load_profiles_from_path(&profiles_path).expect("profiles should load");

    assert_eq!(deleted.id, "winterpack");
    assert_eq!(deleted.installed_pack_version, Some("2.3.7".to_owned()));
    assert!(!deleted_profile_dir.exists());
    assert!(sibling_profile_dir.join("options.txt").is_file());
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].id, "latest-release");
}

#[test]
fn delete_profile_rejects_blank_missing_or_unsafe_ids() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let profiles_path = root.path().join("profiles.json");
    let directories = test_directories(root.path());
    load_profiles_from_path(&profiles_path).expect("profiles should seed");

    assert!(delete_profile_at_path(
        &profiles_path,
        DeleteProfileRequest { id: " ".to_owned() },
        &directories,
    )
    .is_err());
    assert!(delete_profile_at_path(
        &profiles_path,
        DeleteProfileRequest {
            id: "../winterpack".to_owned(),
        },
        &directories,
    )
    .is_err());
    assert!(delete_profile_at_path(
        &profiles_path,
        DeleteProfileRequest {
            id: "missing-profile".to_owned(),
        },
        &directories,
    )
    .is_err());
}

#[test]
fn import_plan_detects_multimc_loader_and_game_version_metadata() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("PrismLauncher/instances/Fabric Night");
    fs::create_dir_all(&source).expect("source fixture");
    fs::write(
        source.join("mmc-pack.json"),
        r#"{
          "components": [
            { "uid": "net.minecraft", "version": "1.20.1" },
            { "uid": "net.fabricmc.fabric-loader", "version": "0.15.11" }
          ]
        }"#,
    )
    .expect("pack fixture");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("target")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };

    let plan = build_import_plan(
        ImportPlanRequest {
            name: "Fabric Night".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");
    let profile = imported_profile_from_plan(&plan);

    assert_eq!(plan.detected_loader, Some(ModLoader::Fabric));
    assert_eq!(plan.detected_game_version.as_deref(), Some("1.20.1"));
    assert_eq!(profile.loader, ModLoader::Fabric);
    assert_eq!(profile.game_version, "1.20.1");
}

#[test]
fn imported_profile_is_persisted_after_successful_import() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("source");
    fs::create_dir_all(&source).expect("source fixture");
    fs::write(source.join("options.txt"), "fov:0.5").expect("options fixture");
    let profiles_path = root.path().join("profiles.json");
    let plan = ImportPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        source_path: display_path(&source),
        destination_path: display_path(&root.path().join("target/winterpack")),
        detected_loader: None,
        detected_game_version: None,
        items: vec![ImportPlanItem {
            kind: ImportPlanItemKind::Options,
            source: display_path(&source.join("options.txt")),
            destination: display_path(&root.path().join("target/winterpack/options.txt")),
            exists: true,
            destination_exists: false,
            resolution: None,
            file_count: Some(1),
            total_bytes: Some(7),
        }],
    };

    execute_import_plan(&plan).expect("import should execute");
    let profile =
        persist_imported_profile_at_path(&profiles_path, &plan).expect("profile persists");
    let profiles = load_profiles_from_path(&profiles_path).expect("profiles load");

    assert_eq!(profile.id, "winterpack");
    assert_eq!(profile.loader, ModLoader::Vanilla);
    assert_eq!(profile.game_version, "1.21.8");
    assert!(profiles.iter().any(|existing| existing.id == "winterpack"));
}

#[test]
fn imported_profile_persistence_updates_existing_profile_id() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let profiles_path = root.path().join("profiles.json");
    save_profiles_to_path(
        &profiles_path,
        &[ProfileSummary {
            id: "winterpack".to_owned(),
            name: "Old Name".to_owned(),
            loader: ModLoader::Fabric,
            game_version: "1.20.1".to_owned(),
            installed_pack_version: None,
            last_played: Some("Earlier".to_owned()),
            memory_mb: 2048,
            jvm_args: vec!["-Dkeep=me".to_owned()],
            resolution: Some(ProfileResolution {
                width: 1280,
                height: 720,
            }),
            default_server: Some(ServerLaunchTarget {
                name: Some("Old Server".to_owned()),
                address: "old.theboys.example".to_owned(),
                port: Some(25565),
            }),
            java_runtime_override_path: None,
        }],
    )
    .expect("fixture saves");
    let plan = ImportPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack Imported".to_owned(),
        source_path: display_path(root.path()),
        destination_path: display_path(&root.path().join("target/winterpack")),
        detected_loader: None,
        detected_game_version: None,
        items: Vec::new(),
    };

    persist_imported_profile_at_path(&profiles_path, &plan).expect("profile updates");
    let profiles = load_profiles_from_path(&profiles_path).expect("profiles load");

    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].name, "WinterPack Imported");
    assert_eq!(profiles[0].loader, ModLoader::Vanilla);
    assert_eq!(profiles[0].last_played, Some("Earlier".to_owned()));
    assert_eq!(profiles[0].jvm_args, vec!["-Dkeep=me"]);
    assert_eq!(
        profiles[0].resolution,
        Some(ProfileResolution {
            width: 1280,
            height: 720,
        })
    );
    assert_eq!(
        profiles[0].default_server,
        Some(ServerLaunchTarget {
            name: Some("Old Server".to_owned()),
            address: "old.theboys.example".to_owned(),
            port: Some(25565),
        })
    );
}

#[test]
fn concurrent_profile_creations_keep_every_pack() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("profiles.json");
    let writers = 8;
    let start = std::sync::Barrier::new(writers);
    std::thread::scope(|scope| {
        for index in 0..writers {
            let (start, path) = (&start, &path);
            scope.spawn(move || {
                start.wait();
                create_profile_at_path(
                    path,
                    CreateProfileRequest {
                        name: format!("New pack {index}"),
                        loader: ModLoader::Vanilla,
                        game_version: "1.21.8".into(),
                        memory_mb: 4096,
                    },
                )
                .unwrap();
            });
        }
    });
    let profiles = load_profiles_from_path(&path).unwrap();
    assert_eq!(profiles.len(), writers + demo_profiles().len());
}

#[cfg(unix)]
#[test]
fn linked_library_cannot_delete_worlds_in_another_folder() {
    let root = tempfile::tempdir().unwrap();
    let dirs = test_directories(root.path());
    let path = root.path().join("profiles.json");
    let pack = winterpack_profile_fixture();
    save_profiles_to_path(&path, std::slice::from_ref(&pack)).unwrap();
    let other = root.path().join("other");
    let world = other.join(&pack.id).join("level.dat");
    fs::create_dir_all(world.parent().unwrap()).unwrap();
    fs::write(&world, b"keep").unwrap();
    fs::create_dir_all(&dirs.data_dir).unwrap();
    std::os::unix::fs::symlink(other, profile_data_root(&dirs)).unwrap();
    assert!(delete_profile_at_path(
        &path,
        DeleteProfileRequest {
            id: pack.id.clone()
        },
        &dirs
    )
    .is_err());
    assert_eq!(fs::read(world).unwrap(), b"keep");
    assert_eq!(load_profiles_from_path(&path).unwrap(), [pack]);
}

#[cfg(unix)]
#[test]
fn linked_pack_cannot_delete_a_sibling_and_failed_copies_leave_no_folder() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let dirs = test_directories(root.path());
    let path = root.path().join("profiles.json");
    let pack = winterpack_profile_fixture();
    save_profiles_to_path(&path, std::slice::from_ref(&pack)).unwrap();
    let sibling = profile_data_dir(&dirs, "other").unwrap();
    fs::create_dir_all(&sibling).unwrap();
    fs::write(sibling.join("world.dat"), b"keep").unwrap();
    let source = profile_data_dir(&dirs, &pack.id).unwrap();
    symlink(&sibling, &source).unwrap();
    assert!(delete_profile_at_path(
        &path,
        DeleteProfileRequest {
            id: pack.id.clone()
        },
        &dirs
    )
    .is_err());
    assert_eq!(fs::read(sibling.join("world.dat")).unwrap(), b"keep");
    fs::remove_file(&source).unwrap();
    fs::create_dir(&source).unwrap();
    symlink(&sibling, source.join("link")).unwrap();
    assert!(duplicate_profile_at_path(
        &path,
        DuplicateProfileRequest {
            id: pack.id.clone(),
            name: None
        },
        &dirs
    )
    .is_err());
    assert!(!profile_data_dir(&dirs, "winterpack-copy").unwrap().exists());
    assert_eq!(load_profiles_from_path(&path).unwrap(), [pack]);
}

#[test]
fn duplicate_without_source_data_does_not_adopt_unregistered_worlds() {
    let root = tempfile::tempdir().unwrap();
    let dirs = test_directories(root.path());
    let path = root.path().join("profiles.json");
    let pack = winterpack_profile_fixture();
    save_profiles_to_path(&path, std::slice::from_ref(&pack)).unwrap();
    let existing = profile_data_dir(&dirs, "winterpack-copy").unwrap();
    fs::create_dir_all(&existing).unwrap();
    fs::write(existing.join("world.dat"), b"keep").unwrap();
    assert!(duplicate_profile_at_path(
        &path,
        DuplicateProfileRequest {
            id: pack.id.clone(),
            name: None
        },
        &dirs
    )
    .is_err());
    assert_eq!(fs::read(existing.join("world.dat")).unwrap(), b"keep");
    assert_eq!(load_profiles_from_path(&path).unwrap(), [pack]);
}
