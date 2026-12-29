use super::*;
use std::io::Write;
use zip::write::SimpleFileOptions;

fn write(root: &Path, path: &str, body: impl AsRef<[u8]>) {
    let p = root.join(path);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}
fn dirs(root: &Path) -> LauncherDirectories {
    LauncherDirectories {
        data_dir: display_path(&root.join("destination/data")),
        config_dir: display_path(&root.join("destination/config")),
        cache_dir: display_path(&root.join("destination/cache")),
        log_dir: display_path(&root.join("destination/logs")),
    }
}
fn prism(root: &Path) -> ImportSource {
    write(root,"instance.cfg","[General]\nname=Winter Pack\nOverrideMemory=true\nMaxMemAlloc=6144\nOverrideJavaLocation=true\nJavaPath=/usr/bin/java\nOverrideJavaArgs=true\nJvmArgs=-Dthing='two words'\ntotalTimePlayed=125\nlastLaunchTime=123456\n");
    write(
        root,
        "mmc-pack.json",
        r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.4.0"}]}"#,
    );
    fs::create_dir_all(root.join("minecraft")).unwrap();
    inspect_source(root).unwrap().remove(0)
}
fn plan(source: ImportSource, d: &LauncherDirectories) -> FullImportPlan {
    plan_import(
        FullImportRequest {
            name: source.name.clone(),
            source,
            mode: ImportMode::Copy,
        },
        d,
    )
    .unwrap()
}
fn archive(root: &Path, name: &str, entries: &[(&str, &str)]) -> PathBuf {
    let p = root.join(name);
    let mut z = zip::ZipWriter::new(fs::File::create(&p).unwrap());
    for (name, body) in entries {
        z.start_file(*name, SimpleFileOptions::default()).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    p
}
#[test]
fn import_keeps_only_available_java_paths() {
    let t = tempfile::tempdir().unwrap();
    let mut source = prism(&t.path().join("source"));
    let java = t.path().join("java");
    source.java_path = Some(display_path(&java));
    let d = dirs(t.path());
    assert_eq!(
        plan(source.clone(), &d).profile.java_runtime_override_path,
        None
    );
    fs::write(&java, b"fixture").unwrap();
    assert_eq!(
        plan(source.clone(), &d).profile.java_runtime_override_path,
        source.java_path
    );
}

#[test]
fn prism_exact_metadata_and_copy_inventory() {
    let t = tempfile::tempdir().unwrap();
    let s = prism(&t.path().join("source"));
    assert_eq!(s.name, "Winter Pack");
    assert_eq!(s.game_version.as_deref(), Some("1.20.1"));
    assert_eq!(s.loader, Some(ModLoader::Forge));
    assert_eq!(s.loader_version.as_deref(), Some("47.4.0"));
    assert_eq!(s.memory_mb, Some(6144));
    assert_eq!(s.playtime_seconds, Some(125));
    assert_eq!(s.jvm_args, ["-Dthing=two words"]);
    let game = Path::new(&s.game_dir);
    for p in [
        "mods/a.jar",
        "resourcepacks/a.zip",
        "shaderpacks/a.zip",
        "config/config.json",
        "config/mod/config.json",
        "saves/world/level.dat",
        "screenshots/a.png",
        "options.txt",
        "servers.dat",
        "kubejs/server_scripts/x.js",
    ] {
        write(game, p, p);
    }
    for p in [
        "accounts.json",
        "launcher_accounts.json",
        "session.lock",
        "versions/secret.json",
        "libraries/secret.jar",
        "assets/x",
        "logs/latest.log",
    ] {
        write(game, p, "secret");
    }
    let p = plan(s, &dirs(t.path()));
    assert_eq!(p.files.len(), 10);
    assert!(
        !t.path().join("destination").exists(),
        "preview must not write"
    );
    assert!(p.files.iter().all(|f| f.sha256.len() == 64));
}
#[test]
fn realistic_launcher_json_fixtures() {
    let fixtures = [
        (
            "cf",
            "minecraftinstance.json",
            r#"{"name":"CF Pack","gameVersion":"1.20.1","baseModLoader":{"name":"forge-47.4.0","forgeVersion":"47.4.0"},"allocatedMemory":6144,"javaArgsOverride":"-Dfoo=bar"}"#,
            ImportFormat::CurseForge,
            ModLoader::Forge,
            "47.4.0",
        ),
        (
            "atl",
            "instance.json",
            r#"{"id":"1.20.1","launcher":{"name":"ATL Pack","loaderVersion":{"type":"fabric","version":"0.16.14"},"maximumMemory":6144,"javaPath":"/java","javaArguments":"-Dfoo=bar","lastPlayed":"2026-12-01T00:00:00Z"}}"#,
            ImportFormat::AtLauncher,
            ModLoader::Fabric,
            "0.16.14",
        ),
        (
            "ftb",
            "instance.json",
            r#"{"name":"FTB","mcVersion":"1.20.1","modLoader":"forge-47.4.0","memory":6144,"jrePath":"/java","jvmArgs":"-Dfoo=bar","totalPlayTime":125000,"lastPlayed":123456}"#,
            ImportFormat::Ftb,
            ModLoader::Forge,
            "47.4.0",
        ),
        (
            "carbon",
            "instance.json",
            r#"{"name":"Carbon","game_configuration":{"version":{"release":"1.20.1","modloaders":[{"type":"Quilt","version":"0.28.1"}]},"memory":{"min_mb":512,"max_mb":6144},"java_override":{"Path":"/java"},"extra_java_args":"-Dfoo=bar"},"seconds_played":125}"#,
            ImportFormat::GdLauncher,
            ModLoader::Quilt,
            "0.28.1",
        ),
        (
            "gdlegacy",
            "config.json",
            r#"{"name":"GD","loader":{"loaderType":"FABRIC","mcVersion":"1.20.1","loaderVersion":"0.16.14"},"timePlayed":2}"#,
            ImportFormat::GdLauncher,
            ModLoader::Fabric,
            "0.16.14",
        ),
        (
            "gdold",
            "config.json",
            r#"{"modloader":["FORGE","1.20.1","47.4.0",12,34]}"#,
            ImportFormat::GdLauncher,
            ModLoader::Forge,
            "47.4.0",
        ),
    ];
    let t = tempfile::tempdir().unwrap();
    for (folder, file, body, format, kind, pin) in fixtures {
        let root = t.path().join(folder);
        write(&root, file, body);
        let s = inspect_source(&root).unwrap().remove(0);
        assert_eq!(s.format, format, "{folder}");
        assert_eq!(s.loader, Some(kind), "{folder}");
        assert_eq!(s.loader_version.as_deref(), Some(pin), "{folder}");
        assert_eq!(s.game_version.as_deref(), Some("1.20.1"), "{folder}");
        assert!(
            plan_import(
                FullImportRequest {
                    name: s.name.clone(),
                    source: s,
                    mode: ImportMode::Copy
                },
                &dirs(t.path())
            )
            .is_ok(),
            "{folder}"
        );
    }
}
#[test]
fn official_shared_gamedir_profiles_are_distinct_and_forge_is_pinned() {
    let t = tempfile::tempdir().unwrap();
    write(
        t.path(),
        "launcher_profiles.json",
        r#"{"profiles":{"a":{"name":"A","lastVersionId":"forge-custom","gameDir":"custom"},"b":{"name":"B","lastVersionId":"1.20.1","gameDir":"custom"}}}"#,
    );
    write(
        t.path(),
        "versions/forge-custom/forge-custom.json",
        r#"{"inheritsFrom":"1.20.1","libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.4.0"}]}"#,
    );
    fs::create_dir(t.path().join("custom")).unwrap();
    let s = inspect_source(t.path()).unwrap();
    assert_eq!(s.len(), 2);
    assert_ne!(s[0].id, s[1].id);
    assert_eq!(s[0].game_dir, s[1].game_dir);
    assert_eq!(s[0].loader_version.as_deref(), Some("47.4.0"));
    assert_eq!(s[0].game_version.as_deref(), Some("1.20.1"));
    assert_eq!(s[1].loader, Some(ModLoader::Vanilla));
}
#[test]
fn technic_modern_loader_metadata() {
    let t = tempfile::tempdir().unwrap();
    write(
        t.path(),
        "bin/version.json",
        r#"{"inheritsFrom":"1.20.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.14"}]}"#,
    );
    let s = inspect_source(t.path()).unwrap().remove(0);
    assert_eq!(s.loader, Some(ModLoader::Fabric));
    assert_eq!(s.loader_version.as_deref(), Some("0.16.14"));
}
#[test]
fn sqlite_legacy_and_current_readonly_with_jsonb_overrides() {
    let t = tempfile::tempdir().unwrap();
    for current in [false, true] {
        let root = t.path().join(if current { "new" } else { "old" });
        fs::create_dir_all(root.join("profiles/winter")).unwrap();
        let dbpath = root.join("app.db");
        let db = Connection::open(&dbpath).unwrap();
        if current {
            db.execute_batch(r#"CREATE TABLE instances(id TEXT,path TEXT,name TEXT,applied_content_set_id TEXT,icon_path TEXT,last_played INTEGER,submitted_time_played INTEGER,recent_time_played INTEGER);
CREATE TABLE instance_content_sets(id TEXT,game_version TEXT,loader TEXT,loader_version TEXT);
CREATE TABLE instance_launch_overrides(instance_id TEXT,overrides BLOB);
INSERT INTO instances VALUES('id','winter','Winter','set',NULL,123,100,25);
INSERT INTO instance_content_sets VALUES('set','1.20.1','forge','47.4.0');
INSERT INTO instance_launch_overrides VALUES('id',jsonb('{"memory":{"maximum":6144},"java_path":"/java","extra_launch_args":["-Dfoo=bar"]}'));"#).unwrap();
        } else {
            db.execute_batch(r#"CREATE TABLE profiles(path TEXT,name TEXT,game_version TEXT,mod_loader TEXT,mod_loader_version TEXT,icon_path TEXT,last_played INTEGER,submitted_time_played INTEGER,recent_time_played INTEGER,override_mc_memory_max INTEGER,override_java_path TEXT,override_extra_launch_args BLOB);
INSERT INTO profiles VALUES('winter','Winter','1.20.1','forge','47.4.0',NULL,123,100,25,6144,'/java',jsonb('["-Dfoo=bar"]'));"#).unwrap();
        }
        drop(db);
        for folder in ["winter", "other"] {
            write(
                &root,
                &format!("profiles/{folder}/profile.json"),
                r#"{"metadata":{"name":"Legacy","game_version":"1.16.5","loader":"vanilla"}}"#,
            );
        }
        let before = fs::read(&dbpath).unwrap();
        let s = inspect_source(&root).unwrap().remove(0);
        assert_eq!(s.loader_version.as_deref(), Some("47.4.0"));
        assert_eq!(s.memory_mb, Some(6144));
        assert_eq!(s.jvm_args, ["-Dfoo=bar"]);
        assert_eq!(s.playtime_seconds, Some(125));
        let profiles = root.join("profiles");
        for roots in [[root.clone(), profiles.clone()], [profiles, root.clone()]] {
            let found = scan_sources_in_roots(roots).unwrap();
            assert_eq!(found.len(), 2);
            let winter = found.iter().find(|source| source.id == s.id).unwrap();
            assert_eq!(winter.name, "Winter");
            assert_eq!(winter.game_version.as_deref(), Some("1.20.1"));
            assert_eq!(winter.memory_mb, Some(6144));
            assert!(found.iter().any(|source| source.name == "Legacy"));
        }
        assert_eq!(fs::read(&dbpath).unwrap(), before);
        assert!(!root.join("app.db-shm").exists());
    }
}
#[test]
fn modes_conflicts_overlap_missing_pin_and_case_collisions_rejected() {
    let t = tempfile::tempdir().unwrap();
    let s = prism(&t.path().join("source"));
    let d = dirs(t.path());
    for mode in [ImportMode::Move, ImportMode::Link] {
        assert!(plan_import(
            FullImportRequest {
                name: "Copy".into(),
                source: s.clone(),
                mode
            },
            &d
        )
        .is_err());
    }
    let first = plan(s.clone(), &d);
    fs::create_dir_all(&first.destination_path).unwrap();
    assert_ne!(first.profile.id, plan(s.clone(), &d).profile.id);
    let mut unpinned = s.clone();
    unpinned.loader_version = None;
    assert!(plan_import(
        FullImportRequest {
            name: "No pin".into(),
            source: unpinned,
            mode: ImportMode::Copy
        },
        &d
    )
    .is_err());
    let mut overlapping = d.clone();
    overlapping.data_dir = s.game_dir.clone();
    assert!(plan_import(
        FullImportRequest {
            name: "Overlap".into(),
            source: s.clone(),
            mode: ImportMode::Copy
        },
        &overlapping
    )
    .is_err());
    write(Path::new(&s.game_dir), "mods/A.jar", "one");
    write(Path::new(&s.game_dir), "mods/a.jar", "two");
    // Some volumes merge these two names, so no colliding source pair exists.
    // Archive collision rejection is also tested below on every filesystem.
    let distinct_names = fs::read_dir(Path::new(&s.game_dir).join("mods"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.eq_ignore_ascii_case("a.jar"))
        .count();
    let collision = plan_import(
        FullImportRequest {
            name: "Collision".into(),
            source: s,
            mode: ImportMode::Copy,
        },
        &d,
    );
    assert_eq!(collision.is_err(), distinct_names == 2);
}
#[test]
fn malicious_archives_rejected_and_formats_detected() {
    let t = tempfile::tempdir().unwrap();
    for name in ["../escape", "/absolute", "C:/evil", "a\\b", "mods/A.jar"] {
        let entries = if name == "mods/A.jar" {
            vec![(name, "bad"), ("mods/a.jar", "collision")]
        } else {
            vec![(name, "bad")]
        };
        let p = archive(t.path(), "bad.zip", &entries);
        assert!(inspect_source(&p).is_err(), "{name}");
    }
    let p = archive(
        t.path(),
        "good.mrpack",
        &[(
            "modrinth.index.json",
            r#"{"formatVersion":1,"game":"minecraft","name":"MR","versionId":"v1","files":[],"dependencies":{"minecraft":"1.20.1","fabric-loader":"0.16.14"}}"#,
        )],
    );
    let s = inspect_source(&p).unwrap().remove(0);
    assert_eq!(s.format, ImportFormat::Mrpack);
    assert_eq!(s.loader_version.as_deref(), Some("0.16.14"));
    let p = archive(
        t.path(),
        "cf.zip",
        &[(
            "manifest.json",
            r#"{"manifestType":"minecraftModpack","name":"CF","manifestVersion":1,"version":"v1","minecraft":{"version":"1.20.1","modLoaders":[{"id":"forge-47.4.0","primary":true}]},"files":[],"overrides":"overrides"}"#,
        )],
    );
    assert_eq!(
        inspect_source(&p).unwrap()[0].format,
        ImportFormat::CurseForgeZip
    );
    let p = archive(
        t.path(),
        "prism.zip",
        &[
            ("Export/instance.cfg", "[General]\nname=Export"),
            (
                "Export/mmc-pack.json",
                r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}]}"#,
            ),
            ("Export/minecraft/options.txt", "a"),
        ],
    );
    assert_eq!(
        inspect_source(&p).unwrap()[0].format,
        ImportFormat::PrismZip
    );
}
#[tokio::test]
async fn execution_copies_offline_and_preserves_source_rejects_changes() {
    let t = tempfile::tempdir().unwrap();
    let s = prism(&t.path().join("source"));
    let d = dirs(t.path());
    write(Path::new(&s.game_dir), "config/config.json", "original");
    write(Path::new(&s.game_dir), "options.txt", "options");
    let p = plan(s.clone(), &d);
    let result = execute_import(&p, &d).await.unwrap();
    assert_eq!(
        fs::read(Path::new(&result.destination_path).join("config/config.json")).unwrap(),
        b"original"
    );
    assert_eq!(
        fs::read(Path::new(&s.game_dir).join("config/config.json")).unwrap(),
        b"original"
    );
    assert_eq!(
        imported_loader_version(&p.profile, &d).unwrap().as_deref(),
        Some("47.4.0")
    );
    assert!(execute_import(&p, &d).await.is_err());
    let p = plan(s.clone(), &d);
    write(Path::new(&s.game_dir), "options.txt", "changed");
    assert!(execute_import(&p, &d).await.is_err());
    assert!(!Path::new(&p.destination_path).exists());
    assert!(!Path::new(&d.config_dir).join("profiles.json").exists());
}
#[tokio::test]
async fn mrpack_download_completion_leaves_room_for_overrides() {
    let t = tempfile::tempdir().unwrap();
    let path = archive(
        t.path(),
        "options.mrpack",
        &[
            (
                "modrinth.index.json",
                r#"{"formatVersion":1,"game":"minecraft","name":"MR","versionId":"v1","files":[],"dependencies":{"minecraft":"1.20.1","fabric-loader":"0.16.14"}}"#,
            ),
            ("overrides/options.txt", "keep"),
        ],
    );
    let d = dirs(t.path());
    let plan = plan(inspect_source(&path).unwrap().remove(0), &d);
    let mut previous = 0;
    let mut downloaded = false;
    let report = execute_import_with_progress(&plan, &d, |step, percent| {
        assert!(
            percent >= previous,
            "{step} went from {previous} to {percent}"
        );
        if step == "Downloading pack files" {
            downloaded = true;
            assert!(percent < 100);
        }
        previous = percent;
        Ok(())
    })
    .await
    .unwrap();
    assert!(downloaded);
    assert_eq!(
        fs::read(Path::new(&report.destination_path).join("options.txt")).unwrap(),
        b"keep"
    );
}

#[tokio::test]
async fn prism_archive_execute_preserves_game_data() {
    let t = tempfile::tempdir().unwrap();
    let p = archive(
        t.path(),
        "prism.zip",
        &[
            ("Pack/instance.cfg", "[General]\nname=Export"),
            (
                "Pack/mmc-pack.json",
                r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}]}"#,
            ),
            ("Pack/.minecraft/config/config.json", "important"),
            ("Pack/.minecraft/saves/world/level.dat", "world"),
            ("Pack/.minecraft/launcher_accounts.json", "secret"),
        ],
    );
    let s = inspect_source(&p).unwrap().remove(0);
    assert_eq!(s.id, inspect_source(&p).unwrap()[0].id);
    let d = dirs(t.path());
    let plan = plan(s, &d);
    let contents = plan.archive_contents.unwrap();
    assert_eq!(contents.files, 5);
    assert_eq!(
        contents.bytes,
        ("[General]\nname=Export".len()
            + r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}]}"#.len()
            + "importantworldsecret".len()) as u64
    );
    assert_eq!(plan.total_bytes, fs::metadata(&p).unwrap().len());
    let mut events = Vec::new();
    let r = execute_import_with_progress(&plan, &d, |step, percent| {
        events.push((step.to_owned(), percent));
        Ok(())
    })
    .await
    .unwrap();
    assert!(
        events.windows(2).all(|pair| pair[0].1 <= pair[1].1),
        "{events:?}"
    );
    let copying: Vec<_> = events
        .iter()
        .filter(|(step, _)| step == "Copying extracted files")
        .map(|(_, percent)| *percent)
        .collect();
    let first = copying[0];
    let last = *copying.last().unwrap();
    assert!(
        copying.iter().any(|&p| first < p && p < last),
        "{copying:?}"
    );
    assert_eq!(r.files_copied, 2);
    assert_eq!(r.bytes_copied, 14);
    let root = Path::new(&r.destination_path);
    assert_eq!(
        fs::read(root.join("config/config.json")).unwrap(),
        b"important"
    );
    assert!(root.join("saves/world/level.dat").is_file());
    assert!(!root.join("launcher_accounts.json").exists());
}
#[test]
fn loader_plan_precedence_and_corrupt_pin_never_falls_back() {
    let t = tempfile::tempdir().unwrap();
    let s = prism(&t.path().join("source"));
    let d = dirs(t.path());
    let p = plan(s, &d);
    let root = Path::new(&p.destination_path);
    assert!(imported_loader_version(&p.profile, &d).unwrap().is_none());
    write(
        root,
        "import-metadata.json",
        r#"{"loader":"forge","gameVersion":"1.20.1","loaderVersion":"47.4.0"}"#,
    );
    let implicit =
        build_modloader_download_plan_for_profile_with_loader_version(&p.profile, None, &d)
            .unwrap();
    assert!(implicit.items[0].url.contains("47.4.0"));
    let explicit = build_modloader_download_plan_for_profile_with_loader_version(
        &p.profile,
        Some("47.3.0"),
        &d,
    )
    .unwrap();
    assert!(explicit.items[0].url.contains("47.3.0"));
    write(
        root,
        "import-metadata.json",
        r#"{"loader":"forge","gameVersion":"1.20.1","loaderVersion":"../bad"}"#,
    );
    assert!(
        build_modloader_download_plan_for_profile_with_loader_version(&p.profile, None, &d)
            .is_err()
    );
    assert!(
        build_modloader_download_plan_for_profile_with_loader_version(
            &p.profile,
            Some("47.3.0"),
            &d
        )
        .is_ok()
    );
}
#[test]
fn mod_identity_must_match_exact_file_hash() {
    let mut mods = vec![ImportedModIdentity {
        curseforge: None,
        relative_path: "mods/a.jar.disabled".into(),
        sha1: "abc".into(),
        project_id: None,
        version_id: None,
        version_number: None,
    }];
    apply_modrinth_identities(
        &mut mods,
        &serde_json::json!({"abc":{"project_id":"p","id":"v","version_number":"1","files":[{"hashes":{"sha1":"different"}}]}}),
    );
    assert!(mods[0].project_id.is_none());
    apply_modrinth_identities(
        &mut mods,
        &serde_json::json!({"abc":{"project_id":"p","id":"v","version_number":"1","files":[{"hashes":{"sha1":"abc"}}]}}),
    );
    assert_eq!(mods[0].project_id.as_deref(), Some("p"));
}
#[cfg(unix)]
#[test]
fn linked_mods_and_world_data_cannot_produce_an_incomplete_import() {
    use std::os::unix::fs::symlink;

    for relative in [
        "mods",
        "mods/example.jar",
        "saves/World/region",
        "saves/World/level.dat",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("ModrinthApp/profiles/Example");
        write(
            &root,
            "profile.json",
            r#"{"metadata":{"name":"Example","game_version":"1.20.1","loader":"fabric","loader_version":{"id":"0.16.14"}}}"#,
        );
        write(&root, "options.txt", "keep");
        let source = inspect_source(&root.join("profile.json"))
            .unwrap()
            .remove(0);
        let link = root.join(relative);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let outside = temp.path().join("store");
        write(&outside, "content", "original");
        let target = if link.extension().is_some() {
            outside.join("content")
        } else {
            outside.clone()
        };
        symlink(&target, &link).unwrap();
        let request = FullImportRequest {
            name: source.name.clone(),
            source,
            mode: ImportMode::Copy,
        };
        let dirs = dirs(temp.path());
        let error = plan_import(request.clone(), &dirs).unwrap_err().to_string();
        assert!(error.contains(relative), "{error}");
        assert!(!error.contains(&display_path(temp.path())));
        assert_eq!(fs::read_link(&link).unwrap(), target);
        assert_eq!(fs::read(outside.join("content")).unwrap(), b"original");
        assert!(!temp.path().join("destination").exists());

        fs::remove_file(&link).unwrap();
        let local = if link.extension().is_some() {
            relative.to_owned()
        } else {
            format!("{relative}/content")
        };
        write(&root, &local, "local");
        let preview = plan_import(request, &dirs).unwrap();
        assert!(preview.files.iter().any(|f| f.relative_path == local));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_are_skipped_and_replaced_source_file_rejected() {
    use std::os::unix::fs::symlink;
    let t = tempfile::tempdir().unwrap();
    let s = prism(&t.path().join("source"));
    let d = dirs(t.path());
    let g = Path::new(&s.game_dir);
    write(t.path(), "outside", "secret");
    symlink(t.path().join("outside"), g.join("link")).unwrap();
    write(g, "options.txt", "original");
    let p = plan(s.clone(), &d);
    assert_eq!(p.files.len(), 1);
    assert!(p.warnings.iter().any(|w| w.contains("symbolic")));
    fs::remove_file(g.join("options.txt")).unwrap();
    symlink(t.path().join("outside"), g.join("options.txt")).unwrap();
    assert!(execute_import(&p, &d).await.is_err());
    assert!(!Path::new(&p.destination_path).exists());
}
#[test]
fn discovery_runtime_pointer_ftba_and_technic_custom_registry() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("data");
    let runtime = t.path().join("carbon-runtime");
    write(
        &root,
        "gdlauncher_carbon/runtime_path_override",
        display_path(&runtime),
    );
    write(
        &runtime,
        "instances/carbon/instance.json",
        r#"{"name":"Carbon","game_configuration":{"version":{"release":"1.20.1","modloaders":[{"type":"Fabric","version":"0.16.14"}]}}}"#,
    );
    fs::create_dir_all(runtime.join("instances/carbon/instance")).unwrap();
    write(
        &root,
        ".ftba/instances/legacy/instance.json",
        r#"{"name":"FTB Legacy","mcVersion":"1.20.1","modLoader":""}"#,
    );
    write(
        &root,
        ".ftba/instances/legacy/.ftbapp/version.json",
        r#"{"targets":[{"name":"minecraft","version":"1.20.1"},{"name":"forge","version":"47.4.0"}]}"#,
    );
    let custom = t.path().join("external-technic");
    write(
        &custom,
        "bin/version.json",
        r#"{"inheritsFrom":"1.20.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.14"}]}"#,
    );
    write(&root,".technic/installedPacks",serde_json::to_vec(&serde_json::json!({"installedPacks":{"my-pack":{"name":"Custom Technic","directory":display_path(&custom)}}})).unwrap());
    let found = scan_sources_in_roots([root]).unwrap();
    assert!(found
        .iter()
        .any(|s| s.name == "Carbon" && s.game_dir.ends_with("/instance")));
    assert!(found
        .iter()
        .any(|s| s.name == "FTB Legacy" && s.loader_version.as_deref() == Some("47.4.0")));
    assert!(found.iter().any(|s| s.name == "Custom Technic"
        && s.game_dir == display_path(&custom.canonicalize().unwrap())));
    let root = t.path().join("portable");
    write(
        &root,
        "installedPacks",
        r#"{"installedPacks":{"test":{"name":"Test","directory":"%MODPACKS%\\test"}}}"#,
    );
    write(
        &root,
        "modpacks/test/bin/version.json",
        r#"{"inheritsFrom":"1.20.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.14"}]}"#,
    );
    assert_eq!(inspect_source(&root).unwrap()[0].name, "Test");
}
#[test]
fn atlauncher_disabled_mods_stay_disabled() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("atl");
    write(
        &root,
        "instance.json",
        r#"{"id":"1.20.1","launcher":{"name":"ATL","loaderVersion":{"type":"fabric","version":"0.16.14"}}}"#,
    );
    write(&root, "disabledmods/a.jar", "disabled");
    write(&root, "mods/b.jar", "enabled");
    let s = inspect_source(&root).unwrap().remove(0);
    let p = plan(s, &dirs(t.path()));
    assert!(p
        .files
        .iter()
        .any(|f| f.relative_path == "mods/a.jar.disabled"));
    assert!(p.files.iter().any(|f| f.relative_path == "mods/b.jar"));
}
#[test]
fn legacy_modrinth_profile_json_and_nested_discovery() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("ModrinthApp/profiles/winter");
    write(
        &root,
        "profile.json",
        r#"{"metadata":{"name":"Old Modrinth","game_version":"1.20.1","loader":"fabric","loader_version":{"id":"0.16.14"},"submitted_time_played":100,"recent_time_played":25,"last_played":"2026-12-01T00:00:00Z"},"java":{"override_version":{"path":"/java"},"extra_arguments":["-Dfoo=bar"],"custom_env_args":[["SECRET","nope"]]},"memory":{"maximum":6144},"hooks":{"pre_launch":"never"},"projects":{}}"#,
    );
    write(&root, "options.txt", "original");
    let s = inspect_source(&root.join("profile.json"))
        .unwrap()
        .remove(0);
    assert_eq!(s.loader_version.as_deref(), Some("0.16.14"));
    assert_eq!(s.memory_mb, Some(6144));
    assert_eq!(s.jvm_args, ["-Dfoo=bar"]);
    assert_eq!(s.java_path.as_deref(), Some("/java"));
    assert_eq!(s.playtime_seconds, Some(125));
    let p = plan(s, &dirs(t.path()));
    assert_eq!(p.files.len(), 1);
    assert!(scan_sources_in_roots([t.path().to_owned()])
        .unwrap()
        .iter()
        .any(|s| s.name == "Old Modrinth"));
}

