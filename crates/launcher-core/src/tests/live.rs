use super::*;
use crate::java::required_java_major_for_profile_version;
use crate::launch::load_cached_minecraft_version_details;
use crate::loaders::{
    build_modloader_download_plan_for_profile, load_cached_modloader_launch_metadata,
};
use shared::{
    DownloadItem, DownloadKind, DownloadPlan, LaunchPlan, ManagedProcessState, ServerLaunchTarget,
};

#[tokio::test]
#[ignore = "hits live modpacks.dylan.lol and packwiz metadata endpoints"]
async fn live_dylan_catalog_and_winterpack_packwiz_metadata_parse() {
    let catalog = fetch_remote_modpack_catalog()
        .await
        .expect("live catalog should fetch");
    assert!(catalog.iter().any(|entry| entry.id == "winterpack"));
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let plan = fetch_packwiz_pack_file_download_plan("winterpack", &directories)
        .await
        .expect("live winterpack packwiz plan should build");

    assert!(plan
        .items
        .iter()
        .any(|item| item.destination == "C:/data/profiles/winterpack/pack.toml"));
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/index.toml"
        && item.sha256.is_some()));
    assert!(plan
        .items
        .iter()
        .any(|item| item.destination.ends_with(".pw.toml")));
}

#[tokio::test]
#[ignore = "hits live modpacks.dylan.lol, packwiz metadata, and modloader metadata endpoints"]
async fn live_remote_winterpack_install_planning_uses_packwiz_and_forge_metadata() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };

    let profile = fetch_pack_install_profile_with_remote_catalog("winterpack")
        .await
        .expect("live winterpack profile should derive from remote pack.toml");
    assert_eq!(profile.id, "winterpack");
    assert_eq!(profile.name, "WinterPack");
    assert_eq!(profile.loader, ModLoader::Forge);
    assert_eq!(profile.game_version, "1.20.1");
    assert_eq!(profile.installed_pack_version.as_deref(), Some("2.3.7"));

    let plan =
        fetch_packwiz_pack_file_download_plan_with_remote_catalog("winterpack", &directories)
            .await
            .expect("live winterpack remote-catalog packwiz plan should build");
    assert!(plan.items.len() > 100);
    assert!(plan
        .items
        .iter()
        .any(|item| item.destination == "C:/data/profiles/winterpack/pack.toml"));
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/index.toml"
        && item.sha256.is_some()));
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/mods/mouse-tweaks.pw.toml"
        && item.sha256.is_some()));

    let auxiliary_plan =
        fetch_install_auxiliary_download_plan_for_pack_profile_with_remote_catalog(
            &profile,
            &directories,
        )
        .await
        .expect("live winterpack auxiliary plan should combine packwiz and Forge artifacts");
    assert!(auxiliary_plan
        .items
        .iter()
        .any(|item| item.kind == DownloadKind::ModLoaderInstaller));
    assert!(auxiliary_plan.items.iter().any(|item| item.destination
        == "C:/cache/modloaders/forge/1.20.1-47.4.0/forge-installer.jar"
        && item.url.ends_with("/forge-1.20.1-47.4.0-installer.jar")));
    assert!(auxiliary_plan
        .items
        .iter()
        .any(|item| item.destination.ends_with(".pw.toml")));
}

#[tokio::test]
#[ignore = "hits a public GitHub-hosted packwiz Fabric pack plus Fabric metadata planning"]
async fn live_public_fabric_packwiz_install_planning_uses_standard_pack_metadata() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let entry = public_fabric_smoke_catalog_entry();

    let profile = fetch_pack_install_profile_from_catalog_entry(&entry)
        .await
        .expect("live Fabric pack profile should derive from standard pack.toml");
    assert_eq!(profile.id, "more-mod-variants");
    assert_eq!(profile.name, "More Mod Variants");
    assert_eq!(profile.loader, ModLoader::Fabric);
    assert_eq!(profile.game_version, "1.21.1");
    assert_eq!(profile.installed_pack_version.as_deref(), Some("0.1.0"));

    let plan = fetch_install_auxiliary_download_plan_for_catalog_entry_profile(
        &entry,
        &profile,
        &directories,
    )
    .await
    .expect("live Fabric auxiliary plan should combine packwiz files and Fabric metadata");

    assert_eq!(plan.version_id, "more-mod-variants");
    assert!(plan.items.iter().any(|item| {
        item.kind == DownloadKind::PackFile
            && item.destination == "C:/data/profiles/more-mod-variants/pack.toml"
    }));
    assert!(plan.items.iter().any(|item| {
        item.kind == DownloadKind::PackFile
            && item.destination.ends_with("mods/fabric-api.pw.toml")
            && item.sha256.is_some()
    }));
    assert!(plan.items.iter().any(|item| {
        item.kind == DownloadKind::ModLoaderMetadata
            && item.url == "https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.16.10"
    }));
}

#[tokio::test]
#[ignore = "downloads live public Fabric packwiz, Fabric loader, and vanilla artifacts before launch preflight"]
async fn live_public_fabric_packwiz_install_artifacts_pass_launch_preflight() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile = install_live_public_fabric_artifacts_for_preflight(&settings, &directories)
        .await
        .expect("live Fabric artifacts should install");

    let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
        .expect("installed Fabric launch plan should build");
    let command = build_process_command_spec(&launch_plan)
        .expect("installed Fabric artifacts should preflight");
    assert!(command
        .args
        .iter()
        .any(|arg| arg == "net.fabricmc.loader.impl.launch.knot.KnotClient"));
}

#[tokio::test]
#[ignore = "downloads live public Fabric packwiz artifacts, starts the real Minecraft Java process, verifies it survives startup, and stops it"]
async fn live_public_fabric_packwiz_launch_process_survives_startup_and_can_stop() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile = install_live_public_fabric_artifacts_for_preflight(&settings, &directories)
        .await
        .expect("live Fabric artifacts should install");

    let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
        .expect("installed Fabric launch plan should build");
    let command = build_process_command_spec(&launch_plan)
        .expect("installed Fabric artifacts should preflight");
    let registry = ProcessRegistry::new();
    let process = registry
        .spawn(command)
        .expect("installed Fabric Java process should spawn");
    let startup = registry
        .wait_for_startup(process.id, Duration::from_secs(20))
        .expect("startup wait should complete");

    if startup.state == ManagedProcessState::Exited {
        let output_tail = startup
            .output
            .iter()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|line| format!("{:?}: {}", line.stream, line.line))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "Fabric smoke process exited during startup with {:?}; output tail:\n{}",
            startup.exit_code, output_tail
        );
    }
    assert_eq!(startup.state, ManagedProcessState::Running);

    let stopped = registry
        .stop(startup.id)
        .expect("Fabric process should stop cleanly after smoke");
    assert_eq!(stopped.state, ManagedProcessState::Exited);
}

