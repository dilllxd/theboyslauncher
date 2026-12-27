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
