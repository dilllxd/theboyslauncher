use super::*;
use crate::loaders::{
    build_modloader_download_plan_for_profile,
    build_modloader_download_plan_for_profile_and_version,
};
use crate::operations::append_modloader_items_for_pack_info;
use crate::packwiz::{pack_file_download_item, CuratedPackFile};
use shared::{DownloadItem, DownloadKind, DownloadPlan, LauncherOperation, MinecraftVersionType};
use std::collections::HashMap;

#[test]
fn minecraft_manifest_resolves_latest_release_by_default() {
    let manifest = minecraft_manifest_fixture();

    let version = resolve_minecraft_version(&manifest, None).expect("version should resolve");

    assert_eq!(version.id, "1.21.8");
    assert_eq!(version.version_type, MinecraftVersionType::Release);
    assert_eq!(version.release_time, "2025-07-17T12:00:00+00:00");
}

#[test]
fn minecraft_manifest_resolves_explicit_snapshot() {
    let manifest = minecraft_manifest_fixture();

    let version =
        resolve_minecraft_version(&manifest, Some("25w31a")).expect("version should resolve");

    assert_eq!(version.id, "25w31a");
    assert_eq!(version.version_type, MinecraftVersionType::Snapshot);
}

#[test]
fn minecraft_manifest_rejects_unknown_versions() {
    let manifest = minecraft_manifest_fixture();

    assert!(resolve_minecraft_version(&manifest, Some("missing")).is_err());
}

#[test]
fn download_plan_includes_client_asset_index_and_libraries() {
    let details = minecraft_details_fixture();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    let plan = build_download_plan(&details, &directories).expect("plan should build");

    assert_eq!(plan.version_id, "1.21.8");
    assert!(plan
        .items
        .iter()
        .any(|item| item.kind == DownloadKind::ClientJar
            && item.destination == "C:/cache/versions/1.21.8/client.jar"));
    assert!(plan
        .items
        .iter()
        .any(|item| item.kind == DownloadKind::AssetIndex
            && item.destination == "C:/cache/assets/indexes/17.json"));
    assert!(plan
        .items
        .iter()
        .any(|item| item.kind == DownloadKind::Library
            && item
                .destination
                .ends_with("com/example/core/1.0.0/core-1.0.0.jar")));
    let has_legacy_native = plan.items.iter().any(|item| {
        item.kind == DownloadKind::NativeLibrary
            && item.id == "native-library-com.example:native:1.0.0-natives-windows"
            && item.destination == "C:/cache/natives/1.21.8/native-1.0.0-natives-windows.jar"
    });
    assert_eq!(has_legacy_native, cfg!(windows));
    let has_modern_native = plan.items.iter().any(|item| {
        item.kind == DownloadKind::NativeLibrary
            && item.id == "native-library-org.lwjgl:lwjgl-glfw:3.3.1:natives-windows"
            && item.destination == "C:/cache/natives/1.21.8/lwjgl-glfw-3.3.1-natives-windows.jar"
    });
    let modern_native_on_classpath = plan
        .items
        .iter()
        .any(|item| item.id == "library-org.lwjgl:lwjgl-glfw:3.3.1:natives-windows");
    assert_eq!(has_modern_native, cfg!(target_os = "windows"));
    assert!(!modern_native_on_classpath);
}

#[test]
fn download_plan_adds_modern_jna_for_old_narrator_snapshots() {
    let mut details = minecraft_details_fixture();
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
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    let plan = build_download_plan(&details, &directories).expect("plan should build");
    let compat_jna = plan
        .items
        .iter()
        .find(|item| item.id == format!("library-{COMPAT_JNA_COORDINATE}"))
        .expect("compat JNA should be planned");

    assert_eq!(
        compat_jna.destination,
        "C:/cache/libraries/net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar"
    );
    assert_eq!(compat_jna.sha1.as_deref(), Some(COMPAT_JNA_SHA1));
}

#[test]
fn download_plan_applies_os_rules_to_libraries() {
    let details = minecraft_details_fixture();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    let plan = build_download_plan(&details, &directories).expect("plan should build");
    let has_windows_only = plan
        .items
        .iter()
        .any(|item| item.id == "library-com.example:windows-only:1.0.0");

    assert_eq!(has_windows_only, cfg!(target_os = "windows"));
}