async fn install_live_public_fabric_artifacts_for_preflight(
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<ProfileSummary> {
    let entry = public_fabric_smoke_catalog_entry();
    let profile = fetch_pack_install_profile_from_catalog_entry(&entry).await?;
    ensure!(
        profile.id == "more-mod-variants",
        "unexpected Fabric smoke profile id"
    );
    ensure!(
        profile.loader == ModLoader::Fabric,
        "Fabric smoke profile should use Fabric"
    );
    persist_installed_pack_profile(profile.clone())?;
    ensure_live_managed_java_for_profile(&profile, directories).await?;

    let vanilla_plan =
        build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
    execute_download_plan(&vanilla_plan).await?;
    extract_native_libraries_from_download_plan(&vanilla_plan)?;

    let auxiliary_plan = fetch_install_auxiliary_download_plan_for_catalog_entry_profile(
        &entry,
        &profile,
        directories,
    )
    .await?;
    execute_live_winterpack_auxiliary_artifacts(&profile, settings, directories, &auxiliary_plan)
        .await?;

    Ok(profile)
}

#[tokio::test]
#[ignore = "hits live Modrinth search and project-version APIs without downloading the archive"]
async fn live_modrinth_discover_search_resolves_installable_archive() {
    let results = search_modrinth_modpacks("fabulously optimized", 6)
        .await
        .expect("live Modrinth modpack search should respond");
    assert!(
        !results.is_empty(),
        "live Modrinth search should return modpack results"
    );
    let selected = results
        .iter()
        .find(|result| result.slug == "fabulously-optimized")
        .unwrap_or(&results[0]);
    assert!(!selected.project_id.trim().is_empty());
    assert!(!selected.title.trim().is_empty());
    assert!(
        selected.loaders.iter().any(|loader| loader == "fabric")
            || !selected.game_versions.is_empty(),
        "search result should include useful loader/version metadata"
    );

    let archive = resolve_modrinth_modpack_archive(&selected.project_id)
        .await
        .expect("live Modrinth project should resolve an installable archive");
    assert_eq!(archive.project_id, selected.project_id);
    assert!(archive.file_name.ends_with(".mrpack"));
    assert!(archive.url.starts_with("https://"));
    assert!(
        archive.size.unwrap_or_default() > 0,
        "archive should report a positive file size"
    );
}

#[tokio::test]
#[ignore = "downloads the live Enigmatica 9 Expert CurseForge export and validates archive planning without downloading every mod"]
async fn live_curseforge_archive_plan_reads_enigmatica_export() -> Result<()> {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let archive_path = PathBuf::from(&directories.cache_dir)
        .join("live-smoke")
        .join("Enigmatica9Expert-1.27.0.zip");
    let archive_plan = DownloadPlan {
        version_id: "live-curseforge-enigmatica-archive".to_owned(),
        items: vec![DownloadItem {
            id: "live-curseforge-enigmatica-archive".to_owned(),
            kind: DownloadKind::PackFile,
            url: public_curseforge_enigmatica_smoke_url().to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive_path),
        }],
    };
    execute_download_plan(&archive_plan).await?;

    let install_plan =
        build_curseforge_modpack_archive_install_plan(&archive_path, None, &directories)
            .expect("live CurseForge export should plan");
    assert_eq!(install_plan.profile.id, "enigmatica9expert");
    assert_eq!(install_plan.profile.name, "Enigmatica9Expert");
    assert_eq!(install_plan.profile.loader, ModLoader::Forge);
    assert_eq!(install_plan.profile.game_version, "1.19.2");
    assert_eq!(install_plan.loader_version.as_deref(), Some("43.4.23"));
    assert_eq!(
        install_plan.mod_download_plan.items.len(),
        232,
        "Enigmatica export should expose every required mod as a planned download"
    );
    assert!(install_plan.mod_download_plan.items.iter().all(|item| {
        item.kind == DownloadKind::PackFile
            && item.url.starts_with("https://edge.forgecdn.net/")
            && item
                .destination
                .contains("profiles/enigmatica9expert/mods/")
    }));

    extract_curseforge_modpack_archive(&archive_path, &install_plan, &directories)
        .expect("live CurseForge overrides should extract");
    let profile_root = PathBuf::from(&directories.data_dir).join("profiles/enigmatica9expert");
    assert!(profile_root
        .join(".theboys/curseforge/manifest.json")
        .is_file());
    assert!(profile_root
        .join("config/AdvancedBackups.properties")
        .is_file());
    Ok(())
}

#[tokio::test]
#[ignore = "downloads a live public Modrinth .mrpack, Fabric loader, pack files, and vanilla artifacts before launch preflight"]
async fn live_public_modrinth_mrpack_install_artifacts_pass_launch_preflight() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile =
        install_live_public_modrinth_mrpack_artifacts_for_preflight(&settings, &directories)
            .await
            .expect("live Modrinth .mrpack artifacts should install");

    let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
        .expect("installed Modrinth .mrpack launch plan should build");
    let command = build_process_command_spec(&launch_plan)
        .expect("installed Modrinth .mrpack artifacts should preflight");
    assert!(command
        .args
        .iter()
        .any(|arg| arg == "net.fabricmc.loader.impl.launch.knot.KnotClient"));
    assert!(PathBuf::from(&directories.data_dir)
        .join(format!(
            "profiles/{}/.theboys/modrinth/modrinth.index.json",
            profile.id
        ))
        .is_file());
}

#[tokio::test]
#[ignore = "downloads live Fabric, Forge, NeoForge, and Quilt Modrinth packs plus loader and vanilla artifacts before launch preflight"]
async fn live_modrinth_loader_matrix_install_artifacts_pass_launch_preflight() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let cases = [
        ModrinthLoaderMatrixCase {
            label: "Fabric Haste",
            project_id: "L9xxumt0",
            version_id: "iQyGNliq",
            expected_loader: ModLoader::Fabric,
            expected_game_version: "1.21.1",
            expected_main_class_fragment: "net.fabricmc.loader.impl.launch.knot.KnotClient",
            min_pack_files: 1,
        },
        ModrinthLoaderMatrixCase {
            label: "Zombie Invade Forge",
            project_id: "l9m9tuPN",
            version_id: "6OMYdNAO",
            expected_loader: ModLoader::Forge,
            expected_game_version: "1.20.1",
            expected_main_class_fragment: "cpw.mods.bootstraplauncher.BootstrapLauncher",
            min_pack_files: 100,
        },
        ModrinthLoaderMatrixCase {
            label: "BlockFront NeoForge",
            project_id: "tT6OXNXX",
            version_id: "hjOotcfZ",
            expected_loader: ModLoader::Neoforge,
            expected_game_version: "1.21.1",
            expected_main_class_fragment: "cpw.mods.bootstraplauncher.BootstrapLauncher",
            min_pack_files: 2,
        },
        ModrinthLoaderMatrixCase {
            label: "Adrenaline Quilt",
            project_id: "BYN9yKrV",
            version_id: "5rQpVqI5",
            expected_loader: ModLoader::Quilt,
            expected_game_version: "1.20.1",
            expected_main_class_fragment: "org.quiltmc.loader.impl.launch.knot.KnotClient",
            min_pack_files: 10,
        },
    ];

    for case in cases {
        let profile =
            install_live_modrinth_version_artifacts_for_preflight(&case, &settings, &directories)
                .await
                .with_context(|| format!("{} should install artifacts", case.label))
                .unwrap();
        assert_eq!(profile.loader, case.expected_loader, "{}", case.label);
        assert_eq!(
            profile.game_version, case.expected_game_version,
            "{}",
            case.label
        );

        let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
            .with_context(|| format!("{} launch plan should build", case.label))
            .unwrap();
        let command = build_process_command_spec(&launch_plan)
            .with_context(|| format!("{} artifacts should pass launch preflight", case.label))
            .unwrap();
        assert!(
            command
                .args
                .iter()
                .any(|arg| arg.contains(case.expected_main_class_fragment)),
            "{} launch command did not include expected loader entrypoint {}; args: {:#?}",
            case.label,
            case.expected_main_class_fragment,
            command.args
        );
    }
}

