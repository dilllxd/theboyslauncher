//! Native packwiz orchestration atop launcher-core's TOML/provider/hash implementation.
//! A ledger owns exact bytes, not whole folders. Modified and untracked files survive.
mod recovery;
use crate::{library::child, store::Pack};
use anyhow::{ensure, Context, Result};
use launcher_core as core;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared::*;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    transaction: Option<uuid::Uuid>,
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
    let (profile, plan, loader_version) = core::resolve_packwiz_install(&pack.entry, dirs).await?;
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
            destinations.insert(relative_key(relative)?),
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
        loader_version,
        files,
        policy,
        mods,
    })
}
// Filesystem components, not the spelling supplied by a download, define ownership.
// On Windows this accepts historical backslash ledgers as well as portable keys.
// On Unix a backslash remains part of the filename, never a separator.
fn relative_key(relative: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            anyhow::bail!("Unsafe relative path");
        };
        parts.push(part.to_str().context("Non UTF-8 pack file")?);
    }
    ensure!(!parts.is_empty(), "Unsafe relative path");
    let name = parts.join("/");
    ensure!(
        !name.starts_with(".packwiz-") && name != ".desktop.json" && name != ".memory.json",
        "Reserved launcher filename"
    );
    Ok(name)
}
fn normalized_ledger(root: &Path, ledger: &Ledger) -> Result<Ledger> {
    let mut normalized = Ledger {
        transaction: ledger.transaction,
        source: ledger.source.clone(),
        version: ledger.version.clone(),
        files: BTreeMap::new(),
    };
    for (name, hash) in &ledger.files {
        let relative = Path::new(name);
        let key = relative_key(relative)?;
        child(root, relative)?;
        ensure!(
            normalized.files.insert(key, hash.clone()).is_none(),
            "Ambiguous pack ownership record; not safe to update"
        );
    }
    Ok(normalized)
}
pub const CHANGED_WHILE_DOWNLOADING: &str = "Something changed while downloading, try again";
pub fn digest(path: &Path) -> Result<String> {
    Ok(fingerprint(path)?.0)
}

