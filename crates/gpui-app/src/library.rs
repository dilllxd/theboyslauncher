use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use shared::*;
use std::path::{Component, Path, PathBuf};

pub fn child(root: &Path, relative: &Path) -> Result<PathBuf> {
    ensure!(
        !relative.as_os_str().is_empty()
            && relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "Unsafe relative path"
    );
    let mut p = root.to_path_buf();
    ensure!(
        !std::fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()),
        "Linked instance folders are not supported"
    );
    for c in relative.components() {
        p.push(c);
        ensure!(
            !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()),
            "Linked files are not supported"
        );
    }
    Ok(p)
}
pub fn profile_root(id: &str) -> Result<PathBuf> {
    ensure!(crate::store::safe_id(id), "Invalid profile id");
    ensure!(
        launcher_core::load_profiles()?.iter().any(|p| p.id == id),
        "Profile no longer exists"
    );
    let root =
        PathBuf::from(launcher_core::prepare_launcher_directories()?.data_dir).join("profiles");
    std::fs::create_dir_all(&root)?;
    let path = child(&root, Path::new(id))?;
    std::fs::create_dir_all(&path)?;
    Ok(path)
}
#[derive(Clone, Debug)]
pub struct ModFile {
    pub name: String,
    pub enabled: bool,
    pub title: String,
    pub optional: bool,
    pub issue: Option<String>,
    pub icon: Option<PathBuf>,
}
pub fn mods(profile: &ProfileSummary) -> Result<Vec<ModFile>> {
    mods_at(&profile_root(&profile.id)?, profile)
}
fn mods_at(root: &Path, profile: &ProfileSummary) -> Result<Vec<ModFile>> {
    let dir = child(root, Path::new("mods"))?;
    let inventory = crate::mod_options::load(root)?;
    let mut inventory_by_path = std::collections::HashMap::with_capacity(inventory.len());
    for entry in &inventory {
        inventory_by_path
            .entry(Path::new(&entry.relative))
            .or_insert(entry);
    }
    let owned = crate::packwiz::load(root)?.files;
    let mut files = vec![];
    let mut manifests = vec![];
    if dir.exists() {
        for e in std::fs::read_dir(&dir)? {
            let e = e?;
            if !e.file_type()?.is_file() {
                continue;
            }
            let Some(n) = e.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !n.ends_with(".jar") && !n.ends_with(".jar.disabled") {
                continue;
            }
            let base = n.trim_end_matches(".disabled");
            let relative = format!("mods/{base}");
            let m = inventory_by_path.get(Path::new(&relative));
            let info = crate::mod_metadata::inspect(root, &e.path()).unwrap_or_default();
            let title = m
                .map(|m| m.name.clone())
                .or(info.name)
                .unwrap_or_else(|| clean_mod_filename(base));
            let icon = info
                .icon
                .and_then(|p| child(root, Path::new(&p)).ok())
                .filter(|p| p.is_file());
            manifests.push(info.manifest);
            files.push(ModFile {
                issue: None,
                name: n.clone(),
                title,
                enabled: n.ends_with(".jar"),
                optional: m
                    .map(|m| m.optional)
                    .unwrap_or(!owned.contains_key(&relative)),
                icon,
            });
        }
    }
    crate::mod_metadata::checks::annotate(&mut files, &manifests, profile);
    for m in &inventory {
        if !m.optional
            || !Path::new(&m.relative).starts_with("mods")
            || !m.relative.ends_with(".jar")
        {
            continue;
        }
        let path = child(root, Path::new(&m.relative))?;
        let disabled = child(root, Path::new(&format!("{}.disabled", m.relative)))?;
        if !path.exists() && !disabled.exists() {
            files.push(ModFile {
                issue: None,
                name: path
                    .file_name()
                    .context("Missing mod filename")?
                    .to_string_lossy()
                    .into(),
                title: m.name.clone(),
                enabled: false,
                optional: true,
                icon: None,
            });
        }
    }
    files.sort_by_cached_key(|m| (m.issue.is_none(), !m.optional, m.title.to_lowercase()));
    Ok(files)
}
fn clean_mod_filename(n: &str) -> String {
    let base = n.trim_end_matches(".jar");
    let cut = base
        .char_indices()
        .find_map(|(i, c)| {
            ((c == '-' || c == '_') && base[i + 1..].starts_with(|c: char| c.is_ascii_digit()))
                .then_some(i)
        })
        .unwrap_or(base.len());
    crate::mod_metadata::clean(&base[..cut].replace(['_', '-'], " "))
}
pub fn toggle(id: &str, name: &str) -> Result<()> {
    ensure!(
        name.ends_with(".jar") || name.ends_with(".jar.disabled"),
        "Not a mod file"
    );
    let root = profile_root(id)?;
    let relative = format!("mods/{}", name.trim_end_matches(".disabled"));
    ensure!(
        !crate::packwiz::load(&root)?.files.contains_key(&relative),
        "This mod is required by the pack"
    );
    let from = child(&root, &Path::new("mods").join(name))?;
    let target = if let Some(n) = name.strip_suffix(".disabled") {
        n.to_owned()
    } else {
        format!("{name}.disabled")
    };
    let to = child(&root, &Path::new("mods").join(target))?;
    ensure!(!to.exists(), "A file with this name already exists");
    std::fs::rename(from, to)?;
    Ok(())
}
pub fn remove(id: &str, name: &str) -> Result<()> {
    ensure!(
        name.ends_with(".jar") || name.ends_with(".jar.disabled"),
        "Not a mod file"
    );
    let root = profile_root(id)?;
    let relative = format!("mods/{}", name.trim_end_matches(".disabled"));
    ensure!(
        !crate::packwiz::load(&root)?.files.contains_key(&relative),
        "Use the optional mod switch instead of removing a pack mod"
    );
    launcher_core::recovery::remove_mod(id, name)
}
pub fn add(id: &str, path: &Path) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jar"))
            && path.is_file(),
        "Choose a .jar mod"
    );
    let root = profile_root(id)?;
    let filename = path.file_name().context("Missing mod filename")?;
    let target = child(&root, &Path::new("mods").join(filename))?;
    copy_mod(std::fs::File::open(path)?, &target)
}

