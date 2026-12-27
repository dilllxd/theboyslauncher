//! Removed packs and pre-update world copies live outside the game directory.
//! Recovery records can only refer to a pack id and fixed relative locations.
use super::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Pack,
    Worlds,
    Mod(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: Uuid,
    pub profile_id: String,
    pub name: String,
    pub game_version: String,
    pub created: u64,
    pub kind: Kind,
}

impl Entry {
    pub fn expires_at(&self) -> u64 {
        self.created.saturating_add(30 * 24 * 60 * 60)
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    profile: ProfileSummary,
    created: u64,
    kind: Kind,
}

impl Record {
    fn entry(&self, key: Uuid) -> Entry {
        Entry {
            key,
            profile_id: self.profile.id.clone(),
            name: self.profile.name.clone(),
            game_version: self.profile.game_version.clone(),
            created: self.created,
            kind: self.kind.clone(),
        }
    }
}

fn directory(path: PathBuf) -> Result<PathBuf> {
    fs::create_dir_all(&path)?;
    ensure!(
        fs::symlink_metadata(&path)?.is_dir(),
        "A linked recovery folder can’t be used."
    );
    Ok(path)
}

fn root(dirs: &LauncherDirectories) -> Result<PathBuf> {
    directory(Path::new(&dirs.data_dir).join("recovery"))
}

fn record(dir: &Path) -> Result<Record> {
    let path = dir.join("record.json");
    ensure!(
        fs::symlink_metadata(dir)?.is_dir() && fs::symlink_metadata(&path)?.is_file(),
        "Invalid recovery record"
    );
    let record: Record = serde_json::from_slice(&fs::read(path)?)?;
    validate_profiles(std::slice::from_ref(&record.profile))?;
    Ok(record)
}

fn save(dir: &Path, profile: &ProfileSummary, kind: Kind) -> Result<()> {
    let record = Record {
        profile: profile.clone(),
        created: current_unix_seconds(),
        kind,
    };
    write_private_file_atomic(&dir.join("record.json"), &serde_json::to_vec(&record)?)
}

pub fn entries() -> Result<Vec<Entry>> {
    list(&prepare_launcher_directories()?)
}

fn list(dirs: &LauncherDirectories) -> Result<Vec<Entry>> {
    let mut entries = vec![];
    for item in fs::read_dir(root(dirs)?)? {
        let item = item?;
        let Ok(key) = Uuid::parse_str(&item.file_name().to_string_lossy()) else {
            continue;
        };
        let Ok(saved) = record(&item.path()) else {
            continue;
        };
        if item.file_name() != key.to_string().as_str() {
            continue;
        }
        let present = has_payload(&item.path(), &saved.kind);
        if present {
            entries.push(saved.entry(key));
        }
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.created));
    Ok(entries)
}

fn has_payload(dir: &Path, kind: &Kind) -> bool {
    match kind {
        Kind::Pack => fs::symlink_metadata(dir.join("pack")).is_ok_and(|m| m.is_dir()),
        Kind::Worlds => fs::symlink_metadata(dir.join("saves")).is_ok_and(|m| m.is_dir()),
        Kind::Mod(name) => {
            jar_name(name).is_ok()
                && fs::symlink_metadata(dir.join("mod")).is_ok_and(|m| m.is_file())
        }
    }
}

pub fn prune_expired() -> Result<()> {
    prune_at(
        &profiles_path()?,
        &prepare_launcher_directories()?,
        current_unix_seconds(),
    )
}