fn fingerprint(path: &Path) -> Result<(String, u64)> {
    let mut hasher = Sha256::new();
    let size = std::io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok((format!("{:x}", hasher.finalize()), size))
}
fn ledger_path(root: &Path) -> Result<PathBuf> {
    child(root, Path::new(".packwiz-ledger.json"))
}
pub fn load(root: &Path) -> Result<Ledger> {
    let path = ledger_path(root)?;
    if !path.exists() {
        return Ok(Ledger::default());
    }
    let ledger = serde_json::from_slice(&std::fs::read(path)?)
        .context("Pack ownership record is damaged; not safe to update")?;
    normalized_ledger(root, &ledger)
}
#[derive(Default, Debug)]
pub struct Delta {
    pub download: Vec<DownloadItem>,
    pub remove: Vec<PathBuf>,
    pub kept: Vec<String>,
    pub owned: BTreeMap<String, String>,
    expected: BTreeMap<String, Option<String>>,
}
// Defaults can seed a fresh pack. Once installed, the player owns the
// whole world, including region files that don't exist in it yet.
fn personal(name: &str) -> bool {
    let first = name
        .split('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches([' ', '.']);
    matches!(
        first.to_ascii_lowercase().as_str(),
        "saves"
            | "screenshots"
            | "options.txt"
            | "optionsof.txt"
            | "optionsshaders.txt"
            | "servers.dat"
            | "servers.dat_old"
            | "hotbar.nbt"
    )
}

pub fn plan(root: &Path, files: &DownloadPlan, previous: &Ledger) -> Result<Delta> {
    let previous = normalized_ledger(root, previous)?;
    let mut d = Delta::default();
    let mut seen = HashSet::new();
    for item in &files.items {
        let path = Path::new(&item.destination);
        let relative = path
            .strip_prefix(root)
            .context("File is outside pack folder")?;
        let target = child(root, relative)?;
        let name = relative_key(relative)?;
        ensure!(seen.insert(name.clone()), "Duplicate pack file");
        if personal(&name) {
            let top = name.split('/').next().context("Invalid pack file")?;
            if !previous.source.is_empty() || root.join(top).try_exists()? {
                if target.try_exists()? {
                    d.kept.push(name);
                }
                continue;
            }
        }
        let disabled = if name.ends_with(".jar") {
            Some(child(root, &PathBuf::from(format!("{name}.disabled")))?)
        } else {
            None
        };
        if disabled.as_ref().is_some_and(|p| p.exists()) {
            d.kept.push(format!("{name} (disabled by you)"));
            continue;
        }
        if target.try_exists()? {
            ensure!(target.is_file(), "A folder is in the way of a pack file");
            // Unmanaged files belong to the player. No need to read their contents.
            let Some(prior) = previous.files.get(&name) else {
                d.kept.push(name);
                continue;
            };
            if item.kind == DownloadKind::PreservedPackFile {
                d.kept.push(name.clone());
                d.owned.insert(name, prior.clone());
                continue;
            }
            let (hash, size) = fingerprint(&target)?;
            if prior != &hash {
                d.kept.push(name.clone());
                d.owned.insert(name, prior.clone());
                continue;
            }
            if matches_fingerprint(&target, item, &hash, size)? {
                d.owned.insert(name, hash);
                continue;
            }
            d.expected.insert(name, Some(hash));
        } else {
            d.expected.insert(name, None);
        }
        d.download.push(item.clone());
    }
    for (name, hash) in &previous.files {
        if !seen.contains(name) {
            let path = child(root, Path::new(name))?;
            if !personal(name) && path.is_file() && digest(&path)? == *hash {
                d.remove.push(path);
            } else if path.exists() {
                d.kept.push(name.clone());
            }
        }
    }
    Ok(d)
}
fn matches_fingerprint(path: &Path, item: &DownloadItem, hash: &str, size: u64) -> Result<bool> {
    // Reuse the ownership check for SHA-256 packs. Core still verifies every
    // advertised digest when a provider includes another checksum.
    if item.sha1.is_some() || item.sha512.is_some() || item.md5.is_some() || item.murmur2.is_some()
    {
        return core::download_item_matches(path, item);
    }
    Ok(item.sha256.as_deref() == Some(hash) && item.size.is_none_or(|expected| expected == size))
}

#[cfg(test)]
pub async fn apply(
    root: &Path,
    records: &Path,
    files: &DownloadPlan,
    source: &str,
    version: &str,
    note: impl FnMut(String, Option<u8>) -> Result<()>,
) -> Result<usize> {
    apply_with_metadata(root, records, files, source, version, note, || Ok(())).await
}

pub async fn apply_with_metadata(
    root: &Path,
    records: &Path,
    files: &DownloadPlan,
    source: &str,
    version: &str,
    mut note: impl FnMut(String, Option<u8>) -> Result<()>,
    save_metadata: impl FnOnce() -> Result<()>,
) -> Result<usize> {
    let (mut transaction, old) = recovery::Transaction::begin(root, records)?;
    let stage = transaction.stage.clone();
    let cleanup = Stage(Some(stage.clone()));
    ensure!(
        old.source.is_empty() || old.source == source,
        "Pack source changed. Install it as a new pack instead."
    );
    let mut delta = plan(root, files, &old)?;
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
    crate::service::space::downloads(&download.items)?;
    core::execute_install_downloads(&download, |e| note(e.message, e.progress_percent)).await?;
    // All network and hash validation succeeds before the first installed file changes.
    transaction.prepare(root, &old, &delta)?;
    let backup = stage.join(".rollback");
    std::fs::create_dir(&backup)?;
    let mut changes = Vec::new();
    let result = (|| -> Result<()> {
        for item in &delta.download {
            let target = PathBuf::from(&item.destination);
            let relative = target.strip_prefix(root)?;
            child(root, relative)?;
            let name = relative_key(relative)?;
            let staged = child(&stage, relative)?;
            let hash = transaction.staged_hash(&name)?;
            let current = if target.exists() {
                Some(digest(&target)?)
            } else {
                None
            };
            ensure!(
                delta.expected.get(&name) == Some(&current),
                CHANGED_WHILE_DOWNLOADING
            );
            let prior = if current.is_some() {
                Some(back_up(&target, &backup, relative)?)
            } else {
                std::fs::create_dir_all(target.parent().context("Missing parent")?)?;
                None
            };
            let result = std::fs::rename(staged, &target);
            changes.push(Change {
                target,
                prior,
                installed_hash: result.is_ok().then(|| hash.clone()),
            });
            result?;
            if !personal(&name) {
                delta.owned.insert(name, hash);
            }
        }
        for target in &delta.remove {
            let relative = target.strip_prefix(root)?;
            child(root, relative)?;
            ensure!(
                target.is_file()
                    && old.files.get(&relative_key(relative)?) == Some(&digest(target)?),
                CHANGED_WHILE_DOWNLOADING
            );
            changes.push(Change {
                target: target.clone(),
                prior: Some(back_up(target, &backup, relative)?),
                installed_hash: None,
            });
        }
        // Preserved defaults belong to the player once installed. Release older
        // ownership too, or a later index that omits the file can delete it.
        for item in &files.items {
            if item.kind == DownloadKind::PreservedPackFile {
                let relative = Path::new(&item.destination).strip_prefix(root)?;
                delta.owned.remove(&relative_key(relative)?);
            }
        }
        save_metadata()?;
        crate::store::atomic_json(
            &ledger_path(root)?,
            &Ledger {
                transaction: Some(transaction.id()),
                source: source.into(),
                version: version.into(),
                files: delta.owned,
            },
        )?;
        Ok(())
    })();
    if let Err(e) = result {
        if !cleanup.rollback(root, changes) {
            // Keep the originals under their pack-relative names for recovery.
            return Err(e.context(format!(
                "Couldn’t restore all pack files. Check {}/.rollback in the pack folder",
                stage.file_name().unwrap_or_default().to_string_lossy()
            )));
        }
        return Err(e);
    }
    let kept = delta.kept.len();
    drop(cleanup);
    Ok(kept)
}
fn back_up(target: &Path, backup: &Path, relative: &Path) -> Result<PathBuf> {
    let prior = child(backup, relative)?;
    std::fs::create_dir_all(prior.parent().context("Missing backup folder")?)?;
    std::fs::rename(target, &prior)?;
    Ok(prior)
}

struct Change {
    target: PathBuf,
    prior: Option<PathBuf>,
    installed_hash: Option<String>,
}

impl Change {
    fn restore(&self, root: &Path) -> Result<()> {
        child(root, self.target.strip_prefix(root)?)?;
        if self.target.try_exists()? {
            // A new or changed file belongs to the player, even on rollback.
            let hash = self
                .installed_hash
                .as_ref()
                .context(CHANGED_WHILE_DOWNLOADING)?;
            ensure!(
                self.target.is_file() && digest(&self.target)? == *hash,
                CHANGED_WHILE_DOWNLOADING
            );
            if self.prior.is_none() {
                std::fs::remove_file(&self.target)?;
            }
        }
        if let Some(prior) = &self.prior {
            std::fs::rename(prior, &self.target)?;
        }
        Ok(())
    }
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
    let _cleanup = Stage(Some(stage.clone()));
    let mut copy = item.clone();
    copy.destination = stage.join("mod.jar").to_string_lossy().into_owned();
    core::execute_install_downloads(
        &DownloadPlan {
            version_id: "optional".into(),
            items: vec![copy.clone()],
        },
        |event| note(event.message, event.progress_percent),
    )
    .await?;
    let hash = digest(Path::new(&copy.destination))?;
    child(root, relative)?;
    ensure!(!destination.exists(), CHANGED_WHILE_DOWNLOADING);
    std::fs::create_dir_all(destination.parent().context("Missing mod folder")?)?;
    std::fs::rename(&copy.destination, destination)?;
    let change = Change {
        target: destination.to_owned(),
        prior: None,
        installed_hash: Some(hash.clone()),
    };
    let result = (|| -> Result<()> {
        let mut ledger = load(root)?;
        ledger.files.insert(relative_key(relative)?, hash);
        crate::store::atomic_json(&ledger_path(root)?, &ledger)
    })();
    if result.is_err() {
        change.restore(root)?;
    }
    result
}
struct Stage(Option<PathBuf>);
impl Stage {
    fn rollback(mut self, root: &Path, changes: Vec<Change>) -> bool {
        for change in changes.iter().rev() {
            if change.restore(root).is_err() {
                // Continue recovering unrelated files, but retain the remaining backups.
                self.0 = None;
            }
        }
        self.0.is_some()
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_dir_all(path);
        }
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
    fn ledger_match_still_requires_all_manifest_checks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mod.jar");
        std::fs::write(&path, b"mod")?;
        let mut file = item(dir.path(), "mod.jar", b"mod");
        let (hash, size) = fingerprint(&path)?;
        file.size = Some(size + 1);
        assert!(!matches_fingerprint(&path, &file, &hash, size)?);
        file.size = Some(size);
        file.sha1 = Some("wrong".into());
        assert!(!matches_fingerprint(&path, &file, &hash, size)?);
        file.sha1 = None;
        file.sha256 = None;
        assert!(!matches_fingerprint(&path, &file, &hash, size)?);
        Ok(())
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
    // A real bounded HTTP response exercises staging, hash validation and commit.
    fn serve(
        bytes: &'static [u8],
        change: impl FnOnce() + Send + 'static,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/payload.jar", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let thread = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "HTTP fixture was not requested");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            // Windows can inherit the nonblocking listener mode.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                assert!(request.len() < 8192);
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            change();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(bytes).unwrap();
        });
        (url, thread)
    }
    fn owned(root: &Path, names: &[&str]) -> Ledger {
        let mut ledger = Ledger {
            source: "fixture".into(),
            version: "old".into(),
            ..Default::default()
        };
        for name in names {
            let target = root.join(name);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(&target, b"old").unwrap();
            ledger
                .files
                .insert(name.to_string(), digest(&target).unwrap());
        }
        crate::store::atomic_json(&ledger_path(root).unwrap(), &ledger).unwrap();
        ledger
    }
    #[tokio::test]
    async fn updates_leave_personal_files_alone_even_if_a_legacy_ledger_owns_them() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        let personal = [
            "saves/My world/level.dat",
            "saves/My world/region/r.0.0.mca",
            "screenshots/memory.png",
            "options.txt",
            "optionsof.txt",
            "servers.dat",
        ];
        owned(r, &personal);
        let files = DownloadPlan {
            version_id: "2".into(),
            items: vec![
                item(r, "saves/My world/level.dat", b"replacement"),
                item(r, "saves/My world/region/r.0.1.mca", b"injected"),
                item(r, "options.txt", b"replacement"),
            ],
        };
        let delta = plan(r, &files, &load(r).unwrap()).unwrap();
        assert!(delta.download.is_empty());
        assert!(delta.remove.is_empty());
        apply(r, r, &files, "fixture", "2", |_, _| Ok(()))
            .await
            .unwrap();
        for file in personal {
            assert_eq!(std::fs::read(r.join(file)).unwrap(), b"old");
        }
        assert!(load(r).unwrap().files.is_empty());
        assert!(!r.join("saves/My world/region/r.0.1.mca").exists());
    }

    #[tokio::test]
    async fn metadata_failure_rolls_back_files_before_committing_the_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        owned(r, &["mods/old.jar"]);
        let files = DownloadPlan {
            version_id: "new".into(),
            items: vec![],
        };
        let error = apply_with_metadata(
            r,
            r,
            &files,
            "fixture",
            "new",
            |_, _| Ok(()),
            || {
                assert!(!r.join("mods/old.jar").exists());
                anyhow::bail!("metadata failure")
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "metadata failure");
        assert_eq!(std::fs::read(r.join("mods/old.jar")).unwrap(), b"old");
        assert_eq!(load(r).unwrap().version, "old");
    }

    #[tokio::test]
    async fn preserved_defaults_survive_removal_from_a_later_index() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        owned(r, &["config/previously-managed.txt", "mods/obsolete.jar"]);
        let (url, server) = serve(b"default", || {});
        let mut fresh = item(r, "config/fresh.txt", b"default");
        fresh.url = url;
        fresh.kind = DownloadKind::PreservedPackFile;
        let mut existing = item(r, "config/previously-managed.txt", b"replacement");
        existing.kind = DownloadKind::PreservedPackFile;
        let mut files = DownloadPlan {
            version_id: "2".into(),
            items: vec![fresh, existing],
        };
        apply(r, r, &files, "fixture", "2", |_, _| Ok(()))
            .await
            .unwrap();
        server.join().unwrap();
        assert!(!r.join("mods/obsolete.jar").exists());

        files.items.clear();
        apply(r, r, &files, "fixture", "3", |_, _| Ok(()))
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(r.join("config/fresh.txt")).unwrap(),
            b"default"
        );
        assert_eq!(
            std::fs::read(r.join("config/previously-managed.txt")).unwrap(),
            b"old"
        );
    }
    async fn nested_update(legacy: bool) {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        let mut ledger = owned(
            r,
            &["mods/voicevanish-0.1.jar", "config/nested/options.txt"],
        );
        if legacy {
            ledger.files = ledger
                .files
                .into_iter()
                .map(|(k, v)| (k.replace('/', "\\"), v))
                .collect();
            crate::store::atomic_json(&ledger_path(r).unwrap(), &ledger).unwrap();
        }
        // One changed nested file and one removed nested jar, exactly the Windows failure.
        let (url, server) = serve(b"new", || {});
        let mut replacement = item(r, "config/nested/options.txt", b"new");
        replacement.url = url;
        // Force a portable destination spelling even when root.join uses backslashes.
        replacement.destination = format!("{}/config/nested/options.txt", r.display());
        let files = DownloadPlan {
            version_id: "new".into(),
            items: vec![replacement],
        };
        assert_eq!(
            apply(r, r, &files, "fixture", "new", |_, _| Ok(()))
                .await
                .unwrap(),
            0
        );
        server.join().unwrap();
        assert!(!r.join("mods/voicevanish-0.1.jar").exists());
        assert_eq!(
            std::fs::read(r.join("config/nested/options.txt")).unwrap(),
            b"new"
        );
        let updated = load(r).unwrap();
        assert_eq!(updated.version, "new");
        assert_eq!(updated.files.len(), 1);
        assert_eq!(
            updated.files.get("config/nested/options.txt"),
            Some(&digest(&r.join("config/nested/options.txt")).unwrap())
        );
        assert!(std::fs::read_dir(r).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".packwiz-stage-")));
    }
    #[tokio::test]
    async fn forward_slash_ledger_nested_replace_and_remove() {
        nested_update(false).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn historical_windows_backslash_ledger_nested_replace_and_remove() {
        nested_update(true).await;
    }

    #[test]
    fn ownership_aliases_and_unsafe_names_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::default();
        ledger.files.insert("mods/a.jar".into(), "hash".into());
        ledger.files.insert("mods//a.jar".into(), "hash".into());
        assert!(plan(
            root.path(),
            &DownloadPlan {
                version_id: "1".into(),
                items: vec![]
            },
            &ledger
        )
        .is_err());
        for name in [
            "../outside",
            "/outside",
            ".packwiz-ledger.json",
            "mods/../../outside",
        ] {
            ledger.files.clear();
            ledger.files.insert(name.into(), "hash".into());
            assert!(normalized_ledger(root.path(), &ledger).is_err(), "{name}");
        }
        #[cfg(windows)]
        {
            ledger.files.clear();
            ledger.files.insert("mods/a.jar".into(), "hash".into());
            ledger.files.insert(r"mods\a.jar".into(), "hash".into());
            assert!(normalized_ledger(root.path(), &ledger).is_err());
        }
    }
    #[cfg(unix)]
    #[test]
    fn unix_literal_backslash_does_not_alias_nested_path() {
        let root = tempfile::tempdir().unwrap();
        let ledger = owned(root.path(), &["mods/a.jar", r"mods\a.jar"]);
        let normalized = load(root.path()).unwrap();
        assert_eq!(normalized.files, ledger.files);
        assert_eq!(normalized.files.len(), 2);
    }
    #[cfg(unix)]
    #[test]
    fn linked_owned_paths_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("mods")).unwrap();
        let mut ledger = Ledger::default();
        ledger.files.insert("mods/a.jar".into(), "hash".into());
        assert!(normalized_ledger(root.path(), &ledger).is_err());
    }
    async fn concurrent_change(kind: &str) {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        owned(r, &["config/nested/options.txt", "mods/removed.jar"]);
        let original_ledger = std::fs::read(ledger_path(r).unwrap()).unwrap();
        let target = if kind == "removal" {
            r.join("mods/removed.jar")
        } else if kind == "arrival" {
            r.join("mods/added.jar")
        } else {
            r.join("config/nested/options.txt")
        };
        let deleting = kind == "deletion";
        let (url, server) = serve(b"new", move || {
            if deleting {
                std::fs::remove_file(target).unwrap();
            } else {
                std::fs::write(target, b"concurrent edit").unwrap();
            }
        });
        let name = if kind == "arrival" {
            "mods/added.jar"
        } else {
            "config/nested/options.txt"
        };
        let mut download = item(r, name, b"new");
        download.url = url;
        let files = DownloadPlan {
            version_id: "new".into(),
            items: vec![download],
        };
        let error = apply(r, r, &files, "fixture", "new", |_, _| Ok(()))
            .await
            .unwrap_err();
        server.join().unwrap();
        assert_eq!(error.to_string(), CHANGED_WHILE_DOWNLOADING);
        assert_eq!(
            std::fs::read(ledger_path(r).unwrap()).unwrap(),
            original_ledger
        );
        if kind == "removal" {
            // Replacement committed first and must have been rolled back.
            assert_eq!(
                std::fs::read(r.join("config/nested/options.txt")).unwrap(),
                b"old"
            );
            assert_eq!(
                std::fs::read(r.join("mods/removed.jar")).unwrap(),
                b"concurrent edit"
            );
        } else if deleting {
            assert!(!r.join("config/nested/options.txt").exists());
        } else {
            assert_eq!(std::fs::read(r.join(name)).unwrap(), b"concurrent edit");
        }
        assert!(std::fs::read_dir(r).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".packwiz-stage-")));
    }
    #[test]
    fn rollback_keeps_concurrent_edits_and_backups_but_restores_other_files() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let stage = root.join(".packwiz-stage-test");
        let backup = stage.join(".rollback");
        let mut changes = vec![];
        for name in [
            "mods/unaffected.jar",
            "mods/edited.jar",
            "mods/recreated.jar",
        ] {
            let target = root.join(name);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(&target, b"original").unwrap();
            let prior = back_up(&target, &backup, Path::new(name)).unwrap();
            let installed_hash = if name == "mods/recreated.jar" {
                None
            } else {
                std::fs::write(&target, b"update").unwrap();
                Some(digest(&target).unwrap())
            };
            changes.push(Change {
                target,
                prior: Some(prior),
                installed_hash,
            });
        }
        for name in ["mods/edited.jar", "mods/recreated.jar"] {
            std::fs::write(root.join(name), b"personal").unwrap();
        }
        assert!(!Stage(Some(stage)).rollback(root, changes));
        for name in ["mods/edited.jar", "mods/recreated.jar"] {
            assert_eq!(std::fs::read(root.join(name)).unwrap(), b"personal");
            assert_eq!(std::fs::read(backup.join(name)).unwrap(), b"original");
        }
        assert_eq!(
            std::fs::read(root.join("mods/unaffected.jar")).unwrap(),
            b"original"
        );
    }

    #[tokio::test]
    async fn concurrent_removal_edit_rolls_back_replacement() {
        concurrent_change("removal").await;
    }
    #[tokio::test]
    async fn concurrent_replacement_edit_is_preserved() {
        concurrent_change("replacement").await;
    }
    #[tokio::test]
    async fn concurrent_replacement_deletion_is_preserved() {
        concurrent_change("deletion").await;
    }
    #[tokio::test]
    async fn concurrent_unmanaged_arrival_is_preserved() {
        concurrent_change("arrival").await;
    }

    #[tokio::test]
    async fn resolve_reads_one_manifest_and_one_index() -> Result<()> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let root = tempfile::tempdir()?;
        let r = root.path().to_string_lossy().into_owned();
        let dirs = LauncherDirectories {
            data_dir: format!("{r}/data"),
            cache_dir: format!("{r}/cache"),
            config_dir: format!("{r}/config"),
            log_dir: format!("{r}/logs"),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let mut pack = crate::store::parse(crate::store::BUNDLED.as_bytes())?.remove(0);
        pack.entry.pack_url = format!("http://{}/pack.toml", listener.local_addr()?);
        let server = tokio::spawn(async move {
            let index = "hash-format = 'sha256'\nfiles = []\n";
            let manifest = format!(
                r#"version = "2.3.7"
[index]
file = "index.toml"
hash-format = "sha256"
hash = "{:x}"
[versions]
forge = "47.4.0"
minecraft = "1.20.1"
"#,
                Sha256::digest(index)
            );
            for (path, body) in [("pack.toml", manifest.as_str()), ("index.toml", index)] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                assert!(line.starts_with(&format!("GET /{path} ")), "{line}");
                while line != "\r\n" {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                }
                reader.get_mut().write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        let resolved = resolve(&pack, &dirs).await?;
        server.await?;
        assert_eq!(
            resolved.profile.installed_pack_version.as_deref(),
            Some("2.3.7")
        );
        assert_eq!(resolved.profile.loader, ModLoader::Forge);
        assert_eq!(resolved.loader_version.as_deref(), Some("47.4.0"));
        Ok(())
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
