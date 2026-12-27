use super::*;

#[test]
fn import_plan_reports_copy_candidates_without_mutating() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("PrismLauncher/instances/WinterPack");
    fs::create_dir_all(source.join("saves/world-one")).expect("saves fixture");
    fs::write(source.join("saves/world-one/level.dat"), "level").expect("save fixture");
    fs::write(source.join("saves/world-one/session.lock"), "lock").expect("save lock fixture");
    fs::create_dir_all(source.join("resourcepacks")).expect("resource packs fixture");
    fs::write(source.join("resourcepacks/pack.zip"), "pack").expect("resource pack fixture");
    fs::write(source.join("options.txt"), "fov:0.5").expect("options fixture");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("TheBoysLauncher")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };

    let plan = build_import_plan(
        ImportPlanRequest {
            name: "WinterPack".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");

    assert_eq!(plan.profile_id, "winterpack");
    assert!(plan.destination_path.ends_with("/profiles/winterpack"));
    assert!(plan.items.iter().any(|item| {
        item.kind == ImportPlanItemKind::Saves
            && item.exists
            && item.destination.ends_with("/profiles/winterpack/saves")
            && item.file_count == Some(2)
            && item.total_bytes == Some(9)
    }));
    assert!(plan.items.iter().any(|item| {
        item.kind == ImportPlanItemKind::Options
            && item.exists
            && item
                .destination
                .ends_with("/profiles/winterpack/options.txt")
            && item.file_count == Some(1)
            && item.total_bytes == Some(7)
    }));
    assert!(plan.items.iter().any(|item| {
        item.kind == ImportPlanItemKind::ResourcePacks
            && item.exists
            && item.file_count == Some(1)
            && item.total_bytes == Some(4)
    }));
    assert!(plan
        .items
        .iter()
        .any(|item| { item.kind == ImportPlanItemKind::Mods && !item.exists }));
    assert!(!Path::new(&plan.destination_path).exists());
}

#[test]
fn import_plan_uses_nested_minecraft_data_folder_when_present() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("PrismLauncher/instances/WinterPack");
    fs::create_dir_all(&source).expect("create source fixture");
    fs::write(
        source.join("instance.cfg"),
        "name=WinterPack\nnotes=Nested Minecraft data fixture",
    )
    .expect("write metadata marker");
    fs::create_dir_all(source.join(".minecraft/saves/world-one")).expect("saves fixture");
    fs::write(source.join(".minecraft/saves/world-one/level.dat"), "level").expect("save fixture");
    fs::write(source.join(".minecraft/options.txt"), "fov:0.5").expect("options fixture");
    fs::write(source.join("options.txt"), "launcher-root-options")
        .expect("root options should be ignored");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("TheBoysLauncher")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };

    let plan = build_import_plan(
        ImportPlanRequest {
            name: "WinterPack".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");

    assert_eq!(plan.source_path, display_path(&source));
    assert!(plan.items.iter().any(|item| {
        item.kind == ImportPlanItemKind::Saves
            && item.exists
            && item.source.ends_with("/.minecraft/saves")
            && item.destination.ends_with("/profiles/winterpack/saves")
            && item.file_count == Some(1)
            && item.total_bytes == Some(5)
    }));
    assert!(plan.items.iter().any(|item| {
        item.kind == ImportPlanItemKind::Options
            && item.exists
            && item.source.ends_with("/.minecraft/options.txt")
            && item.total_bytes == Some(7)
    }));
}

#[test]
fn import_plan_rejects_missing_source_directory() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("TheBoysLauncher")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };

    assert!(build_import_plan(
        ImportPlanRequest {
            name: "Missing".to_owned(),
            source_path: display_path(&root.path().join("missing")),
        },
        &directories,
    )
    .is_err());
}

#[test]
fn import_plan_execution_copies_existing_items_without_mutating_source() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("PrismLauncher/instances/WinterPack");
    let save = source.join("saves/world-one");
    fs::create_dir_all(&save).expect("save fixture");
    fs::write(save.join("level.dat"), "world").expect("world fixture");
    fs::write(source.join("options.txt"), "fov:0.5").expect("options fixture");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("TheBoysLauncher")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let plan = build_import_plan(
        ImportPlanRequest {
            name: "WinterPack".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");

    let events = execute_import_plan(&plan).expect("import should execute");

    assert_eq!(events.operation, LauncherOperation::ImportProfile);
    assert_eq!(events.subject_id, "winterpack");
    assert!(Path::new(&plan.destination_path)
        .join("saves/world-one/level.dat")
        .is_file());
    assert!(Path::new(&plan.destination_path)
        .join("options.txt")
        .is_file());
    assert!(source.join("saves/world-one/level.dat").is_file());
    assert_eq!(
        events.events.last().map(|event| &event.kind),
        Some(&LauncherEventKind::Completed)
    );
}

#[test]
fn import_plan_execution_copies_nested_minecraft_data_items() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("PrismLauncher/instances/WinterPack");
    let save = source.join(".minecraft/saves/world-one");
    fs::create_dir_all(&save).expect("save fixture");
    fs::write(save.join("level.dat"), "world").expect("world fixture");
    fs::write(source.join(".minecraft/options.txt"), "fov:0.5").expect("options fixture");
    fs::write(source.join("options.txt"), "root").expect("root fixture");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("TheBoysLauncher")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let plan = build_import_plan(
        ImportPlanRequest {
            name: "WinterPack".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");

    execute_import_plan(&plan).expect("import should execute");

    assert!(Path::new(&plan.destination_path)
        .join("saves/world-one/level.dat")
        .is_file());
    assert_eq!(
        fs::read_to_string(Path::new(&plan.destination_path).join("options.txt"))
            .expect("imported options should read"),
        "fov:0.5"
    );
    assert!(source
        .join(".minecraft/saves/world-one/level.dat")
        .is_file());
    assert!(source.join("options.txt").is_file());
}

#[test]
fn import_plan_execution_rejects_out_of_bounds_destination() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("source");
    fs::create_dir_all(&source).expect("source fixture");
    fs::write(source.join("options.txt"), "fov:0.5").expect("options fixture");
    let mut plan = ImportPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        source_path: display_path(&source),
        destination_path: display_path(&root.path().join("target")),
        detected_loader: None,
        detected_game_version: None,
        items: vec![ImportPlanItem {
            kind: ImportPlanItemKind::Options,
            source: display_path(&source.join("options.txt")),
            destination: display_path(&root.path().join("outside/options.txt")),
            exists: true,
            destination_exists: false,
            resolution: None,
            file_count: Some(1),
            total_bytes: Some(7),
        }],
    };

    assert!(execute_import_plan(&plan).is_err());

    plan.items[0].destination = display_path(&root.path().join("target/options.txt"));
    assert!(execute_import_plan(&plan).is_ok());
}

