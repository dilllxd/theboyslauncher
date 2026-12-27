use super::*;
use crate::build_managed_java_runtime_download_plan;
use shared::LauncherDirectories;

#[test]
fn java_version_parser_handles_legacy_and_modern_versions() {
    assert_eq!(
        parse_java_version(r#"java version "1.8.0_391""#),
        Some(("1.8.0_391".to_owned(), 8))
    );
    assert_eq!(
        parse_java_version(r#"openjdk version "17.0.12" 2024-07-16"#),
        Some(("17.0.12".to_owned(), 17))
    );
    assert_eq!(
        parse_java_version("openjdk 21.0.4 2024-07-16"),
        Some(("21.0.4".to_owned(), 21))
    );
}

#[test]
fn java_release_file_parser_reads_java_version() {
    assert_eq!(
        parse_java_release_version(
            r#"
IMPLEMENTOR="Eclipse Adoptium"
JAVA_VERSION="21.0.4"
"#
        ),
        Some("21.0.4".to_owned())
    );
    assert_eq!(
        parse_java_release_version("JAVA_VERSION='17.0.12'"),
        Some("17.0.12".to_owned())
    );
    assert_eq!(parse_java_release_version("IMPLEMENTOR=\"missing\""), None);
}

#[test]
fn managed_java_runtime_requires_a_working_executable_even_with_release_metadata() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let java = root.path().join("runtimes/java-21/bin/java.exe");
    fs::create_dir_all(java.parent().expect("java parent should exist"))
        .expect("java parent should create");
    fs::write(&java, b"not a real executable").expect("java fixture should write");
    fs::write(
        root.path().join("runtimes/java-21/release"),
        "JAVA_VERSION=\"21.0.4\"\n",
    )
    .expect("release fixture should write");

    assert!(inspect_java_runtime(&java, JavaRuntimeSource::Bundled).is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(
            &java,
            b"#!/bin/sh\necho 'openjdk version \"21.0.4\"' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&java, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(inspect_java_runtime(&java, JavaRuntimeSource::Bundled).is_err());

        fs::write(&java, b"#!/bin/sh\nexit 0\n").unwrap();
        let runtime = inspect_java_runtime(&java, JavaRuntimeSource::Bundled)
            .expect("a successful probe can use release metadata");
        assert_eq!(runtime.version, "21.0.4");
        assert_eq!(runtime.major_version, 21);
    }
}

#[test]
fn required_java_major_tracks_minecraft_generations() {
    assert_eq!(required_java_major_for_minecraft("1.16.5"), 8);
    assert_eq!(required_java_major_for_minecraft("1.17.1"), 16);
    assert_eq!(required_java_major_for_minecraft("1.18.2"), 17);
    assert_eq!(required_java_major_for_minecraft("1.20.4"), 17);
    assert_eq!(required_java_major_for_minecraft("1.20.5"), 21);
    assert_eq!(required_java_major_for_minecraft("1.21.8"), 21);
    assert_eq!(required_java_major_for_minecraft("26.2"), 25);
    assert_eq!(required_java_major_for_minecraft("26w14a"), 25);
}

#[test]
fn java_runtime_selection_prefers_lowest_satisfying_runtime() {
    let runtimes = vec![
        JavaRuntimeSummary {
            id: "java-8".to_owned(),
            path: "C:/Java/8/bin/java.exe".to_owned(),
            version: "1.8.0_391".to_owned(),
            major_version: 8,
            source: JavaRuntimeSource::Path,
        },
        JavaRuntimeSummary {
            id: "java-21".to_owned(),
            path: "C:/Java/21/bin/java.exe".to_owned(),
            version: "21.0.4".to_owned(),
            major_version: 21,
            source: JavaRuntimeSource::JavaHome,
        },
        JavaRuntimeSummary {
            id: "java-17".to_owned(),
            path: "C:/Java/17/bin/java.exe".to_owned(),
            version: "17.0.12".to_owned(),
            major_version: 17,
            source: JavaRuntimeSource::Path,
        },
    ];

    let selected = select_java_runtime(&runtimes, 17).expect("runtime should match");

    assert_eq!(selected.major_version, 17);
}

#[test]
fn java_runtime_selection_requires_java_8_for_legacy_profiles() {
    let runtimes = vec![
        JavaRuntimeSummary {
            id: "java-17".to_owned(),
            path: "C:/Java/17/bin/java.exe".to_owned(),
            version: "17.0.12".to_owned(),
            major_version: 17,
            source: JavaRuntimeSource::Path,
        },
        JavaRuntimeSummary {
            id: "java-8".to_owned(),
            path: "C:/Java/8/bin/java.exe".to_owned(),
            version: "1.8.0_391".to_owned(),
            major_version: 8,
            source: JavaRuntimeSource::Path,
        },
    ];

    let selected = select_java_runtime(&runtimes, 8).expect("Java 8 should match legacy");

    assert_eq!(selected.major_version, 8);
    assert_eq!(selected.path, "C:/Java/8/bin/java.exe");
    assert!(select_java_runtime(&runtimes[..1], 8).is_none());
}

#[test]
fn java_runtime_selection_can_use_bundled_runtime() {
    let runtimes = vec![
        JavaRuntimeSummary {
            id: "java-8".to_owned(),
            path: "C:/Java/8/bin/java.exe".to_owned(),
            version: "1.8.0_391".to_owned(),
            major_version: 8,
            source: JavaRuntimeSource::Path,
        },
        JavaRuntimeSummary {
            id: "java-21-bundled".to_owned(),
            path: "C:/TheBoysLauncher/runtimes/java-21/bin/java.exe".to_owned(),
            version: "21.0.4".to_owned(),
            major_version: 21,
            source: JavaRuntimeSource::Bundled,
        },
    ];

    let selected = select_java_runtime(&runtimes, 21).expect("bundled runtime should match");

    assert_eq!(selected.source, JavaRuntimeSource::Bundled);
    assert_eq!(selected.major_version, 21);
}

#[test]
fn java_launch_executable_selection_returns_compatible_path() {
    let runtimes = vec![JavaRuntimeSummary {
        id: "java-21-bundled".to_owned(),
        path: "C:/TheBoysLauncher/runtimes/java-21/bin/java.exe".to_owned(),
        version: "21.0.4".to_owned(),
        major_version: 21,
        source: JavaRuntimeSource::Bundled,
    }];

    let executable =
        select_java_executable_from_runtimes(&runtimes, 21).expect("Java 21 should match");

    assert_eq!(
        executable,
        "C:/TheBoysLauncher/runtimes/java-21/bin/java.exe"
    );
}

#[test]
fn java_launch_executable_selection_rejects_incompatible_runtime() {
    let runtimes = vec![JavaRuntimeSummary {
        id: "java-17".to_owned(),
        path: "C:/Java/17/bin/java.exe".to_owned(),
        version: "17.0.12".to_owned(),
        major_version: 17,
        source: JavaRuntimeSource::Path,
    }];

    let error = select_java_executable_from_runtimes(&runtimes, 21)
        .expect_err("Java 17 should not satisfy Java 21 launch");
    let message = error.to_string();

    assert!(message.contains("Minecraft requires Java 21 or newer"));
    assert!(message.contains("Java 17 at C:/Java/17/bin/java.exe"));
    assert!(message.contains("Install a managed Java runtime from Settings"));
}

#[test]
fn managed_java_candidate_paths_scan_launcher_runtime_layouts() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    fs::create_dir_all(root.path().join("runtimes/java-21/bin")).expect("create bin runtime");
    fs::create_dir_all(root.path().join("runtimes/java-17")).expect("create flat runtime");
    fs::create_dir_all(root.path().join("runtimes/temurin-21/jdk-21.0.4+7/bin"))
        .expect("create nested JDK runtime");
    fs::write(
        root.path()
            .join("runtimes/java-21/bin")
            .join(java_executable_name()),
        "",
    )
    .expect("write bin java fixture");
    fs::write(
        root.path()
            .join("runtimes/java-17")
            .join(java_executable_name()),
        "",
    )
    .expect("write flat java fixture");
    fs::write(
        root.path()
            .join("runtimes/temurin-21/jdk-21.0.4+7/bin")
            .join(java_executable_name()),
        "",
    )
    .expect("write nested JDK java fixture");

    let mac_bin = root
        .path()
        .join("runtimes/temurin-mac/jdk-21-jre/Contents/Home/bin");
    fs::create_dir_all(&mac_bin).unwrap();
    let candidates = managed_java_candidate_paths_from_root(root.path().join("runtimes"));
    assert!(candidates
        .iter()
        .any(|(path, _)| *path == mac_bin.join(java_executable_name())));

    assert!(candidates
        .iter()
        .all(|(_, source)| *source == JavaRuntimeSource::Bundled));
    assert!(candidates.iter().any(|(path, _)| path.ends_with(
        Path::new("java-21")
            .join("bin")
            .join(java_executable_name())
    )));
    assert!(candidates
        .iter()
        .any(|(path, _)| path.ends_with(Path::new("java-17").join(java_executable_name()))));
    assert!(candidates.iter().any(|(path, _)| path.ends_with(
        Path::new("temurin-21")
            .join("jdk-21.0.4+7")
            .join("bin")
            .join(java_executable_name())
    )));
}

#[test]
fn recommended_java_manifest_entries_build_download_requests() {
    let manifest = recommended_java_runtime_manifest();
    for platform in ["linux-x64", "macos-arm64"] {
        for major in [17, 21, 25] {
            let runtime = manifest
                .iter()
                .find(|e| e.platform == platform && e.major_version == major)
                .unwrap();
            assert!(runtime
                .archive_file_name
                .as_deref()
                .unwrap()
                .ends_with(".tar.gz"));
            assert!(runtime.url.contains("/jre/"));
        }
    }
    let java_21 = manifest
        .iter()
        .find(|entry| entry.major_version == 21)
        .expect("Java 21 recommendation should exist");
    let java_25 = manifest
        .iter()
        .find(|entry| entry.major_version == 25)
        .expect("Java 25 recommendation should exist");
    let java_8 = manifest
        .iter()
        .find(|entry| entry.major_version == 8)
        .expect("Java 8 recommendation should exist");

    assert_eq!(java_21.vendor, "Eclipse Adoptium");
    assert_eq!(java_21.platform, "windows-x64");
    assert!(java_21.url.contains("/binary/latest/21/"));
    assert!(java_25.url.contains("/binary/latest/25/"));
    assert!(java_8.url.contains("/binary/latest/8/"));
    let request = java_runtime_request_from_manifest_entry(java_21);

    assert_eq!(request.runtime_id, "temurin-21-windows-x64");
    assert_eq!(
        request.archive_file_name.as_deref(),
        Some("temurin-21-windows-x64.zip")
    );
    assert_eq!(request.url, java_21.url);
}

#[test]
fn java_runtime_manifest_parses_object_and_normalizes_entries() {
    let manifest = parse_recommended_java_runtime_manifest_json(
        r#"{
              "runtimes": [
                {
                  "runtimeId": " Temurin 21 Windows x64 ",
                  "label": " Temurin 21 LTS ",
                  "vendor": " Eclipse Adoptium ",
                  "majorVersion": 21,
                  "platform": " windows-x64 ",
                  "url": " https://example.com/java/temurin-21.zip ",
                  "sha1": " abc123 ",
                  "size": 12345,
                  "archiveFileName": " temurin-21.zip ",
                  "notes": " Recommended for current Minecraft. "
                }
              ]
            }"#,
    )
    .expect("manifest should parse");

    assert_eq!(manifest.len(), 1);
    assert_eq!(manifest[0].runtime_id, "temurin-21-windows-x64");
    assert_eq!(manifest[0].label, "Temurin 21 LTS");
    assert_eq!(manifest[0].vendor, "Eclipse Adoptium");
    assert_eq!(manifest[0].url, "https://example.com/java/temurin-21.zip");
    assert_eq!(manifest[0].sha1.as_deref(), Some("abc123"));
    assert_eq!(
        manifest[0].archive_file_name.as_deref(),
        Some("temurin-21.zip")
    );
    assert_eq!(manifest[0].notes, "Recommended for current Minecraft.");
}

