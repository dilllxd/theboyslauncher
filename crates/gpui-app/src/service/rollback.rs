//! Packwiz owns the file transaction. Keep launcher metadata in step with it,
//! leaving the pending recipe in place if either half needs recovery.
use super::*;
use std::path::Path;

struct SavedFile {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}

impl SavedFile {
    fn capture(path: PathBuf) -> Result<Self> {
        let bytes = if path.try_exists()? {
            Some(
                crate::cache::read(&path, 32 * 1024 * 1024)
                    .context("Couldn't back up pack settings")?,
            )
        } else {
            None
        };
        Ok(Self { path, bytes })
    }

    fn restore(self) -> Result<()> {
        if let Some(bytes) = self.bytes {
            if crate::cache::read(&self.path, bytes.len()).as_ref() != Some(&bytes) {
                crate::cache::write(&self.path, &bytes)?;
            }
        } else if self.path.try_exists()? {
            std::fs::remove_file(self.path)?;
        }
        Ok(())
    }
}

pub(super) struct Checkpoint {
    profile: ProfileSummary,
    files: Vec<SavedFile>,
    recipe: SavedFile,
}

impl Checkpoint {
    pub fn capture(
        service: &Service,
        profile: &ProfileSummary,
        dirs: &LauncherDirectories,
    ) -> Result<Self> {
        let root = crate::library::profile_root(&profile.id)?;
        ensure!(
            service.can_restore_update(&profile.id),
            "Finish the previous installation first."
        );
        let mut files = Vec::new();
        for name in [".memory.json", ".store-pack.json", ".pack-mods.json"] {
            files.push(SavedFile::capture(crate::library::child(
                &root,
                Path::new(name),
            )?)?);
        }
        if let Some(path) = core::profile_loader_metadata_path(profile, dirs)? {
            files.push(SavedFile::capture(path)?);
        }
        Ok(Self {
            profile: profile.clone(),
            files,
            recipe: SavedFile::capture(service.recipe_path(&profile.id)?)?,
        })
    }

    pub fn restore(self) -> Result<()> {
        // A retained journal means Packwiz couldn't safely revert every file.
        // Never mark that installation playable.
        ensure!(
            !journal_exists(&self.profile.id)?,
            "Pack files need recovery."
        );
        for file in self.files {
            file.restore()?;
        }
        if !core::load_profiles()?.contains(&self.profile) {
            core::persist_installed_pack_profile(self.profile)?;
        }
        self.recipe.restore()
    }
}

fn journal_exists(id: &str) -> Result<bool> {
    Ok(crate::library::child(
        &Service::recipe_root()?,
        Path::new(&format!("{id}.update.json")),
    )?
    .try_exists()?)
}

impl Service {
    pub(super) fn can_restore_update(&self, id: &str) -> bool {
        matches!(journal_exists(id), Ok(false))
            && self
                .load_recipe(id)
                .is_ok_and(|r| !r.is_some_and(|r| r.pending))
    }

    pub(super) fn updating(&self, id: &str) -> bool {
        matches!(
            self.install_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(id),
            Some(InstallSource::Store(_, true))
        )
    }
}