#[test]
fn official_defaults_collapse_and_alias_uses_cached_manifest() {
    let t = tempfile::tempdir().unwrap();
    write(
        t.path(),
        "launcher_profiles.json",
        r#"{"profiles":{
        "73dc64b6a4c0dd3f9333601fe0d7c6d2":{"name":"","type":"latest-release","lastVersionId":"latest-release"},
        "snapshot-id":{"type":"latest-snapshot","lastVersionId":"latest-snapshot"},
        "custom-id":{"name":"My worlds","lastVersionId":"1.20.1","gameDir":"custom"}
    }}"#,
    );
    write(
        t.path(),
        "version_manifest_v2.json",
        r#"{"latest":{"release":"1.21.11","snapshot":"25w45a"}}"#,
    );
    let sources = inspect_source(t.path()).unwrap();
    assert_eq!(sources.len(), 2);
    let default = sources
        .iter()
        .find(|s| s.name == "Minecraft (default)")
        .unwrap();
    assert_eq!(default.game_version.as_deref(), Some("1.21.11"));
    assert_eq!(default.version_label.as_deref(), Some("Latest release"));
    assert!(sources
        .iter()
        .any(|s| s.name == "My worlds" && s.game_version.as_deref() == Some("1.20.1")));
}

#[test]
fn official_unresolved_alias_is_a_label_not_an_installable_version() {
    let t = tempfile::tempdir().unwrap();
    write(
        t.path(),
        "launcher_profiles.json",
        r#"{"profiles":{
        "raw-id":{"name":"  ","type":"latest-snapshot","lastVersionId":"latest-snapshot","gameDir":"snapshot-worlds"}
    }}"#,
    );
    let source = official_with_manifest(t.path(), || None).unwrap().remove(0);
    assert_eq!(source.name, "Latest snapshot");
    assert_eq!(source.version_label.as_deref(), Some("Latest snapshot"));
    assert!(source.game_version.is_none());
    assert!(plan_import(
        FullImportRequest {
            source,
            name: "Snapshot".into(),
            mode: ImportMode::Copy
        },
        &dirs(t.path())
    )
    .is_err());
}