#[derive(Clone)]
struct ModrinthLoaderMatrixCase {
    label: &'static str,
    project_id: &'static str,
    version_id: &'static str,
    expected_loader: ModLoader,
    expected_game_version: &'static str,
    expected_main_class_fragment: &'static str,
    min_pack_files: usize,
}

async fn install_live_modrinth_version_artifacts_for_preflight(
    case: &ModrinthLoaderMatrixCase,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<ProfileSummary> {
    let archive = resolve_modrinth_modpack_archive_version(case.project_id, case.version_id)
        .await
        .with_context(|| format!("{} archive should resolve", case.label))?;
    let archive_path = PathBuf::from(&directories.cache_dir)
        .join("live-smoke")
        .join(&archive.file_name);
    let archive_plan = DownloadPlan {
        version_id: format!("live-modrinth-loader-matrix-{}", case.version_id),
        items: vec![DownloadItem {
            id: format!("live-modrinth-loader-matrix-{}", case.version_id),
            kind: DownloadKind::PackFile,
            url: archive.url,
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: archive.size,
            destination: display_path(&archive_path),
        }],
    };
    execute_download_plan(&archive_plan)
        .await
        .with_context(|| format!("{} archive should download", case.label))?;
    ensure!(
        modpack_archive_contains_modrinth_index(&archive_path)?,
        "{} archive should contain modrinth.index.json",
        case.label
    );

    let install_plan =
        build_modrinth_modpack_archive_install_plan(&archive_path, None, directories)
            .with_context(|| format!("{} archive should plan", case.label))?;
    ensure!(
        install_plan.profile.loader == case.expected_loader,
        "{} resolved loader {:?}, expected {:?}",
        case.label,
        install_plan.profile.loader,
        case.expected_loader
    );
    ensure!(
        install_plan.profile.game_version == case.expected_game_version,
        "{} resolved Minecraft {}, expected {}",
        case.label,
        install_plan.profile.game_version,
        case.expected_game_version
    );
    ensure!(
        install_plan.file_download_plan.items.len() >= case.min_pack_files,
        "{} planned {} pack files, expected at least {}",
        case.label,
        install_plan.file_download_plan.items.len(),
        case.min_pack_files
    );

    let profile = install_plan.profile.clone();
    extract_modrinth_modpack_archive(&archive_path, &install_plan, directories)
        .with_context(|| format!("{} archive should extract", case.label))?;
    persist_installed_pack_profile(profile.clone())
        .with_context(|| format!("{} profile should persist", case.label))?;

    let vanilla_plan = build_vanilla_download_plan(Some(&profile.game_version), directories)
        .await
        .with_context(|| format!("{} vanilla artifacts should plan", case.label))?;
    execute_download_plan(&vanilla_plan)
        .await
        .with_context(|| format!("{} vanilla artifacts should download", case.label))?;
    extract_native_libraries_from_download_plan(&vanilla_plan)
        .with_context(|| format!("{} native libraries should extract", case.label))?;
    ensure_live_managed_java_for_profile(&profile, directories)
        .await
        .with_context(|| format!("{} managed Java should be ready", case.label))?;

    let mut auxiliary_plan = install_plan.file_download_plan.clone();
    let modloader_plan = build_modloader_download_plan_for_profile_with_loader_version(
        &profile,
        install_plan.loader_version.as_deref(),
        directories,
    )
    .with_context(|| format!("{} modloader artifacts should plan", case.label))?;
    auxiliary_plan.items.extend(modloader_plan.items);
    execute_live_winterpack_auxiliary_artifacts(&profile, settings, directories, &auxiliary_plan)
        .await
        .with_context(|| format!("{} auxiliary artifacts should install", case.label))?;

    Ok(profile)
}

async fn install_live_public_modrinth_mrpack_artifacts_for_preflight(
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<ProfileSummary> {
    let archive_path = PathBuf::from(&directories.cache_dir)
        .join("live-smoke")
        .join("haste.mrpack");
    let archive_plan = DownloadPlan {
        version_id: "live-public-modrinth-mrpack-archive".to_owned(),
        items: vec![DownloadItem {
            id: "live-public-modrinth-mrpack-archive".to_owned(),
            kind: DownloadKind::PackFile,
            url: public_modrinth_mrpack_smoke_url().to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
            destination: display_path(&archive_path),
        }],
    };
    execute_download_plan(&archive_plan).await?;
    ensure!(
        modpack_archive_contains_modrinth_index(&archive_path)?,
        "live Modrinth smoke archive should contain modrinth.index.json"
    );

    let install_plan =
        build_modrinth_modpack_archive_install_plan(&archive_path, None, directories)?;
    let profile = install_plan.profile.clone();
    ensure!(profile.id == "fabric-haste-1-21-1", "unexpected profile id");
    ensure!(
        profile.loader == ModLoader::Fabric,
        "profile should use Fabric"
    );
    ensure!(
        profile.game_version == "1.21.1",
        "profile should target Minecraft 1.21.1"
    );
    extract_modrinth_modpack_archive(&archive_path, &install_plan, directories)?;
    persist_installed_pack_profile(profile.clone())?;

    let vanilla_plan =
        build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
    execute_download_plan(&vanilla_plan).await?;
    extract_native_libraries_from_download_plan(&vanilla_plan)?;
    ensure_live_managed_java_for_profile(&profile, directories).await?;

    let mut auxiliary_plan = install_plan.file_download_plan.clone();
    let modloader_plan = build_modloader_download_plan_for_profile_with_loader_version(
        &profile,
        install_plan.loader_version.as_deref(),
        directories,
    )?;
    auxiliary_plan.items.extend(modloader_plan.items);
    execute_live_winterpack_auxiliary_artifacts(&profile, settings, directories, &auxiliary_plan)
        .await?;

    Ok(profile)
}

fn public_modrinth_mrpack_smoke_url() -> &'static str {
    "https://cdn.modrinth.com/data/L9xxumt0/versions/iQyGNliq/%5BFabric%5DHaste-1.21.1%201.21.1.mrpack"
}

fn public_curseforge_enigmatica_smoke_url() -> &'static str {
    "https://i.dylan.lol/dylan/Enigmatica9Expert-1.27.0.zip"
}