#[test]
fn java_runtime_manifest_parses_bare_array() {
    let manifest = parse_recommended_java_runtime_manifest_json(
        r#"[
              {
                "runtimeId": "temurin-17-windows-x64",
                "label": "Temurin 17 LTS",
                "vendor": "Eclipse Adoptium",
                "majorVersion": 17,
                "platform": "windows-x64",
                "url": "https://example.com/java/temurin-17.zip",
                "archiveFileName": "temurin-17.zip",
                "notes": "Recommended for older packs."
              }
            ]"#,
    )
    .expect("array manifest should parse");

    assert_eq!(manifest[0].runtime_id, "temurin-17-windows-x64");
    assert_eq!(manifest[0].major_version, 17);
}

#[test]
fn java_runtime_manifest_rejects_duplicate_or_unsafe_entries() {
    assert!(parse_recommended_java_runtime_manifest_json(
        r#"[
                  {
                    "runtimeId": "temurin-21",
                    "label": "Temurin 21",
                    "vendor": "Eclipse Adoptium",
                    "majorVersion": 21,
                    "platform": "windows-x64",
                    "url": "https://example.com/java/temurin-21.zip",
                    "archiveFileName": "temurin-21.zip",
                    "notes": "Current"
                  },
                  {
                    "runtimeId": "Temurin 21",
                    "label": "Temurin 21 Duplicate",
                    "vendor": "Eclipse Adoptium",
                    "majorVersion": 21,
                    "platform": "windows-x64",
                    "url": "https://example.com/java/temurin-21b.zip",
                    "archiveFileName": "temurin-21b.zip",
                    "notes": "Duplicate"
                  }
                ]"#
    )
    .is_err());
    assert!(parse_recommended_java_runtime_manifest_json(
        r#"[
                  {
                    "runtimeId": "bad-url",
                    "label": "Bad URL",
                    "vendor": "Example",
                    "majorVersion": 21,
                    "platform": "windows-x64",
                    "url": "file:///tmp/java.zip",
                    "archiveFileName": "java.zip",
                    "notes": "Nope"
                  }
                ]"#
    )
    .is_err());
    assert!(parse_recommended_java_runtime_manifest_json(
        r#"[
                  {
                    "runtimeId": "bad-archive",
                    "label": "Bad Archive",
                    "vendor": "Example",
                    "majorVersion": 21,
                    "platform": "windows-x64",
                    "url": "https://example.com/java.zip",
                    "archiveFileName": "../java.zip",
                    "notes": "Nope"
                  }
                ]"#
    )
    .is_err());
}

