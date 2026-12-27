use super::*;
#[cfg(windows)]
use std::env;
use std::io::Cursor;

fn exit_command_spec(root: &Path, code: i32) -> ProcessCommandSpec {
    #[cfg(windows)]
    let (executable, args) = (
        "cmd".to_owned(),
        vec!["/C".to_owned(), format!("exit {code}")],
    );
    #[cfg(not(windows))]
    let (executable, args) = (
        "sh".to_owned(),
        vec!["-c".to_owned(), format!("exit {code}")],
    );

    ProcessCommandSpec {
        executable,
        args,
        working_dir: display_path(root),
        env: Vec::new(),
    }
}

fn sleep_command_spec(root: &Path) -> ProcessCommandSpec {
    #[cfg(windows)]
    let (executable, args) = (
        "cmd".to_owned(),
        vec![
            "/D".to_owned(),
            "/C".to_owned(),
            "for /L %i in (1,1,80000000) do @rem".to_owned(),
        ],
    );
    #[cfg(not(windows))]
    let (executable, args) = ("sh".to_owned(), vec!["-c".to_owned(), "sleep 5".to_owned()]);

    ProcessCommandSpec {
        executable,
        args,
        working_dir: display_path(root),
        env: Vec::new(),
    }
}

fn output_command_spec(root: &Path) -> ProcessCommandSpec {
    #[cfg(windows)]
    let (executable, args) = (
        "cmd".to_owned(),
        vec![
            "/C".to_owned(),
            "echo hello stdout && echo hello stderr 1>&2".to_owned(),
        ],
    );
    #[cfg(not(windows))]
    let (executable, args) = (
        "sh".to_owned(),
        vec![
            "-c".to_owned(),
            "echo hello stdout && echo hello stderr >&2".to_owned(),
        ],
    );

    ProcessCommandSpec {
        executable,
        args,
        working_dir: display_path(root),
        env: Vec::new(),
    }
}

fn live_output_command_spec(root: &Path) -> ProcessCommandSpec {
    #[cfg(windows)]
    let (executable, args) = (
        "cmd".to_owned(),
        vec![
            "/D".to_owned(),
            "/C".to_owned(),
            "echo live stdout && for /L %i in (1,1,50000000) do @rem".to_owned(),
        ],
    );
    #[cfg(not(windows))]
    let (executable, args) = (
        "sh".to_owned(),
        vec!["-c".to_owned(), "echo live stdout; sleep 3".to_owned()],
    );

    ProcessCommandSpec {
        executable,
        args,
        working_dir: display_path(root),
        env: Vec::new(),
    }
}

fn noisy_output_command_spec(root: &Path, lines: usize) -> ProcessCommandSpec {
    #[cfg(windows)]
    let (executable, args) = (
        "cmd".to_owned(),
        vec![
            "/C".to_owned(),
            format!("for /L %i in (1,1,{lines}) do @echo line-%i"),
        ],
    );
    #[cfg(not(windows))]
    let (executable, args) = (
        "sh".to_owned(),
        vec![
            "-c".to_owned(),
            format!("for i in $(seq 1 {lines}); do echo line-$i; done"),
        ],
    );

    ProcessCommandSpec {
        executable,
        args,
        working_dir: display_path(root),
        env: Vec::new(),
    }
}

fn wait_for_managed_process<F>(
    registry: &ProcessRegistry,
    id: Uuid,
    attempts: usize,
    delay: Duration,
    mut predicate: F,
) -> ManagedProcessSummary
where
    F: FnMut(&ManagedProcessSummary) -> bool,
{
    let mut latest = None;
    for _ in 0..attempts {
        let summary = registry
            .list()
            .expect("registry should list")
            .into_iter()
            .find(|process| process.id == id)
            .expect("process should remain tracked");
        if predicate(&summary) {
            return summary;
        }
        latest = Some(summary);
        thread::sleep(delay);
    }
    latest.expect("process should be observed")
}

#[test]
fn process_command_spec_is_built_from_launch_plan() {
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: vec![
            "-Xmx4096M".to_owned(),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let spec = build_process_command_spec(&launch_plan).expect("spec should build");

    assert_eq!(spec.executable, "java");
    assert_eq!(spec.working_dir, "C:/data/profiles/winterpack");
    assert!(spec.args.contains(&"-Xmx4096M".to_owned()));
    assert!(spec
        .env
        .iter()
        .any(|env| { env.key == "THEBOYSLAUNCHER_PROFILE_ID" && env.value == "winterpack" }));
}

#[test]
fn process_command_spec_requires_executable_and_working_dir() {
    let mut launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: String::new(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: Vec::new(),
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    assert!(build_process_command_spec(&launch_plan).is_err());
    launch_plan.java_executable = "java".to_owned();
    launch_plan.working_dir.clear();
    assert!(build_process_command_spec(&launch_plan).is_err());
}

#[test]
fn process_command_spec_rejects_missing_explicit_java_executable_path() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let missing_java = root.path().join("runtimes/java-21/bin/java.exe");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: display_path(&missing_java),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec!["net.minecraft.client.main.Main".to_owned()],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let error = build_process_command_spec(&launch_plan)
        .expect_err("missing explicit Java path should fail before process spawn");
    let message = error.to_string();

    assert!(message.contains("Java executable"));
    assert!(message.contains("Install a managed Java runtime from Settings"));
}

#[test]
fn process_command_spec_allows_bare_java_executable_names_from_path() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "missing-java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec!["net.minecraft.client.main.Main".to_owned()],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let spec = build_process_command_spec(&launch_plan)
        .expect("bare executable names should be resolved by the process spawn environment");

    assert_eq!(spec.executable, "missing-java");
}