fn public_fabric_smoke_catalog_entry() -> ModpackCatalogEntry {
    ModpackCatalogEntry {
            id: "more-mod-variants".to_owned(),
            display_name: Some("More Mod Variants".to_owned()),
            pack_url: "https://raw.githubusercontent.com/LieOnStudios/more_mod_variants/refs/heads/main/pack.toml".to_owned(),
            instance_name: "More Mod Variants".to_owned(),
            description: Some("Public packwiz Fabric smoke fixture.".to_owned()),
            author: Some("LieOnLion, Pnku".to_owned()),
            tags: vec!["fabric".to_owned(), "packwiz".to_owned()],
            last_updated: Some("live".to_owned()),
            category: Some("external-smoke".to_owned()),
            min_ram: Some(2048),
            recommended_ram: Some(4096),
            default_server: None,
            changelog: None,
            default: false,
        }
}

#[tokio::test]
#[ignore = "downloads the live Forge installer declared by the current WinterPack pack.toml"]
async fn live_winterpack_forge_installer_extracts_launch_metadata_and_dependencies() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let profile = fetch_pack_install_profile_with_remote_catalog("winterpack")
        .await
        .expect("live winterpack profile should derive from remote pack.toml");
    assert_eq!(profile.loader, ModLoader::Forge);
    assert_eq!(profile.game_version, "1.20.1");

    let auxiliary_plan =
        fetch_install_auxiliary_download_plan_for_pack_profile_with_remote_catalog(
            &profile,
            &directories,
        )
        .await
        .expect("live winterpack auxiliary plan should include Forge installer");
    let installer_items = auxiliary_plan
        .items
        .iter()
        .filter(|item| item.kind == DownloadKind::ModLoaderInstaller)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(installer_items.len(), 1);
    assert!(installer_items[0]
        .url
        .ends_with("/forge-1.20.1-47.4.0-installer.jar"));

    let installer_plan = DownloadPlan {
        version_id: "winterpack-live-forge-installer".to_owned(),
        items: installer_items,
    };
    let download_operation = execute_download_plan(&installer_plan)
        .await
        .expect("live Forge installer should download");
    assert!(download_operation
        .events
        .iter()
        .any(|event| event.kind == LauncherEventKind::Completed));

    let extraction =
        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
            .expect("live Forge installer metadata should extract")
            .expect("Forge installer should produce metadata operation");
    assert!(extraction
        .events
        .iter()
        .any(|event| event.message.contains("Cached forge launch metadata")));
    let launch_metadata = load_cached_modloader_launch_metadata(&profile, &directories)
        .expect("cached live Forge metadata should be readable")
        .expect("live Forge metadata should be cached");
    assert_eq!(
        launch_metadata.main_class,
        "cpw.mods.bootstraplauncher.BootstrapLauncher"
    );
    assert!(launch_metadata
        .classpath_entries
        .iter()
        .any(|entry| entry.ends_with("fmlloader/1.20.1-47.4.0/fmlloader-1.20.1-47.4.0.jar")));
    assert!(launch_metadata
        .classpath_entries
        .iter()
        .any(|entry| entry.ends_with("bootstraplauncher/1.1.2/bootstraplauncher-1.1.2.jar")));

    let dependency_plan =
        build_modloader_dependency_download_plan_for_profile(&profile, &directories)
            .expect("dependency plan should build from live Forge metadata")
            .expect("live Forge metadata should produce dependencies");
    let dependency_urls = dependency_plan
        .items
        .iter()
        .map(|item| item.url.as_str())
        .collect::<Vec<_>>();
    assert!(
        dependency_urls
            .iter()
            .any(|url| url.ends_with("/fmlloader-1.20.1-47.4.0.jar")),
        "live Forge dependency plan did not include fmlloader; urls: {dependency_urls:#?}"
    );
    assert!(dependency_urls
        .iter()
        .any(|url| url.ends_with("/fmlearlydisplay-1.20.1-47.4.0.jar")));
    assert!(dependency_urls
        .iter()
        .any(|url| url.ends_with("/bootstraplauncher-1.1.2.jar")));
    assert!(dependency_urls
        .iter()
        .any(|url| url.ends_with("/fmlcore-1.20.1-47.4.0.jar")));
    assert!(dependency_urls
        .iter()
        .any(|url| url.ends_with("/forge-1.20.1-47.4.0-universal.jar")));
    assert!(dependency_urls
        .iter()
        .any(|url| url.contains("/net/minecraftforge/")));
}

#[tokio::test]
#[ignore = "downloads the live NeoForge seed-catalog installer and verifies extracted launch dependencies"]
async fn live_neoforge_installer_extracts_launch_metadata_and_dependencies() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let profile = ProfileSummary {
        id: "neoforge-live".to_owned(),
        name: "NeoForge Live".to_owned(),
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

    let installer_plan = build_modloader_download_plan_for_profile(&profile, &directories)
        .expect("live NeoForge installer plan should build from the seed catalog");
    assert_eq!(installer_plan.items.len(), 1);
    assert_eq!(
        installer_plan.items[0].kind,
        DownloadKind::ModLoaderInstaller
    );
    assert!(installer_plan.items[0]
        .url
        .ends_with("/neoforge-21.1.1-installer.jar"));

    let download_operation = execute_download_plan(&installer_plan)
        .await
        .expect("live NeoForge installer should download");
    assert!(download_operation
        .events
        .iter()
        .any(|event| event.kind == LauncherEventKind::Completed));

    let extraction =
        extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
            .expect("live NeoForge installer metadata should extract")
            .expect("NeoForge installer should produce metadata operation");
    assert!(extraction
        .events
        .iter()
        .any(|event| event.message.contains("Cached neoforge launch metadata")));
    let launch_metadata = load_cached_modloader_launch_metadata(&profile, &directories)
        .expect("cached live NeoForge metadata should be readable")
        .expect("live NeoForge metadata should be cached");
    assert_eq!(
        launch_metadata.main_class,
        "cpw.mods.bootstraplauncher.BootstrapLauncher"
    );
    assert!(launch_metadata
        .classpath_entries
        .iter()
        .any(|entry| entry.contains("bootstraplauncher")));
    assert!(launch_metadata.game_arguments.iter().any(|arg| {
        matches!(
            arg,
            MinecraftArgument::String(value) if value == "--fml.neoForgeVersion"
        )
    }));
    assert!(launch_metadata.game_arguments.iter().any(|arg| {
        matches!(
            arg,
            MinecraftArgument::String(value) if value == "21.1.1"
        )
    }));

    let dependency_plan =
        build_modloader_dependency_download_plan_for_profile(&profile, &directories)
            .expect("dependency plan should build from live NeoForge metadata")
            .expect("live NeoForge metadata should produce dependencies");
    let dependency_urls = dependency_plan
        .items
        .iter()
        .map(|item| item.url.as_str())
        .collect::<Vec<_>>();
    assert!(
            dependency_urls
                .iter()
                .any(|url| url.contains("maven.neoforged.net")
                    && url.ends_with("/neoforge-21.1.1-universal.jar")),
            "live NeoForge dependency plan did not include the universal jar; urls: {dependency_urls:#?}"
        );
    assert!(dependency_urls.iter().any(|url| {
        url.contains("maven.neoforged.net") && url.contains("/net/neoforged/neoforge/21.1.1/")
    }));
    assert!(dependency_urls
        .iter()
        .any(|url| url.ends_with("/bootstraplauncher-2.0.2.jar")));
}

