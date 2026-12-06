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
#[cfg(test)]
pub async fn toggle(root: &Path, name: &str) -> Result<bool> {
    toggle_with_progress(root, name, |_, _| Ok(())).await
}
pub async fn toggle_with_progress(
    root: &Path,
    name: &str,
    note: impl FnMut(String, Option<u8>) -> Result<()>,
) -> Result<bool> {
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
            crate::packwiz::apply_optional_download_with_progress(root, &item, note).await?;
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
    async fn optional_download_reports_progress_cancels_cleans_and_retries() {
        use sha2::{Digest, Sha256};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let root = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let bytes = b"fixture optional mod";
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).await.unwrap();
                    request.push(byte[0]);
                }
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(bytes).await.unwrap();
            }
        });
        let destination = root.path().join("mods/extra.jar");
        let item = DownloadItem {
            id: "extra".into(),
            kind: DownloadKind::PackFile,
            url: format!("http://{address}/extra.jar"),
            destination: destination.to_string_lossy().into_owned(),
            size: Some(bytes.len() as u64),
            sha256: Some(format!("{:x}", Sha256::digest(bytes))),
            sha1: None,
            sha512: None,
            md5: None,
            murmur2: None,
        };
        save(
            root.path(),
            &[Mod {
                name: "Extra".into(),
                relative: "mods/extra.jar".into(),
                optional: true,
                default: false,
                enabled: false,
                download: item,
            }],
        )
        .unwrap();
        std::fs::write(root.path().join("options.txt"), b"personal settings").unwrap();
        let mut events = Vec::new();
        let cancelled = toggle_with_progress(root.path(), "extra.jar", |_, percent| {
            events.push(percent);
            anyhow::ensure!(!percent.is_some_and(|p| p >= 85), "fixture cancellation");
            Ok(())
        })
        .await;
        assert!(cancelled.is_err());
        assert!(!destination.exists());
        assert!(!load(root.path()).unwrap()[0].enabled);
        assert!(events.iter().any(Option::is_some));
        assert!(!std::fs::read_dir(root.path()).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".optional-")));
        events.clear();
        assert!(
            toggle_with_progress(root.path(), "extra.jar", |_, percent| {
                events.push(percent);
                Ok(())
            })
            .await
            .unwrap()
        );
        assert_eq!(std::fs::read(&destination).unwrap(), bytes);
        assert!(load(root.path()).unwrap()[0].enabled);
        assert!(events.contains(&Some(100)));
        assert_eq!(
            std::fs::read(root.path().join("options.txt")).unwrap(),
            b"personal settings"
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    }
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