#[test]
fn import_plan_execution_rejects_existing_destinations() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("source");
    let destination = root.path().join("target/profiles/winterpack/options.txt");
    fs::create_dir_all(&source).expect("source fixture");
    fs::create_dir_all(destination.parent().expect("destination parent")).expect("target fixture");
    fs::write(source.join("options.txt"), "new").expect("source options");
    fs::write(&destination, "existing").expect("destination options");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("target")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let plan = build_import_plan(
        ImportPlanRequest {
            name: "WinterPack".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");

    assert!(plan
        .items
        .iter()
        .any(|item| { item.kind == ImportPlanItemKind::Options && item.destination_exists }));
    assert!(execute_import_plan(&plan).is_err());
    assert_eq!(
        fs::read_to_string(&destination).expect("destination reads"),
        "existing"
    );
}

#[test]
fn import_plan_execution_can_skip_existing_destinations() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("source");
    let destination = root.path().join("target/profiles/winterpack/options.txt");
    fs::create_dir_all(&source).expect("source fixture");
    fs::create_dir_all(destination.parent().expect("destination parent")).expect("target fixture");
    fs::write(source.join("options.txt"), "new").expect("source options");
    fs::write(&destination, "existing").expect("destination options");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("target")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let mut plan = build_import_plan(
        ImportPlanRequest {
            name: "WinterPack".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");
    let item = plan
        .items
        .iter_mut()
        .find(|item| item.kind == ImportPlanItemKind::Options)
        .expect("options item exists");
    item.resolution = Some(ImportConflictResolution::Skip);

    let operation = execute_import_plan(&plan).expect("skip should execute");

    assert!(operation
        .events
        .iter()
        .any(|event| event.message == "Skipped existing options."));
    assert_eq!(
        fs::read_to_string(&destination).expect("destination reads"),
        "existing"
    );
}

#[test]
fn import_plan_execution_can_overwrite_existing_destinations() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("source");
    let destination = root.path().join("target/profiles/winterpack/options.txt");
    fs::create_dir_all(&source).expect("source fixture");
    fs::create_dir_all(destination.parent().expect("destination parent")).expect("target fixture");
    fs::write(source.join("options.txt"), "new").expect("source options");
    fs::write(&destination, "existing").expect("destination options");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("target")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let mut plan = build_import_plan(
        ImportPlanRequest {
            name: "WinterPack".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");
    let item = plan
        .items
        .iter_mut()
        .find(|item| item.kind == ImportPlanItemKind::Options)
        .expect("options item exists");
    item.resolution = Some(ImportConflictResolution::Overwrite);

    execute_import_plan(&plan).expect("overwrite should execute");

    assert_eq!(
        fs::read_to_string(&destination).expect("destination reads"),
        "new"
    );
}

#[test]
fn import_plan_execution_can_rename_existing_destinations() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let source = root.path().join("source");
    let destination = root.path().join("target/profiles/winterpack/options.txt");
    let renamed_destination = root
        .path()
        .join("target/profiles/winterpack/options-imported.txt");
    fs::create_dir_all(&source).expect("source fixture");
    fs::create_dir_all(destination.parent().expect("destination parent")).expect("target fixture");
    fs::write(source.join("options.txt"), "new").expect("source options");
    fs::write(&destination, "existing").expect("destination options");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("target")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let mut plan = build_import_plan(
        ImportPlanRequest {
            name: "WinterPack".to_owned(),
            source_path: display_path(&source),
        },
        &directories,
    )
    .expect("import plan should build");
    let item = plan
        .items
        .iter_mut()
        .find(|item| item.kind == ImportPlanItemKind::Options)
        .expect("options item exists");
    item.resolution = Some(ImportConflictResolution::Rename);

    let operation = execute_import_plan(&plan).expect("rename should execute");

    assert!(operation
        .events
        .iter()
        .any(|event| event.message == "Copied options to renamed destination."));
    assert_eq!(
        fs::read_to_string(&destination).expect("destination reads"),
        "existing"
    );
    assert_eq!(
        fs::read_to_string(&renamed_destination).expect("renamed destination reads"),
        "new"
    );
}