#[test]
fn recommended_java_manifest_entry_targets_managed_runtime_download() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let request = java_runtime_request_from_manifest_entry(
        recommended_java_runtime_manifest()
            .first()
            .expect("recommendation should exist"),
    );

    let plan = build_managed_java_runtime_download_plan(request, &directories)
        .expect("recommended runtime should plan");
    let runtime_id = recommended_java_runtime_manifest()
        .first()
        .expect("recommendation should exist")
        .runtime_id
        .clone();
    let archive_file_name = recommended_java_runtime_manifest()
        .first()
        .expect("recommendation should exist")
        .archive_file_name
        .as_deref()
        .expect("recommendation should include an archive file name")
        .to_owned();

    assert_eq!(plan.version_id, runtime_id);
    assert_eq!(plan.items.len(), 1);
    assert!(plan.items[0]
        .destination
        .replace('\\', "/")
        .ends_with(&format!(
            "data/runtimes/{runtime_id}/downloads/{archive_file_name}"
        )));
}

#[test]
fn java_runtime_summary_can_be_built_from_version_output() {
    let runtime = java_runtime_from_version_output(
        Path::new("C:/Java/21/bin/java.exe"),
        JavaRuntimeSource::JavaHome,
        r#"openjdk version "21.0.4" 2024-07-16"#,
    )
    .expect("runtime should parse");

    assert_eq!(runtime.major_version, 21);
    assert_eq!(runtime.source, JavaRuntimeSource::JavaHome);
    assert!(runtime.id.starts_with("java-21-"));
}

