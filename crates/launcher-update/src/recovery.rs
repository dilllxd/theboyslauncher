use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const HEALTH_SECONDS: u64 = 90;
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Transaction {
    config: PathBuf,
    install: PathBuf,
    backup: PathBuf,
    executable: PathBuf,
    old_pid: u32,
    directory: bool,
    #[serde(default)]
    expected_target_version: Option<String>,
}
pub(crate) fn private_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(from)?;
    // Symlinks in .app frameworks must be preserved, never followed into user data.
    if meta.file_type().is_symlink() {
        let target = fs::read_link(from)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, to)?;
        #[cfg(windows)]
        {
            if from.is_dir() {
                std::os::windows::fs::symlink_dir(target, to)?;
            } else {
                std::os::windows::fs::symlink_file(target, to)?;
            }
        }
    } else if meta.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        fs::set_permissions(to, meta.permissions())?;
    } else {
        fs::copy(from, to)?;
    }
    Ok(())
}
fn restore_application(tx: &Transaction) -> Result<()> {
    let source = tx.backup.join("app");
    let meta = fs::symlink_metadata(&source)?;
    ensure!(
        if tx.directory {
            meta.is_dir()
        } else {
            meta.is_file()
        },
        "Invalid launcher backup"
    );

    // Prepare a complete copy on the destination volume before touching the
    // installed launcher. A full disk or unreadable backup leaves it intact.
    let parent = tx.install.parent().context("Install has no parent")?;
    let stage = tempfile::Builder::new()
        .prefix(".launcher-restore-")
        .tempdir_in(parent)?;
    let ready = stage.path().join("ready");
    copy_tree(&source, &ready)?;
    if !tx.directory || !tx.install.try_exists()? {
        fs::rename(ready, &tx.install)?;
        return Ok(());
    }

    // A populated directory cannot be replaced by a single rename.
    let previous = stage.path().join("previous");
    fs::rename(&tx.install, &previous)?;
    if let Err(error) = fs::rename(ready, &tx.install) {
        if fs::rename(&previous, &tx.install).is_err() {
            let retained = stage.keep();
            return Err(error)
                .with_context(|| format!("Recovery files kept at {}", retained.display()));
        }
        return Err(error.into());
    }
    Ok(())
}

// On macOS the configuration directory also contains worlds and downloaded
// game files. Never snapshot or replace it as a tree. In particular, a rollback
// must not resurrect old sign-in credentials after a refresh or sign-out.
const CONFIG_FILES: &[&str] = &[
    "settings.json",
    "desktop.json",
    "profiles.json",
    "update-channel.json",
];

fn copy_config(from: &Path, to: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(from)?.is_dir(),
        "Missing recovery source directory"
    );
    fs::create_dir_all(to)?;
    for name in CONFIG_FILES {
        let path = from.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(meta) => ensure!(meta.is_file(), "Expected a regular file for {name}"),
        }
        let mut tmp = tempfile::NamedTempFile::new_in(to)?;
        std::io::copy(&mut fs::File::open(path)?, &mut tmp)?;
        tmp.as_file().sync_all()?;
        tmp.persist(to.join(name)).map_err(|err| err.error)?;
    }
    Ok(())
}

fn restore_config(tx: &Transaction) -> Result<()> {
    copy_config(&tx.backup.join("config"), &tx.config)?;
    // A rejected package must not be retried automatically on the next start.
    for name in ["previous-channel.json", "staged-update.json"] {
        if let Err(error) = fs::remove_file(tx.config.join(name)) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error.into());
            }
        }
    }
    Ok(())
}