#[tokio::test]
async fn cancellation_mid_copy_rolls_back_and_retry_keeps_source_unchanged() {
    let t = tempfile::tempdir().unwrap();
    let source = prism(&t.path().join("source"));
    let d = dirs(t.path());
    let body = vec![b'x'; 256 * 1024];
    write(Path::new(&source.game_dir), "saves/world/level.dat", &body);
    let p = plan(source.clone(), &d);
    let mut chunks = 0;
    let result = execute_import_with_progress(&p, &d, |step, _| {
        if step == "Copying pack files" {
            chunks += 1;
            ensure!(chunks < 3, "fixture cancel during copy");
        }
        Ok(())
    })
    .await;
    assert!(result.unwrap_err().to_string().contains("fixture cancel"));
    assert!(!Path::new(&p.destination_path).exists());
    assert_eq!(
        fs::read(Path::new(&source.game_dir).join("saves/world/level.dat")).unwrap(),
        body
    );
    assert!(!Path::new(&d.config_dir).join("profiles.json").exists());
    let report = execute_import(&p, &d).await.unwrap();
    assert_eq!(report.profile.id, p.profile.id);
    assert_eq!(
        fs::read(Path::new(&report.destination_path).join("saves/world/level.dat")).unwrap(),
        body
    );
    assert_eq!(
        fs::read_dir(Path::new(&d.data_dir).join("profiles"))
            .unwrap()
            .count(),
        1
    );
    assert!(execute_import(&p, &d).await.is_err());
}