#[tokio::test]
#[ignore = "downloads real NeoForge installer dependencies and resolves client processor Java command specs"]
async fn live_neoforge_installer_processors_resolve_command_specs_from_real_jars() {
    let _smoke_root = LiveSmokeRoot::new();
    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let profile = ProfileSummary {
        id: "neoforge-live".to_owned(),
        name: "NeoForge Live".to_owned(),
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

    let installer_plan = build_modloader_download_plan_for_profile(&profile, &directories)
        .expect("live NeoForge installer plan should build from the seed catalog");
    execute_download_plan(&installer_plan)
        .await
        .expect("live NeoForge installer should download");
    extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, &directories)
        .expect("live NeoForge installer metadata should extract")
        .expect("NeoForge installer should produce metadata operation");

    let dependency_plan =
        build_modloader_dependency_download_plan_for_profile(&profile, &directories)
            .expect("dependency plan should build from live NeoForge metadata")
            .expect("live NeoForge metadata should produce dependencies");
    assert!(dependency_plan.items.iter().any(|item| {
            item.url
                == "https://maven.neoforged.net/releases/net/neoforged/installertools/jarsplitter/2.1.2/jarsplitter-2.1.2.jar"
        }));
    execute_download_plan(&dependency_plan)
        .await
        .expect("live NeoForge processor dependencies should download");

    let settings = LauncherSettings {
        max_memory_mb: 8192,
        min_memory_mb: 1024,
        offline_username: "Builder".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    };
    ensure_live_managed_java_for_profile(&profile, &directories)
        .await
        .expect("managed Java should be available for live NeoForge processors");
    let processors =
        build_modloader_installer_processor_plan_for_profile(&profile, &settings, &directories)
            .expect("live NeoForge processor plans should build")
            .expect("live NeoForge metadata should include client processors");
    assert!(
        processors.len() >= 3,
        "expected several live NeoForge client processors, got {}",
        processors.len()
    );
    assert!(
            processors
                .iter()
                .all(|processor| processor.expected_outputs.is_empty()),
            "live NeoForge 21.1.1 processors route generated artifacts through installer data instead of output hashes"
        );
    let processor_args = processors
        .iter()
        .flat_map(|processor| processor.args.iter())
        .collect::<Vec<_>>();
    assert!(processor_args.iter().any(|arg| {
            arg.contains("cache")
                && arg.contains("libraries")
                && arg.contains("net/minecraft/client/1.21.1-20240808.144430/client-1.21.1-20240808.144430-slim.jar")
        }));
    assert!(processor_args.iter().any(|arg| {
        arg.contains("cache")
            && arg.contains("libraries")
            && arg.contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-client.jar")
    }));
    let installer_data_inputs = processors
        .iter()
        .flat_map(|processor| processor.args.iter())
        .filter(|arg| arg.contains("installer-data"))
        .collect::<Vec<_>>();
    assert!(
        !installer_data_inputs.is_empty(),
        "live NeoForge processor plans should reference installer data extracted from the jar"
    );
    assert!(installer_data_inputs
        .iter()
        .all(|arg| Path::new(arg).is_file()));
    let specs = build_modloader_installer_processor_command_specs_for_profile(
        &profile,
        &settings,
        &directories,
    )
    .expect("live NeoForge processor command specs should build")
    .expect("live NeoForge metadata should include client processors");

    assert_eq!(specs.len(), processors.len());
    assert!(specs.iter().any(|spec| {
        spec.args
            .iter()
            .any(|arg| arg == "net.neoforged.jarsplitter.ConsoleTool")
    }));
    assert!(specs.iter().any(|spec| {
        spec.args
            .iter()
            .any(|arg| arg == "net.neoforged.binarypatcher.ConsoleTool")
    }));
    assert!(specs.iter().all(|spec| {
        spec.args
            .iter()
            .all(|arg| !arg.contains('{') && !arg.contains('}'))
    }));
    assert!(specs.iter().all(|spec| spec
        .env
        .iter()
        .any(|env| env.key == "THEBOYSLAUNCHER_MODLOADER_PROCESSOR")));
}

#[tokio::test]
#[ignore = "downloads live NeoForge, vanilla, and processor artifacts before launch preflight"]
async fn live_neoforge_install_artifacts_pass_launch_preflight() {
    let _smoke_root = LiveSmokeRoot::new();
    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile = install_live_neoforge_artifacts_for_preflight(&settings, &directories)
        .await
        .expect("live NeoForge artifacts should install");

    let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
        .expect("installed NeoForge launch plan should build");
    assert!(launch_plan
        .arguments
        .iter()
        .any(|arg| arg == "cpw.mods.bootstraplauncher.BootstrapLauncher"));
    let command = build_process_command_spec(&launch_plan)
        .expect("installed NeoForge artifacts should pass launch preflight");
    assert!(command
        .args
        .iter()
        .any(|arg| arg == "cpw.mods.bootstraplauncher.BootstrapLauncher"));
    let classpath = launch_plan_argument_value(&launch_plan.arguments, "-cp")
        .expect("NeoForge launch plan should include a classpath");
    assert!(
            !classpath.contains("net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar"),
            "NeoForge universal jar must stay off the classpath so the NeoForge PathBasedLocator can load it as the neoforge mod"
        );
    let module_path = launch_plan_argument_value(&launch_plan.arguments, "-p")
        .expect("NeoForge launch plan should include a module path");
    assert!(
        module_path.contains("cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar")
            && module_path.contains("cpw/mods/securejarhandler/3.0.8/securejarhandler-3.0.8.jar"),
        "NeoForge launch plan should reference BootstrapLauncher module-path artifacts"
    );
}

#[tokio::test]
#[ignore = "downloads live NeoForge artifacts, starts the real Minecraft Java process, verifies it survives startup, and stops it"]
async fn live_neoforge_launch_process_survives_startup_and_can_stop() {
    let _smoke_root = LiveSmokeRoot::new();
    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile = install_live_neoforge_artifacts_for_preflight(&settings, &directories)
        .await
        .expect("live NeoForge artifacts should install");

    let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
        .expect("installed NeoForge launch plan should build");
    let command = build_process_command_spec(&launch_plan)
        .expect("installed NeoForge artifacts should pass launch preflight");
    let registry = ProcessRegistry::new();
    let process = registry
        .spawn(command)
        .expect("installed NeoForge Java process should spawn");
    let startup = registry
        .wait_for_startup(process.id, Duration::from_secs(20))
        .expect("startup wait should complete");

    if startup.state == ManagedProcessState::Exited {
        let output_tail = startup
            .output
            .iter()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|line| format!("{:?}: {}", line.stream, line.line))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "NeoForge smoke process exited during startup with {:?}; output tail:\n{}",
            startup.exit_code, output_tail
        );
    }
    assert_eq!(startup.state, ManagedProcessState::Running);

    let stopped = registry
        .stop(startup.id)
        .expect("NeoForge process should stop cleanly after smoke");
    assert_eq!(stopped.state, ManagedProcessState::Exited);
}

