//! A hard stop bypasses Stage::drop. Record the transaction outside the pack,
//! where a downloaded archive cannot supply cleanup paths. Never sweep by glob.
use super::*;
use std::fs;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
struct Journal {
    id: Uuid,
    files: BTreeMap<String, Replacement>,
}

#[derive(Serialize, Deserialize)]
struct Replacement {
    before: Option<String>,
    after: Option<String>,
}

impl Journal {
    fn stage(&self, root: &Path) -> Result<PathBuf> {
        child(root, Path::new(&format!(".packwiz-stage-{}", self.id)))
    }

    fn recover(&self, root: &Path, ledger: &Ledger) -> Result<()> {
        let stage = self.stage(root)?;
        if !stage.try_exists()? {
            return Ok(());
        }
        if ledger.transaction != Some(self.id) {
            let backup = child(&stage, Path::new(".rollback"))?;
            for (name, record) in &self.files {
                let relative = Path::new(name);
                relative_key(relative)?;
                let prior = child(&backup, relative)?;
                if let Some(expected) = &record.before {
                    // No backup means the operation never started or is already undone.
                    if !prior.try_exists()? {
                        continue;
                    }
                    ensure!(digest(&prior)? == *expected, CHANGED_WHILE_DOWNLOADING);
                } else if child(&stage, relative)?.try_exists()? {
                    // A new file that is still staged was never installed.
                    continue;
                }
                Change {
                    target: child(root, relative)?,
                    prior: record.before.as_ref().map(|_| prior),
                    installed_hash: record.after.clone(),
                }
                .restore(root)?;
            }
        }
        fs::remove_dir_all(stage)?;
        Ok(())
    }
}

pub(super) struct Transaction {
    _lock: fs::File,
    path: PathBuf,
    journal: Journal,
    pub stage: PathBuf,
}

impl Transaction {
    pub fn begin(root: &Path, records: &Path) -> Result<(Self, Ledger)> {
        let id = root
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid pack folder")?;
        let path = child(records, Path::new(&format!("{id}.update.json")))?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(child(records, Path::new(&format!("{id}.update.lock")))?)?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .context("This pack is already updating. Try again shortly.")?;
        let ledger = load(root)?;
        if path.try_exists()? {
            let pending: Journal = serde_json::from_slice(&fs::read(&path)?)?;
            pending.recover(root, &ledger).with_context(|| format!(
                "Some files changed during the last update. Your backup is in .packwiz-stage-{}/.rollback in the pack folder.", pending.id
            ))?;
        }
        let journal = Journal {
            id: Uuid::new_v4(),
            files: BTreeMap::new(),
        };
        let stage = journal.stage(root)?;
        fs::create_dir(&stage)?;
        let transaction = Self {
            _lock: lock,
            path,
            journal,
            stage,
        };
        if let Err(error) = crate::store::atomic_json(&transaction.path, &transaction.journal) {
            let _ = fs::remove_dir(&transaction.stage);
            return Err(error);
        }
        Ok((transaction, ledger))
    }

    pub fn id(&self) -> Uuid {
        self.journal.id
    }

    pub fn prepare(&mut self, root: &Path, old: &Ledger, delta: &Delta) -> Result<()> {
        for (name, before) in &delta.expected {
            let hash = digest(&child(&self.stage, Path::new(name))?)?;
            self.journal.files.insert(
                name.clone(),
                Replacement {
                    before: before.clone(),
                    after: Some(hash),
                },
            );
        }
        for target in &delta.remove {
            let name = relative_key(target.strip_prefix(root)?)?;
            let hash = old
                .files
                .get(&name)
                .context("Missing original file record")?;
            self.journal.files.insert(
                name,
                Replacement {
                    before: Some(hash.clone()),
                    after: None,
                },
            );
        }
        crate::store::atomic_json(&self.path, &self.journal)
    }

    pub fn staged_hash(&self, name: &str) -> Result<String> {
        self.journal
            .files
            .get(name)
            .and_then(|file| file.after.clone())
            .context("Missing pack file checksum")
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if matches!(self.stage.try_exists(), Ok(false)) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_cleans_only_the_interrupted_download_and_never_a_live_one() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let records = tempfile::tempdir()?;
        let root = dir.path();
        let lookalike = root.join(format!(".packwiz-stage-{}", Uuid::new_v4()));
        fs::create_dir(&lookalike)?;
        fs::write(lookalike.join("mine"), b"player")?;
        let (interrupted, _) = Transaction::begin(root, records.path())?;
        let stage = interrupted.stage.clone();
        fs::write(stage.join("partial"), b"unfinished")?;
        assert!(Transaction::begin(root, records.path()).is_err());
        assert!(stage.join("partial").exists());
        drop(interrupted);
        let (_retry, _) = Transaction::begin(root, records.path())?;
        assert!(!stage.exists());
        assert_eq!(fs::read(lookalike.join("mine"))?, b"player");
        Ok(())
    }

    #[test]
    fn restart_observes_the_ledger_commit_boundary_and_keeps_concurrent_edits() -> Result<()> {
        for state in ["before", "committed", "edited"] {
            let dir = tempfile::tempdir()?;
            let records = tempfile::tempdir()?;
            let root = dir.path();
            let (mut interrupted, mut old) = Transaction::begin(root, records.path())?;
            let stage = interrupted.stage.clone();
            let backup = stage.join(".rollback");
            fs::create_dir(&backup)?;
            for name in ["obsolete", "replace"] {
                fs::write(root.join(name), b"original")?;
                old.files.insert(name.into(), digest(&root.join(name))?);
            }
            let mut delta = Delta::default();
            delta.remove.push(root.join("obsolete"));
            for name in ["added", "replace"] {
                fs::write(stage.join(name), b"new")?;
                delta
                    .expected
                    .insert(name.into(), old.files.get(name).cloned());
            }
            interrupted.prepare(root, &old, &delta)?;
            for name in ["obsolete", "replace"] {
                fs::rename(root.join(name), backup.join(name))?;
            }
            for name in ["added", "replace"] {
                fs::rename(stage.join(name), root.join(name))?;
            }
            if state == "committed" {
                old.transaction = Some(interrupted.id());
            } else if state == "edited" {
                fs::write(root.join("replace"), b"player")?;
            }
            crate::store::atomic_json(&ledger_path(root)?, &old)?;
            drop(interrupted);
            let retry = Transaction::begin(root, records.path());
            if state == "edited" {
                assert!(retry.is_err());
                assert_eq!(fs::read(root.join("replace"))?, b"player");
                assert_eq!(fs::read(backup.join("replace"))?, b"original");
                continue;
            }
            let (_transaction, _) = retry?;
            assert!(!stage.exists());
            if state == "committed" {
                assert_eq!(fs::read(root.join("replace"))?, b"new");
                assert_eq!(fs::read(root.join("added"))?, b"new");
                assert!(!root.join("obsolete").exists());
            } else {
                assert_eq!(fs::read(root.join("replace"))?, b"original");
                assert_eq!(fs::read(root.join("obsolete"))?, b"original");
                assert!(!root.join("added").exists());
            }
        }
        Ok(())
    }
}
