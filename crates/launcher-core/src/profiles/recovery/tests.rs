use super::*;
use crate::tests::winterpack_profile_fixture;

struct Fixture {
    _temp: tempfile::TempDir,
    catalog: PathBuf,
    dirs: LauncherDirectories,
    pack: ProfileSummary,
    live: PathBuf,
    recipe: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let catalog = temp.path().join("profiles.json");
        let dirs = crate::profiles::tests::test_directories(temp.path());
        let pack = winterpack_profile_fixture();
        save_profiles_to_path(&catalog, std::slice::from_ref(&pack))?;
        let live = profile_data_dir(&dirs, &pack.id)?;
        fs::create_dir_all(live.join("saves/Home"))?;
        fs::write(live.join("saves/Home/level.dat"), b"original")?;
        let recipes = directory(Path::new(&dirs.data_dir).join("preparations"))?;
        let recipe = recipes.join("winterpack.json");
        fs::write(&recipe, b"recipe")?;
        Ok(Self {
            _temp: temp,
            catalog,
            dirs,
            pack,
            live,
            recipe,
        })
    }
    fn first(&self) -> Result<Entry> {
        let mut entries = list(&self.dirs)?;
        assert_eq!(entries.len(), 1);
        Ok(entries.remove(0))
    }
}

#[test]
fn removed_pack_keeps_preparation_records_and_rejects_conflicts() -> Result<()> {
    let f = Fixture::new()?;
    let journal = f.recipe.with_extension("update.json");
    fs::write(&journal, b"journal")?;
    delete_profile_at_path(
        &f.catalog,
        DeleteProfileRequest {
            id: f.pack.id.clone(),
        },
        &f.dirs,
    )?;
    assert!(!f.recipe.exists() && !journal.exists() && !f.live.exists());
    let archived = f.first()?;
    fs::create_dir(&f.live)?;
    assert!(restore_at(&f.catalog, &f.dirs, &archived).is_err());
    fs::remove_dir(&f.live)?;
    fs::write(&f.recipe, b"new")?;
    assert!(restore_at(&f.catalog, &f.dirs, &archived).is_err());
    assert_eq!(fs::read(&f.recipe)?, b"new");
    fs::remove_file(&f.recipe)?;
    restore_at(&f.catalog, &f.dirs, &archived)?;
    assert_eq!(fs::read(f.live.join("saves/Home/level.dat"))?, b"original");
    assert_eq!(fs::read(f.recipe)?, b"recipe");
    assert_eq!(fs::read(journal)?, b"journal");
    assert_eq!(load_profiles_from_path(&f.catalog)?, [f.pack]);
    assert!(list(&f.dirs)?.is_empty());
    Ok(())
}

#[test]
fn failed_catalog_save_and_stopped_moves_follow_committed_library() -> Result<()> {
    let f = Fixture::new()?;
    assert!(remove_pack(&f.dirs, &f.pack, || anyhow::bail!("write failed")).is_err());
    assert!(list(&f.dirs)?.is_empty());
    assert!(f.live.exists() && f.recipe.exists());
    for step in [1, 2] {
        let key = Uuid::new_v4();
        let root = root(&f.dirs)?;
        let dir = directory(root.join(key.to_string()))?;
        save(&dir, &f.pack, Kind::Pack)?;
        fs::write(root.join(PENDING), serde_json::to_vec(&key)?)?;
        let moves = plan_moves(&f.dirs, &f.pack.id, &dir, false, false)?;
        apply_moves(moves.into_iter().take(step).collect())?;
        reconcile(&f.dirs, std::slice::from_ref(&f.pack))?;
        assert!(f.live.exists() && f.recipe.exists());
        assert!(!root.join(PENDING).exists());
    }
    Ok(())
}

#[test]
fn only_complete_backups_are_visible_and_restore_adds_distinct_copies() -> Result<()> {
    let f = Fixture::new()?;
    let mut checks = 0;
    assert!(backup_at(&f.dirs, &f.pack, || {
        checks += 1;
        ensure!(checks < 3, "cancel");
        Ok(())
    })
    .is_err());
    assert!(list(&f.dirs)?.is_empty());
    backup_at(&f.dirs, &f.pack, || Ok(()))?;
    let saved = f.first()?;
    let world = f.live.join("saves/Home/level.dat");
    fs::write(&world, b"progress")?;
    for i in 1..=2 {
        restore_at(&f.catalog, &f.dirs, &saved)?;
        assert_eq!(
            fs::read(f.live.join(format!("saves/Home (restored {i})/level.dat")))?,
            b"original"
        );
        assert_eq!(fs::read(&world)?, b"progress");
    }
    assert_eq!(f.first()?, saved);
    Ok(())
}