#[tokio::test]
async fn cancellation_during_archive_check_copy_and_extract_leaves_source_retryable() {
    for stage in [
        "Checking archive",
        "Copying archive",
        "Extracting archive",
        "Checking extracted files",
        "Copying extracted files",
    ] {
        let t = tempfile::tempdir().unwrap();
        let zip = archive(
            t.path(),
            "source.zip",
            &[
                ("Pack/instance.cfg", "[General]\nname=Fixture"),
                (
                    "Pack/mmc-pack.json",
                    r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}]}"#,
                ),
                ("Pack/minecraft/options.txt", "unchanged"),
                ("Pack/minecraft/large.dat", &"x".repeat(192 * 1024)),
            ],
        );
        let before = fs::read(&zip).unwrap();
        let source = inspect_source(&zip).unwrap().remove(0);
        let d = dirs(t.path());
        let p = plan(source, &d);
        let mut checks = 0;
        let result = execute_import_with_progress(&p, &d, |step, _| {
            if step == "Checking extracted files" {
                checks += 1;
                if checks < 3 {
                    return Ok(());
                }
            }
            ensure!(step != stage, "fixture cancel {stage}");
            Ok(())
        })
        .await;
        assert!(
            result.unwrap_err().to_string().contains("fixture cancel"),
            "{stage}"
        );
        assert!(!Path::new(&p.destination_path).exists(), "{stage}");
        assert_eq!(fs::read(&zip).unwrap(), before);
        let report = execute_import(&p, &d).await.unwrap();
        assert_eq!(
            fs::read(Path::new(&report.destination_path).join("options.txt")).unwrap(),
            b"unchanged"
        );
        assert_eq!(
            fs::read_dir(Path::new(&d.data_dir).join("profiles"))
                .unwrap()
                .count(),
            1
        );
    }
}