#[test]
fn process_command_spec_rejects_missing_concrete_classpath_entries() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let missing_library = root.path().join("cache/libraries/missing.jar");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            "-cp".to_owned(),
            display_path(&missing_library),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let error = build_process_command_spec(&launch_plan)
        .expect_err("missing concrete classpath entry should fail");

    assert!(error.to_string().contains("launch artifact is missing"));
    assert!(error.to_string().contains("Set up the profile files"));
}

#[test]
fn process_command_spec_allows_existing_classpath_entries_and_wildcards() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let client_jar = root.path().join("cache/versions/1.21.8/client.jar");
    let libraries_dir = root.path().join("cache/libraries");
    fs::create_dir_all(client_jar.parent().expect("client jar parent should exist"))
        .expect("client jar parent should create");
    fs::create_dir_all(&libraries_dir).expect("libraries wildcard dir should create");
    fs::write(&client_jar, b"jar").expect("client jar fixture should write");
    let classpath = format!(
        "{}{}{}",
        display_path(&client_jar),
        if cfg!(windows) { ";" } else { ":" },
        display_path(&libraries_dir.join("*"))
    );
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            "-cp".to_owned(),
            classpath,
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let spec = build_process_command_spec(&launch_plan).expect("valid artifacts should build");

    assert_eq!(spec.executable, "java");
}

#[test]
fn process_command_spec_validates_module_path_entries() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let module_jar = root
        .path()
        .join("cache/libraries/cpw/mods/bootstraplauncher.jar");
    fs::create_dir_all(module_jar.parent().expect("module jar parent should exist"))
        .expect("module jar parent should create");
    fs::write(&module_jar, b"jar").expect("module jar fixture should write");
    let mut launch_plan = LaunchPlan {
        profile_id: "neoforge-live".to_owned(),
        profile_name: "NeoForge Live".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/neoforge-live")),
        arguments: vec![
            "-p".to_owned(),
            display_path(&module_jar),
            "--add-modules".to_owned(),
            "ALL-MODULE-PATH".to_owned(),
            "cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    build_process_command_spec(&launch_plan).expect("existing module path should build");

    launch_plan.arguments[1] = display_path(&root.path().join("cache/libraries/missing.jar"));
    let error = build_process_command_spec(&launch_plan)
        .expect_err("missing module path entry should fail before Java starts");

    assert!(error.to_string().contains("module path"));
    assert!(error.to_string().contains("Set up the profile files"));
}

#[test]
fn process_command_spec_rejects_missing_classpath_wildcard_directory() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            "-cp".to_owned(),
            display_path(&root.path().join("cache/libraries/*")),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let error = build_process_command_spec(&launch_plan)
        .expect_err("missing classpath wildcard directory should fail");
    let message = error.to_string();

    assert!(message.contains("launch artifact is missing"));
    assert!(message.contains("classpath wildcard directory"));
    assert!(message.contains("Set up the profile files"));
}

#[test]
fn process_command_spec_rejects_malformed_classpath_wildcards() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            "-cp".to_owned(),
            display_path(&root.path().join("cache/libraries/*.jar")),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let error = build_process_command_spec(&launch_plan)
        .expect_err("malformed classpath wildcard should fail");

    assert!(error.to_string().contains("unsupported classpath wildcard"));
}

#[test]
fn process_command_spec_rejects_classpath_flag_without_value() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            "-cp".to_owned(),
            "--assetsDir".to_owned(),
            display_path(&root.path().join("cache/assets")),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let error = build_process_command_spec(&launch_plan)
        .expect_err("classpath flag without a value should fail before Java starts");

    assert!(error
        .to_string()
        .contains("launch argument '-cp' is missing a value"));
}

#[test]
fn process_command_spec_rejects_missing_asset_index() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            "--assetsDir".to_owned(),
            display_path(&root.path().join("cache/assets")),
            "--assetIndex".to_owned(),
            "1.21.8".to_owned(),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let error =
        build_process_command_spec(&launch_plan).expect_err("missing asset index should fail");

    assert!(error.to_string().contains("launch artifact is missing"));
    assert!(error.to_string().contains("asset index"));
    assert!(error.to_string().contains("Set up the profile files"));
}

#[test]
fn process_command_spec_allows_legacy_assets_dir_without_asset_index() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let assets_dir = root.path().join("cache/assets");
    fs::create_dir_all(&assets_dir).expect("assets dir should create");
    fs::create_dir_all(root.path().join("profiles/winterpack")).expect("working dir should create");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            "--assetsDir".to_owned(),
            display_path(&assets_dir),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let command = build_process_command_spec(&launch_plan)
        .expect("legacy assetsDir without assetIndex should be allowed");

    assert_eq!(command.args, launch_plan.arguments);
}

#[test]
fn process_command_spec_rejects_missing_natives_directory() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let natives_dir = root.path().join("cache/natives/1.21.8");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            format!("-Djava.library.path={}", display_path(&natives_dir)),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let error = build_process_command_spec(&launch_plan)
        .expect_err("missing natives directory should fail");

    assert!(error.to_string().contains("launch artifact is missing"));
    assert!(error.to_string().contains("natives directory"));
    assert!(error.to_string().contains(&display_path(&natives_dir)));
    assert!(error.to_string().contains("Set up the profile files"));
}

#[test]
fn process_command_spec_reports_all_missing_launch_artifacts() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let missing_library = root.path().join("cache/libraries/missing.jar");
    let assets_dir = root.path().join("cache/assets");
    let asset_index = assets_dir.join("indexes/1.21.8.json");
    let natives_dir = root.path().join("cache/natives/1.21.8");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            "-cp".to_owned(),
            display_path(&missing_library),
            "--assetsDir".to_owned(),
            display_path(&assets_dir),
            "--assetIndex".to_owned(),
            "1.21.8".to_owned(),
            format!("-Djava.library.path={}", display_path(&natives_dir)),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let error = build_process_command_spec(&launch_plan)
        .expect_err("missing artifacts should be reported together");
    let message = error.to_string();

    assert!(message.contains("launch artifacts are missing"));
    assert!(message.contains(&display_path(&missing_library)));
    assert!(message.contains(&format!("asset index {}", display_path(&asset_index))));
    assert!(message.contains(&format!("natives directory {}", display_path(&natives_dir))));
    assert!(message.contains("Set up the profile files"));
}