#[test]
fn removed_mod_checks_both_names_and_ignores_files_inside_the_pack() -> Result<()> {
    let f = Fixture::new()?;
    let fake = directory(f.live.join(".removed-mods"))?;
    fs::write(
        fake.join(format!("{}-fake.jar", Uuid::new_v4())),
        b"not removed",
    )?;
    assert!(list(&f.dirs)?.is_empty());
    let mods = directory(f.live.join("mods"))?;
    let disabled = mods.join("cosmetic.jar.disabled");
    fs::write(&disabled, b"mod")?;
    remove_mod_at(&f.dirs, &f.pack, "cosmetic.jar.disabled")?;
    let saved = f.first()?;
    let enabled = mods.join("cosmetic.jar");
    fs::write(&enabled, b"replacement")?;
    assert!(restore_at(&f.catalog, &f.dirs, &saved).is_err());
    assert_eq!(fs::read(&enabled)?, b"replacement");
    fs::remove_file(enabled)?;
    restore_at(&f.catalog, &f.dirs, &saved)?;
    assert_eq!(fs::read(disabled)?, b"mod");
    assert!(list(&f.dirs)?.is_empty());
    assert!(remove_mod_at(&f.dirs, &f.pack, "../other.jar").is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn no_linked_world_data_can_enter_or_leave_recovery() -> Result<()> {
    use std::os::unix::fs::symlink;
    let f = Fixture::new()?;
    let link = f.live.join("saves/Home/linked");
    symlink(&f.recipe, &link)?;
    assert!(backup_at(&f.dirs, &f.pack, || Ok(())).is_err());
    fs::remove_file(link)?;
    backup_at(&f.dirs, &f.pack, || Ok(()))?;
    let saved = f.first()?;
    fs::rename(f.live.join("saves"), f.live.join("original"))?;
    symlink(f.live.join("original"), f.live.join("saves"))?;
    assert!(restore_at(&f.catalog, &f.dirs, &saved).is_err());
    assert_eq!(fs::read_dir(f.live.join("original"))?.count(), 1);
    Ok(())
}

#[test]
fn expiration_keeps_restored_worlds_and_live_mods() -> Result<()> {
    let f = Fixture::new()?;
    backup_at(&f.dirs, &f.pack, || Ok(()))?;
    let entry = f.first()?;
    restore_at(&f.catalog, &f.dirs, &entry)?;
    let mods = directory(f.live.join("mods"))?;
    fs::write(mods.join("old.jar"), b"old")?;
    remove_mod_at(&f.dirs, &f.pack, "old.jar")?;
    fs::write(mods.join("old.jar"), b"new")?;
    let deadline = entry.created + 30 * 86400;
    prune_at(&f.catalog, &f.dirs, deadline - 1)?;
    assert_eq!(list(&f.dirs)?.len(), 2);
    prune_at(&f.catalog, &f.dirs, deadline)?;
    assert!(!root(&f.dirs)?.join(entry.key.to_string()).exists());
    prune_at(&f.catalog, &f.dirs, deadline + 60)?;
    assert_eq!(fs::read_dir(root(&f.dirs)?)?.count(), 0);
    assert_eq!(fs::read(mods.join("old.jar"))?, b"new");
    for name in ["Home", "Home (restored 1)"] {
        assert_eq!(
            fs::read(f.live.join("saves").join(name).join("level.dat"))?,
            b"original"
        );
    }
    Ok(())
}

#[test]
fn expiration_skips_pending_moves_and_resumes_interrupted_deletion() -> Result<()> {
    let f = Fixture::new()?;
    delete_profile_at_path(
        &f.catalog,
        DeleteProfileRequest {
            id: f.pack.id.clone(),
        },
        &f.dirs,
    )?;
    let entry = f.first()?;
    let root = root(&f.dirs)?;
    let dir = root.join(entry.key.to_string());
    fs::write(root.join(PENDING), serde_json::to_vec(&entry.key)?)?;
    prune_at(&f.catalog, &f.dirs, entry.expires_at())?;
    assert!(dir.join("pack/saves/Home/level.dat").exists());
    reconcile(&f.dirs, &[])?;
    let hidden = root.join(format!(".expired-{}", entry.key));
    fs::rename(&dir, &hidden)?;
    assert!(restore_at(&f.catalog, &f.dirs, &entry).is_err());
    prune_at(&f.catalog, &f.dirs, entry.expires_at())?;
    assert!(!hidden.exists());
    Ok(())
}

#[test]
fn expiration_ignores_incomplete_and_unrecognized_folders() -> Result<()> {
    let f = Fixture::new()?;
    let root = root(&f.dirs)?;
    let dir = directory(root.join(Uuid::new_v4().to_string()))?;
    save(&dir, &f.pack, Kind::Pack)?;
    fs::write(dir.join("recipe.json"), b"unfinished")?;
    let malformed = directory(root.join(Uuid::new_v4().to_string()))?;
    fs::write(malformed.join("record.json"), b"broken")?;
    let other = directory(root.join("manual-backup"))?;
    save(&other, &f.pack, Kind::Worlds)?;
    fs::create_dir(other.join("saves"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&f.live, dir.join("pack"))?;
    prune_at(&f.catalog, &f.dirs, u64::MAX)?;
    assert!(dir.join("recipe.json").exists() && malformed.exists() && other.join("saves").exists());
    assert!(f.live.join("saves/Home/level.dat").exists());
    Ok(())
}

#[test]
fn recover_mod_preserves_leading_spaces_without_accepting_paths() -> Result<()> {
    let f = Fixture::new()?;
    let mods = directory(f.live.join("mods"))?;
    for name in [" example.jar", " other.jar.disabled"] {
        fs::write(mods.join(name), b"original")?;
        remove_mod_at(&f.dirs, &f.pack, name)?;
        assert!(!mods.join(name).exists());
        restore_at(&f.catalog, &f.dirs, &f.first()?)?;
        assert_eq!(fs::read(mods.join(name))?, b"original");
    }
    for invalid in [
        "../escape.jar",
        r"..\escape.jar",
        "C:escape.jar",
        "mod.jar ",
    ] {
        assert!(jar_name(invalid).is_err());
    }
    Ok(())
}
