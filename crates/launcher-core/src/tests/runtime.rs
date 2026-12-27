use super::*;
use crate::operations::build_repair_auxiliary_download_plan_for_profile;
use crate::packwiz::repair_catalog_entry_for_profile;
use crate::runtime::extract_managed_java_runtime_tar_gz;
use shared::{
    DownloadItem, DownloadKind, DownloadPlan, JavaRuntimeDownloadRequest, LauncherOperation,
};

#[test]
fn managed_java_runtime_download_plan_targets_runtime_directory() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let plan = build_managed_java_runtime_download_plan(
        JavaRuntimeDownloadRequest {
            runtime_id: "Java 21 LTS".to_owned(),
            url: "https://downloads.example/java-21.zip".to_owned(),
            sha1: Some("abc123".to_owned()),
            size: Some(4096),
            archive_file_name: Some("java-21.zip".to_owned()),
        },
        &directories,
    )
    .expect("managed Java plan should build");

    assert_eq!(plan.version_id, "java-21-lts");
    assert_eq!(plan.items.len(), 1);
    let item = &plan.items[0];
    assert_eq!(item.kind, DownloadKind::JavaRuntimeArchive);
    assert_eq!(item.url, "https://downloads.example/java-21.zip");
    assert_eq!(item.sha1.as_deref(), Some("abc123"));
    assert_eq!(item.size, Some(4096));
    assert_eq!(
        item.destination,
        "C:/data/runtimes/java-21-lts/downloads/java-21.zip"
    );
}

#[test]
fn managed_java_runtime_download_plan_rejects_archive_path_escape() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    assert!(build_managed_java_runtime_download_plan(
        JavaRuntimeDownloadRequest {
            runtime_id: "java-21".to_owned(),
            url: "https://downloads.example/java-21.zip".to_owned(),
            sha1: None,
            size: None,
            archive_file_name: Some("../escape.zip".to_owned()),
        },
        &directories,
    )
    .is_err());
}

#[test]
fn managed_java_runtime_download_plan_rejects_non_http_urls() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    assert!(build_managed_java_runtime_download_plan(
        JavaRuntimeDownloadRequest {
            runtime_id: "java-21".to_owned(),
            url: "file:///C:/temp/java-21.zip".to_owned(),
            sha1: None,
            size: None,
            archive_file_name: Some("java-21.zip".to_owned()),
        },
        &directories,
    )
    .is_err());
}

#[test]
fn managed_java_runtime_install_plan_validates_staged_archive() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let archive = root.path().join("runtimes/java-21/downloads/java-21.zip");
    fs::create_dir_all(archive.parent().expect("archive parent should exist"))
        .expect("archive parent should create");
    fs::write(&archive, "zip").expect("archive fixture should write");
    let plan = DownloadPlan {
        version_id: "java-21".to_owned(),
        items: vec![DownloadItem {
            id: "java-runtime-archive-java-21".to_owned(),
            kind: DownloadKind::JavaRuntimeArchive,
            url: "https://downloads.example/java-21.zip".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(3),
            destination: display_path(&archive),
        }],
    };

    let operation = plan_managed_java_runtime_install(&plan).expect("runtime install should plan");

    assert_eq!(operation.operation, LauncherOperation::InstallJavaRuntime);
    assert_eq!(operation.subject_id, "java-21");
    assert_eq!(
        operation
            .events
            .last()
            .and_then(|event| event.progress_percent),
        Some(100)
    );
    assert!(operation
        .events
        .iter()
        .any(|event| event.message.contains("ready for archive extraction")));
}

#[test]
fn managed_java_runtime_install_plan_rejects_missing_archive() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let archive = root.path().join("runtimes/java-21/downloads/java-21.zip");
    let plan = DownloadPlan {
        version_id: "java-21".to_owned(),
        items: vec![DownloadItem {
            id: "java-runtime-archive-java-21".to_owned(),
            kind: DownloadKind::JavaRuntimeArchive,
            url: "https://downloads.example/java-21.zip".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive),
        }],
    };

    assert!(plan_managed_java_runtime_install(&plan).is_err());
}

