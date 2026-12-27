use super::*;
use crate::java::required_java_major_for_profile_version;
use crate::launch::build_launch_plan_for_profile_with_version_details;
use crate::loaders::build_modloader_download_plan_for_profile_and_version;
use crate::modrinth::{modrinth_minecraft_version, ModrinthModpackIndex};
use shared::DownloadKind;

#[test]
fn year_versions_accept_official_families_and_reject_unsafe_or_nonsense_ids() {
    for version in [
        "26.1",
        "26.3",
        "26.1.2",
        "27.1",
        "99.4.2",
        "26.4-snapshot-10",
        "26.4-pre-3",
        "26.4-rc-1",
        "26.1.1-rc-1",
        "1.20.5-pre1",
        "1.21-rc1",
        "25w31a",
    ] {
        assert!(looks_like_minecraft_version(version), "{version}");
    }
    for version in [
        "",
        "2.0",
        "25.4",
        "126.3",
        "26",
        "26.",
        "26..3",
        "26.3.1.2",
        "26.+3",
        "26.3-pre",
        "26.3-pre1",
        "26.3-pre-0",
        "26.3-pre--1",
        "26.3-rc-1-extra",
        "26.3-snapshot-",
        "26.3-snapshot-foo",
        "1.21-prefix1",
        "1.21-rcfoo1",
        "../26.3",
        "26.3/../evil",
        "26.3\\evil",
        "C:/26.3",
        "26.3\0",
        "latest-release",
        "nonsense",
    ] {
        assert!(!looks_like_minecraft_version(version), "{version:?}");
    }
}

#[test]
fn year_versions_java_fallback_preserves_legacy_thresholds_and_metadata_authority() {
    for version in [
        "26.3",
        "26.1.2",
        "26.4-pre-3",
        "26.4-rc-1",
        "27.1-snapshot-1",
    ] {
        assert_eq!(required_java_major_for_minecraft(version), 25, "{version}");
    }
    for (version, expected) in [
        ("1.20.4", 17),
        ("1.20.5-pre1", 21),
        ("1.20.5-rc1", 21),
        ("1.21-pre1", 21),
        ("1.21.8", 21),
        ("1.17-pre1", 16),
    ] {
        assert_eq!(
            required_java_major_for_minecraft(version),
            expected,
            "{version}"
        );
    }
    let mut details: MinecraftVersionDetails =
        serde_json::from_str(mojang_year_version_fixture_json()).unwrap();
    assert_eq!(
        required_java_major_for_profile_version("26.3", Some(&details)),
        25
    );
    details.java_version.as_mut().unwrap().major_version = 26;
    assert_eq!(
        required_java_major_for_profile_version("26.3", Some(&details)),
        26
    );
    assert_eq!(
        required_java_major_for_profile_version("26.4-snapshot-1", None),
        25
    );
}

#[test]
fn year_versions_create_profile_prepares_each_loader_without_downloading() {
    let root = tempfile::tempdir().unwrap();
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    for (loader, pin) in [
        (ModLoader::Fabric, "0.18.1"),
        (ModLoader::Quilt, "0.29.1"),
        (ModLoader::Forge, "62.0.1"),
        (ModLoader::Neoforge, "26.3.0.1"),
    ] {
        let profile = create_profile_at_path(
            &root.path().join(format!("{loader:?}.json")),
            CreateProfileRequest {
                name: format!("Minecraft {loader:?}"),
                loader,
                game_version: "26.3".into(),
                memory_mb: 4096,
            },
        )
        .unwrap();
        let plan = build_modloader_download_plan_for_profile_and_version(
            &profile,
            Some(pin),
            &directories,
        )
        .unwrap();
        assert_eq!(plan.items.len(), 1);
        assert!(plan.items[0].url.contains("26.3") || profile.loader == ModLoader::Neoforge);
    }
    assert!(!Path::new(&directories.cache_dir).exists());
}

#[test]
fn year_versions_official_metadata_builds_download_and_launch_plans_without_downloads() {
    let _java = JavaRuntimeDiscoveryGuard::with_runtime(25, "25.0.1");
    let root = tempfile::tempdir().unwrap();
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let profile = create_profile_at_path(
        &root.path().join("profiles.json"),
        CreateProfileRequest {
            name: "Minecraft".into(),
            loader: ModLoader::Vanilla,
            game_version: "26.3".into(),
            memory_mb: 4096,
        },
    )
    .unwrap();
    let details: MinecraftVersionDetails =
        serde_json::from_str(mojang_year_version_fixture_json()).unwrap();
    let downloads = build_download_plan(&details, &directories).unwrap();
    assert_eq!(downloads.version_id, "26.3");
    assert!(downloads
        .items
        .iter()
        .any(|item| item.kind == DownloadKind::ClientJar));
    let launch = build_launch_plan_for_profile_with_version_details(
        &profile,
        &default_settings(),
        &directories,
        None,
        None,
        Some(&details),
    )
    .unwrap();
    assert!(launch
        .arguments
        .contains(&"net.minecraft.client.main.Main".into()));
    assert_eq!(
        launch_plan_argument_value(&launch.arguments, "--version").as_deref(),
        Some("26.3")
    );
    assert!(launch.java_executable.contains("java-25"));
    assert!(!Path::new(&directories.cache_dir).exists());
}

#[test]
fn year_versions_pack_metadata_and_loader_plans_share_the_validator() {
    for version in [
        "26.3",
        "26.1.2",
        "26.4-pre-3",
        "26.4-rc-1",
        "26.4-snapshot-10",
    ] {
        let index: ModrinthModpackIndex = serde_json::from_value(serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
            "files": [], "dependencies": {"minecraft": version, "fabric-loader": "0.18.1"}
        }))
        .unwrap();
        assert_eq!(modrinth_minecraft_version(&index).unwrap(), version);
        let mut profile = winterpack_profile_fixture();
        profile.game_version = version.into();
        profile.loader = ModLoader::Fabric;
        let directories = LauncherDirectories {
            data_dir: "data".into(),
            config_dir: "config".into(),
            cache_dir: "cache".into(),
            log_dir: "logs".into(),
        };
        let plan = build_modloader_download_plan_for_profile_and_version(
            &profile,
            Some("0.18.1"),
            &directories,
        )
        .unwrap();
        assert!(plan.items[0].url.contains(version));
    }
}
// Mojang 26.3 metadata, fetched 2026-12-06. Client/libraries are never downloaded.
fn mojang_year_version_fixture_json() -> &'static str {
    include_str!("mojang-year-version.json")
}

#[test]
fn minecraft_version_detector_accepts_releases_snapshots_and_prereleases() {
    assert!(looks_like_minecraft_version("1.21.8"));
    assert!(looks_like_minecraft_version("1.5.2"));
    assert!(looks_like_minecraft_version("1.4.7"));
    assert!(looks_like_minecraft_version("25w31a"));
    assert!(looks_like_minecraft_version("1.21-pre1"));
    assert!(looks_like_minecraft_version("1.21-rc1"));
    assert!(!looks_like_minecraft_version("2.0"));
    assert!(!looks_like_minecraft_version("1.21-pre"));
    assert!(!looks_like_minecraft_version("profile-latest"));
}