#[cfg(unix)]
#[test]
fn copy_verified_accepts_aliased_root_but_rejects_real_escapes() {
    use std::os::unix::fs::symlink;

    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("source");
    write(&root, "options.txt", "safe");
    let alias = t.path().join("source-alias");
    symlink(&root, &alias).unwrap();
    let mut files = vec![];
    collect_files(&root, &root, false, &mut files, &mut vec![], &mut || Ok(())).unwrap();
    let stage = t.path().join("stage");
    copy_verified(&files[0], &alias, false, &stage, &mut |_| Ok(())).unwrap();
    assert_eq!(fs::read(stage.join("options.txt")).unwrap(), b"safe");

    let outside = t.path().join("outside");
    write(&outside, "options.txt", "outside");
    symlink(&outside, root.join("escape")).unwrap();
    let escaped = ImportFile {
        source: display_path(&alias.join("escape/options.txt")),
        relative_path: "escaped.txt".into(),
        bytes: 7,
        sha256: hash_file_checked(&outside.join("options.txt"), &mut || Ok(())).unwrap(),
    };
    let error = copy_verified(&escaped, &alias, false, &stage, &mut |_| Ok(())).unwrap_err();
    assert!(error.to_string().contains("source file escapes instance"));
    assert!(!stage.join("escaped.txt").exists());

    symlink(outside.join("options.txt"), root.join("leaf-link")).unwrap();
    let linked = ImportFile {
        source: display_path(&alias.join("leaf-link")),
        relative_path: "linked.txt".into(),
        ..escaped
    };
    let error = copy_verified(&linked, &alias, false, &stage, &mut |_| Ok(())).unwrap_err();
    assert!(error.to_string().contains("source became a symbolic link"));
    assert!(!stage.join("linked.txt").exists());
}