async fn install_live_neoforge_artifacts_for_preflight(
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<ProfileSummary> {
    let profile = ProfileSummary {
        id: "neoforge-live".to_owned(),
        name: "NeoForge Live".to_owned(),
        loader: ModLoader::Neoforge,
        game_version: "1.21.1".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: Some(ProfileResolution {
            width: 1280,
            height: 720,
        }),
        default_server: None,
        java_runtime_override_path: None,
    };
    persist_installed_pack_profile(profile.clone())?;
    ensure_live_managed_java_for_profile(&profile, directories).await?;

    let vanilla_plan =
        build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
    execute_download_plan(&vanilla_plan).await?;
    extract_native_libraries_from_download_plan(&vanilla_plan)?;

    let installer_plan = build_modloader_download_plan_for_profile(&profile, directories)?;
    execute_download_plan(&installer_plan).await?;
    extract_modloader_installer_metadata_for_profile(&profile, &installer_plan, directories)?;
    if let Some(dependency_plan) =
        build_modloader_dependency_download_plan_for_profile(&profile, directories)?
    {
        execute_download_plan(&dependency_plan).await?;
    }
    execute_modloader_installer_processors_for_profile(&profile, settings, directories)?;

    Ok(profile)
}

#[tokio::test]
#[ignore = "downloads live vanilla Minecraft artifacts, starts the real Java process, verifies it survives startup, and stops it"]
async fn live_vanilla_launch_process_survives_startup_and_can_stop() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile = install_live_vanilla_artifacts_for_preflight(&directories, "1.21.8")
        .await
        .expect("live vanilla artifacts should install");

    let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
        .expect("installed vanilla launch plan should build");
    let command = build_process_command_spec(&launch_plan)
        .expect("installed vanilla artifacts should preflight");
    assert!(command
        .args
        .iter()
        .any(|arg| arg == "net.minecraft.client.main.Main"));

    let registry = ProcessRegistry::new();
    let process = registry
        .spawn(command)
        .expect("installed vanilla Java process should spawn");
    let startup = registry
        .wait_for_startup(process.id, Duration::from_secs(20))
        .expect("startup wait should complete");

    if startup.state == ManagedProcessState::Exited {
        let output_tail = startup
            .output
            .iter()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|line| format!("{:?}: {}", line.stream, line.line))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "Vanilla smoke process exited during startup with {:?}; output tail:\n{}",
            startup.exit_code, output_tail
        );
    }
    assert_eq!(startup.state, ManagedProcessState::Running);

    let stopped = registry
        .stop(startup.id)
        .expect("vanilla process should stop cleanly after smoke");
    assert_eq!(stopped.state, ManagedProcessState::Exited);
}

#[tokio::test]
#[ignore = "downloads live vanilla Minecraft artifacts, deletes the managed profile instance, and verifies shared cache is retained"]
async fn live_vanilla_delete_removes_profile_data_but_keeps_shared_cache() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile = install_live_vanilla_artifacts_for_preflight(&directories, "1.21.8")
        .await
        .expect("live vanilla artifacts should install");

    let launch_plan = build_offline_launch_plan(&profile.id, &settings, &directories)
        .expect("installed vanilla launch plan should build");
    build_process_command_spec(&launch_plan).expect("installed vanilla artifacts should preflight");

    let profile_dir = PathBuf::from(&directories.data_dir)
        .join("profiles")
        .join(&profile.id);
    fs::create_dir_all(&profile_dir).expect("profile directory should create");
    let profile_options = profile_dir.join("options.txt");
    fs::write(&profile_options, b"live vanilla profile data")
        .expect("profile-owned file should write");
    assert!(profile_dir.is_dir());
    assert!(profile_options.is_file());

    let assets_dir = launch_plan_argument_value(&launch_plan.arguments, "--assetsDir")
        .expect("launch plan should include assets directory");
    let asset_index = launch_plan_argument_value(&launch_plan.arguments, "--assetIndex")
        .expect("launch plan should include asset index");
    let shared_asset_index = PathBuf::from(assets_dir)
        .join("indexes")
        .join(format!("{asset_index}.json"));
    assert!(shared_asset_index.is_file());
    let cache_dir = PathBuf::from(&directories.cache_dir);
    let client_jar = cache_dir
        .join("versions")
        .join(&profile.game_version)
        .join("client.jar");
    assert!(client_jar.is_file());

    let deleted = delete_profile(DeleteProfileRequest {
        id: profile.id.clone(),
    })
    .expect("live vanilla profile should delete");
    let profiles = load_profiles().expect("profiles should reload after delete");

    assert_eq!(deleted.id, profile.id);
    assert!(!profiles.iter().any(|saved| saved.id == profile.id));
    assert!(!profile_dir.exists());
    assert!(!profile_options.exists());
    assert!(shared_asset_index.is_file());
    assert!(client_jar.is_file());
}

#[tokio::test]
#[ignore = "downloads and launches the vanilla Minecraft version from THEBOYS_VANILLA_COMPAT_VERSION, then stops it"]
async fn live_vanilla_compat_version_launch_process_survives_startup_and_can_stop() {
    let _smoke_root = LiveSmokeRoot::new();
    let version = env::var("THEBOYS_VANILLA_COMPAT_VERSION")
        .expect("THEBOYS_VANILLA_COMPAT_VERSION must be set");
    assert!(
        !version.trim().is_empty(),
        "THEBOYS_VANILLA_COMPAT_VERSION must not be blank"
    );

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile = install_live_vanilla_artifacts_for_preflight(&directories, version.trim())
        .await
        .expect("live vanilla compatibility artifacts should install");

    let launch_plan = if env::var("THEBOYS_VANILLA_COMPAT_AUTH").as_deref() == Ok("stored") {
        let stored_session = load_minecraft_session()
            .expect("stored Minecraft session should load")
            .expect("stored Minecraft session should exist for stored-auth compatibility smoke");
        build_stored_authenticated_launch_plan(
            &profile.id,
            &settings,
            &directories,
            &stored_session,
            None,
        )
        .expect("installed vanilla compatibility stored-auth launch plan should build")
    } else {
        build_offline_launch_plan(&profile.id, &settings, &directories)
            .expect("installed vanilla compatibility launch plan should build")
    };
    let command = build_process_command_spec(&launch_plan)
        .expect("installed vanilla compatibility artifacts should preflight");

    let registry = ProcessRegistry::new();
    let process = registry
        .spawn(command)
        .expect("installed vanilla compatibility Java process should spawn");
    let startup = registry
        .wait_for_startup(process.id, Duration::from_secs(20))
        .expect("startup wait should complete");

    if startup.state == ManagedProcessState::Exited {
        let output_tail = startup
            .output
            .iter()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|line| format!("{:?}: {}", line.stream, line.line))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "Vanilla compatibility smoke for {} exited during startup with {:?}; output tail:\n{}",
            version, startup.exit_code, output_tail
        );
    }
    assert_eq!(startup.state, ManagedProcessState::Running);

    let stopped = registry
        .stop(startup.id)
        .expect("vanilla compatibility process should stop cleanly after smoke");
    assert_eq!(stopped.state, ManagedProcessState::Exited);
}