#[test]
fn system_java_scan_only_includes_conventional_installations() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("jdk/bin")).unwrap();
    fs::write(root.join("jdk/bin/java"), []).unwrap();
    fs::write(root.join("java"), []).unwrap();
    let paths = system_java_paths(root, "bin/java");
    assert_eq!(
        paths,
        [(root.join("jdk/bin/java"), JavaRuntimeSource::Path)]
    );
}

#[cfg(unix)]
#[test]
fn java_discovery_probes_aliases_once_and_stops_at_the_requested_version() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut paths = vec![];
    for major in [17, 21, 25] {
        let java = root.join(format!("java-{major}"));
        fs::write(&java,format!("#!/bin/sh\necho {major} >> \"$0.probed\"\necho 'openjdk version \"{major}.0.1\"'\n")).unwrap();
        fs::set_permissions(&java, fs::Permissions::from_mode(0o700)).unwrap();
        paths.push((java.clone(), JavaRuntimeSource::Path));
        let alias = java.with_extension("alias");
        symlink(&java, &alias).unwrap();
        paths.push((alias, JavaRuntimeSource::Path));
    }
    let found = probe_candidates(paths, Some(21));
    assert_eq!(found.len(), 2);
    assert_eq!(select_java_runtime(&found, 21).unwrap().major_version, 21);
    assert!(!root.join("java-17.alias.probed").exists());
    assert!(!root.join("java-25.probed").exists());
}
