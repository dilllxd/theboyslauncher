use crate::display_path;
use anyhow::{anyhow, ensure, Result};
use directories::ProjectDirs;
use shared::LauncherDirectories;
use std::path::{Path, PathBuf};
use std::{env, fs};

pub fn prepare_launcher_directories() -> Result<LauncherDirectories> {
    let data_dir = launcher_data_dir()?;
    let config_dir = launcher_config_dir()?;
    let cache_dir = launcher_cache_dir()?;
    let log_dir = launcher_log_dir(&data_dir)?;

    for dir in [&data_dir, &config_dir, &cache_dir, &log_dir] {
        fs::create_dir_all(dir)?;
    }

    Ok(LauncherDirectories {
        data_dir: display_path(&data_dir),
        config_dir: display_path(&config_dir),
        cache_dir: display_path(&cache_dir),
        log_dir: display_path(&log_dir),
    })
}

fn launcher_project_dirs() -> Result<ProjectDirs> {
    ProjectDirs::from("com", "theboys", "TheBoysLauncher")
        .ok_or_else(|| anyhow!("could not resolve launcher directories"))
}

fn launcher_root_dir() -> Result<Option<PathBuf>> {
    env_path("THEBOYS_LAUNCHER_ROOT_DIR")
}

pub(super) fn launcher_data_dir() -> Result<PathBuf> {
    if let Some(path) = env_path("THEBOYS_LAUNCHER_DATA_DIR")? {
        return Ok(path);
    }
    if let Some(root) = launcher_root_dir()? {
        return Ok(root.join("data"));
    }
    let project_dirs = ProjectDirs::from("com", "theboys", "TheBoysLauncher")
        .ok_or_else(|| anyhow!("could not resolve launcher data directory"))?;
    Ok(project_dirs.data_dir().to_path_buf())
}

pub(super) fn launcher_config_dir() -> Result<PathBuf> {
    if let Some(path) = env_path("THEBOYS_LAUNCHER_CONFIG_DIR")? {
        return Ok(path);
    }
    if let Some(root) = launcher_root_dir()? {
        return Ok(root.join("config"));
    }
    Ok(launcher_project_dirs()?.config_dir().to_path_buf())
}

fn launcher_cache_dir() -> Result<PathBuf> {
    if let Some(path) = env_path("THEBOYS_LAUNCHER_CACHE_DIR")? {
        return Ok(path);
    }
    if let Some(root) = launcher_root_dir()? {
        return Ok(root.join("cache"));
    }
    Ok(launcher_project_dirs()?.cache_dir().to_path_buf())
}

fn launcher_log_dir(data_dir: &Path) -> Result<PathBuf> {
    if let Some(path) = env_path("THEBOYS_LAUNCHER_LOG_DIR")? {
        return Ok(path);
    }
    if let Some(root) = launcher_root_dir()? {
        return Ok(root.join("logs"));
    }
    Ok(data_dir.join("logs"))
}

fn env_path(name: &str) -> Result<Option<PathBuf>> {
    let Some(value) = env::var_os(name) else {
        return Ok(None);
    };
    ensure!(
        !value.is_empty(),
        "{name} must not be empty when it is configured"
    );
    Ok(Some(PathBuf::from(value)))
}
