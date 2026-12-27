use super::{launcher_config_dir, write_private_file_atomic, MAX_MEMORY_MB, MIN_MEMORY_MB};
use anyhow::{ensure, Context, Result};
use shared::LauncherSettings;
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub fn load_settings() -> Result<LauncherSettings> {
    load_settings_from_path(&settings_path()?)
}

pub fn save_settings(settings: &LauncherSettings) -> Result<LauncherSettings> {
    let path = settings_path()?;
    let _lock = crate::storage::lock_for_write(&path)?;
    save_settings_to_path(&path, settings)
}

fn settings_path() -> Result<PathBuf> {
    let config_dir = launcher_config_dir()?;
    fs::create_dir_all(&config_dir)?;
    Ok(config_dir.join("settings.json"))
}

enum SettingsFile {
    Ready(LauncherSettings),
    Missing,
    Damaged(Vec<u8>),
}

fn read_settings(path: &Path) -> Result<SettingsFile> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound && !path.is_symlink() => {
            return Ok(SettingsFile::Missing);
        }
        Err(e) => return Err(e).context("Couldn't read launcher settings."),
    };
    match serde_json::from_slice::<LauncherSettings>(&bytes) {
        Ok(settings) => {
            validate_settings(&settings)?;
            Ok(SettingsFile::Ready(settings))
        }
        // Leave incompatible settings and links to external files alone.
        Err(e) if (e.is_syntax() || e.is_eof()) && !path.is_symlink() => {
            Ok(SettingsFile::Damaged(bytes))
        }
        Err(e) => Err(e).context("These settings don't match this version of the launcher."),
    }
}

fn load_settings_from_path(path: &Path) -> Result<LauncherSettings> {
    if let SettingsFile::Ready(settings) = read_settings(path)? {
        return Ok(settings);
    }
    // A concurrent save may have repaired or initialized the file while we waited.
    let _lock = crate::storage::lock_for_write(path)?;
    match read_settings(path)? {
        SettingsFile::Ready(settings) => return Ok(settings),
        SettingsFile::Missing => (),
        SettingsFile::Damaged(bytes) => {
            let backup =
                path.with_file_name(format!("settings-damaged-{}.json", uuid::Uuid::new_v4()));
            write_private_file_atomic(&backup, &bytes).context(
                "Couldn't save a copy of the damaged settings. Check your free disk space.",
            )?;
        }
    }
    save_settings_to_path(path, &default_settings())
}

fn save_settings_to_path(path: &Path, settings: &LauncherSettings) -> Result<LauncherSettings> {
    validate_settings(settings)?;
    write_private_file_atomic(path, &serde_json::to_vec_pretty(settings)?)?;
    Ok(settings.clone())
}

pub(super) fn validate_settings(settings: &LauncherSettings) -> Result<()> {
    ensure!(
        settings.min_memory_mb >= MIN_MEMORY_MB,
        "minimum memory must be at least 512 MB"
    );
    ensure!(
        settings.max_memory_mb >= settings.min_memory_mb,
        "maximum memory must be greater than or equal to minimum memory"
    );
    ensure!(
        settings.max_memory_mb <= MAX_MEMORY_MB,
        "maximum memory must be 32768 MB or lower"
    );
    ensure!(
        !settings.offline_username.trim().is_empty(),
        "offline username is required"
    );
    if let Some(path) = settings.java_runtime_override_path.as_deref() {
        ensure!(
            !path.trim().is_empty(),
            "global Java runtime override path must not be empty"
        );
    }
    Ok(())
}

pub(super) fn default_settings() -> LauncherSettings {
    LauncherSettings {
        max_memory_mb: 6144,
        min_memory_mb: 2048,
        offline_username: "Player".to_owned(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_to_json() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let path = root.path().join("settings.json");
        let settings = LauncherSettings {
            max_memory_mb: 8192,
            min_memory_mb: 1024,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: true,
            java_runtime_override_path: None,
        };

        save_settings_to_path(&path, &settings).expect("settings should save");
        let loaded = load_settings_from_path(&path).expect("settings should load");

        assert_eq!(loaded, settings);
    }

    #[test]
    fn settings_validation_rejects_invalid_memory_ranges() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let path = root.path().join("settings.json");
        let settings = LauncherSettings {
            max_memory_mb: 1024,
            min_memory_mb: 2048,
            offline_username: "Builder".to_owned(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };

        assert!(save_settings_to_path(&path, &settings).is_err());
    }

    #[test]
    fn damaged_settings_are_preserved_before_resetting_only_once() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        let truncated = br#"{"maxMemoryMb": 4096,"#;
        fs::write(&path, truncated)?;
        assert_eq!(load_settings_from_path(&path)?, default_settings());
        assert_eq!(load_settings_from_path(&path)?, default_settings());
        let backups: Vec<_> = fs::read_dir(dir.path())?
            .map(|e| e.unwrap().path())
            .filter(|p| p != &path && p.extension().is_some_and(|e| e == "json"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0])?, truncated);
        Ok(())
    }

    #[test]
    fn incompatible_or_unreadable_settings_are_not_replaced() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        let future = br#"{"newFormat":true}"#;
        fs::write(&path, future)?;
        assert!(load_settings_from_path(&path).is_err());
        assert_eq!(fs::read(&path)?, future);
        assert!(load_settings_from_path(dir.path()).is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }
}