#[test]
fn managed_java_runtime_install_plan_rejects_non_runtime_items() {
    let plan = DownloadPlan {
        version_id: "java-21".to_owned(),
        items: vec![DownloadItem {
            id: "client-1.21.8".to_owned(),
            kind: DownloadKind::ClientJar,
            url: "https://downloads.example/client.jar".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: "C:/cache/versions/1.21.8/client.jar".to_owned(),
        }],
    };

    assert!(plan_managed_java_runtime_install(&plan).is_err());
}

fn check_java_cache_repair(item: &DownloadItem) {
    let path = Path::new(&item.destination);
    let valid = fs::read(path).unwrap();
    fs::write(path, &valid[..valid.len() - 8]).unwrap();
    assert!(!download_item_matches(path, item).unwrap());
    assert_eq!(
        write_download_item_bytes(item, &valid).unwrap(),
        DownloadOutcome::Downloaded
    );
    assert!(download_item_matches(path, item).unwrap());
}

#[test]
fn managed_java_runtime_install_extracts_zip_archive() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let archive = root.path().join("runtimes/java-21/downloads/java-21.zip");
    write_zip_archive(
        &archive,
        &[
            ("bin/java.exe", b"java binary".as_slice()),
            ("release", b"JAVA_VERSION=\"21\"".as_slice()),
        ],
    );
    let plan = DownloadPlan {
        version_id: "java-21".to_owned(),
        items: vec![DownloadItem {
            id: "java-runtime-archive-java-21".to_owned(),
            kind: DownloadKind::JavaRuntimeArchive,
            url: "https://downloads.example/java-21.zip".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive),
        }],
    };

    check_java_cache_repair(&plan.items[0]);
    let operation =
        execute_managed_java_runtime_install(&plan).expect("runtime archive should install");

    assert_eq!(operation.operation, LauncherOperation::InstallJavaRuntime);
    assert_eq!(operation.subject_id, "java-21");
    assert_eq!(
        fs::read(root.path().join("runtimes/java-21/bin/java.exe"))
            .expect("java binary should extract"),
        b"java binary"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("runtimes/java-21/release"))
            .expect("release file should extract"),
        "JAVA_VERSION=\"21\""
    );
    assert!(operation
        .events
        .iter()
        .any(|event| event.message.contains("Extracted 2 Java runtime file")));
    assert!(operation
        .events
        .last()
        .expect("completion event should exist")
        .message
        .contains("is installed"));
}

#[test]
fn native_library_extraction_writes_allowed_native_files_only() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let archive = root
        .path()
        .join("cache/natives/1.21.8/native-1.0.0-natives-windows.jar");
    write_zip_archive(
        &archive,
        &[
            ("native.dll", b"dll".as_slice()),
            ("libnative.so", b"so".as_slice()),
            ("META-INF/MANIFEST.MF", b"manifest".as_slice()),
            ("windows/x64/org/example/nested.dll", b"nested".as_slice()),
            ("readme.txt", b"text".as_slice()),
            (
                "windows/x64/org/example/nested.dll.sha1",
                b"sidecar".as_slice(),
            ),
        ],
    );
    let plan = DownloadPlan {
        version_id: "1.21.8".to_owned(),
        items: vec![DownloadItem {
            id: "native-library-example".to_owned(),
            kind: DownloadKind::NativeLibrary,
            url: "https://example.invalid/native.jar".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive),
        }],
    };

    let extracted = extract_native_libraries_from_download_plan(&plan)
        .expect("native libraries should extract");

    assert_eq!(extracted, 3);
    assert_eq!(
        fs::read(root.path().join("cache/natives/1.21.8/native.dll"))
            .expect("native dll should extract"),
        b"dll"
    );
    assert_eq!(
        fs::read(root.path().join("cache/natives/1.21.8/libnative.so"))
            .expect("native so should extract"),
        b"so"
    );
    assert_eq!(
        fs::read(root.path().join("cache/natives/1.21.8/nested.dll"))
            .expect("nested native dll should extract flat"),
        b"nested"
    );
    assert_eq!(
        fs::read(root.path().join("cache/natives/1.21.8/java/native.dll"))
            .expect("native dll should mirror into java child directory"),
        b"dll"
    );
    assert_eq!(
        fs::read(root.path().join("cache/natives/1.21.8/java/nested.dll"))
            .expect("nested native dll should mirror flat into java child directory"),
        b"nested"
    );
    assert!(!root
        .path()
        .join("cache/natives/1.21.8/META-INF/MANIFEST.MF")
        .exists());
    assert!(!root
        .path()
        .join("cache/natives/1.21.8/nested.dll.sha1")
        .exists());
}

