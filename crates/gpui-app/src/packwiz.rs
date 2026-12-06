//! Native packwiz orchestration atop launcher-core's TOML/provider/hash implementation.
//! A ledger owns exact bytes, not whole folders. Modified and untracked files survive.
use crate::{library::child, store::Pack};
use anyhow::{ensure, Context, Result};
use launcher_core as core;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared::*;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ledger {
    pub source: String,
    pub version: String,
    pub files: BTreeMap<String, String>,
}
pub struct Resolved {
    pub profile: ProfileSummary,
    pub loader_version: Option<String>,
    pub files: DownloadPlan,
    pub policy: crate::ram::Policy,
    pub mods: Vec<crate::mod_options::Mod>,
}
pub async fn resolve(pack: &Pack, dirs: &LauncherDirectories) -> Result<Resolved> {
    ensure!(crate::store::safe_id(&pack.entry.id), "Unsafe pack id");
    let info = core::fetch_packwiz_pack_info(&pack.entry.pack_url).await?;
    let mut profile = core::fetch_pack_install_profile_from_catalog_entry(&pack.entry).await?;
    // The source metadata, not a guessed latest version, selects the loader.
    profile.loader = info.loader.clone();
    profile.game_version = info.minecraft_version.clone();
    let plan = core::fetch_install_auxiliary_download_plan_for_catalog_entry_profile(
        &pack.entry,
        &profile,
        dirs,
    )
    .await?;
    let mut files = core::direct_pack_file_download_plan(&plan)?.unwrap_or(DownloadPlan {
        version_id: pack.entry.id.clone(),
        items: vec![],
    });
    let mut destinations = HashSet::new();
    let root = PathBuf::from(&dirs.data_dir)
        .join("profiles")
        .join(&pack.entry.id);
    let mods =
        crate::mod_options::from_resolved(&root, core::fetch_packwiz_client_mods(&plan).await?)?;
    files.items.extend(
        mods.iter()
            .filter(|m| !m.optional || m.enabled)
            .map(|m| m.download.clone()),
    );
    for item in &files.items {
        let relative = Path::new(&item.destination)
            .strip_prefix(&root)
            .context("Pack file escapes profile")?;
        child(&root, relative)?;
        ensure!(
            destinations.insert(relative.to_path_buf()),
            "Duplicate pack destination"
        );
    }
    let policy = crate::ram::Policy {
        min_mb: pack.entry.min_ram,
        recommended_mb: pack.entry.recommended_ram,
        manual_mb: None,
    };
    Ok(Resolved {
        profile,
        loader_version: info.loader_version,
        files,
        policy,
        mods,
    })
}
pub fn digest(path: &Path) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(std::fs::read(path)?)))
}
fn ledger_path(root: &Path) -> Result<PathBuf> {
    child(root, Path::new(".packwiz-ledger.json"))
}
pub fn load(root: &Path) -> Result<Ledger> {
    let path = ledger_path(root)?;
    if !path.exists() {
        return Ok(Ledger::default());
    }
    serde_json::from_slice(&std::fs::read(path)?)
        .context("Pack ownership record is damaged; not safe to update")
}
#[derive(Default, Debug)]
pub struct Delta {
    pub download: Vec<DownloadItem>,
    pub remove: Vec<PathBuf>,
    pub kept: Vec<String>,
    pub owned: BTreeMap<String, String>,
}
pub fn plan(root: &Path, files: &DownloadPlan, previous: &Ledger) -> Result<Delta> {
    let mut d = Delta::default();
    let mut seen = HashSet::new();
    for item in &files.items {
        let path = Path::new(&item.destination);
        let relative = path
            .strip_prefix(root)
            .context("File is outside pack folder")?;
        let target = child(root, relative)?;
        let name = relative.to_str().context("Non UTF-8 pack file")?.to_owned();
        ensure!(
            !name.starts_with(".packwiz-") && name != ".desktop.json" && name != ".memory.json",
            "Reserved launcher filename"
        );
        ensure!(seen.insert(name.clone()), "Duplicate pack file");
        let disabled = if name.ends_with(".jar") {
            Some(child(root, &PathBuf::from(format!("{name}.disabled")))?)
        } else {
            None
        };
        if disabled.as_ref().is_some_and(|p| p.exists()) {
            d.kept.push(format!("{name} (disabled by you)"));
            continue;
        }
        if target.exists() {
            let hash = digest(&target)?;
            // Previously unmanaged files are never silently taken over.
            if !previous.files.contains_key(&name)
                || previous.files.get(&name) != Some(&hash)
                || item.kind == DownloadKind::PreservedPackFile
            {
                d.kept.push(name.clone());
                // Keep the old ownership fingerprint, never own the user's new bytes.
                if let Some(h) = previous.files.get(&name) {
                    d.owned.insert(name, h.clone());
                }
                continue;
            }
            if core::download_item_matches(&target, item)? && has_hash(item) {
                d.owned.insert(name, hash);
                continue;
            }
        }
        d.download.push(item.clone());
    }
    for (name, hash) in &previous.files {
        if !seen.contains(name) {
            let path = child(root, Path::new(name))?;
            if path.is_file() && digest(&path)? == *hash {
                d.remove.push(path);
            } else if path.exists() {
                d.kept.push(name.clone());
            }
        }
    }
    Ok(d)
}
fn has_hash(i: &DownloadItem) -> bool {
    i.sha1.is_some()
        || i.sha256.is_some()
        || i.sha512.is_some()
        || i.md5.is_some()
        || i.murmur2.is_some()
}
pub async fn apply(
    root: &Path,
    files: &DownloadPlan,
    source: &str,
    version: &str,
    mut note: impl FnMut(String, Option<u8>) -> Result<()>,
) -> Result<usize> {
    let old = load(root)?;
    ensure!(
        old.source.is_empty() || old.source == source,
        "Pack source changed. Install it as a new pack instead."
    );
    let mut delta = plan(root, files, &old)?;
    let stage = child(
        root,
        Path::new(&format!(".packwiz-stage-{}", uuid::Uuid::new_v4())),
    )?;
    std::fs::create_dir(&stage)?;
    let cleanup = Stage(stage.clone());
    let mut download = DownloadPlan {
        version_id: files.version_id.clone(),
        items: vec![],
    };
    for item in &delta.download {
        let mut staged = item.clone();
        let relative = Path::new(&item.destination).strip_prefix(root)?;
        staged.destination = child(&stage, relative)?.to_string_lossy().into_owned();
        download.items.push(staged);
    }
    core::execute_download_plan_with_event_callback(&download, |e| {
        note(e.message, e.progress_percent)
    })
    .await?;
    // All network and hash validation succeeds before the first installed file changes.
    let backup = stage.join(".rollback");
    std::fs::create_dir(&backup)?;
    let mut changes: Vec<(PathBuf, Option<PathBuf>)> = vec![];
    let result = (|| -> Result<()> {
        for (index, item) in delta.download.iter().enumerate() {
            let target = PathBuf::from(&item.destination);
            let relative = target.strip_prefix(root)?;
            child(root, relative)?;
            let prior = if target.exists() {
                // Refuse a file edited while downloading.
                ensure!(
                    old.files.get(relative.to_str().context("Invalid path")?)
                        == Some(&digest(&target)?),
                    "A pack file changed while downloading; retry"
                );
                let b = backup.join(index.to_string());
                std::fs::rename(&target, &b)?;
                Some(b)
            } else {
                None
            };
            changes.push((target.clone(), prior));
            std::fs::create_dir_all(target.parent().context("Missing parent")?)?;
            std::fs::rename(child(&stage, relative)?, &target)?;
            delta.owned.insert(
                relative.to_str().context("Invalid path")?.into(),
                digest(&target)?,
            );
        }
        for (index, target) in delta.remove.iter().enumerate() {
            let relative = target.strip_prefix(root)?;
            child(root, relative)?;
            ensure!(
                old.files.get(relative.to_str().context("Invalid path")?) == Some(&digest(target)?),
                "A removed pack file changed while downloading; retry"
            );
            let b = backup.join(format!("removed-{index}"));
            std::fs::rename(target, &b)?;
            changes.push((target.clone(), Some(b)));
        }
        crate::store::atomic_json(
            &ledger_path(root)?,
            &Ledger {
                source: source.into(),
                version: version.into(),
                files: delta.owned,
            },
        )?;
        Ok(())
    })();
    if let Err(e) = result {
        for (target, backup) in changes.into_iter().rev() {
            let _ = std::fs::remove_file(&target);
            if let Some(backup) = backup {
                let _ = std::fs::rename(backup, target);
            }
        }
        return Err(e);
    }
    let kept = delta.kept.len();
    drop(cleanup);
    Ok(kept)
}
pub async fn apply_optional_download_with_progress(
    root: &Path,
    item: &DownloadItem,
    mut note: impl FnMut(String, Option<u8>) -> Result<()>,
) -> Result<()> {
    let destination = Path::new(&item.destination);
    let relative = destination.strip_prefix(root)?;
    child(root, relative)?;
    ensure!(!destination.exists(), "Mod already exists");
    let stage = child(
        root,
        Path::new(&format!(".optional-{}", uuid::Uuid::new_v4())),
    )?;
    std::fs::create_dir(&stage)?;
    let _cleanup = Stage(stage.clone());
    let mut copy = item.clone();
    copy.destination = stage.join("mod.jar").to_string_lossy().into_owned();
    core::execute_download_plan_with_event_callback(
        &DownloadPlan {
            version_id: "optional".into(),
            items: vec![copy.clone()],
        },
        |event| note(event.message, event.progress_percent),
    )
    .await?;
    ensure!(!destination.exists(), "Mod changed while downloading");
    std::fs::create_dir_all(destination.parent().context("Missing mod folder")?)?;
    std::fs::rename(&copy.destination, destination)?;
    let result = (|| -> Result<()> {
        let mut ledger = load(root)?;
        ledger.files.insert(
            relative.to_str().context("Invalid path")?.into(),
            digest(destination)?,
        );
        crate::store::atomic_json(&ledger_path(root)?, &ledger)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(destination);
    }
    result
}
struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(root: &Path, name: &str, bytes: &[u8]) -> DownloadItem {
        DownloadItem {
            id: name.into(),
            kind: DownloadKind::PackFile,
            url: format!("https://example.com/{name}"),
            sha256: Some(format!("{:x}", Sha256::digest(bytes))),
            sha1: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(bytes.len() as u64),
            destination: root.join(name).to_string_lossy().into_owned(),
        }
    }
    #[test]
    fn incremental_only_changed_removes_deleted_and_preserves_user_files() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        for (n, b) in [
            ("same", b"same".as_slice()),
            ("changed", b"old"),
            ("deleted", b"old"),
            ("custom", b"mine"),
            ("user", b"user edit"),
        ] {
            std::fs::write(r.join(n), b).unwrap();
        }
        let mut old = Ledger::default();
        for n in ["same", "changed", "deleted"] {
            old.files.insert(n.into(), digest(&r.join(n)).unwrap());
        }
        old.files
            .insert("user".into(), format!("{:x}", Sha256::digest(b"original")));
        let files = DownloadPlan {
            version_id: "2".into(),
            items: vec![
                item(r, "same", b"same"),
                item(r, "changed", b"new"),
                item(r, "user", b"new"),
                item(r, "custom", b"new"),
                item(r, "added", b"new"),
            ],
        };
        let d = plan(r, &files, &old).unwrap();
        assert_eq!(
            d.download.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["changed", "added"]
        );
        assert_eq!(d.remove, vec![r.join("deleted")]);
        assert_eq!(d.kept.len(), 2);
        assert_eq!(std::fs::read(r.join("custom")).unwrap(), b"mine");
    }
    #[test]
    fn disabled_mods_and_paths_are_preserved() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        std::fs::write(r.join("test.jar.disabled"), b"mod").unwrap();
        let files = DownloadPlan {
            version_id: "1".into(),
            items: vec![item(r, "test.jar", b"mod")],
        };
        assert!(plan(r, &files, &Ledger::default())
            .unwrap()
            .download
            .is_empty());
        let files = DownloadPlan {
            version_id: "1".into(),
            items: vec![item(r, "../outside", b"bad")],
        };
        assert!(plan(r, &files, &Ledger::default()).is_err());
    }
    #[tokio::test]
    #[ignore = "Live metadata and provider requests, run explicitly with --ignored"]
    async fn live_winterpack_native_metadata() -> Result<()> {
        let root = tempfile::tempdir()?;
        let r = root.path().to_string_lossy().into_owned();
        let dirs = LauncherDirectories {
            data_dir: format!("{r}/data"),
            cache_dir: format!("{r}/cache"),
            config_dir: format!("{r}/config"),
            log_dir: format!("{r}/logs"),
        };
        let mut pack = crate::store::parse(crate::store::BUNDLED.as_bytes())?.remove(0);
        pack.entry.pack_url = "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".into();
        let resolved = resolve(&pack, &dirs).await?;
        assert!(!resolved.files.items.is_empty());
        assert_eq!(resolved.profile.loader, ModLoader::Forge);
        assert!(resolved.loader_version.is_some());
        println!(
            "Native live resolve: {} Minecraft {}, {:?} {}, {} files",
            pack.name(),
            resolved.profile.game_version,
            resolved.profile.loader,
            resolved.loader_version.unwrap(),
            resolved.files.items.len()
        );
        Ok(())
    }
}