#[test]
fn download_plan_rejects_non_http_manifest_urls() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let mut details = minecraft_details_fixture();
    details.downloads.client.url = "file:///C:/temp/client.jar".to_owned();

    assert!(build_download_plan(&details, &directories).is_err());
}

#[test]
fn download_plan_rejects_escaping_library_paths() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let mut details = minecraft_details_fixture();
    details.libraries[0]
        .downloads
        .artifact
        .as_mut()
        .expect("fixture has artifact")
        .path = "../outside.jar".to_owned();

    assert!(build_download_plan(&details, &directories).is_err());
}

#[test]
fn fabric_and_quilt_modloader_metadata_plans_use_requested_loader_version() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let fabric_profile = ProfileSummary {
        id: "fabric-versioned".to_owned(),
        name: "Fabric Versioned".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let quilt_profile = ProfileSummary {
        id: "quilt-versioned".to_owned(),
        name: "Quilt Versioned".to_owned(),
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

    let fabric_plan = build_modloader_download_plan_for_profile_with_loader_version(
        &fabric_profile,
        Some("0.16.14"),
        &directories,
    )
    .expect("Fabric metadata plan should build");
    let quilt_plan = build_modloader_download_plan_for_profile_with_loader_version(
        &quilt_profile,
        Some("0.26.0"),
        &directories,
    )
    .expect("Quilt metadata plan should build");

    assert_eq!(
        fabric_plan.items[0].url,
        "https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.16.14"
    );
    assert_eq!(
        quilt_plan.items[0].url,
        "https://meta.quiltmc.org/v3/versions/loader/1.20.1/0.26.0"
    );
}

#[tokio::test]
async fn minecraft_metadata_fetch_rejects_non_http_urls_before_requesting() {
    assert!(
        fetch_minecraft_version_details("file:///C:/temp/version.json")
            .await
            .is_err()
    );
    assert!(fetch_minecraft_asset_index("file:///C:/temp/assets.json")
        .await
        .is_err());
}

#[test]
fn download_plan_extends_with_asset_objects() {
    let details = minecraft_details_fixture();
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let mut plan = build_download_plan(&details, &directories).expect("plan should build");
    let asset_index = minecraft_asset_index_fixture();

    extend_download_plan_with_assets(&mut plan, &asset_index, &directories)
        .expect("assets should plan");

    let asset_items = plan
        .items
        .iter()
        .filter(|item| item.kind == DownloadKind::AssetObject)
        .collect::<Vec<_>>();
    assert_eq!(asset_items.len(), 2);
    assert_eq!(
        asset_items[0].destination,
        "C:/cache/assets/objects/12/1234567890abcdef"
    );
    assert_eq!(
        asset_items[1].url,
        "https://resources.download.minecraft.net/ab/abcdef1234567890"
    );
}

#[test]
fn curated_pack_file_download_plan_targets_profile_directory() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    let plan = build_curated_pack_file_download_plan("winterpack", &directories)
        .expect("pack files should plan");

    assert_eq!(plan.version_id, "winterpack");
    assert_eq!(plan.items.len(), 1);
    assert!(plan.items.iter().all(|item| {
        item.kind == DownloadKind::PackFile
            && item.destination.starts_with("C:/data/profiles/winterpack/")
    }));
    assert_eq!(
        plan.items[0].url,
        "https://modpacks.dylan.lol/winterpack-modpack/pack.toml"
    );
    assert!(plan.items[0].destination.ends_with("/pack.toml"));
    assert_eq!(plan.items[0].sha1, None);
}

#[test]
fn curated_pack_file_download_plan_rejects_unknown_pack() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    assert!(build_curated_pack_file_download_plan("missing-pack", &directories).is_err());
}

#[test]
fn pack_file_download_item_rejects_profile_escape_targets() {
    let root = Path::new("C:/data/profiles/winterpack");
    let file = CuratedPackFile {
        id: "bad-file".to_owned(),
        url: "https://cdn.theboys.example/bad.jar".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        target_path: "../escape.jar".to_owned(),
        preserve: false,
    };

    assert!(pack_file_download_item(root, file).is_err());
}

#[test]
fn pack_file_download_item_rejects_non_http_urls() {
    let root = Path::new("C:/data/profiles/winterpack");
    let file = CuratedPackFile {
        id: "bad-file".to_owned(),
        url: "file:///C:/Users/server/.ssh/id_rsa".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        target_path: "mods/bad.jar".to_owned(),
        preserve: false,
    };

    assert!(pack_file_download_item(root, file).is_err());
}