// Claim complete entries under the same lock as restore, then release it before
// walking large worlds. An interrupted deletion stays hidden and can be retried.
fn prune_at(catalog: &Path, dirs: &LauncherDirectories, now: u64) -> Result<()> {
    let root = root(dirs)?;
    for item in fs::read_dir(&root)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        let raw = name.strip_prefix(".expired-").unwrap_or(name);
        let Ok(key) = Uuid::parse_str(raw) else {
            continue;
        };
        if key.to_string() != raw {
            continue;
        }
        let path = item.path();
        let Ok(saved) = record(&path) else { continue };
        if saved.created == 0 || saved.entry(key).expires_at() > now {
            continue;
        }
        let expired = root.join(format!(".expired-{key}"));
        if name == raw {
            let _lock = crate::storage::lock_for_write(catalog)?;
            if root.join(PENDING).try_exists()? {
                return Ok(());
            }
            if !has_payload(&path, &saved.kind) || expired.try_exists()? {
                continue;
            }
            if fs::rename(&path, &expired).is_err() {
                continue;
            }
        }
        // Only delete launcher-owned payloads. Leave unrelated files alone.
        let removed = match saved.kind {
            Kind::Pack => fs::remove_dir_all(expired.join("pack")),
            Kind::Worlds => fs::remove_dir_all(expired.join("saves")),
            Kind::Mod(_) => fs::remove_file(expired.join("mod")),
        };
        if removed.is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound) {
            continue;
        }
        if saved.kind == Kind::Pack {
            for name in ["recipe.json", "recipe.update.json"] {
                let _ = fs::remove_file(expired.join(name));
            }
        }
        let _ = fs::remove_file(expired.join("record.json"));
        let _ = fs::remove_dir(expired);
    }
    Ok(())
}

// A catalog write is atomic, but moving the game folder and its private
// preparation records is not. Keep the key until all paths agree with the
// catalog. This also makes replay safe if a second shutdown interrupts it.
const PENDING: &str = "pack-move.json";

pub(super) fn recover_if_needed(catalog: &Path) -> Result<()> {
    if !crate::launcher_data_dir()?
        .join("recovery")
        .join(PENDING)
        .try_exists()?
    {
        return Ok(());
    }
    let (_lock, profiles) = begin_profile_edit(catalog)?;
    reconcile(&prepare_launcher_directories()?, &profiles)
}

fn reconcile(dirs: &LauncherDirectories, profiles: &[ProfileSummary]) -> Result<()> {
    let root = root(dirs)?;
    let marker = root.join(PENDING);
    // Another launcher may have finished while we waited for the catalog lock.
    if !marker.try_exists()? {
        return Ok(());
    }
    ensure!(
        fs::symlink_metadata(&marker)?.is_file(),
        "Invalid recovery marker"
    );
    let key: Uuid = serde_json::from_slice(&fs::read(&marker)?)?;
    let dir = root.join(key.to_string());
    let saved = record(&dir)?;
    ensure!(saved.kind == Kind::Pack, "Invalid pack recovery record.");
    let live = profiles.iter().any(|p| p.id == saved.profile.id);
    apply_moves(plan_moves(dirs, &saved.profile.id, &dir, live, true)?)?;
    finish_move(&marker, &dir, live)
}