async fn install_live_vanilla_artifacts_for_preflight(
    directories: &LauncherDirectories,
    game_version: &str,
) -> Result<ProfileSummary> {
    let safe_profile_id = game_version
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    let profile = ProfileSummary {
        id: format!("vanilla-{safe_profile_id}"),
        name: format!("Vanilla {game_version}"),
        loader: ModLoader::Vanilla,
        game_version: game_version.to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: Some(ProfileResolution {
            width: 1280,
            height: 720,
        }),
        default_server: None,
        java_runtime_override_path: None,
    };
    persist_installed_pack_profile(profile.clone())?;

    let vanilla_plan =
        build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
    execute_download_plan(&vanilla_plan).await?;
    extract_native_libraries_from_download_plan(&vanilla_plan)?;
    ensure_live_managed_java_for_profile(&profile, directories).await?;

    Ok(profile)
}

async fn ensure_live_managed_java_for_profile(
    profile: &ProfileSummary,
    directories: &LauncherDirectories,
) -> Result<()> {
    let cached_version_details =
        load_cached_minecraft_version_details(&profile.game_version, directories)?;
    let required_java = required_java_major_for_profile_version(
        &profile.game_version,
        cached_version_details.as_ref(),
    );
    if select_java_runtime(&discover_java_runtimes(), required_java).is_some() {
        return Ok(());
    }

    let manifest = fetch_recommended_java_runtime_manifest().await?;
    let runtime = manifest
        .iter()
        .filter(|entry| entry.major_version >= required_java)
        .min_by_key(|entry| entry.major_version)
        .ok_or_else(|| {
            anyhow!(
                "no recommended Java runtime satisfies Minecraft {} requirement Java {}",
                profile.game_version,
                required_java
            )
        })?;
    let request = java_runtime_request_from_manifest_entry(runtime);
    let plan = build_managed_java_runtime_download_plan(request, directories)?;
    execute_download_plan(&plan).await?;
    execute_managed_java_runtime_install(&plan)?;

    ensure!(
        select_java_runtime(&discover_java_runtimes(), required_java).is_some(),
        "managed Java runtime install did not produce a Java {}+ executable",
        required_java
    );
    Ok(())
}

#[tokio::test]
#[ignore = "downloads full live WinterPack vanilla, packwiz, Forge, and mod artifacts before launch preflight"]
async fn live_winterpack_install_artifacts_pass_launch_preflight() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    install_live_winterpack_artifacts_for_preflight(&settings, &directories)
        .await
        .expect("live WinterPack artifacts should install");

    let launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
        .expect("installed WinterPack launch plan should build");
    let command =
        build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");

    assert_eq!(command.executable, launch_plan.java_executable);
    assert!(command
        .args
        .iter()
        .any(|arg| arg == "cpw.mods.bootstraplauncher.BootstrapLauncher"));
}

#[tokio::test]
#[ignore = "downloads full live WinterPack artifacts, deletes a Forge dependency, repairs it, and verifies launch preflight"]
async fn live_winterpack_repair_restores_deleted_launch_dependency() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let profile = install_live_winterpack_artifacts_for_preflight(&settings, &directories)
        .await
        .expect("live WinterPack artifacts should install");
    let launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
        .expect("installed WinterPack launch plan should build");
    build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");

    let deleted_dependency =
        live_winterpack_fmlloader_classpath_entry(&launch_plan).expect("fmlloader is required");
    fs::remove_file(&deleted_dependency).expect("dependency should be removable");
    let missing_error = build_process_command_spec(&launch_plan)
        .expect_err("deleted dependency should fail launch preflight");
    assert!(
        missing_error.to_string().contains("fmlloader"),
        "missing dependency error should mention fmlloader: {missing_error}"
    );

    let vanilla_plan = build_vanilla_download_plan(Some(&profile.game_version), &directories)
        .await
        .expect("repair vanilla download plan should build");
    execute_download_plan(&vanilla_plan)
        .await
        .expect("repair vanilla artifacts should download");
    extract_native_libraries_from_download_plan(&vanilla_plan)
        .expect("repair native libraries should extract");
    let auxiliary_plan = fetch_repair_auxiliary_download_plan_for_profile_with_remote_catalog(
        &profile,
        &directories,
    )
    .await
    .expect("WinterPack repair auxiliary plan should build");
    execute_live_winterpack_auxiliary_artifacts(&profile, &settings, &directories, &auxiliary_plan)
        .await
        .expect("repair auxiliary artifacts should download and process");

    let repaired_launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
        .expect("repaired WinterPack launch plan should build");
    build_process_command_spec(&repaired_launch_plan)
        .expect("repair should restore deleted launch dependency");
}

#[test]
#[ignore = "requires an existing live smoke root with installed WinterPack artifacts and a stored Microsoft/Minecraft session"]
fn live_winterpack_stored_authenticated_command_uses_saved_session() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let stored_session = load_minecraft_session()
        .expect("stored Minecraft session should load")
        .expect("stored Minecraft session should exist");
    let server = ServerLaunchTarget {
        name: Some("The Cabin".to_owned()),
        address: "play.theboys.example".to_owned(),
        port: Some(25565),
    };

    let launch_plan = build_stored_authenticated_launch_plan(
        "winterpack",
        &settings,
        &directories,
        &stored_session,
        Some(&server),
    )
    .expect("stored authenticated WinterPack launch plan should build");
    let command =
        build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");

    assert!(command
        .args
        .windows(2)
        .any(|pair| pair[0] == "--username" && pair[1] == stored_session.session.username));
    assert!(command
        .args
        .windows(2)
        .any(|pair| pair[0] == "--uuid"
            && pair[1] == stored_session.session.uuid.simple().to_string()));
    assert!(command.args.windows(2).any(|pair| {
        pair[0] == "--accessToken"
            && pair[1] == stored_session.session.access_token
            && !pair[1].starts_with("dpapi:")
    }));
    assert!(command
        .args
        .windows(2)
        .any(|pair| pair[0] == "--server" && pair[1] == "play.theboys.example"));
    assert!(command
        .args
        .windows(2)
        .any(|pair| pair[0] == "--port" && pair[1] == "25565"));
}