#[test]
fn modloader_download_plan_builds_fabric_metadata_item() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "fabric-night".to_owned(),
        name: "Fabric Night".to_owned(),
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

    let plan = build_modloader_download_plan_for_profile(&profile, &directories)
        .expect("modloader plan should build");

    assert_eq!(plan.version_id, "fabric-night-fabric");
    assert_eq!(plan.items.len(), 1);
    let item = &plan.items[0];
    assert_eq!(item.kind, DownloadKind::ModLoaderMetadata);
    assert_eq!(
        item.url,
        "https://meta.fabricmc.net/v2/versions/loader/1.21.8"
    );
    assert_eq!(
        item.destination,
        "C:/cache/modloaders/fabric-loader/1.21.8/profiles/fabric-night/metadata.json"
    );
}

#[test]
fn modloader_download_plan_builds_forge_installer_item() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "forge-night".to_owned(),
        name: "Forge Night".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.20.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };

    let plan = build_modloader_download_plan_for_profile(&profile, &directories)
        .expect("modloader plan should build");

    assert_eq!(plan.version_id, "forge-night-forge");
    let item = &plan.items[0];
    assert_eq!(item.kind, DownloadKind::ModLoaderInstaller);
    assert!(item
        .url
        .ends_with("/1.20.1-47.4.10/forge-1.20.1-47.4.10-installer.jar"));
    assert_eq!(
        item.destination,
        "C:/cache/modloaders/forge/1.20.1-47.4.10/forge-installer.jar"
    );
}

#[test]
fn modloader_download_plan_prefers_packwiz_forge_version() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.20.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };

    let plan = build_modloader_download_plan_for_profile_and_version(
        &profile,
        Some("47.4.0"),
        &directories,
    )
    .expect("modloader plan should build");

    assert_eq!(plan.version_id, "winterpack-forge");
    let item = &plan.items[0];
    assert_eq!(item.kind, DownloadKind::ModLoaderInstaller);
    assert!(item
        .url
        .ends_with("/1.20.1-47.4.0/forge-1.20.1-47.4.0-installer.jar"));
    assert_eq!(
        item.destination,
        "C:/cache/modloaders/forge/1.20.1-47.4.0/forge-installer.jar"
    );
}

#[test]
fn modloader_download_plan_builds_neoforge_installer_item() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "neoforge-night".to_owned(),
        name: "NeoForge Night".to_owned(),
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

    let plan = build_modloader_download_plan_for_profile(&profile, &directories)
        .expect("modloader plan should build");

    assert_eq!(plan.version_id, "neoforge-night-neoforge");
    let item = &plan.items[0];
    assert_eq!(item.kind, DownloadKind::ModLoaderInstaller);
    assert_eq!(
            item.url,
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-installer.jar"
        );
    assert_eq!(
        item.destination,
        "C:/cache/modloaders/neoforge/21.1.1/neoforge-installer.jar"
    );
}

#[test]
fn modloader_download_plan_rejects_missing_installer_catalog_entries() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "forge-latest".to_owned(),
        name: "Forge Latest".to_owned(),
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

    assert!(build_modloader_download_plan_for_profile(&profile, &directories).is_err());
}

#[test]
fn modloader_download_plan_rejects_vanilla_profiles() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "vanilla".to_owned(),
        name: "Vanilla".to_owned(),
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

    assert!(build_modloader_download_plan_for_profile(&profile, &directories).is_err());
}

#[test]
fn packwiz_modloader_plan_uses_pack_metadata_over_stale_profile_loader() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let stale_profile = ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Fabric,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: Some("10/30/2025".to_owned()),
        last_played: Some("Yesterday".to_owned()),
        memory_mb: 6144,
        jvm_args: vec!["-Dtheboyslauncher.pack=winterpack".to_owned()],
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let pack_info = PackwizPackInfo {
        name: Some("WinterPack".to_owned()),
        author: None,
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "1.20.1".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: Some("index.toml".to_owned()),
        index_hash_format: Some("sha256".to_owned()),
        index_hash: Some(
            "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701".to_owned(),
        ),
    };
    let mut plan = DownloadPlan {
        version_id: "winterpack".to_owned(),
        items: Vec::new(),
    };

    append_modloader_items_for_pack_info(&mut plan, &stale_profile, &pack_info, &directories)
        .expect("pack metadata should override stale profile loader during repair/update planning");

    assert!(plan.items.iter().any(|item| {
        item.kind == DownloadKind::ModLoaderInstaller
            && item
                .destination
                .ends_with("modloaders/forge/1.20.1-47.4.0/forge-installer.jar")
            && item.url.ends_with("/forge-1.20.1-47.4.0-installer.jar")
    }));
    assert!(!plan.items.iter().any(|item| item.url.contains("fabric")));
}

