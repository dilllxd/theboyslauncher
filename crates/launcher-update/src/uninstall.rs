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
    data: PathBuf,
    install: PathBuf,
    updater: PathBuf,
    pid: u32,
}
fn check_install(install: &Path, config: &Path, data: &Path) -> Result<()> {
    let root = install.canonicalize()?;
    for path in [config, data] {
        ensure!(
            !path.canonicalize()?.starts_with(&root),
            "User data must be outside the installation"
        );
    }
    #[cfg(target_os = "linux")]
    ensure!(root.is_file(), "Expected an AppImage file");
    #[cfg(target_os = "macos")]
    ensure!(
        root.extension().is_some_and(|x| x == "app") && root.join("Contents/Info.plist").is_file(),
        "Expected an application bundle"
    );
    Ok(())
}

pub fn uninstall(config: &Path, data: &Path) -> Result<()> {
    use velopack::locator::{auto_locate_app_manifest, LocationContext};
    let loc = auto_locate_app_manifest(LocationContext::FromCurrentExe)?;
    #[cfg(target_os = "linux")]
    let install = loc.get_appimage_path();
    #[cfg(not(target_os = "linux"))]
    let install = loc.get_root_dir();
    check_install(&install, config, data)?;
    let parent = config.parent().context("Config parent")?;
    #[cfg(windows)]
    let dir = parent.join("launcher-uninstall");
    #[cfg(not(windows))]
    let dir = parent.join(format!("launcher-uninstall-{}", uuid::Uuid::new_v4()));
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
        data: data.into(),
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
    check_install(&plan.install, &plan.config, &plan.data)?;
    #[cfg(windows)]
    {
        let status = crate::windowless(&mut Command::new(&plan.updater))
            .arg("uninstall")
            .status()?;
        ensure!(status.success(), "Windows uninstaller failed");
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        fs::remove_dir_all(&plan.install)?;
        #[cfg(not(target_os = "macos"))]
        fs::remove_file(&plan.install)?;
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
    fs::remove_file(path)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        let _ = fs::remove_file(dir.join("uninstall"));
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_install_containing_game_data() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("Launcher.app");
        let data = install.join("profiles");
        fs::create_dir_all(&data).unwrap();
        assert!(check_install(&install, root.path(), &data).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn uninstall_keeps_shared_settings_and_worlds() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("user");
        let helper = root.path().join("helper");
        fs::create_dir_all(shared.join("profiles")).unwrap();
        fs::create_dir(&helper).unwrap();
        let world = shared.join("profiles/world");
        fs::write(&world, b"save").unwrap();
        let app = root.path().join("Launcher.AppImage");
        fs::write(&app, b"fixture").unwrap();
        let path = helper.join("plan.json");
        let plan = Plan {
            config: shared.clone(),
            data: shared,
            install: app.clone(),
            updater: PathBuf::new(),
            pid: 0,
        };
        fs::write(&path, serde_json::to_vec(&plan).unwrap()).unwrap();
        run(&path).unwrap();
        assert!(!app.exists());
        assert_eq!(fs::read(world).unwrap(), b"save");
    }
}