#[test]
fn process_command_spec_allows_existing_asset_index_and_natives_directory() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let assets_dir = root.path().join("cache/assets");
    let asset_index = assets_dir.join("indexes/1.21.8.json");
    let natives_dir = root.path().join("cache/natives/1.21.8");
    fs::create_dir_all(
        asset_index
            .parent()
            .expect("asset index parent should exist"),
    )
    .expect("asset index parent should create");
    fs::write(&asset_index, b"{}").expect("asset index fixture should write");
    fs::create_dir_all(&natives_dir).expect("natives dir should create");
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: display_path(&root.path().join("profiles/winterpack")),
        arguments: vec![
            format!("-Djava.library.path={}", display_path(&natives_dir)),
            "--assetsDir".to_owned(),
            display_path(&assets_dir),
            "--assetIndex".to_owned(),
            "1.21.8".to_owned(),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };

    let spec = build_process_command_spec(&launch_plan)
        .expect("existing asset index and natives should build");

    assert_eq!(spec.executable, "java");
}

#[test]
fn process_working_dir_is_created() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let working_dir = root.path().join("profiles/winterpack");
    let spec = ProcessCommandSpec {
        executable: "java".to_owned(),
        args: Vec::new(),
        working_dir: display_path(&working_dir),
        env: Vec::new(),
    };

    prepare_process_working_dir(&spec).expect("working dir should be created");

    assert!(working_dir.is_dir());
}

#[test]
fn long_java_process_uses_argument_file() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let long_classpath = "library.jar;".repeat(3_000);
    let spec = ProcessCommandSpec {
        executable: "javaw.exe".to_owned(),
        args: vec![
            "-Xmx4096M".to_owned(),
            "-cp".to_owned(),
            long_classpath,
            "--accessToken".to_owned(),
            "token-123".to_owned(),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        working_dir: display_path(root.path()),
        env: Vec::new(),
    };

    let args = process_spawn_args(&spec).expect("spawn args should build");

    assert_eq!(args.len(), 1);
    assert!(args[0].starts_with('@'));
    let arg_file = PathBuf::from(args[0].trim_start_matches('@'));
    assert!(arg_file.starts_with(root.path()));
    assert!(arg_file.is_file());
    assert_eq!(
        arg_file.parent().and_then(Path::file_name),
        Some(std::ffi::OsStr::new("launch-args"))
    );
    let contents = fs::read_to_string(arg_file).expect("arg file should be readable");
    assert!(contents.contains("\"-Xmx4096M\""));
    assert!(contents.contains("\"--accessToken\""));
    assert!(contents.contains("\"token-123\""));
    assert!(contents.contains("\"net.minecraft.client.main.Main\""));

    let temp_files = fs::read_dir(root.path().join(".theboyslauncher/launch-args"))
        .expect("arg file directory should read")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
        .count();
    assert_eq!(temp_files, 0);
}

#[test]
fn short_or_non_java_process_keeps_inline_arguments() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let java_spec = ProcessCommandSpec {
        executable: "java.exe".to_owned(),
        args: vec!["-version".to_owned()],
        working_dir: display_path(root.path()),
        env: Vec::new(),
    };
    let non_java_spec = ProcessCommandSpec {
        executable: "launcher-helper.exe".to_owned(),
        args: vec!["x".repeat(JAVA_ARG_FILE_THRESHOLD_CHARS + 1)],
        working_dir: display_path(root.path()),
        env: Vec::new(),
    };

    assert_eq!(
        process_spawn_args(&java_spec).expect("short java args should build"),
        java_spec.args
    );
    assert_eq!(
        process_spawn_args(&non_java_spec).expect("non-java args should build"),
        non_java_spec.args
    );
}

#[cfg(windows)]
#[test]
fn windows_child_processes_use_no_console_creation_flag() {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const DETACHED_PROCESS: u32 = 0x00000008;

    assert_eq!(
        WINDOWS_WINDOWLESS_PROCESS_FLAGS,
        CREATE_NO_WINDOW | DETACHED_PROCESS
    );
}

#[test]
fn java_argument_file_quoting_escapes_special_characters() {
    assert_eq!(
        quote_java_argument_file_arg(r#"C:\Users\Player Name\game "dir""#),
        r#""C:\\Users\\Player Name\\game \"dir\"""#
    );
    assert_eq!(
        quote_java_argument_file_arg("line\nnext"),
        r#""line\nnext""#
    );
}

// Re-execute only this inert fixture test as a synthetic wrapper/game.
// The files are private to a tempdir; no Java or real game is ever touched.
#[cfg(windows)]
#[test]
fn windows_job_fixture() {
    let Ok(mode) = env::var("TBL_JOB_TEST_MODE") else {
        return;
    };
    let root = PathBuf::from(env::var_os("TBL_JOB_TEST_ROOT").unwrap());
    if mode == "pipe-wrapper" || mode == "pipe-middle" {
        let next = if mode == "pipe-wrapper" {
            "pipe-middle"
        } else {
            "pipe-game"
        };
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "processes::tests::windows_job_fixture",
                "--nocapture",
            ])
            .env("TBL_JOB_TEST_MODE", next)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        apply_windowless_child_process(&mut command);
        let _child = command.spawn().expect("detached fixture descendant spawns");
        if mode == "pipe-wrapper" {
            wait_for_job_test_file(&root.join("release-wrapper"));
        }
    } else if mode == "pipe-game" {
        use std::io::Write;
        // Larger than Windows anonymous pipe buffers on both streams.
        let line = "fixture game output ".repeat(64);
        for _ in 0..256 {
            writeln!(std::io::stdout(), "{line}").unwrap();
            writeln!(std::io::stderr(), "{line}").unwrap();
        }
        fs::write(root.join("game-pid"), std::process::id().to_string()).unwrap();
        wait_for_job_test_file(&root.join("release-game"));
        eprintln!("fixture game shutdown");
    } else if mode == "wrapper" {
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "processes::tests::windows_job_fixture",
                "--nocapture",
            ])
            .env("TBL_JOB_TEST_MODE", "game")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        apply_windowless_child_process(&mut command);
        let _child = command.spawn().expect("fixture game spawns");
        wait_for_job_test_file(&root.join("release-wrapper"));
    } else {
        fs::write(root.join("game-pid"), std::process::id().to_string()).unwrap();
        wait_for_job_test_file(&root.join("release-game"));
    }
}