#[tokio::test]
async fn repair_auxiliary_download_plan_for_manual_profile_falls_back_to_modloader_only() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
        id: "manual-forge".to_owned(),
        name: "Manual Forge".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.20.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };

    let plan =
        fetch_repair_auxiliary_download_plan_for_profile_with_catalog(&profile, &[], &directories)
            .await
            .expect("manual profile repair should plan");

    assert_eq!(plan.version_id, "manual-forge-auxiliary");
    assert!(plan
        .items
        .iter()
        .all(|item| item.kind == DownloadKind::ModLoaderInstaller));
}

#[test]
fn download_artifact_plan_reports_pending_items_without_execution() {
    let plan = DownloadPlan {
        version_id: "winterpack".to_owned(),
        items: vec![
            DownloadItem {
                id: "pack-file".to_owned(),
                kind: DownloadKind::PackFile,
                url: "https://cdn.theboys.example/pack-file.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: "C:/data/profiles/winterpack/mods/pack-file.jar".to_owned(),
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
                destination: "C:/cache/modloaders/fabric/metadata.json".to_owned(),
            },
        ],
    };

    let operation = plan_download_artifacts(&plan);

    assert_eq!(operation.operation, LauncherOperation::DownloadArtifacts);
    assert_eq!(operation.subject_id, "winterpack");
    assert!(operation
        .events
        .iter()
        .any(|event| event.message == "Artifact pending: pack-file (pack file)"));
    assert!(operation
        .events
        .iter()
        .any(|event| event.message == "Artifact pending: fabric-loader (modloader metadata)"));
}

#[test]
fn launcher_event_log_stores_player_facing_download_progress() {
    let plan = DownloadPlan {
        version_id: "winterpack-modloader-artifacts".to_owned(),
        items: vec![
            DownloadItem {
                id: "client-1.21.8".to_owned(),
                kind: DownloadKind::ClientJar,
                url: "https://cdn.theboys.example/client.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(20),
                destination: "C:/cache/versions/1.21.8/client.jar".to_owned(),
            },
            DownloadItem {
                id: "asset-object-minecraft/sounds/random/click.ogg".to_owned(),
                kind: DownloadKind::AssetObject,
                url: "https://resources.download.minecraft.net/00/click.ogg".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(16),
                destination: "C:/cache/assets/objects/00/click.ogg".to_owned(),
            },
            DownloadItem {
                id: "forge-bootstrap".to_owned(),
                kind: DownloadKind::ModLoaderInstaller,
                url: "https://maven.minecraftforge.net/bootstrap.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(12),
                destination: "C:/cache/modloaders/forge/bootstrap.jar".to_owned(),
            },
        ],
    };
    let raw_plan = plan_download_artifacts(&plan);
    let event_log = LauncherEventLog::new();

    event_log
        .record_plan(&raw_plan)
        .expect("plan should record");
    let events = event_log.list(None).expect("events should list");
    let messages = events
        .iter()
        .map(|event| event.message.as_str())
        .collect::<Vec<_>>();

    assert!(messages.contains(&"Waiting to download Minecraft client"));
    assert!(messages.contains(&"Waiting to download Minecraft assets"));
    assert!(messages.contains(&"Waiting to download mod loader files"));
    assert!(messages.contains(&"Checking downloaded files."));
    assert!(messages.contains(&"Files are ready."));
    assert!(messages.iter().all(|message| {
        !message.contains("Artifact pending:")
            && !message.contains("File download completed")
            && !message.contains("(client jar")
            && !message.contains("(modloader installer")
    }));
}

#[test]
fn download_plan_rejects_invalid_asset_hashes() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let mut plan = DownloadPlan {
        version_id: "1.21.8".to_owned(),
        items: Vec::new(),
    };
    let asset_index = MinecraftAssetIndexObjects {
        objects: HashMap::from([(
            "bad/hash".to_owned(),
            MinecraftAssetObject {
                hash: "x".to_owned(),
                size: 1,
            },
        )]),
    };

    assert!(extend_download_plan_with_assets(&mut plan, &asset_index, &directories).is_err());
}