#[test]
fn native_library_extraction_rejects_path_traversal() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let archive = root
        .path()
        .join("cache/natives/1.21.8/native-1.0.0-natives-windows.jar");
    write_zip_archive(&archive, &[("../escape.dll", b"escape".as_slice())]);
    let plan = DownloadPlan {
        version_id: "1.21.8".to_owned(),
        items: vec![DownloadItem {
            id: "native-library-example".to_owned(),
            kind: DownloadKind::NativeLibrary,
            url: "https://example.invalid/native.jar".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive),
        }],
    };

    assert!(extract_native_libraries_from_download_plan(&plan).is_err());
    assert!(!root.path().join("cache/natives/escape.dll").exists());
}

#[test]
fn managed_java_runtime_install_extracts_tar_gz_archive() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let archive = root
        .path()
        .join("runtimes/java-21/downloads/java-21.tar.gz");
    write_tar_gz_archive(
        &archive,
        &[
            ("bin/java", b"java binary".as_slice()),
            ("release", b"JAVA_VERSION=\"21\"".as_slice()),
        ],
    );
    let plan = DownloadPlan {
        version_id: "java-21".to_owned(),
        items: vec![DownloadItem {
            id: "java-runtime-archive-java-21".to_owned(),
            kind: DownloadKind::JavaRuntimeArchive,
            url: "https://downloads.example/java-21.tar.gz".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive),
        }],
    };

    check_java_cache_repair(&plan.items[0]);
    let operation =
        execute_managed_java_runtime_install(&plan).expect("runtime archive should install");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |file: &str| {
            fs::metadata(root.path().join("runtimes/java-21").join(file))
                .unwrap()
                .permissions()
                .mode()
        };
        assert_ne!(mode("bin/java") & 0o100, 0);
        assert_eq!(mode("release") & 0o111, 0);
    }
    assert_eq!(operation.operation, LauncherOperation::InstallJavaRuntime);
    assert_eq!(operation.subject_id, "java-21");
    assert_eq!(
        fs::read(root.path().join("runtimes/java-21/bin/java"))
            .expect("java binary should extract"),
        b"java binary"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("runtimes/java-21/release"))
            .expect("release file should extract"),
        "JAVA_VERSION=\"21\""
    );
    assert!(operation
        .events
        .iter()
        .any(|event| event.message.contains("Extracted 2 Java runtime file")));
}

#[test]
fn managed_java_runtime_install_rejects_zip_path_traversal() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let archive = root.path().join("runtimes/java-21/downloads/java-21.zip");
    write_zip_archive(&archive, &[("../escape.txt", b"escape".as_slice())]);
    let plan = DownloadPlan {
        version_id: "java-21".to_owned(),
        items: vec![DownloadItem {
            id: "java-runtime-archive-java-21".to_owned(),
            kind: DownloadKind::JavaRuntimeArchive,
            url: "https://downloads.example/java-21.zip".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive),
        }],
    };

    assert!(execute_managed_java_runtime_install(&plan).is_err());
    assert!(!root.path().join("runtimes/escape.txt").exists());
}