#[cfg(windows)]
fn wait_for_job_test_file(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "fixture timed out waiting for {path:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(windows)]
fn windows_job_test_spec(root: &Path, mode: &str) -> ProcessCommandSpec {
    ProcessCommandSpec {
        executable: display_path(&env::current_exe().unwrap()),
        args: vec![
            "--exact".into(),
            "processes::tests::windows_job_fixture".into(),
            "--nocapture".into(),
        ],
        working_dir: display_path(root),
        env: vec![
            ProcessEnvVar {
                key: "TBL_JOB_TEST_MODE".into(),
                value: mode.into(),
            },
            ProcessEnvVar {
                key: "TBL_JOB_TEST_ROOT".into(),
                value: display_path(root),
            },
        ],
    }
}

#[cfg(windows)]
fn windows_job_test_release_wrapper(registry: &ProcessRegistry, id: Uuid, root: &Path) {
    wait_for_job_test_file(&root.join("game-pid"));
    fs::write(root.join("release-wrapper"), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let exited = registry
            .processes
            .lock()
            .unwrap()
            .get_mut(&id)
            .unwrap()
            .child
            .try_wait()
            .unwrap()
            .is_some();
        if exited {
            break;
        }
        assert!(Instant::now() < deadline, "wrapper did not exit");
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(windows)]
#[test]
fn windows_job_tracks_game_after_wrapper_exits() {
    let root = tempfile::tempdir().unwrap();
    let registry = ProcessRegistry::new();
    let summary = registry
        .spawn(windows_job_test_spec(root.path(), "wrapper"))
        .unwrap();
    windows_job_test_release_wrapper(&registry, summary.id, root.path());

    let running = registry.list().unwrap().pop().unwrap();
    assert_eq!(running.state, ManagedProcessState::Running);
    assert_eq!(running.exit_code, None);
    assert_eq!(
        registry.processes.lock().unwrap()[&summary.id]
            .job
            .as_ref()
            .unwrap()
            .active_processes()
            .unwrap(),
        1
    );

    fs::write(root.path().join("release-game"), "").unwrap();
    let exited =
        wait_for_managed_process(&registry, summary.id, 200, Duration::from_millis(25), |p| {
            p.state == ManagedProcessState::Exited
        });
    assert_eq!(exited.state, ManagedProcessState::Exited);
    assert_eq!(exited.exit_code, Some(0));
    assert!(registry.processes.lock().unwrap()[&summary.id]
        .job
        .is_none());
    assert!(registry.clear_exited().unwrap().is_empty());
}

#[cfg(windows)]
#[test]
fn windows_job_stop_after_wrapper_exit_does_not_stop_another_launch() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let registry = ProcessRegistry::new();
    let target = registry
        .spawn(windows_job_test_spec(root.path(), "wrapper"))
        .unwrap();
    let survivor = registry
        .spawn(windows_job_test_spec(other.path(), "game"))
        .unwrap();
    wait_for_job_test_file(&other.path().join("game-pid"));
    windows_job_test_release_wrapper(&registry, target.id, root.path());

    let stopped = registry.stop(target.id).unwrap();
    assert_eq!(stopped.state, ManagedProcessState::Exited);
    assert!(stopped.stop_requested);
    let processes = registry.list().unwrap();
    assert_eq!(
        processes
            .iter()
            .find(|p| p.id == survivor.id)
            .unwrap()
            .state,
        ManagedProcessState::Running
    );
    assert!(registry.processes.lock().unwrap()[&target.id].job.is_none());
    assert_eq!(
        registry.stop(target.id).unwrap().state,
        ManagedProcessState::Exited
    );
    registry.stop(survivor.id).unwrap();
}

#[cfg(windows)]
#[test]
fn windows_job_registry_drop_kills_owned_descendants() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    let root = tempfile::tempdir().unwrap();
    let registry = ProcessRegistry::new();
    let target = registry
        .spawn(windows_job_test_spec(root.path(), "wrapper"))
        .unwrap();
    windows_job_test_release_wrapper(&registry, target.id, root.path());
    let pid: u32 = fs::read_to_string(root.path().join("game-pid"))
        .unwrap()
        .parse()
        .unwrap();
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!raw.is_null());
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    drop(registry);
    assert_eq!(
        unsafe { WaitForSingleObject(handle.as_raw_handle(), 5000) },
        WAIT_OBJECT_0
    );
}

#[cfg(windows)]
fn windows_job_game_handle(root: &Path) -> std::os::windows::io::OwnedHandle {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
    wait_for_job_test_file(&root.join("game-pid"));
    let pid: u32 = fs::read_to_string(root.join("game-pid"))
        .unwrap()
        .parse()
        .unwrap();
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(
        !raw.is_null(),
        "open exact fixture game: {}",
        std::io::Error::last_os_error()
    );
    unsafe { OwnedHandle::from_raw_handle(raw) }
}