pub(crate) fn prepare(config: &Path, root: &Path, target_version: &str) -> Result<PathBuf> {
    use velopack::locator::{auto_locate_app_manifest, LocationContext};
    let locator = auto_locate_app_manifest(LocationContext::FromCurrentExe)?;
    #[cfg(target_os = "linux")]
    let install = locator.get_appimage_path();
    #[cfg(not(target_os = "linux"))]
    let install = if cfg!(target_os = "windows") {
        locator.get_current_bin_dir()
    } else {
        locator.get_root_dir()
    };
    // Never invoke an updater in an admin-owned location or request elevation.
    let parent = install.parent().context("Install has no parent")?;
    let probe = parent.join(format!(".launcher-write-{}", uuid::Uuid::new_v4()));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .context("Install the launcher in your own account before updating")?;
    fs::remove_file(probe)?;
    let executable = std::env::current_exe()?;
    // Retain the last known-good version until the next update, not an unbounded archive.
    for entry in fs::read_dir(root)?.flatten() {
        let dir = entry.path();
        if dir.is_dir() && (dir.join("healthy").exists() || dir.join("cancelled").exists()) {
            let _ = fs::remove_dir_all(dir);
        }
    }
    let backup = root.join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&backup)?;
    private_dir(&backup)?;
    ensure!(
        !config.starts_with(&install),
        "Config must be outside installation"
    );
    ensure!(
        !backup.starts_with(&install),
        "Recovery must be outside installation"
    );
    copy_tree(&install, &backup.join("app"))?;
    copy_config(config, &backup.join("config"))?;
    if let Ok(channel) = fs::read(config.join("previous-channel.json")) {
        fs::write(backup.join("config/update-channel.json"), channel)?;
    }
    let guardian = if install.is_dir() {
        backup.join("app").join(
            executable
                .strip_prefix(&install)
                .context("Executable outside install")?,
        )
    } else {
        let guardian = backup.join(if cfg!(windows) {
            "guardian.exe"
        } else {
            "guardian"
        });
        fs::copy(&executable, &guardian)?;
        guardian
    };
    let tx = Transaction {
        config: config.into(),
        directory: install.is_dir(),
        install,
        backup: backup.clone(),
        executable,
        old_pid: std::process::id(),
        expected_target_version: Some(target_version.to_owned()),
    };
    let path = backup.join("transaction.json");
    fs::write(&path, serde_json::to_vec(&tx)?)?;
    fs::write(
        backup.join("guardian-path"),
        guardian.to_string_lossy().as_bytes(),
    )?;
    Ok(path)
}
fn guardian_command(path: &Path) -> Result<Command> {
    let dir = path.parent().context("Recovery path")?;
    let exe = fs::read_to_string(dir.join("guardian-path"))?;
    let mut cmd = Command::new(exe);
    // Windows keeps a process working directory open, blocking Velopack's rename.
    // The helper must release the installed tree even while it waits for health.
    cmd.current_dir(dir)
        .arg("--launcher-update-watch")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    Ok(cmd)
}
pub(crate) fn start_guardian(path: &Path) -> Result<()> {
    let dir = path.parent().context("Recovery path")?;
    let mut child = guardian_command(path)?.spawn()?;
    let start = Instant::now();
    while !dir.join("watching").exists() {
        ensure!(child.try_wait()?.is_none(), "Recovery helper stopped");
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "Recovery helper did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}
pub(crate) fn cancel(path: &Path) -> Result<()> {
    let tx: Transaction = serde_json::from_slice(&fs::read(path)?)?;
    fs::write(tx.backup.join("cancelled"), b"")?;
    restore_config(&tx)
}
pub(crate) fn alive(pid: u32) -> bool {
    // Zero/negative Unix PIDs refer to process GROUPS, never one launcher.
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    #[cfg(unix)]
    {
        (unsafe { libc::kill(pid as libc::pid_t, 0) == 0 })
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        crate::windowless(&mut Command::new("tasklist"))
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .is_ok_and(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .any(|w| w == pid.to_string())
            })
    }
}
fn stop(pid: u32) -> Result<()> {
    ensure!(
        pid != std::process::id(),
        "Refusing to stop recovery helper"
    );
    #[cfg(unix)]
    let status = Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()?;
    #[cfg(windows)]
    let status = crate::windowless(&mut Command::new("taskkill"))
        .args(["/PID", &pid.to_string(), "/F"])
        .status()?;
    ensure!(
        status.success() || !alive(pid),
        "Failed update still running"
    );
    Ok(())
}
fn restore(tx: &Transaction) -> Result<()> {
    restore_application(tx)?;
    restore_config(&tx)?;
    fs::write(tx.config.join("update-notice.txt"),"That update didn't start properly, so we restored your previous launcher. Your packs and worlds are untouched.")?;
    // Pause retries after rollback. No repeated crash/update loop.
    fs::write(tx.config.join("update-paused"), b"")?;
    Ok(())
}
fn watch(path: &Path) -> Result<()> {
    watch_for(path, Duration::from_secs(HEALTH_SECONDS), true)
}
fn watch_for(path: &Path, timeout: Duration, restart: bool) -> Result<()> {
    let tx: Transaction = serde_json::from_slice(&fs::read(path)?)?;
    fs::write(tx.backup.join("watching"), b"")?;
    // Do not touch live installation while the original process still runs.
    while alive(tx.old_pid) {
        if tx.backup.join("cancelled").exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let deadline = Instant::now() + timeout;
    loop {
        if health_acknowledged(&tx) || tx.backup.join("cancelled").exists() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            break;
        }
        // A first-start crash is detected even before the deadline.
        if let Ok(pid) = fs::read_to_string(tx.backup.join("new-pid")) {
            if let Ok(pid) = pid.parse::<u32>() {
                if !alive(pid) {
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if let Ok(pid) = fs::read_to_string(tx.backup.join("new-pid")) {
        if let Ok(pid) = pid.parse::<u32>() {
            if alive(pid) {
                stop(pid)?;
            }
        }
    }
    restore(&tx)?;
    let mut cmd = if cfg!(target_os = "linux") {
        Command::new(&tx.install)
    } else {
        Command::new(&tx.executable)
    };
    // Keep recovery launches independent of the tree that an updater replaces.
    cmd.current_dir(&tx.backup);
    if restart {
        crate::windowless(&mut cmd);
        cmd.spawn()?;
    }
    Ok(())
}
/// Handle recovery before GPUI or any other app initialization.
/// Returns true in helper mode so the caller exits without opening a window.
pub fn early_start() -> Result<bool> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "--launcher-uninstall") {
        super::uninstall::run(Path::new(args.get(2).context("Missing uninstall plan")?))?;
        return Ok(true);
    }
    if args.get(1).is_some_and(|a| a == "--launcher-update-watch") {
        watch(Path::new(
            args.get(2).context("Missing recovery transaction")?,
        ))?;
        return Ok(true);
    }
    if args.get(1).is_some_and(|a| a == "--launcher-update-health") {
        let tx = Path::new(args.get(2).context("Missing recovery transaction")?);
        let dir = tx.parent().context("Invalid transaction path")?;
        fs::write(dir.join("new-pid"), std::process::id().to_string())?;
    }
    Ok(false)
}
// Empty legacy markers are not proof that the selected replacement started.
fn health_acknowledged(tx: &Transaction) -> bool {
    tx.expected_target_version
        .as_deref()
        .is_some_and(|expected| {
            !expected.is_empty()
                && fs::read(tx.backup.join("healthy"))
                    .is_ok_and(|bytes| bytes == expected.as_bytes())
        })
}

// running_version is the full, parsed version from the running app's Velopack
// manifest, not the Rust crate version shared by different release packages.
fn acknowledge_health(path: &Path, running_version: &str) -> Result<()> {
    let tx: Transaction = serde_json::from_slice(&fs::read(path)?)?;
    let expected = tx
        .expected_target_version
        .as_deref()
        .context("Recovery transaction has no target version")?;
    ensure!(
        !expected.is_empty() && expected == running_version,
        "Running launcher does not match recovery target"
    );
    fs::write(tx.backup.join("healthy"), running_version.as_bytes())?;
    let _ = fs::remove_file(tx.config.join("previous-channel.json"));
    let _ = fs::remove_file(tx.config.join("staged-update.json"));
    Ok(())
}

/// Only acknowledge after GPUI has presented a frame and remained alive for 10 seconds.
pub fn mark_healthy() {
    use velopack::locator::{auto_locate_app_manifest, LocationContext};
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "--launcher-update-health") {
        if let Some(path) = args.get(2).map(PathBuf::from) {
            // Capture the running installation's identity before the delay.
            let Ok(locator) = auto_locate_app_manifest(LocationContext::FromCurrentExe) else {
                return;
            };
            let version = locator.get_manifest_version_full_string();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(10));
                let _ = acknowledge_health(&path, &version);
            });
        }
    }
}
pub fn take_notice(config: &Path) -> Option<String> {
    let path = config.join("update-notice.txt");
    let text = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(path);
    Some(text)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Transaction) {
        let d = tempfile::tempdir().unwrap();
        let install = d.path().join("installed");
        let config = d.path().join("config");
        let backup = d.path().join("backup");
        for p in [
            &install,
            &config,
            &backup.join("app"),
            &backup.join("config"),
        ] {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(backup.join("app/version"), b"old").unwrap();
        fs::write(backup.join("config/settings.json"), b"old settings").unwrap();
        fs::write(install.join("version"), b"broken").unwrap();
        fs::write(config.join("settings.json"), b"new settings").unwrap();
        let tx = Transaction {
            install,
            config,
            backup,
            executable: PathBuf::new(),
            old_pid: 0,
            expected_target_version: Some("5.0.0-dev.4".into()),
            directory: true,
        };
        (d, tx)
    }
    #[test]
    fn guardian_command_uses_backup_directory_outside_install() {
        let (_d, tx) = fixture();
        let executable = std::env::current_exe().unwrap();
        fs::write(
            tx.backup.join("guardian-path"),
            executable.to_str().unwrap(),
        )
        .unwrap();
        let path = tx.backup.join("transaction.json");
        let cmd = guardian_command(&path).unwrap();
        assert_eq!(cmd.get_program(), executable.as_os_str());
        assert_eq!(cmd.get_current_dir(), Some(tx.backup.as_path()));
        assert!(!cmd.get_current_dir().unwrap().starts_with(&tx.install));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("--launcher-update-watch"),
                path.as_os_str()
            ]
        );
    }

    // A separate test process holds the command's actual working directory open.
    // Pipes synchronize its lifetime without timing guesses or polling.
    #[test]
    fn guardian_directory_lock_probe() {
        use std::io::{Read, Write};
        let Some(expected) = std::env::var_os("TBL_GUARDIAN_CWD_PROBE") else {
            return;
        };
        // macOS resolves /var to /private/var when reporting the working directory.
        assert_eq!(
            std::env::current_dir().unwrap().canonicalize().unwrap(),
            PathBuf::from(expected).canonicalize().unwrap()
        );
        std::io::stdout().write_all(b"ready\n").unwrap();
        std::io::stdout().flush().unwrap();
        let mut release = [0];
        std::io::stdin().read_exact(&mut release).unwrap();
    }

    #[test]
    fn installed_tree_can_be_renamed_while_guardian_process_runs() {
        use std::io::{BufRead, BufReader, Write};
        struct Probe(std::process::Child);
        impl Drop for Probe {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let (_d, tx) = fixture();
        fs::write(
            tx.backup.join("guardian-path"),
            std::env::current_exe().unwrap().to_str().unwrap(),
        )
        .unwrap();
        let cmd = guardian_command(&tx.backup.join("transaction.json")).unwrap();
        // Retain the production executable and working directory, but invoke
        // this test binary's pipe-controlled helper instead of the application.
        // Exercise the same alias-versus-real-path case on Linux as on macOS.
        #[cfg(unix)]
        let expected_cwd = {
            let alias = tx.backup.with_file_name("backup-alias");
            std::os::unix::fs::symlink(&tx.backup, &alias).unwrap();
            alias
        };
        #[cfg(not(unix))]
        let expected_cwd = tx.backup.clone();
        let mut probe = Command::new(cmd.get_program());
        probe.current_dir(cmd.get_current_dir().unwrap());
        probe
            .args([
                "--exact",
                "recovery::tests::guardian_directory_lock_probe",
                "--nocapture",
            ])
            .env("TBL_GUARDIAN_CWD_PROBE", &expected_cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = Probe(probe.spawn().unwrap());
        let mut output = BufReader::new(child.0.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(
                output.read_line(&mut line).unwrap(),
                0,
                "Probe stopped before ready"
            );
            if line.ends_with("ready\n") {
                break;
            }
        }
        assert!(child.0.try_wait().unwrap().is_none());
        let renamed = tx.install.with_file_name("installed.old");
        fs::rename(&tx.install, &renamed).unwrap();
        assert_eq!(fs::read(renamed.join("version")).unwrap(), b"broken");
        child.0.stdin.take().unwrap().write_all(b"x").unwrap();
        assert!(child.0.wait().unwrap().success());
    }

    fn health_fixture(tx: &Transaction) -> PathBuf {
        let path = tx.backup.join("transaction.json");
        fs::write(&path, serde_json::to_vec(tx).unwrap()).unwrap();
        fs::write(tx.config.join("staged-update.json"), b"receipt").unwrap();
        fs::write(tx.config.join("previous-channel.json"), b"previous").unwrap();
        path
    }

    #[test]
    fn old_version_cannot_acknowledge_or_clear_update_receipts() {
        let (_d, tx) = fixture();
        let path = health_fixture(&tx);
        assert!(acknowledge_health(&path, "5.0.0-dev.2").is_err());
        assert!(!tx.backup.join("healthy").exists());
        assert!(!health_acknowledged(&tx));
        assert_eq!(
            fs::read(tx.config.join("staged-update.json")).unwrap(),
            b"receipt"
        );
        assert_eq!(
            fs::read(tx.config.join("previous-channel.json")).unwrap(),
            b"previous"
        );
    }

    #[test]
    fn matching_version_acknowledges_and_clears_update_receipts() {
        let (_d, tx) = fixture();
        let path = health_fixture(&tx);
        acknowledge_health(&path, "5.0.0-dev.4").unwrap();
        assert_eq!(fs::read(tx.backup.join("healthy")).unwrap(), b"5.0.0-dev.4");
        assert!(health_acknowledged(&tx));
        assert!(!tx.config.join("staged-update.json").exists());
        assert!(!tx.config.join("previous-channel.json").exists());
    }

    #[test]
    fn missing_or_malformed_target_cannot_acknowledge() {
        for target in [None, Some(""), Some("not-a-version"), Some("5.0.0-dev.4 ")] {
            let (_d, mut tx) = fixture();
            tx.expected_target_version = target.map(str::to_owned);
            let path = health_fixture(&tx);
            assert!(acknowledge_health(&path, "5.0.0-dev.4").is_err());
            assert!(!tx.backup.join("healthy").exists());
            assert!(!health_acknowledged(&tx));
            assert_eq!(
                fs::read(tx.config.join("staged-update.json")).unwrap(),
                b"receipt"
            );
            assert_eq!(
                fs::read(tx.config.join("previous-channel.json")).unwrap(),
                b"previous"
            );
        }
    }

    #[test]
    fn legacy_transaction_deserializes_but_cannot_acknowledge() {
        let (_d, tx) = fixture();
        let path = health_fixture(&tx);
        let mut legacy = serde_json::to_value(&tx).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("expected_target_version");
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let restored: Transaction = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(restored.expected_target_version.is_none());
        // Even a previously written marker cannot make a targetless transaction healthy.
        fs::write(tx.backup.join("healthy"), b"5.0.0-dev.4").unwrap();
        assert!(!health_acknowledged(&restored));
        assert!(acknowledge_health(&path, "5.0.0-dev.4").is_err());
        assert_eq!(
            fs::read(tx.config.join("staged-update.json")).unwrap(),
            b"receipt"
        );
        assert_eq!(
            fs::read(tx.config.join("previous-channel.json")).unwrap(),
            b"previous"
        );
    }

    #[test]
    fn stale_health_marker_does_not_suppress_recovery() {
        for marker in [b"".as_slice(), b"5.0.0-dev.2".as_slice()] {
            let (_d, mut tx) = fixture();
            tx.old_pid = u32::MAX;
            let path = health_fixture(&tx);
            fs::write(tx.backup.join("healthy"), marker).unwrap();
            assert!(!health_acknowledged(&tx));
            assert!(acknowledge_health(&path, "5.0.0-dev.2").is_err());
            assert!(!health_acknowledged(&tx));
            watch_for(&path, Duration::ZERO, false).unwrap();
            assert_eq!(fs::read(tx.install.join("version")).unwrap(), b"old");
            assert!(tx.config.join("update-paused").exists());
        }
    }

    #[test]
    fn watchdog_timeout_restores_binary_and_config() {
        let (_d, mut tx) = fixture();
        tx.old_pid = u32::MAX;
        let p = tx.backup.join("transaction.json");
        fs::write(&p, serde_json::to_vec(&tx).unwrap()).unwrap();
        watch_for(&p, Duration::ZERO, false).unwrap();
        assert_eq!(fs::read(tx.install.join("version")).unwrap(), b"old");
    }
    #[test]
    fn healthy_start_does_not_rollback() {
        let (_d, mut tx) = fixture();
        tx.old_pid = u32::MAX;
        fs::write(tx.backup.join("healthy"), b"5.0.0-dev.4").unwrap();
        let p = tx.backup.join("transaction.json");
        fs::write(&p, serde_json::to_vec(&tx).unwrap()).unwrap();
        watch_for(&p, Duration::ZERO, false).unwrap();
        assert_eq!(fs::read(tx.install.join("version")).unwrap(), b"broken");
    }
    #[test]
    fn first_start_crash_restores_without_waiting_for_deadline() {
        let (_d, mut tx) = fixture();
        tx.old_pid = u32::MAX;
        fs::write(tx.backup.join("new-pid"), u32::MAX.to_string()).unwrap();
        let p = tx.backup.join("transaction.json");
        fs::write(&p, serde_json::to_vec(&tx).unwrap()).unwrap();
        watch_for(&p, Duration::from_secs(90), false).unwrap();
        assert_eq!(fs::read(tx.install.join("version")).unwrap(), b"old");
    }
    #[test]
    fn file_install_restores_in_place_and_keeps_the_backup() {
        let (_d, mut tx) = fixture();
        tx.directory = false;
        tx.install.set_file_name("Launcher.AppImage");
        let source = tx.backup.join("app");
        fs::remove_dir_all(&source).unwrap();
        fs::write(&source, b"working").unwrap();
        fs::write(&tx.install, b"broken").unwrap();
        restore_application(&tx).unwrap();
        assert_eq!(fs::read(&tx.install).unwrap(), b"working");
        assert_eq!(fs::read(source).unwrap(), b"working");
    }

    #[test]
    fn missing_backup_never_erases_the_installed_application() {
        let (_d, tx) = fixture();
        fs::remove_dir_all(tx.backup.join("app")).unwrap();
        assert!(restore(&tx).is_err());
        assert_eq!(fs::read(tx.install.join("version")).unwrap(), b"broken");
    }

    #[test]
    fn crash_recovery_restores_version_and_config_not_instances() {
        let (_d, tx) = fixture();
        // macOS stores launcher configuration and game data under the same root.
        let world = tx.config.join("profiles/friends/saves");
        fs::create_dir_all(&world).unwrap();
        let account = tx.config.join("minecraft-accounts.json");
        fs::write(&account, b"refreshed").unwrap();
        fs::write(tx.backup.join("config/minecraft-accounts.json"), b"stale").unwrap();
        fs::write(world.join("world"), b"precious").unwrap();
        restore(&tx).unwrap();
        assert_eq!(fs::read(tx.install.join("version")).unwrap(), b"old");
        assert_eq!(
            fs::read(tx.config.join("settings.json")).unwrap(),
            b"old settings"
        );
        assert_eq!(fs::read(world.join("world")).unwrap(), b"precious");
        assert_eq!(fs::read(account).unwrap(), b"refreshed");
        assert!(tx.config.join("update-paused").exists());
    }
    #[test]
    fn snapshot_excludes_packs_and_accounts_and_cancel_preserves_later_changes() {
        let (_d, tx) = fixture();
        let path = tx.backup.join("transaction.json");
        fs::write(&path, serde_json::to_vec(&tx).unwrap()).unwrap();
        fs::create_dir(tx.config.join("profiles")).unwrap();
        fs::write(tx.config.join("minecraft-session.json"), b"original").unwrap();
        for name in CONFIG_FILES {
            fs::write(tx.config.join(name), b"original").unwrap();
        }
        let snapshot = tx.backup.join("config");
        copy_config(&tx.config, &snapshot).unwrap();
        assert!(!snapshot.join("profiles").exists());
        assert!(!snapshot.join("minecraft-session.json").exists());
        fs::write(tx.config.join("profiles/world"), b"latest").unwrap();
        fs::write(tx.config.join("minecraft-session.json"), b"rotated").unwrap();
        fs::write(tx.config.join("staged-update.json"), b"rejected").unwrap();
        for name in CONFIG_FILES {
            fs::write(tx.config.join(name), b"changed").unwrap();
        }
        cancel(&path).unwrap();
        for name in CONFIG_FILES {
            assert_eq!(fs::read(tx.config.join(name)).unwrap(), b"original");
        }
        assert_eq!(
            fs::read(tx.config.join("profiles/world")).unwrap(),
            b"latest"
        );
        assert_eq!(
            fs::read(tx.config.join("minecraft-session.json")).unwrap(),
            b"rotated"
        );
        assert!(!tx.config.join("staged-update.json").exists());
    }

    #[test]
    fn failed_apply_restores_config_and_disarms_guardian() {
        let (_d, tx) = fixture();
        let p = tx.backup.join("transaction.json");
        fs::write(&p, serde_json::to_vec(&tx).unwrap()).unwrap();
        cancel(&p).unwrap();
        assert!(tx.backup.join("cancelled").exists());
        assert_eq!(
            fs::read(tx.config.join("settings.json")).unwrap(),
            b"old settings"
        );
    }
}