#[cfg(unix)]
#[test]
fn modrinth_store_objects_are_verified_copied_and_confined() {
    use std::os::unix::fs::symlink;

    let t = tempfile::tempdir().unwrap();
    let app = t.path().canonicalize().unwrap();
    let root = app.join("profiles/Winter");
    write(
        &root,
        "profile.json",
        r#"{"metadata":{"game_version":"1.20.1","loader":"vanilla"}}"#,
    );
    let hash = format!("{:x}", sha2::Sha512::digest(b"mod"));
    let object = format!("store/content/objects/{}/{hash}", &hash[..2]);
    write(&app, &object, "mod");
    let target = app.join(&object);
    let link = root.join("mods/one.jar.disabled");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(Path::new("../../..").join(&object), &link).unwrap();
    let request = FullImportRequest {
        name: "Winter".into(),
        source: inspect_source(&root).unwrap().remove(0),
        mode: ImportMode::Copy,
    };
    let d = dirs(&app);
    let preview = plan_import(request.clone(), &d).unwrap();
    assert_eq!(preview.files.len(), 1);
    let stage = app.join("stage");
    let file = &preview.files[0];
    copy_verified(file, &root, true, &stage, &mut |_| Ok(())).unwrap();
    let copied = stage.join("mods/one.jar.disabled");
    assert!(fs::symlink_metadata(&copied).unwrap().is_file());
    assert_eq!(fs::read(&copied).unwrap(), b"mod");
    fs::write(copied, "modified").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"mod");

    fs::write(&target, "changed").unwrap();
    assert!(plan_import(request.clone(), &d)
        .unwrap_err()
        .to_string()
        .contains("shared Modrinth"));
    fs::remove_file(&target).unwrap();
    write(&app, "unrelated", "mod");
    symlink(app.join("unrelated"), &target).unwrap();
    assert!(plan_import(request.clone(), &d).is_err());
    assert!(copy_verified(file, &root, true, &app.join("retry"), &mut |_| Ok(())).is_err());
    assert!(!app.join("retry").exists());

    fs::remove_file(&target).unwrap();
    fs::write(&target, "mod").unwrap();
    fs::remove_file(&link).unwrap();
    symlink(&target, &link).unwrap();
    assert!(plan_import(request.clone(), &d).is_ok());
    let mut other = request;
    other.source.format = ImportFormat::Prism;
    assert!(plan_import(other, &d).is_err());
}