#[test]
fn runtime_aliases_only_copy_regular_files_from_the_same_archive() {
    for (target, valid) in [
        ("../java.base/LICENSE", true),
        ("../../outside", false),
        ("../../../../escape", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("outside"), b"not part of the archive").unwrap();
        let archive = root.join("java.tar.gz");
        let file = fs::File::create(&archive).unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            file,
            flate2::Compression::default(),
        ));
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_mode(0o777);
        link.set_size(0);
        tar.append_link(&mut link, "legal/java.desktop/LICENSE", target)
            .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(7);
        tar.append_data(&mut header, "legal/java.base/LICENSE", &b"license"[..])
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        let item = DownloadItem {
            id: "java".into(),
            kind: DownloadKind::JavaRuntimeArchive,
            url: "https://example.invalid/java.tar.gz".into(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive),
        };
        assert_eq!(
            extract_managed_java_runtime_tar_gz(&item, root).is_ok(),
            valid
        );
        let dest = root.join("legal/java.desktop/LICENSE");
        assert!(!dest.is_symlink());
        assert_eq!(dest.exists(), valid);
        if valid {
            assert_eq!(fs::read(dest).unwrap(), b"license");
        }
    }
}

#[test]
fn managed_java_runtime_install_rejects_tar_gz_path_traversal() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let archive = root.path().join("runtimes/java-21/downloads/java-21.tgz");
    write_raw_tar_gz_archive(&archive, &[("../escape.txt", b"escape".as_slice())]);
    let plan = DownloadPlan {
        version_id: "java-21".to_owned(),
        items: vec![DownloadItem {
            id: "java-runtime-archive-java-21".to_owned(),
            kind: DownloadKind::JavaRuntimeArchive,
            url: "https://downloads.example/java-21.tgz".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive),
        }],
    };

    assert!(execute_managed_java_runtime_install(&plan).is_err());
    assert!(!root.path().join("runtimes/escape.txt").exists());
}

#[test]
fn install_auxiliary_download_plan_combines_pack_files_and_modloader() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    let plan = build_install_auxiliary_download_plan_from_catalog(
        "winterpack",
        &demo_packs(),
        &[winterpack_profile_fixture()],
        &directories,
    )
    .expect("auxiliary plan should build");

    assert_eq!(plan.version_id, "winterpack");
    assert!(plan
        .items
        .iter()
        .any(|item| item.kind == DownloadKind::PackFile));
    assert!(plan
        .items
        .iter()
        .any(|item| item.kind == DownloadKind::ModLoaderInstaller));
}

#[test]
fn install_auxiliary_download_plan_for_pack_profile_uses_packwiz_and_modloader() {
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

    let plan = build_install_auxiliary_download_plan_for_pack_profile(&profile, &directories)
        .expect("auxiliary plan should build");

    assert_eq!(plan.version_id, "winterpack");
    assert!(plan.items.iter().any(|item| {
        item.kind == DownloadKind::PackFile
            && item.url == "https://modpacks.dylan.lol/winterpack-modpack/pack.toml"
    }));
    assert!(plan
        .items
        .iter()
        .any(|item| item.kind == DownloadKind::ModLoaderInstaller));
}

#[test]
fn repair_auxiliary_download_plan_skips_modloader_for_vanilla_profiles() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let profile = ProfileSummary {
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
    };

    let plan = build_repair_auxiliary_download_plan_for_profile(&profile, &directories)
        .expect("auxiliary plan should build");

    assert_eq!(plan.version_id, "latest-release-auxiliary");
    assert!(plan.items.is_empty());
}

#[test]
fn repair_pack_file_planning_only_uses_catalog_for_installed_pack_profiles() {
    let catalog = vec![ModpackCatalogEntry {
        id: "winterpack".to_owned(),
        display_name: Some("WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
        instance_name: "WinterPack".to_owned(),
        description: None,
        author: None,
        tags: Vec::new(),
        last_updated: Some("10/30/2025".to_owned()),
        category: None,
        min_ram: None,
        recommended_ram: None,
        default_server: None,
        changelog: None,
        default: false,
    }];
    let installed_profile = ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.20.1".to_owned(),
        installed_pack_version: Some("10/01/2025".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let manual_profile = ProfileSummary {
        installed_pack_version: None,
        ..installed_profile.clone()
    };

    assert_eq!(
        repair_catalog_entry_for_profile(&installed_profile, &catalog)
            .map(|entry| entry.id.as_str()),
        Some("winterpack")
    );
    assert!(repair_catalog_entry_for_profile(&manual_profile, &catalog).is_none());
}