#[cfg(windows)]
fn windows_job_assert_game_exit(handle: &std::os::windows::io::OwnedHandle, exited: bool) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::WaitForSingleObject,
    };
    let result =
        unsafe { WaitForSingleObject(handle.as_raw_handle(), if exited { 5000 } else { 0 }) };
    assert_eq!(result, if exited { WAIT_OBJECT_0 } else { WAIT_TIMEOUT });
}

#[cfg(windows)]
#[test]
fn windows_job_piped_grandchild_stop_kills_exact_game_not_unmanaged_process() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};

    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    // Same executable image, deliberately not registered in any game job.
    let spec = windows_job_test_spec(other.path(), "game");
    let mut command = Command::new(&spec.executable);
    command
        .args(&spec.args)
        .current_dir(&spec.working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for variable in &spec.env {
        command.env(&variable.key, &variable.value);
    }
    apply_windowless_child_process(&mut command);
    let mut unrelated = command.spawn().unwrap();
    let unrelated_handle = windows_job_game_handle(other.path());
    let registry = ProcessRegistry::new();
    let target = registry
        .spawn(windows_job_test_spec(root.path(), "pipe-wrapper"))
        .unwrap();
    let game_handle = windows_job_game_handle(root.path());
    windows_job_test_release_wrapper(&registry, target.id, root.path());
    {
        let processes = registry.processes.lock().unwrap();
        let job = processes[&target.id].job.as_ref().unwrap();
        let mut flags = 0;
        assert_ne!(
            unsafe { GetHandleInformation(job.0.as_raw_handle(), &mut flags) },
            0
        );
        assert_eq!(
            flags & HANDLE_FLAG_INHERIT,
            0,
            "game cannot inherit the owning job handle"
        );
    }
    assert_eq!(
        registry.list().unwrap()[0].state,
        ManagedProcessState::Running
    );
    windows_job_assert_game_exit(&game_handle, false);
    let stopped = registry.stop(target.id).unwrap();
    assert_eq!(stopped.state, ManagedProcessState::Exited);
    assert!(stopped.stop_requested);
    windows_job_assert_game_exit(&game_handle, true);
    windows_job_assert_game_exit(&unrelated_handle, false);
    assert!(unrelated.try_wait().unwrap().is_none());
    fs::write(other.path().join("release-game"), "").unwrap();
    assert!(unrelated.wait().unwrap().success());
}

#[cfg(windows)]
#[test]
fn windows_job_piped_grandchild_natural_exit_refreshes_fresh_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let registry = ProcessRegistry::new();
    let target = registry
        .spawn(windows_job_test_spec(root.path(), "pipe-wrapper"))
        .unwrap();
    let game_handle = windows_job_game_handle(root.path());
    let updates = registry.subscribe().unwrap();
    windows_job_test_release_wrapper(&registry, target.id, root.path());
    assert_eq!(
        registry.list().unwrap()[0].state,
        ManagedProcessState::Running
    );
    fs::write(root.path().join("release-game"), "").unwrap();
    windows_job_assert_game_exit(&game_handle, true);
    let exited =
        wait_for_managed_process(&registry, target.id, 200, Duration::from_millis(25), |p| {
            p.state == ManagedProcessState::Exited
        });
    assert_eq!(exited.state, ManagedProcessState::Exited);
    assert!(!exited.stop_requested);
    assert_eq!(exited.exit_code, Some(0));
    let fresh = registry.list().unwrap();
    assert!(fresh.iter().all(|p| p.state == ManagedProcessState::Exited));
    assert!(registry.processes.lock().unwrap()[&target.id].job.is_none());
    assert!(updates
        .try_iter()
        .any(|p| p.id == target.id && p.state == ManagedProcessState::Exited));
    assert!(registry.clear_exited().unwrap().is_empty());
}

#[test]
fn process_registry_records_exited_processes() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let summary = registry
        .spawn(exit_command_spec(root.path(), 7))
        .expect("process should spawn");

    let latest = wait_for_managed_process(
        &registry,
        summary.id,
        80,
        Duration::from_millis(25),
        |process| process.state == ManagedProcessState::Exited,
    );

    assert_eq!(latest.state, ManagedProcessState::Exited);
    assert_eq!(latest.exit_code, Some(7));
    assert!(latest.exited_at_unix_seconds.is_some());
    assert!(latest.exited_at_unix_seconds.unwrap() >= latest.started_at_unix_seconds);
}

#[test]
fn process_registry_startup_wait_reports_fast_exit() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let summary = registry
        .spawn(exit_command_spec(root.path(), 7))
        .expect("process should spawn");

    let startup = registry
        .wait_for_startup(summary.id, Duration::from_secs(2))
        .expect("startup wait should complete");

    assert_eq!(startup.state, ManagedProcessState::Exited);
    assert_eq!(startup.exit_code, Some(7));
    assert!(startup.exited_at_unix_seconds.is_some());
}

#[test]
fn process_registry_startup_wait_keeps_running_processes() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let summary = registry
        .spawn(sleep_command_spec(root.path()))
        .expect("process should spawn");

    let startup = registry
        .wait_for_startup(summary.id, Duration::from_millis(150))
        .expect("startup wait should complete");

    assert_eq!(startup.state, ManagedProcessState::Running);
    assert_eq!(startup.exit_code, None);
    let _ = registry.stop(startup.id);
}