#[test]
fn preview_cancels_while_hashing_without_creating_destination() {
    let t = tempfile::tempdir().unwrap();
    let source = prism(&t.path().join("source"));
    write(
        Path::new(&source.game_dir),
        "large.dat",
        vec![0u8; 1024 * 1024],
    );
    let d = dirs(t.path());
    let request = FullImportRequest {
        name: "Large".into(),
        source,
        mode: ImportMode::Copy,
    };
    let mut ticks = 0;
    let result = plan_import_in_batch(request.clone(), &d, &BTreeSet::new(), || {
        ticks += 1;
        ensure!(ticks < 8, "cancel preview");
        Ok(())
    });
    assert_eq!(result.unwrap_err().to_string(), "cancel preview");
    assert!(!t.path().join("destination").exists());
    assert_eq!(plan_import(request, &d).unwrap().total_bytes, 1024 * 1024);
}

#[test]
fn batch_reserves_unique_names_even_after_fifty_similar_packs() {
    let t = tempfile::tempdir().unwrap();
    let source = prism(&t.path().join("source"));
    let d = dirs(t.path());
    let request = FullImportRequest {
        name: "Winter Pack".into(),
        source,
        mode: ImportMode::Copy,
    };
    let first = plan_import(request.clone(), &d).unwrap();
    assert_eq!(first.profile.name, "Winter Pack");
    let mut reserved: BTreeSet<_> = (2..=50).map(|n| format!("winter-pack-{n}")).collect();
    reserved.insert(first.profile.id);
    let next = plan_import_in_batch(request, &d, &reserved, || Ok(())).unwrap();
    assert_eq!(next.profile.name, "Winter Pack (51)");
    assert_eq!(next.profile.id, "winter-pack-51");
    assert_ne!(first.destination_path, next.destination_path);
}