fn finish_move(marker: &Path, dir: &Path, live: bool) -> Result<()> {
    fs::remove_file(marker)?;
    if live {
        let _ = fs::remove_file(dir.join("record.json"));
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

fn present(path: &Path, folder: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                if folder {
                    meta.is_dir()
                } else {
                    meta.is_file()
                },
                "A linked or unexpected file can’t be moved."
            );
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn plan_moves(
    dirs: &LauncherDirectories,
    id: &str,
    dir: &Path,
    live: bool,
    replay: bool,
) -> Result<Vec<(PathBuf, PathBuf)>> {
    let records = directory(Path::new(&dirs.data_dir).join("preparations"))?;
    directory(profile_data_root(dirs))?;
    let mut moves = Vec::new();
    for (active, saved, folder) in [
        (
            records.join(format!("{id}.json")),
            dir.join("recipe.json"),
            false,
        ),
        (
            records.join(format!("{id}.update.json")),
            dir.join("recipe.update.json"),
            false,
        ),
        (profile_data_dir(dirs, id)?, dir.join("pack"), true),
    ] {
        let (from, to) = if live {
            (saved, active)
        } else {
            (active, saved)
        };
        let source = present(&from, folder)?;
        let destination = present(&to, folder)?;
        ensure!(
            !destination || (replay && !source),
            "A file already exists for this pack. No files were replaced."
        );
        ensure!(
            !folder || source || destination,
            "The pack folder is missing."
        );
        if source {
            moves.push((from, to));
        }
    }
    Ok(moves)
}

fn apply_moves(moves: Vec<(PathBuf, PathBuf)>) -> Result<()> {
    for (from, to) in moves {
        fs::rename(from, to)?;
    }
    Ok(())
}

fn move_pack(
    dirs: &LauncherDirectories,
    id: &str,
    key: Uuid,
    restoring: bool,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let root = root(dirs)?;
    let dir = root.join(key.to_string());
    let marker = root.join(PENDING);
    ensure!(
        !marker.try_exists()?,
        "Reopen your library to finish an earlier recovery."
    );
    // Check every destination before writing the marker. A conflicting file
    // must never be mistaken for a partially moved original on replay.
    let moves = plan_moves(dirs, id, &dir, restoring, false)?;
    write_private_file_atomic(&marker, &serde_json::to_vec(&key)?)?;
    let result = apply_moves(moves).and_then(|()| commit());
    if result.is_err() {
        apply_moves(plan_moves(dirs, id, &dir, !restoring, true)?)?;
    }
    finish_move(&marker, &dir, result.is_ok() == restoring)?;
    result
}

pub(super) fn remove_pack(
    dirs: &LauncherDirectories,
    profile: &ProfileSummary,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if existing_profile_directory(dirs, &profile.id)?.is_none() {
        reserve_profile_directory(dirs, &profile_data_dir(dirs, &profile.id)?)?;
    }
    let key = Uuid::new_v4();
    let dir = root(dirs)?.join(key.to_string());
    fs::create_dir(&dir)?;
    save(&dir, profile, Kind::Pack)?;
    move_pack(dirs, &profile.id, key, false, commit)
}

pub fn restore(entry: &Entry) -> Result<()> {
    restore_at(&profiles_path()?, &prepare_launcher_directories()?, entry)
}

fn restore_at(catalog: &Path, dirs: &LauncherDirectories, entry: &Entry) -> Result<()> {
    let (_lock, mut profiles) = begin_profile_edit(catalog)?;
    let dir = root(dirs)?.join(entry.key.to_string());
    let saved = record(&dir)?;
    ensure!(
        saved.entry(entry.key) == *entry,
        "The recovery list changed. Open Recovery again."
    );
    let id = &entry.profile_id;
    let existing = profiles.iter().find(|p| p.id == *id);
    match saved.kind {
        Kind::Worlds | Kind::Mod(_) => {
            ensure!(existing.is_some(), "Restore this pack first.");
            let live =
                existing_profile_directory(dirs, id)?.context("The pack folder is missing.")?;
            if let Kind::Mod(name) = saved.kind {
                restore_mod(&dir, &live, &name)?;
            } else {
                return restore_worlds(&dir.join("saves"), &live);
            }
        }
        Kind::Pack => {
            ensure!(
                existing.is_none() && existing_profile_directory(dirs, id)?.is_none(),
                "This pack is already installed. Remove it before restoring an older copy."
            );
            directory(profile_data_root(dirs))?;
            ensure!(
                fs::symlink_metadata(dir.join("pack"))?.is_dir(),
                "The removed pack folder is missing."
            );
            profiles.push(saved.profile);
            profiles.sort_by_cached_key(|p| p.name.to_lowercase());
            return move_pack(dirs, id, entry.key, true, || {
                save_profiles_to_path(catalog, &profiles)
            });
        }
    }
    let _ = fs::remove_file(dir.join("record.json"));
    let _ = fs::remove_dir(dir);
    Ok(())
}

fn jar_name(name: &str) -> Result<&str> {
    // Local JAR names can start with spaces. Preserve the exact filename on disk.
    ensure_safe_path_segment(name.trim_start_matches(' '), "mod name")?;
    let base = name.strip_suffix(".disabled").unwrap_or(name);
    ensure!(base.ends_with(".jar"), "This file is not a mod.");
    Ok(base)
}

pub fn remove_mod(id: &str, name: &str) -> Result<()> {
    let (_lock, profiles) = begin_profile_edit(&profiles_path()?)?;
    let profile = profiles
        .iter()
        .find(|p| p.id == id)
        .context("Pack not found")?;
    remove_mod_at(&prepare_launcher_directories()?, profile, name)
}

fn remove_mod_at(dirs: &LauncherDirectories, profile: &ProfileSummary, name: &str) -> Result<()> {
    jar_name(name)?;
    let live = existing_profile_directory(dirs, &profile.id)?.context("Pack not found")?;
    let mods = live.join("mods");
    let file = mods.join(name);
    ensure!(
        fs::symlink_metadata(mods)?.is_dir() && fs::symlink_metadata(&file)?.is_file(),
        "Linked mods can’t be removed."
    );
    // Imported packs and Store files cannot populate this trusted list.
    let dir = root(dirs)?.join(Uuid::new_v4().to_string());
    fs::create_dir(&dir)?;
    save(&dir, profile, Kind::Mod(name.into()))?;
    fs::rename(file, dir.join("mod"))?;
    Ok(())
}

fn restore_mod(dir: &Path, pack: &Path, name: &str) -> Result<()> {
    let base = jar_name(name)?;
    let mods = directory(pack.join("mods"))?;
    for other in [base.to_owned(), format!("{base}.disabled")] {
        ensure!(
            fs::symlink_metadata(mods.join(other))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "A mod with this name is already installed."
        );
    }
    let file = dir.join("mod");
    ensure!(
        fs::symlink_metadata(&file)?.is_file(),
        "That mod can’t be restored."
    );
    fs::rename(file, mods.join(name))?;
    Ok(())
}

pub fn backup_worlds(profile: &ProfileSummary, check: impl FnMut() -> Result<()>) -> Result<()> {
    backup_at(&prepare_launcher_directories()?, profile, check)
}

fn backup_at(
    dirs: &LauncherDirectories,
    profile: &ProfileSummary,
    mut check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let Some(pack) = existing_profile_directory(dirs, &profile.id)? else {
        return Ok(());
    };
    let saves = pack.join("saves");
    match fs::symlink_metadata(&saves) {
        Ok(m) => ensure!(m.is_dir(), "Linked worlds can’t be backed up safely."),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    if fs::read_dir(&saves)?.next().is_none() {
        return Ok(());
    }
    let root = root(dirs)?;
    let staging = tempfile::tempdir_in(&root)?;
    let destination = staging.path().join("saves");
    fs::create_dir(&destination)?;
    copy_checked(&saves, &destination, &mut check)?;
    check()?;
    save(staging.path(), profile, Kind::Worlds)?;
    fs::rename(staging.path(), root.join(Uuid::new_v4().to_string()))?;
    Ok(())
}

// Add copies as new worlds instead of replacing progress made since the backup.
fn restore_worlds(source: &Path, pack: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(source)?.is_dir(),
        "The world backup is missing."
    );
    let saves = directory(pack.join("saves"))?;
    let staging = tempfile::tempdir_in(pack)?;
    copy_checked(source, staging.path(), &mut || Ok(()))?;
    let mut count = 0;
    for item in fs::read_dir(staging.path())? {
        let item = item?;
        if !item.file_type()?.is_dir() {
            continue;
        }
        let mut suffix = 1;
        loop {
            let mut name = item.file_name();
            name.push(format!(" (restored {suffix})"));
            let dest = saves.join(name);
            match fs::symlink_metadata(&dest) {
                Ok(_) => suffix += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fs::rename(item.path(), dest)?;
                    count += 1;
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
    ensure!(count > 0, "This backup has no world folders.");
    Ok(())
}

#[cfg(test)]
mod tests;