#[test]
fn process_registry_captures_output_after_process_exits() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let summary = registry
        .spawn(output_command_spec(root.path()))
        .expect("process should spawn");

    let latest = wait_for_managed_process(
        &registry,
        summary.id,
        80,
        Duration::from_millis(25),
        // The two pipe readers can finish after the process itself exits.
        |process| process.state == ManagedProcessState::Exited && process.output.len() >= 2,
    );

    assert_eq!(latest.state, ManagedProcessState::Exited);
    assert!(latest.output.iter().any(|line| {
        line.stream == ProcessOutputStream::Stdout && line.line.contains("hello stdout")
    }));
    assert!(latest.output.iter().any(|line| {
        line.stream == ProcessOutputStream::Stderr && line.line.contains("hello stderr")
    }));
}

#[test]
fn process_log_export_writes_summary_and_output_lines() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let summary = ManagedProcessSummary {
        id: Uuid::parse_str("12345678-1234-5678-1234-567812345678").expect("uuid fixture"),
        process_id: 42,
        command: ProcessCommandSpec {
            executable: "java".to_owned(),
            args: vec![
                "-Xmx4096M".to_owned(),
                "--accessToken".to_owned(),
                "secret-token-123".to_owned(),
                "--token=inline-secret".to_owned(),
                "net.minecraft.client.main.Main".to_owned(),
            ],
            working_dir: "C:/data/profiles/winterpack".to_owned(),
            env: vec![
                ProcessEnvVar {
                    key: "THEBOYSLAUNCHER_PROFILE_ID".to_owned(),
                    value: "winterpack".to_owned(),
                },
                ProcessEnvVar {
                    key: "MINECRAFT_ACCESS_TOKEN".to_owned(),
                    value: "env-secret-token".to_owned(),
                },
            ],
        },
        state: ManagedProcessState::Exited,
        stop_requested: false,
        exit_code: Some(0),
        started_at_unix_seconds: 1234,
        exited_at_unix_seconds: Some(1246),
        runtime_seconds: 12,
        total_output_line_count: 5,
        dropped_output_line_count: 3,
        output: vec![
            ProcessOutputLine {
                stream: ProcessOutputStream::Stdout,
                line: "hello".to_owned(),
            },
            ProcessOutputLine {
                stream: ProcessOutputStream::Stderr,
                line: "warning X-Api-Key: privatefixture".to_owned(),
            },
        ],
    };

    let exported = export_process_log(&summary, &directories).expect("log should export");
    let content = fs::read_to_string(&exported.path).expect("log should read");

    assert_eq!(exported.line_count, 2);
    assert_eq!(exported.total_output_line_count, 5);
    assert_eq!(exported.dropped_output_line_count, 3);
    assert!(exported
        .path
        .ends_with("1234-12345678-1234-5678-1234-567812345678.log"));
    assert!(content.contains("processId: 42"));
    assert!(content.contains("exitedAtUnixSeconds: Some(1246)"));
    assert!(content.contains("runtimeSeconds: 12"));
    assert!(content.contains("totalOutputLineCount: 5"));
    assert!(content.contains("droppedOutputLineCount: 3"));
    assert!(content.contains("capturedOutputLineCount: 2"));
    assert!(content.contains("executable: java"));
    assert!(content.contains(
        "args: -Xmx4096M --accessToken [hidden] --token=[hidden] net.minecraft.client.main.Main"
    ));
    assert!(content.contains("env:"));
    assert!(content.contains("THEBOYSLAUNCHER_PROFILE_ID=winterpack"));
    assert!(content.contains("MINECRAFT_ACCESS_TOKEN=[hidden]"));
    assert!(!content.contains("secret-token-123"));
    assert!(!content.contains("inline-secret"));
    assert!(!content.contains("env-secret-token"));
    assert!(content.contains("Stdout: hello"));
    assert!(content.contains("Stderr: warning"));
    assert!(!content.contains("privatefixture"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&exported.path).unwrap().permissions().mode() & 0o077,
            0
        );
    }
}

#[test]
fn process_arg_redaction_hides_access_tokens() {
    for key in [
        "--access-token",
        "--refresh_token",
        "-DapiKey",
        "--password",
    ] {
        let args = [
            key.to_string(),
            "privatefixture".into(),
            format!("{key}=privatefixture"),
        ];
        assert!(!log::redact_process_args(&args)
            .join(" ")
            .contains("privatefixture"));
    }
    for key in ["APIKEY", "X-Api-Key"] {
        assert!(log::is_sensitive_process_env_key(key));
    }
    let args = vec![
        "--username".to_owned(),
        "Builder".to_owned(),
        "--accessToken".to_owned(),
        "secret-token".to_owned(),
        "--access_token=snake-secret".to_owned(),
        "--token=inline-secret".to_owned(),
    ];

    let redacted = log::redact_process_args(&args);

    assert_eq!(
        redacted,
        vec![
            "--username",
            "Builder",
            "--accessToken",
            "[redacted]",
            "--access_token=[redacted]",
            "--token=[redacted]",
        ]
    );
}

