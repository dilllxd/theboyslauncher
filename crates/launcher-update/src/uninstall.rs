//! The user confirms in GPUI. Helpers never present UI in Velopack fast hooks.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
#[derive(Serialize, Deserialize)]
struct Plan {
    config: PathBuf,
    remove_settings: bool,
    install: PathBuf,
    updater: PathBuf,
    pid: u32,
}
pub fn uninstall(config: &Path, remove_settings: bool) -> Result<()> {
    use velopack::locator::{auto_locate_app_manifest, LocationContext};
    let loc = auto_locate_app_manifest(LocationContext::FromCurrentExe)?;
    #[cfg(target_os = "linux")]
    let install = loc.get_appimage_path();
    #[cfg(not(target_os = "linux"))]
    let install = loc.get_root_dir();
    ensure!(
        !config.starts_with(&install),
        "User data must be outside the installation"
    );
    let dir = config
        .parent()
        .context("Config parent")?
        .join("launcher-uninstall");
    fs::create_dir_all(&dir)?;
    super::recovery::private_dir(&dir)?;
    let helper = dir.join(if cfg!(windows) {
        "uninstall.exe"
    } else {
        "uninstall"
    });
    fs::copy(std::env::current_exe()?, &helper)?;
    let plan = Plan {
        config: config.into(),
        remove_settings,
        install,
        updater: loc.get_update_path(),
        pid: std::process::id(),
    };
    let path = dir.join("plan.json");
    fs::write(&path, serde_json::to_vec(&plan)?)?;
    let mut command = Command::new(helper);
    command
        .arg("--launcher-uninstall")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.spawn()?;
    Ok(())
}
pub(crate) fn run(path: &Path) -> Result<()> {
    let plan: Plan = serde_json::from_slice(&fs::read(path)?)?;
    while super::recovery::alive(plan.pid) {
        std::thread::sleep(Duration::from_millis(250));
    }
    #[cfg(windows)]
    {
        let status = crate::windowless(&mut Command::new(&plan.updater))
            .arg("uninstall")
            .status()?;
        ensure!(status.success(), "Windows uninstaller failed");
    }
    #[cfg(not(windows))]
    {
        if plan.install.is_dir() {
            fs::remove_dir_all(&plan.install)?
        } else {
            fs::remove_file(&plan.install)?
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(home) = std::env::var_os("HOME") {
                let entry =
                    PathBuf::from(home).join(".local/share/applications/theboyslauncher.desktop");
                // Only remove the entry our install script created for this exact AppImage.
                if fs::read_to_string(&entry)
                    .is_ok_and(|s| s.contains(&format!("Exec=\"{}\"", plan.install.display())))
                {
                    let _ = fs::remove_file(entry);
                }
            }
        }
    }
    if plan.remove_settings && plan.config.exists() {
        fs::remove_dir_all(&plan.config)?;
        if let Some(parent) = plan.config.parent() {
            // Recovery snapshots contain old settings too. Packs are never backed up here.
            let backup = parent.join("launcher-recovery");
            if backup.exists() {
                fs::remove_dir_all(backup)?;
            }
        }
    }
    // Unix can unlink the running helper; Windows leaves just this credential-free helper.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}