#[test]
#[ignore = "requires an existing live smoke root with installed WinterPack artifacts and a stored Microsoft/Minecraft session, then starts real Java"]
fn live_winterpack_stored_authenticated_launch_process_survives_startup_and_can_stop() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    let stored_session = load_minecraft_session()
        .expect("stored Minecraft session should load")
        .expect("stored Minecraft session should exist");
    let server = ServerLaunchTarget {
        name: Some("The Cabin".to_owned()),
        address: "play.theboys.example".to_owned(),
        port: Some(25565),
    };

    let launch_plan = build_stored_authenticated_launch_plan(
        "winterpack",
        &settings,
        &directories,
        &stored_session,
        Some(&server),
    )
    .expect("stored authenticated WinterPack launch plan should build");
    let command =
        build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");
    assert!(command.args.windows(2).any(|pair| {
        pair[0] == "--accessToken"
            && pair[1] == stored_session.session.access_token
            && !pair[1].starts_with("dpapi:")
    }));
    assert!(command
        .args
        .windows(2)
        .any(|pair| pair[0] == "--server" && pair[1] == "play.theboys.example"));

    let registry = ProcessRegistry::new();
    let process = registry
        .spawn(command)
        .expect("stored authenticated WinterPack Java process should spawn");
    let startup = registry
        .wait_for_startup(process.id, Duration::from_secs(20))
        .expect("startup wait should complete");

    if startup.state == ManagedProcessState::Exited {
        let output_tail = startup
            .output
            .iter()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|line| format!("{:?}: {}", line.stream, line.line))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
                "stored authenticated WinterPack process exited during startup with {:?}; output tail:\n{}",
                startup.exit_code, output_tail
            );
    }
    assert_eq!(startup.state, ManagedProcessState::Running);

    let stopped = registry
        .stop(startup.id)
        .expect("stored authenticated WinterPack process should stop cleanly after smoke");
    assert_eq!(stopped.state, ManagedProcessState::Exited);
}

#[tokio::test]
#[ignore = "downloads full live WinterPack artifacts, starts the real Minecraft Java process, verifies it survives startup, and stops it"]
async fn live_winterpack_launch_process_survives_startup_and_can_stop() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    install_live_winterpack_artifacts_for_preflight(&settings, &directories)
        .await
        .expect("live WinterPack artifacts should install");

    let launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
        .expect("installed WinterPack launch plan should build");
    let command =
        build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");
    let registry = ProcessRegistry::new();
    let process = registry
        .spawn(command)
        .expect("installed WinterPack Java process should spawn");
    let startup = registry
        .wait_for_startup(process.id, Duration::from_secs(20))
        .expect("startup wait should complete");

    if startup.state == ManagedProcessState::Exited {
        let output_tail = startup
            .output
            .iter()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|line| format!("{:?}: {}", line.stream, line.line))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "WinterPack process exited during startup with {:?}; output tail:\n{}",
            startup.exit_code, output_tail
        );
    }
    assert_eq!(startup.state, ManagedProcessState::Running);

    let stopped = registry
        .stop(startup.id)
        .expect("WinterPack process should stop cleanly after smoke");
    assert_eq!(stopped.state, ManagedProcessState::Exited);
}

#[tokio::test]
#[ignore = "downloads full live WinterPack artifacts, deletes the managed profile instance, and verifies shared cache is retained"]
async fn live_winterpack_delete_removes_profile_data_but_keeps_shared_cache() {
    let _smoke_root = LiveSmokeRoot::new();

    let directories = prepare_launcher_directories().expect("isolated directories prepare");
    let settings = load_settings().expect("isolated settings load");
    install_live_winterpack_artifacts_for_preflight(&settings, &directories)
        .await
        .expect("live WinterPack artifacts should install");

    let launch_plan = build_offline_launch_plan("winterpack", &settings, &directories)
        .expect("installed WinterPack launch plan should build");
    build_process_command_spec(&launch_plan).expect("installed artifacts should preflight");

    let profile_dir = PathBuf::from(&directories.data_dir).join("profiles/winterpack");
    let pack_manifest = profile_dir.join("pack.toml");
    assert!(pack_manifest.is_file());

    let assets_dir = launch_plan_argument_value(&launch_plan.arguments, "--assetsDir")
        .expect("launch plan should include assets directory");
    let asset_index = launch_plan_argument_value(&launch_plan.arguments, "--assetIndex")
        .expect("launch plan should include asset index");
    let shared_asset_index = PathBuf::from(assets_dir)
        .join("indexes")
        .join(format!("{asset_index}.json"));
    assert!(shared_asset_index.is_file());
    let cache_dir = PathBuf::from(&directories.cache_dir);

    let deleted = delete_profile(DeleteProfileRequest {
        id: "winterpack".to_owned(),
    })
    .expect("live WinterPack profile should delete");
    let profiles = load_profiles().expect("profiles should reload after delete");

    assert_eq!(deleted.id, "winterpack");
    assert!(!profiles.iter().any(|profile| profile.id == "winterpack"));
    assert!(!profile_dir.exists());
    assert!(shared_asset_index.is_file());
    assert!(cache_dir.join("versions").is_dir());
}

async fn install_live_winterpack_artifacts_for_preflight(
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
) -> Result<ProfileSummary> {
    let profile = fetch_pack_install_profile_with_remote_catalog("winterpack").await?;
    persist_installed_pack_profile(profile.clone())?;

    let vanilla_plan =
        build_vanilla_download_plan(Some(&profile.game_version), directories).await?;
    execute_download_plan(&vanilla_plan).await?;
    extract_native_libraries_from_download_plan(&vanilla_plan)?;

    let auxiliary_plan =
        fetch_install_auxiliary_download_plan_for_pack_profile_with_remote_catalog(
            &profile,
            directories,
        )
        .await?;
    execute_live_winterpack_auxiliary_artifacts(&profile, settings, directories, &auxiliary_plan)
        .await?;

    Ok(profile)
}

async fn execute_live_winterpack_auxiliary_artifacts(
    profile: &ProfileSummary,
    settings: &LauncherSettings,
    directories: &LauncherDirectories,
    auxiliary_plan: &DownloadPlan,
) -> Result<()> {
    if let Some(direct_pack_plan) = direct_pack_file_download_plan(auxiliary_plan)? {
        execute_download_plan(&direct_pack_plan).await?;
    }
    if let Some(metafile_plan) = fetch_packwiz_metafile_download_plan(auxiliary_plan).await? {
        execute_download_plan(&metafile_plan).await?;
    }

    let metadata_plan = DownloadPlan {
        version_id: format!("{}-modloader-artifacts", profile.id),
        items: auxiliary_plan
            .items
            .iter()
            .filter(|item| {
                matches!(
                    item.kind,
                    DownloadKind::ModLoaderMetadata | DownloadKind::ModLoaderInstaller
                )
            })
            .cloned()
            .collect(),
    };
    execute_download_plan(&metadata_plan).await?;
    extract_modloader_installer_metadata_for_profile(profile, &metadata_plan, directories)?;
    if let Some(dependency_plan) =
        build_modloader_dependency_download_plan_for_profile(profile, directories)?
    {
        execute_download_plan(&dependency_plan).await?;
    }
    execute_modloader_installer_processors_for_profile(profile, settings, directories)?;
    Ok(())
}

fn live_winterpack_fmlloader_classpath_entry(launch_plan: &LaunchPlan) -> Option<PathBuf> {
    let classpath = launch_plan_argument_value(&launch_plan.arguments, "-cp")?;
    classpath_entries(&classpath)
        .into_iter()
        .find(|entry| entry.contains("fmlloader") && entry.ends_with(".jar"))
        .map(PathBuf::from)
}