fn copy_mod(mut source: impl std::io::Read, target: &Path) -> Result<()> {
    ensure!(
        !target.try_exists()?,
        "A mod with this name already exists."
    );
    let dir = target.parent().context("Missing mods folder")?;
    std::fs::create_dir_all(dir)?;
    // A partial copy must never be loaded as a mod. Keep staging beside the
    // destination and refuse to replace a file that appeared during the copy.
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    std::io::copy(&mut source, staged.as_file_mut())?;
    staged.persist_noclobber(target).map_err(|e| e.error)?;
    Ok(())
}

#[derive(Default, Deserialize, Serialize)]
pub struct Metadata {
    pub icon: Option<String>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    pub accent: Option<u32>,
}
#[derive(Default)]
pub struct PackDetails {
    pub imported_seconds: Option<u64>,
    icon: Option<PathBuf>,
    thumbnail: Option<PathBuf>,
    pub accent: Option<u32>,
    pub memory: crate::ram::Policy,
}

fn imported_seconds(root: &Path) -> Option<u64> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct History {
        playtime_seconds: Option<u64>,
    }
    let path = child(root, Path::new("import-metadata.json")).ok()?;
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice::<History>(&bytes)
        .ok()?
        .playtime_seconds
}

impl PackDetails {
    pub fn artwork(&self, small: bool) -> Option<&PathBuf> {
        if small {
            self.thumbnail.as_ref().or(self.icon.as_ref())
        } else {
            self.icon.as_ref()
        }
    }
}