#[test]
fn process_command_spec_redaction_hides_sensitive_summary_args() {
    let spec = ProcessCommandSpec {
        executable: "java".to_owned(),
        args: vec![
            "-Xmx4096M".to_owned(),
            "--accessToken".to_owned(),
            "secret-token".to_owned(),
            "--token=inline-secret".to_owned(),
            "net.minecraft.client.main.Main".to_owned(),
        ],
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        env: vec![
            ProcessEnvVar {
                key: "JAVA_TOOL_OPTIONS".to_owned(),
                value: "-Dlauncher=test".to_owned(),
            },
            ProcessEnvVar {
                key: "MINECRAFT_ACCESS_TOKEN".to_owned(),
                value: "env-secret".to_owned(),
            },
        ],
    };

    let redacted = redact_process_command_spec(&spec);

    assert_eq!(redacted.executable, "java");
    assert_eq!(redacted.working_dir, "C:/data/profiles/winterpack");
    assert_eq!(
        redacted.env,
        vec![
            ProcessEnvVar {
                key: "JAVA_TOOL_OPTIONS".to_owned(),
                value: "-Dlauncher=test".to_owned(),
            },
            ProcessEnvVar {
                key: "MINECRAFT_ACCESS_TOKEN".to_owned(),
                value: "[redacted]".to_owned(),
            },
        ]
    );
    assert_eq!(
        redacted.args,
        vec![
            "-Xmx4096M",
            "--accessToken",
            "[redacted]",
            "--token=[redacted]",
            "net.minecraft.client.main.Main",
        ]
    );
    assert!(spec.args.contains(&"secret-token".to_owned()));
    assert!(!redacted.args.contains(&"secret-token".to_owned()));
    assert!(!redacted.args.contains(&"--token=inline-secret".to_owned()));
    assert!(spec.env.iter().any(|env_var| env_var.value == "env-secret"));
    assert!(!redacted
        .env
        .iter()
        .any(|env_var| env_var.value == "env-secret"));
}

#[test]
fn process_registry_reports_truncated_output_counts() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let noisy_line_count = PROCESS_OUTPUT_CAPACITY + 30;
    let summary = registry
        .spawn(noisy_output_command_spec(root.path(), noisy_line_count))
        .expect("process should spawn");

    let latest = wait_for_managed_process(
        &registry,
        summary.id,
        300,
        Duration::from_millis(25),
        |process| {
            process.state == ManagedProcessState::Exited
                && process.total_output_line_count >= noisy_line_count as u64
        },
    );

    assert_eq!(latest.total_output_line_count, noisy_line_count as u64);
    assert_eq!(latest.output.len(), PROCESS_OUTPUT_CAPACITY);
    assert_eq!(latest.dropped_output_line_count, 30);
    assert!(latest
        .output
        .first()
        .is_some_and(|line| line.line.contains("line-31")));
    assert!(latest
        .output
        .last()
        .is_some_and(|line| line.line.contains(&format!("line-{noisy_line_count}"))));
}

#[test]
fn process_registry_captures_output_while_process_runs() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let summary = registry
        .spawn(live_output_command_spec(root.path()))
        .expect("process should spawn");

    let latest = wait_for_managed_process(
        &registry,
        summary.id,
        120,
        Duration::from_millis(25),
        |process| {
            process.output.iter().any(|line| {
                line.stream == ProcessOutputStream::Stdout && line.line.contains("live stdout")
            })
        },
    );

    assert!(latest.output.iter().any(|line| {
        line.stream == ProcessOutputStream::Stdout && line.line.contains("live stdout")
    }));
    let _ = registry.stop(latest.id);
}

#[test]
fn process_registry_notifies_subscribers_on_spawn_and_stop() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let subscriber = registry.subscribe().expect("subscriber should register");

    let summary = registry
        .spawn(sleep_command_spec(root.path()))
        .expect("process should spawn");
    let spawned = subscriber
        .recv_timeout(Duration::from_millis(250))
        .expect("spawn summary should be broadcast");

    assert_eq!(spawned.id, summary.id);
    assert_eq!(spawned.state, ManagedProcessState::Running);

    let stopped = registry.stop(summary.id).expect("process should stop");
    let stop_requested_update = subscriber
        .recv_timeout(Duration::from_millis(250))
        .expect("stop-requested summary should be broadcast");
    assert_eq!(stop_requested_update.id, summary.id);
    assert_eq!(
        stop_requested_update.state,
        ManagedProcessState::StopRequested
    );

    let stopped_update = (0..5)
        .map(|_| {
            subscriber
                .recv_timeout(Duration::from_millis(250))
                .expect("stop summary should be broadcast")
        })
        .find(|update| update.id == summary.id && update.state == ManagedProcessState::Exited)
        .expect("exited summary should be broadcast");
    assert_eq!(stopped_update.exit_code, stopped.exit_code);
}

#[test]
fn process_registry_notifies_subscribers_with_live_output() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let subscriber = registry.subscribe().expect("subscriber should register");
    let summary = registry
        .spawn(live_output_command_spec(root.path()))
        .expect("process should spawn");

    let output_update = (0..10)
        .map(|_| {
            subscriber
                .recv_timeout(Duration::from_millis(750))
                .expect("process update should be broadcast")
        })
        .find(|update| {
            update.id == summary.id
                && update.state == ManagedProcessState::Running
                && update.output.iter().any(|line| {
                    line.stream == ProcessOutputStream::Stdout && line.line.contains("live stdout")
                })
        })
        .expect("live output summary should be broadcast");

    assert!(output_update.output.iter().any(|line| {
        line.stream == ProcessOutputStream::Stdout && line.line.contains("live stdout")
    }));
    let _ = registry.stop(summary.id);
}

#[test]
fn malformed_output_does_not_hide_later_lines_or_reset_exit_state() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let (tx, rx) = mpsc::channel();
    let lifecycle = Arc::new(Mutex::new(ProcessLifecycleSnapshot {
        state: ManagedProcessState::Exited,
        stop_requested: true,
        exit_code: Some(0),
        exited_at_unix_seconds: Some(1_710_000_005),
    }));
    let subscribers = Arc::new(Mutex::new(vec![tx]));

    spawn_output_reader(
        Cursor::new(b"old charset: \xff\r\nlate stdout after stop".to_vec()),
        ProcessOutputStream::Stdout,
        ProcessUpdateContext {
            id: Uuid::new_v4(),
            process_id: 42,
            command: sleep_command_spec(root.path()),
            started_at_unix_seconds: 1_710_000_000,
            output: Arc::new(Mutex::new(ProcessOutput::default())),
            lifecycle,
            subscribers,
        },
    );

    let first = rx
        .recv_timeout(Duration::from_secs(1))
        .expect("malformed line");
    assert_eq!(first.output[0].line, "old charset: \u{fffd}");
    let update = rx
        .recv_timeout(Duration::from_secs(1))
        .expect("final unterminated line");
    assert_eq!(update.total_output_line_count, 2);
    assert_eq!(update.output[1].line, "late stdout after stop");
    assert_eq!(update.state, ManagedProcessState::Exited);
    assert!(update.stop_requested);
    assert_eq!(update.exit_code, Some(0));
    assert_eq!(update.exited_at_unix_seconds, Some(1_710_000_005));
}