#[test]
fn official_heap_flags_and_window_size_survive_import_as_settings() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("source");
    write(
        &root,
        "launcher_profiles.json",
        r#"{"profiles":{"one":{"name":"Pack","lastVersionId":"1.20.1","javaArgs":"-Xms512M -Xmx6G -Dtest=true","resolution":{"width":1280,"height":720}}}}"#,
    );
    let src = inspect_source(&root).unwrap().remove(0);
    let profile = plan(src, &dirs(t.path())).profile;
    assert_eq!(profile.memory_mb, 6144);
    assert_eq!(profile.jvm_args, ["-Dtest=true"]);
    assert_eq!(
        profile.resolution,
        Some(shared::ProfileResolution {
            width: 1280,
            height: 720
        })
    );
}

#[test]
fn explicit_prism_settings_win_and_invalid_windows_fall_back() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("source");
    prism(&root);
    for (width, expected) in [(1280, true), (10, false)] {
        write(&root,"instance.cfg",format!("OverrideWindow=true\nMinecraftWinWidth={width}\nMinecraftWinHeight=720\nOverrideMemory=true\nMaxMemAlloc=6144\nOverrideJavaArgs=true\nJvmArgs=-Xmx3072m -Xms1G"));
        let src = inspect_source(&root).unwrap().remove(0);
        let p = plan(src, &dirs(t.path()));
        assert_eq!(p.profile.memory_mb, 6144);
        assert!(p.profile.jvm_args.is_empty());
        assert_eq!(p.profile.resolution.is_some(), expected);
        assert_eq!(
            p.warnings.iter().any(|w| w.contains("window size")),
            !expected
        );
    }
    assert_eq!(heap_mb("3072m"), Some(3072));
    assert_eq!(heap_mb("999999999G"), None);
    assert_eq!(heap_mb("1m"), None);
}

#[test]
fn curseforge_inventory_only_retains_unambiguous_exact_local_matches() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("source");
    let addon = |bytes: &[u8], project: u64, algo: u8| {
        serde_json::json!({
            "addonID":project, "installedFile":{"id":44,"hashes":[
                {"algo":algo,"value":format!("{:X}",Sha1::digest(bytes))}
            ]}
        })
    };
    let instance = serde_json::json!({"installedAddons":[
        addon(b"matched",123,1),addon(b"matched",123,1),
        addon(b"conflict",12,1),addon(b"conflict",13,1),addon(b"conflict",12,1),
        addon(b"wrong algorithm",14,2)
    ]});
    write(&root, "minecraftinstance.json", instance.to_string());
    let src = inspect_source(&root).unwrap().remove(0);
    assert_eq!(src.curseforge_files.len(), 1);
    let staged = t.path().join("staged");
    write(&staged, "mods/a.jar.disabled", "matched");
    write(&staged, "mods/b.jar", "changed");
    let mods = inventory_mods(&staged, &src.curseforge_files).unwrap();
    assert_eq!(
        mods[0].curseforge,
        Some(CurseForgeIdentity {
            project_id: 123,
            file_id: 44
        })
    );
    assert!(mods[0].project_id.is_none());
    assert!(mods[1].curseforge.is_none());
    let old = serde_json::json!({"relativePath":"mods/old.jar","sha1":"000"});
    assert!(serde_json::from_value::<ImportedModIdentity>(old)
        .unwrap()
        .curseforge
        .is_none());
}
