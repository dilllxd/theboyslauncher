//! Human-readable packwiz mod inventory and persisted optional choices.
use crate::library::child;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use shared::*;
use std::path::{Path, PathBuf};
#[derive(Clone, Serialize, Deserialize)]
pub struct Mod {
    pub name: String,
    pub relative: String,
    pub optional: bool,
    pub default: bool,
    pub enabled: bool,
    pub download: DownloadItem,
}
pub fn load(root: &Path) -> Result<Vec<Mod>> {
    let path = child(root, Path::new(".pack-mods.json"))?;
    match std::fs::read(path) {
        Ok(b) => {
            ensure!(b.len() < 4 * 1024 * 1024, "Mod inventory too large");
            Ok(serde_json::from_slice(&b)?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}
pub fn save(root: &Path, mods: &[Mod]) -> Result<()> {
    crate::store::atomic_json(&child(root, Path::new(".pack-mods.json"))?, &mods)
}
pub fn from_resolved(root: &Path, mods: Vec<launcher_core::PackwizClientMod>) -> Result<Vec<Mod>> {
    let old = load(root)?;
    mods.into_iter()
        .map(|m| {
            let path = Path::new(&m.download.destination)
                .strip_prefix(root)
                .context("Mod escapes profile")?;
            let relative = path.to_str().context("Invalid mod path")?.to_owned();
            child(root, path)?;
            let enabled = if m.optional {
                old.iter()
                    .find(|o| {
                        o.name == crate::mod_metadata::clean(&m.name)
                            || Path::new(&o.relative).file_stem() == path.file_stem()
                    })
                    .map(|o| o.enabled)
                    .unwrap_or_else(|| {
                        !PathBuf::from(format!("{}.disabled", m.download.destination)).exists()
                            && m.default
                    })
            } else {
                true
            };
            Ok(Mod {
                name: crate::mod_metadata::clean(&m.name),
                relative,
                optional: m.optional,
                default: m.default,
                enabled,
                download: m.download,
            })
        })
        .collect()
}
pub async fn toggle(root: &Path, name: &str) -> Result<bool> {
    let filename = name.trim_end_matches(".disabled");
    let mut mods = load(root)?;
    let Some(index) = mods.iter().position(|m| {
        Path::new(&m.relative).file_name().and_then(|s| s.to_str()) == Some(filename)
    }) else {
        return Ok(false);
    };
    let m = &mut mods[index];
    ensure!(m.optional, "This mod is required by the pack");
    let enabled = child(root, Path::new(&m.relative))?;
    let disabled = child(root, Path::new(&format!("{}.disabled", m.relative)))?;
    let mut moved = None;
    let mut downloaded = false;
    if m.enabled {
        ensure!(!disabled.exists(), "A disabled copy already exists");
        if enabled.exists() {
            std::fs::rename(&enabled, &disabled)?;
            moved = Some((enabled.clone(), disabled.clone()));
        }
        m.enabled = false;
    } else {
        ensure!(!enabled.exists(), "An enabled copy already exists");
        if disabled.exists() {
            std::fs::rename(&disabled, &enabled)?;
            moved = Some((disabled.clone(), enabled.clone()));
        } else {
            let mut item = m.download.clone();
            item.destination = enabled.to_string_lossy().into_owned();
            ensure!(
                item.sha1.is_some()
                    || item.sha256.is_some()
                    || item.sha512.is_some()
                    || item.md5.is_some()
                    || item.murmur2.is_some(),
                "Optional mod is missing a verification hash"
            );
            crate::packwiz::apply_optional_download(root, &item).await?;
            downloaded = true;
        }
        m.enabled = true;
    }
    if let Err(error) = save(root, &mods) {
        if downloaded {
            let _ = std::fs::remove_file(&enabled);
        }
        if let Some((from, to)) = moved {
            let _ = std::fs::rename(to, from);
        }
        return Err(error);
    }
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn choices_survive_jar_renames_and_required_mods_are_locked() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("mods")).unwrap();
        let mut item = DownloadItem {
            id: "jade".into(),
            kind: DownloadKind::PackFile,
            url: "https://example.com/jade.jar".into(),
            destination: root.path().join("mods/jade.jar").to_string_lossy().into(),
            sha1: Some("a".repeat(40)),
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: None,
        };
        let m = Mod {
            name: "Jade".into(),
            relative: "mods/jade.jar".into(),
            optional: true,
            default: true,
            enabled: true,
            download: item.clone(),
        };
        save(root.path(), &[m]).unwrap();
        std::fs::write(&item.destination, b"fake jar").unwrap();
        assert!(toggle(root.path(), "jade.jar").await.unwrap());
        assert!(!load(root.path()).unwrap()[0].enabled);
        assert!(toggle(root.path(), "jade.jar.disabled").await.unwrap());
        assert!(load(root.path()).unwrap()[0].enabled);
        item.destination = root
            .path()
            .join("mods/required.jar")
            .to_string_lossy()
            .into();
        let m = Mod {
            name: "Required".into(),
            relative: "mods/required.jar".into(),
            optional: false,
            default: true,
            enabled: true,
            download: item,
        };
        save(root.path(), &[m]).unwrap();
        assert!(toggle(root.path(), "required.jar").await.is_err());
    }
}