#[cfg(unix)]
#[test]
fn unix_stop_terminates_wrapper_and_game_without_stopping_another_launch() {
    let root = tempfile::tempdir().unwrap();
    let registry = ProcessRegistry::new();
    let launch = |marker: &str| {
        let mut spec = sleep_command_spec(root.path());
        // The shell represents a wrapper. Its child signals readiness and
        // writes a second marker if it survives the stop request.
        spec.args = vec![
            "-c".into(),
            r#"(echo ready; sleep 1; echo finished > "$1") & wait"#.into(),
            "wrapper".into(),
            marker.into(),
        ];
        registry.spawn(spec).unwrap()
    };
    let target = launch("target");
    let ready =
        wait_for_managed_process(&registry, target.id, 100, Duration::from_millis(10), |p| {
            !p.output.is_empty()
        });
    assert_eq!(ready.output[0].line, "ready");
    let other = launch("other");
    assert!(registry.stop(target.id).unwrap().stop_requested);
    let finished = registry
        .wait_for_startup(other.id, Duration::from_secs(3))
        .unwrap();
    assert_eq!(finished.exit_code, Some(0));
    assert!(root.path().join("other").exists());
    assert!(!root.path().join("target").exists());
}

#[test]
fn process_registry_can_stop_running_processes() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let summary = registry
        .spawn(sleep_command_spec(root.path()))
        .expect("process should spawn");

    let stopped = registry.stop(summary.id).expect("process should stop");

    assert_eq!(stopped.state, ManagedProcessState::Exited);
    assert!(stopped.stop_requested);
    assert!(stopped.exited_at_unix_seconds.is_some());
    assert!(stopped.exited_at_unix_seconds.unwrap() >= stopped.started_at_unix_seconds);
}

#[test]
fn process_registry_retries_stop_requested_process() {
    let root = tempfile::tempdir().unwrap();
    let registry = ProcessRegistry::new();
    let summary = registry.spawn(sleep_command_spec(root.path())).unwrap();
    {
        let mut processes = registry.processes.lock().unwrap();
        let process = processes.get_mut(&summary.id).unwrap();
        process.state = ManagedProcessState::StopRequested;
        process.stop_requested = true;
        process.sync_lifecycle_snapshot().unwrap();
    }
    let stopped = registry.stop(summary.id).unwrap();
    assert_eq!(stopped.state, ManagedProcessState::Exited);
    assert!(stopped.stop_requested);
}

#[test]
fn process_registry_refreshes_stop_requested_process_after_exit() {
    let root = tempfile::tempdir().unwrap();
    let registry = ProcessRegistry::new();
    let summary = registry.spawn(exit_command_spec(root.path(), 7)).unwrap();
    {
        let mut processes = registry.processes.lock().unwrap();
        let process = processes.get_mut(&summary.id).unwrap();
        process.state = ManagedProcessState::StopRequested;
        process.stop_requested = true;
        process.sync_lifecycle_snapshot().unwrap();
    }
    let exited =
        wait_for_managed_process(&registry, summary.id, 200, Duration::from_millis(25), |p| {
            p.state == ManagedProcessState::Exited
        });
    assert_eq!(exited.state, ManagedProcessState::Exited);
    assert_eq!(exited.exit_code, Some(7));
    assert!(exited.stop_requested);
}

#[test]
fn process_registry_stop_refreshes_already_exited_process_once() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let subscriber = registry.subscribe().expect("subscriber should register");
    let summary = registry
        .spawn(exit_command_spec(root.path(), 7))
        .expect("process should spawn");
    let spawned = subscriber
        .recv_timeout(Duration::from_millis(250))
        .expect("spawn summary should be broadcast");
    assert_eq!(spawned.id, summary.id);
    assert_eq!(spawned.state, ManagedProcessState::Running);

    wait_for_managed_process(
        &registry,
        summary.id,
        80,
        Duration::from_millis(25),
        |process| process.state == ManagedProcessState::Exited,
    );
    let stopped = registry.stop(summary.id).expect("process should refresh");
    assert_eq!(stopped.state, ManagedProcessState::Exited);
    assert_eq!(stopped.exit_code, Some(7));

    let exited = subscriber
        .recv_timeout(Duration::from_millis(500))
        .expect("exited summary should be broadcast");
    assert_eq!(exited.id, summary.id);
    assert_eq!(exited.state, ManagedProcessState::Exited);
    assert_eq!(exited.exit_code, Some(7));
    assert!(subscriber.recv_timeout(Duration::from_millis(150)).is_err());
}

#[test]
fn process_registry_can_clear_exited_processes() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let registry = ProcessRegistry::new();
    let exited = registry
        .spawn(exit_command_spec(root.path(), 0))
        .expect("process should spawn");
    let running = registry
        .spawn(sleep_command_spec(root.path()))
        .expect("process should spawn");

    for _ in 0..50 {
        let processes = registry.list().expect("registry should list");
        if processes
            .iter()
            .any(|process| process.id == exited.id && process.state == ManagedProcessState::Exited)
        {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }

    let remaining = registry
        .clear_exited()
        .expect("exited processes should clear");

    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, running.id);
    assert_eq!(remaining[0].state, ManagedProcessState::Running);

    let _ = registry.stop(running.id);
}