// The worker already has the registered profiles. Reading their display data
// must not reload the profile catalog or create missing pack directories.
pub fn details_at(profiles_root: &Path, id: &str) -> Option<PackDetails> {
    if !crate::store::safe_id(id) {
        return None;
    }
    let root = child(profiles_root, Path::new(id)).ok()?;
    let metadata: Metadata = child(&root, Path::new(".desktop.json"))
        .ok()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    Some(PackDetails {
        imported_seconds: imported_seconds(&root),
        icon: metadata
            .icon
            .and_then(|icon| child(&root, Path::new(&icon)).ok()),
        thumbnail: metadata
            .thumbnail
            .and_then(|name| child(&root, Path::new(&name)).ok())
            .filter(|p| p.is_file()),
        accent: metadata.accent.map(crate::theme::accessible_accent),
        memory: crate::ram::load_at(&root),
    })
}
pub fn set_icon(id: &str, source: &Path) -> Result<()> {
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    ensure!(
        matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp"),
        "Choose PNG, JPEG or WebP artwork"
    );
    let bytes = crate::cache::read(source, 8 * 1024 * 1024)
        .context("Choose a readable image smaller than 8 MB.")?;
    save_artwork(&profile_root(id)?, &bytes, &ext)
}

fn save_artwork(root: &Path, bytes: &[u8], ext: &str) -> Result<()> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .context("Choose a valid image up to 4096 pixels per side.")?;
    let id = uuid::Uuid::new_v4();
    let filename = format!(".pack-icon-{id}.{ext}");
    let original = child(root, Path::new(&filename))?;
    let tile = format!(".pack-thumb-{id}.png");
    let thumb = child(root, Path::new(&tile))?;
    let metadata = child(root, Path::new(".desktop.json"))?;
    let make_tile = image.width().max(image.height()) > 160;
    crate::cache::write(&original, bytes)?;
    let result = (|| {
        if make_tile {
            // Match ObjectFit::Cover for square rows without changing the banner.
            let side = image.width().min(image.height());
            let square = image.crop_imm(
                (image.width() - side) / 2,
                (image.height() - side) / 2,
                side,
                side,
            );
            let mut data = std::io::Cursor::new(Vec::new());
            square
                .thumbnail(160, 160)
                .write_to(&mut data, image::ImageFormat::Png)?;
            crate::cache::write(&thumb, data.get_ref())?;
        }
        crate::store::atomic_json(
            &metadata,
            &Metadata {
                icon: Some(filename),
                thumbnail: make_tile.then_some(tile),
                accent: crate::theme::from_art(&image),
            },
        )
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(original);
        let _ = std::fs::remove_file(thumb);
    }
    result
}
pub fn edit_request(p: &ProfileSummary, values: [String; 7]) -> Result<UpdateProfileRequest> {
    let [name, _, _, ram, java, args, server] = values;
    let saved = p
        .default_server
        .as_ref()
        .map(launcher_core::multiplayer::address)
        .unwrap_or_default();
    let changed = saved != server.trim();
    let target = if changed && !server.trim().is_empty() {
        Some(launcher_core::multiplayer::parse(&server).map_err(|_| {
            anyhow::anyhow!("Enter a server address like play.example.com or leave it blank.")
        })?)
    } else {
        None
    };
    let version = p.game_version.clone();
    let loader = crate::model::loader(&p.loader).to_owned();
    ensure!(
        !name.trim().is_empty() && name.len() <= 128,
        "Enter a pack name"
    );
    ensure!(
        !version.trim().is_empty()
            && version.len() <= 64
            && version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)),
        "Enter a Minecraft version"
    );
    let loader = match loader.trim().to_lowercase().as_str() {
        "vanilla" | "standard minecraft" => ModLoader::Vanilla,
        "fabric" => ModLoader::Fabric,
        "forge" => ModLoader::Forge,
        "neoforge" => ModLoader::Neoforge,
        "quilt" => ModLoader::Quilt,
        _ => anyhow::bail!("Choose Vanilla, Fabric, Forge, NeoForge or Quilt"),
    };
    let memory = ram
        .trim()
        .parse::<u32>()
        .context("Memory must be a number in MB")?;
    ensure!(
        (launcher_core::MIN_MEMORY_MB..=launcher_core::MAX_MEMORY_MB).contains(&memory),
        "Choose between {} and {} MB of memory.",
        launcher_core::MIN_MEMORY_MB,
        launcher_core::MAX_MEMORY_MB
    );
    // One JVM argument per line/field token. No shell is ever invoked.
    let jvm_args: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
    ensure!(
        jvm_args
            .iter()
            .all(|a| a.starts_with('-') && !a.chars().any(char::is_control)),
        "Each Java argument must start with a dash"
    );
    Ok(UpdateProfileRequest {
        id: p.id.clone(),
        name: Some(name.trim().into()),
        loader: Some(loader),
        game_version: Some(version.trim().into()),
        memory_mb: Some(memory),
        jvm_args: Some(jvm_args),
        resolution: None,
        clear_resolution: false,
        default_server: target,
        clear_default_server: changed && server.trim().is_empty(),
        java_runtime_override_path: (!java.trim().is_empty()).then(|| java.trim().into()),
        clear_java_runtime_override: java.trim().is_empty(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_history_is_optional_and_bounded() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("import-metadata.json");
        assert_eq!(imported_seconds(root.path()), None);
        std::fs::write(&path, br#"{"playtimeSeconds":7260,"files":[]}"#).unwrap();
        assert_eq!(imported_seconds(root.path()), Some(7260));
        std::fs::write(&path, b"broken").unwrap();
        assert_eq!(imported_seconds(root.path()), None);
        std::fs::File::create(&path)
            .unwrap()
            .set_len(5 * 1024 * 1024)
            .unwrap();
        assert_eq!(imported_seconds(root.path()), None);
    }
    #[test]
    fn failed_mod_copies_leave_no_jar_and_retry_never_overwrites_another_mod() {
        use std::io::{Error, Read};
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(Error::other("source disconnected"))
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let mods = tmp.path().join("mods");
        let target = mods.join("extra.jar");
        assert!(copy_mod(b"partial".as_slice().chain(Broken), &target).is_err());
        assert_eq!(std::fs::read_dir(&mods).unwrap().count(), 0);

        copy_mod(b"complete".as_slice(), &target).unwrap();
        assert!(copy_mod(b"other".as_slice(), &target).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"complete");
        assert_eq!(std::fs::read_dir(&mods).unwrap().count(), 1);
    }

    #[test]
    fn mod_scan_distinguishes_an_unreadable_inventory_from_an_empty_list_and_recovers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let profile = crate::model::sample_profiles().remove(0);
        assert!(mods_at(root, &profile).unwrap().is_empty());
        let inventory = root.join(".pack-mods.json");
        std::fs::write(&inventory, b"truncated").unwrap();
        assert!(mods_at(root, &profile).is_err());

        std::fs::create_dir(root.join("mods")).unwrap();
        std::fs::write(root.join("mods/a.jar.disabled"), b"fixture").unwrap();
        let entries: Vec<_> = [("a", true), ("b", true), ("c", false)].into_iter()
            .map(|(id, optional)| serde_json::json!({
                "name": id.to_uppercase(), "relative": format!("mods/{id}.jar"),
                "optional": optional, "default": false, "enabled": false,
                "download": {"id": id, "kind": "pack_file", "url": "https://example.invalid/", "destination": id}
            })).collect();
        std::fs::write(inventory, serde_json::to_vec(&entries).unwrap()).unwrap();
        let mods = mods_at(root, &profile).unwrap();
        assert_eq!(
            mods.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert!(mods.iter().all(|m| m.optional && !m.enabled));
    }

    fn put_jar(root: &Path, name: &str, manifest: &str, body: &str) {
        use std::io::Write;
        std::fs::create_dir_all(root.join("mods")).unwrap();
        let file = std::fs::File::create(root.join("mods").join(name)).unwrap();
        let mut jar = zip::ZipWriter::new(file);
        jar.start_file(manifest, zip::write::SimpleFileOptions::default())
            .unwrap();
        jar.write_all(body.as_bytes()).unwrap();
        jar.finish().unwrap();
    }

    #[test]
    fn fabric_inspection_uses_enabled_ids_aliases_and_only_the_active_loader() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut profile = crate::model::sample_profiles().remove(0);
        profile.loader = ModLoader::Fabric;
        profile.game_version = "1.21.1".into();
        let jar = |name, body| put_jar(root, name, "fabric.mod.json", body);
        jar(
            "addon.jar",
            r#"{"id":"addon","depends":{"java":">=17","fabricloader":"*","minecraft":">=1.21 <1.22","shared":"*"},"breaks":{"forge":"*","quilt_loader":"*","legacy":"<2"}} "#,
        );
        jar(
            "library.jar.disabled",
            r#"{"id":"lib","provides":["shared"]}"#,
        );
        jar("server.jar", r#"{"id":"shared","environment":"server"}"#);
        let scan = || mods_at(root, &profile).unwrap();
        assert!(scan()[0].issue.as_deref().unwrap().contains("Needs shared"));
        jar("lib.jar", r#"{"id":"lib","provides":["shared"]}"#);
        jar("legacy.jar", r#"{"id":"legacy"}"#);
        assert!(scan().iter().all(|m| m.issue.is_none()));
        jar("duplicate.jar", r#"{"id":"lib"}"#);
        jar("conflict.jar", r#"{"id":"problem","breaks":{"addon":"*"}}"#);
        jar(
            "outdated.jar",
            r#"{"id":"old","depends":{"minecraft":"<1.21"}}"#,
        );
        let files = scan();
        assert_eq!(files.iter().filter(|m| m.issue.is_some()).count(), 4);
        for (file, warning) in [
            ("lib.jar", "copy"),
            ("duplicate.jar", "copy"),
            ("conflict.jar", "addon"),
            ("outdated.jar", "1.21.1"),
        ] {
            let entry = files.iter().find(|m| m.name == file).unwrap();
            assert!(entry.issue.as_deref().unwrap().contains(warning));
        }
    }

    #[test]
    fn embedded_or_unreadable_libraries_do_not_trigger_absence_warnings() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut profile = crate::model::sample_profiles().remove(0);
        profile.loader = ModLoader::Fabric;
        put_jar(
            root,
            "addon.jar",
            "fabric.mod.json",
            r#"{"id":"addon","depends":{"shared":"*"}}"#,
        );
        put_jar(
            root,
            "bundle.jar",
            "fabric.mod.json",
            r#"{"id":"bundle","jars":[{"file":"shared.jar"}]}"#,
        );
        assert!(mods_at(root, &profile)
            .unwrap()
            .iter()
            .all(|m| m.issue.is_none()));
        std::fs::write(root.join("mods/bundle.jar"), b"unreadable").unwrap();
        assert!(mods_at(root, &profile)
            .unwrap()
            .iter()
            .all(|m| m.issue.is_none()));
    }

    #[test]
    fn forge_family_checks_only_client_requirements_and_unconditional_conflicts() {
        for (loader, manifest, required, optional) in [
            (
                ModLoader::Forge,
                "META-INF/mods.toml",
                "mandatory=true",
                "mandatory=false",
            ),
            (
                ModLoader::Neoforge,
                "META-INF/neoforge.mods.toml",
                "type='required'",
                "type='optional'",
            ),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let mut profile = crate::model::sample_profiles().remove(0);
            profile.loader = loader;
            profile.game_version = "1.21.1".into();
            put_jar(
                root,
                "main.jar",
                manifest,
                &format!(
                    r#"
[[mods]]
modId="main"
[[dependencies.main]]
modId="optional"
{optional}
[[dependencies.main]]
modId="server"
side="SERVER"
{required}
[[dependencies.main]]
modId="minecraft"
versionRange="[1.21,1.22)"
{required}
[[dependencies.main]]
modId="shared"
{required}
"#
                ),
            );
            let scan = || mods_at(root, &profile).unwrap();
            assert!(scan()[0].issue.as_deref().unwrap().contains("Needs shared"));
            put_jar(
                root,
                "lib.jar",
                manifest,
                "[[mods]]\nmodId='bundle'\n[[mods]]\nmodId='shared'",
            );
            assert!(scan().iter().all(|m| m.issue.is_none()));
            if profile.loader == ModLoader::Neoforge {
                put_jar(root,"other.jar",manifest,"[[mods]]\nmodId='other'\n[[dependencies.other]]\nmodId='main'\ntype='incompatible'");
                assert!(scan()[0].issue.as_deref().unwrap().contains("main"));
            }
        }
    }

    #[test]
    fn artwork_keeps_original_and_uses_small_tiles_with_legacy_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("pack");
        std::fs::create_dir(&root).unwrap();
        let original = include_bytes!("../assets/winter.jpg");
        save_artwork(&root, original, "jpg").unwrap();
        let details = || details_at(temp.path(), "pack").unwrap();
        let full = details().artwork(false).unwrap().clone();
        let tile = details().artwork(true).unwrap().clone();
        assert_eq!(std::fs::read(&full).unwrap(), original);
        assert_eq!(image::image_dimensions(&tile).unwrap(), (160, 160));
        assert!(save_artwork(&root, b"invalid", "png").is_err());
        assert_eq!(details().artwork(false), Some(&full));
        std::fs::remove_file(tile).unwrap();
        assert_eq!(details().artwork(true), Some(&full));
    }

    #[test]
    fn display_data_is_read_only_and_rejects_escaping_artwork() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("example");
        assert!(details_at(tmp.path(), "example").unwrap().icon.is_none());
        assert!(!root.exists());
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(".desktop.json"), r#"{"icon":"../outside.png"}"#).unwrap();
        std::fs::write(root.join(".memory.json"), r#"{"manualMb":6144}"#).unwrap();
        let details = details_at(tmp.path(), "example").unwrap();
        assert!(details.icon.is_none());
        assert_eq!(details.memory.manual_mb, Some(6144));
        assert!(details_at(tmp.path(), "../example").is_none());
    }

    #[test]
    fn child_rejects_escape_and_links() {
        let root = tempfile::tempdir().unwrap();
        for path in ["../oops", "/tmp/elsewhere", "mods/../../oops", ""] {
            assert!(child(root.path(), Path::new(path)).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/tmp", root.path().join("linked")).unwrap();
            assert!(child(root.path(), Path::new("linked/file")).is_err());
        }
    }
    #[test]
    fn quick_join_edits_are_explicit_and_reversible() {
        let mut p = crate::model::sample_profiles().remove(0);
        let fields = |server: &str| ["Test", "", "", "4096", "", "", server].map(str::to_owned);
        assert!(edit_request(&p, fields("https://example.com")).is_err());
        let r = edit_request(&p, fields("play.example:25570")).unwrap();
        assert_eq!(r.default_server.as_ref().unwrap().port, Some(25570));
        assert!(!r.clear_default_server);
        p.default_server = r.default_server;
        let unchanged = edit_request(&p, fields("play.example:25570")).unwrap();
        assert!(!unchanged.clear_default_server && unchanged.default_server.is_none());
        assert!(edit_request(&p, fields("")).unwrap().clear_default_server);
    }
    #[test]
    fn editor_locks_versions_and_keeps_unrelated_fields() {
        let p = crate::model::sample_profiles().remove(0);
        let r = edit_request(
            &p,
            ["Renamed", "1.20.1", "forge", "6144", "", "-XX:+UseG1GC", ""].map(str::to_owned),
        )
        .unwrap();
        assert_eq!(r.memory_mb, Some(6144));
        for (ram, valid) in [
            ("511", false),
            ("512", true),
            ("32768", true),
            ("32769", false),
        ] {
            assert_eq!(
                edit_request(
                    &p,
                    ["Renamed", "1.20.1", "forge", ram, "", "", ""].map(str::to_owned)
                )
                .is_ok(),
                valid,
                "{ram}"
            );
        }
        assert!(!r.clear_default_server);
        let locked = edit_request(
            &p,
            ["A", "../escape", "invalid", "6144", "", "", ""].map(str::to_owned),
        )
        .unwrap();
        assert_eq!(locked.game_version, Some(p.game_version.clone()));
        assert_eq!(locked.loader, Some(p.loader));
    }
}
