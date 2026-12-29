//! Read-only launcher discovery and transactional, copy-only instance import.
//! Source launch hooks are never executed. Imported jars/worlds remain untrusted.
use super::*;
use crate::profiles::{load_profiles_from_path, profile_data_root};
use rusqlite::{Connection, OpenFlags};

mod modrinth;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImportFormat {
    Prism,
    MultiMc,
    Modrinth,
    CurseForge,
    AtLauncher,
    GdLauncher,
    Ftb,
    Technic,
    Official,
    Mrpack,
    CurseForgeZip,
    PrismZip,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    #[default]
    Copy,
    Move,
    Link,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSource {
    pub id: String,
    pub format: ImportFormat,
    pub path: String,
    pub game_dir: String,
    pub name: String,
    pub game_version: Option<String>,
    /// Human-readable alias when a pinned launchable version is not yet known.
    #[serde(default)]
    pub version_label: Option<String>,
    pub loader: Option<ModLoader>,
    pub loader_version: Option<String>,
    pub memory_mb: Option<u32>,
    pub resolution: Option<shared::ProfileResolution>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub curseforge_files: BTreeMap<String, CurseForgeIdentity>,
    pub java_path: Option<String>,
    pub jvm_args: Vec<String>,
    pub icon_path: Option<String>,
    pub last_played: Option<String>,
    pub playtime_seconds: Option<u64>,
    pub warnings: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FullImportRequest {
    pub source: ImportSource,
    pub name: String,
    #[serde(default)]
    pub mode: ImportMode,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportFile {
    pub source: String,
    pub relative_path: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FullImportPlan {
    pub source: ImportSource,
    pub profile: ProfileSummary,
    pub destination_path: String,
    pub files: Vec<ImportFile>,
    pub total_bytes: u64,
    /// Uncompressed archive entries, including metadata but excluding later downloads.
    #[serde(default)]
    pub archive_contents: Option<ArchiveContents>,
    pub warnings: Vec<String>,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub struct ArchiveContents {
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub profile: ProfileSummary,
    pub destination_path: String,
    pub files_copied: usize,
    pub bytes_copied: u64,
    pub warnings: Vec<String>,
}

fn json(path: impl AsRef<Path>) -> Result<Value> {
    let p = path.as_ref();
    ensure!(
        fs::metadata(p)?.len() <= 16 * 1024 * 1024,
        "launcher metadata exceeds 16 MiB"
    );
    serde_json::from_slice(&fs::read(p)?)
        .with_context(|| format!("invalid metadata {}", p.display()))
}
fn string(v: &Value, pointers: &[&str]) -> Option<String> {
    pointers.iter().find_map(|p| {
        v.pointer(p)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    })
}
fn number(v: &Value, pointers: &[&str]) -> Option<u64> {
    pointers.iter().find_map(|p| {
        v.pointer(p)
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
    })
}
fn base(path: &Path, format: ImportFormat) -> ImportSource {
    let game = ["minecraft", ".minecraft", "instance"]
        .iter()
        .map(|s| path.join(s))
        .find(|p| p.is_dir())
        .unwrap_or_else(|| path.to_owned());
    let id = format!(
        "{:x}",
        Sha256::digest(format!("{format:?}:{}", path.display()).as_bytes())
    );
    ImportSource {
        id,
        format,
        path: display_path(path),
        game_dir: display_path(&game),
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        game_version: None,
        version_label: None,
        loader: None,
        loader_version: None,
        memory_mb: None,
        resolution: None,
        curseforge_files: Default::default(),
        java_path: None,
        jvm_args: vec![],
        icon_path: find_import_icon_path(path),
        last_played: None,
        playtime_seconds: None,
        warnings: vec![],
    }
}
fn args(source: &mut ImportSource, text: Option<String>) {
    if let Some(text) = text {
        match shell_words::split(&text) {
            Ok(a) => source.jvm_args = a,
            Err(_) => source
                .warnings
                .push("Some custom Java settings couldn’t be read and were skipped.".into()),
        }
    }
}
fn loader(source: &mut ImportSource, name: Option<String>, version: Option<String>) {
    if let Some(n) = name {
        source.loader = parse_mod_loader(n.split('-').next().unwrap_or(&n));
        source.loader_version = version.or_else(|| n.split_once('-').map(|(_, s)| s.to_owned()));
    }
}
fn icon(source: &mut ImportSource, value: Option<String>) {
    if let Some(i) = value {
        let p = Path::new(&source.path).join(i);
        // Never follow an icon reference outside its instance, including absolute paths.
        if let (Ok(p), Ok(root)) = (p.canonicalize(), Path::new(&source.path).canonicalize()) {
            if p.starts_with(root) && p.is_file() {
                source.icon_path = Some(display_path(&p));
            }
        }
    }
}

/// Inspect a manually chosen instance, launcher data folder, SQLite database, or archive.
/// Official custom profiles stay distinct; built-in shared-directory defaults collapse.
pub fn inspect_source(path: &Path) -> Result<Vec<ImportSource>> {
    let path = path
        .canonicalize()
        .with_context(|| format!("source missing {}", path.display()))?;
    if path.is_file()
        && path.file_name().is_some_and(|n| {
            matches!(
                n.to_str(),
                Some(
                    "instance.cfg"
                        | "mmc-pack.json"
                        | "instance.json"
                        | "minecraftinstance.json"
                        | "profile.json"
                        | "launcher_profiles.json"
                        | "launcher_profiles_microsoft_store.json"
                        | "config.json"
                )
            )
        })
    {
        return inspect_source(path.parent().context("metadata has no parent")?);
    }
    if path.is_file() && path.file_name().is_some_and(|n| n == "installedPacks") {
        return technic_registry(path.parent().context("missing Technic root")?);
    }
    if path.is_file() {
        return if path.extension().is_some_and(|s| s == "db" || s == "sqlite") {
            read_modrinth_db(&path)
        } else {
            inspect_archive(&path).map(|s| vec![s])
        };
    }
    if path.join("installedPacks").is_file() {
        return technic_registry(&path);
    }
    for db in ["app.db", "theseus.db"] {
        if path.join(db).is_file() {
            return read_modrinth_db(&path.join(db));
        }
    }
    if path.join("launcher_profiles.json").is_file()
        || path
            .join("launcher_profiles_microsoft_store.json")
            .is_file()
    {
        return official(&path);
    }
    if path.join("mmc-pack.json").is_file() || path.join("instance.cfg").is_file() {
        let mut s = base(&path, ImportFormat::Prism);
        if let Some(pack) = read_mmc_pack(&path) {
            if let Some(cs) = pack.get("components").and_then(Value::as_array) {
                for c in cs {
                    let uid = c.get("uid").and_then(Value::as_str).unwrap_or_default();
                    let v = c.get("version").and_then(Value::as_str).map(str::to_owned);
                    if uid == "net.minecraft" {
                        s.game_version = v;
                    } else {
                        let l = match uid {
                            "net.fabricmc.fabric-loader" => Some(ModLoader::Fabric),
                            "org.quiltmc.quilt-loader" => Some(ModLoader::Quilt),
                            "net.minecraftforge" => Some(ModLoader::Forge),
                            "net.neoforged" => Some(ModLoader::Neoforge),
                            _ => None,
                        };
                        if l.is_some() {
                            s.loader = l;
                            s.loader_version = v;
                        }
                    }
                }
            }
        }
        let cfg = fs::read_to_string(path.join("instance.cfg")).unwrap_or_default();
        let values: BTreeMap<_, _> = cfg
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim()))
            .collect();
        if let Some(name) = values.get("name") {
            s.name = (*name).into();
        }
        if values.get("OverrideWindow") == Some(&"true")
            && values.get("LaunchMaximized") != Some(&"true")
        {
            s.resolution = values
                .get("MinecraftWinWidth")
                .and_then(|w| w.parse().ok())
                .zip(
                    values
                        .get("MinecraftWinHeight")
                        .and_then(|h| h.parse().ok()),
                )
                .map(|(width, height)| shared::ProfileResolution { width, height });
        }
        if values.get("OverrideMemory") == Some(&"true") {
            s.memory_mb = values.get("MaxMemAlloc").and_then(|v| v.parse().ok());
        }
        if values.get("OverrideJavaLocation") == Some(&"true") {
            s.java_path = values.get("JavaPath").map(|v| (*v).into());
        }
        if values.get("OverrideJavaArgs") == Some(&"true") {
            args(&mut s, values.get("JvmArgs").map(|v| (*v).into()));
        }
        s.playtime_seconds = values.get("totalTimePlayed").and_then(|v| v.parse().ok());
        s.last_played = values.get("lastLaunchTime").map(|v| (*v).into());
        icon(&mut s, values.get("iconKey").map(|v| format!("{v}.png")));
        s.loader.get_or_insert(ModLoader::Vanilla);
        return Ok(vec![s]);
    }
    if path.join("profile.json").is_file() {
        let v = json(path.join("profile.json"))?;
        ensure!(
            v.pointer("/metadata/game_version").is_some(),
            "Unrecognized Modrinth profile.json"
        );
        let mut s = base(&path, ImportFormat::Modrinth);
        s.game_dir = display_path(&path);
        s.name = string(&v, &["/metadata/name"]).unwrap_or(s.name);
        s.game_version = string(&v, &["/metadata/game_version"]);
        loader(
            &mut s,
            string(&v, &["/metadata/loader"]),
            string(&v, &["/metadata/loader_version/id"]),
        );
        s.memory_mb = number(&v, &["/memory/maximum"]).and_then(|n| n.try_into().ok());
        s.java_path = string(&v, &["/java/override_version/path"]);
        s.jvm_args = v
            .pointer("/java/extra_arguments")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        s.last_played = string(&v, &["/metadata/last_played"]);
        s.playtime_seconds = number(&v, &["/metadata/submitted_time_played"])
            .unwrap_or(0)
            .checked_add(number(&v, &["/metadata/recent_time_played"]).unwrap_or(0));
        icon(&mut s, string(&v, &["/metadata/icon"]));
        s.warnings
            .push("Custom startup commands and environment settings stay in Modrinth.".into());
        return Ok(vec![s]);
    }
    if path.join("minecraftinstance.json").is_file() {
        let v = json(path.join("minecraftinstance.json"))?;
        let mut s = base(&path, ImportFormat::CurseForge);
        s.name = string(&v, &["/name"]).unwrap_or(s.name);
        s.game_version = string(&v, &["/gameVersion", "/baseModLoader/minecraftVersion"]);
        loader(
            &mut s,
            string(&v, &["/baseModLoader/name"]),
            string(
                &v,
                &["/baseModLoader/forgeVersion", "/baseModLoader/version"],
            ),
        );
        s.curseforge_files = curseforge_files(&v);
        s.memory_mb = number(&v, &["/allocatedMemory"]).and_then(|n| n.try_into().ok());
        s.java_path = string(&v, &["/javaPath"]);
        args(&mut s, string(&v, &["/javaArgsOverride"]));
        s.last_played = string(&v, &["/lastPlayed"]);
        icon(&mut s, string(&v, &["/profileImagePath"]));
        return Ok(vec![s]);
    }
    if path.join("instance.json").is_file() {
        let v = json(path.join("instance.json"))?;
        let format = if v.get("game_configuration").is_some() {
            ImportFormat::GdLauncher
        } else if v.get("launcher").is_some() {
            ImportFormat::AtLauncher
        } else if v.get("mcVersion").is_some() {
            ImportFormat::Ftb
        } else {
            bail!("Unrecognized instance.json schema; no import was attempted")
        };
        let mut s = base(&path, format.clone());
        s.name = string(&v, &["/launcher/name", "/name"]).unwrap_or(s.name);
        match format {
            ImportFormat::GdLauncher => {
                s.game_version = string(&v, &["/game_configuration/version/release"]);
                if let Some(l) = v
                    .pointer("/game_configuration/version/modloaders")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                {
                    loader(&mut s, string(l, &["/type"]), string(l, &["/version"]));
                }
                s.memory_mb = number(&v, &["/game_configuration/memory/max_mb"])
                    .and_then(|n| n.try_into().ok());
                s.java_path = string(&v, &["/game_configuration/java_override/Path"]);
                args(&mut s, string(&v, &["/game_configuration/extra_java_args"]));
                s.playtime_seconds = number(&v, &["/seconds_played"]);
                s.last_played = string(&v, &["/last_played"]);
                icon(&mut s, string(&v, &["/icon"]));
            }
            ImportFormat::AtLauncher => {
                s.game_version = string(&v, &["/inheritsFrom", "/id"]);
                loader(
                    &mut s,
                    string(&v, &["/launcher/loaderVersion/type"]),
                    string(&v, &["/launcher/loaderVersion/version"]),
                );
                s.memory_mb = number(&v, &["/launcher/maximumMemory", "/launcher/requiredMemory"])
                    .and_then(|n| n.try_into().ok());
                s.java_path = string(&v, &["/launcher/javaPath"]);
                args(&mut s, string(&v, &["/launcher/javaArguments"]));
                s.last_played = string(&v, &["/launcher/lastPlayed"]);
            }
            ImportFormat::Ftb => {
                s.game_version = string(&v, &["/mcVersion"]);
                loader(&mut s, string(&v, &["/modLoader"]), None);
                if s.loader.is_none() {
                    for metadata in [".ftbapp/version.json", "version.json"] {
                        if !path.join(metadata).is_file() {
                            continue;
                        }
                        let old = json(path.join(metadata))?;
                        if let Some(targets) = old.get("targets").and_then(Value::as_array) {
                            for target in targets {
                                let name = string(target, &["/name"]);
                                let kind = name
                                    .as_deref()
                                    .and_then(|n| parse_mod_loader(&n.to_ascii_lowercase()));
                                if kind.is_some_and(|k| k != ModLoader::Vanilla) {
                                    loader(&mut s, name, string(target, &["/version"]));
                                    break;
                                }
                            }
                        }
                        if s.loader.is_some() {
                            break;
                        }
                    }
                }
                s.memory_mb =
                    number(&v, &["/memory", "/recMemory"]).and_then(|n| n.try_into().ok());
                s.java_path = string(&v, &["/jrePath"]);
                args(&mut s, string(&v, &["/jvmArgs"]));
                s.playtime_seconds = number(&v, &["/totalPlayTime"]).map(|n| n / 1000);
                s.last_played = v.get("lastPlayed").map(Value::to_string);
            }
            _ => unreachable!(),
        }
        s.loader.get_or_insert(ModLoader::Vanilla);
        s.warnings
            .push("Accounts and custom launch commands stay in the original launcher.".into());
        return Ok(vec![s]);
    }
    if path.join("config.json").is_file() {
        let mut v = json(path.join("config.json"))?;
        if let Some(a) = v.get("modloader").and_then(Value::as_array).cloned() {
            v["loader"] = serde_json::json!({"loaderType":a.first(),"mcVersion":a.get(1),"loaderVersion":a.get(2),"projectID":a.get(3),"fileID":a.get(4),"source":a.get(5)});
        }
        ensure!(
            v.pointer("/loader/mcVersion").is_some(),
            "Not a recognized GDLauncher legacy instance"
        );
        let mut s = base(&path, ImportFormat::GdLauncher);
        s.name = string(&v, &["/name"]).unwrap_or(s.name);
        s.game_version = string(&v, &["/loader/mcVersion"]);
        loader(
            &mut s,
            string(&v, &["/loader/loaderType"]),
            string(&v, &["/loader/loaderVersion"]),
        );
        s.playtime_seconds = number(&v, &["/timePlayed"]).map(|n| n * 60);
        return Ok(vec![s]);
    }
    if path.join("bin/version.json").is_file() || path.join("bin/modpack.jar").is_file() {
        let mut s = base(&path, ImportFormat::Technic);
        let parsed = if path.join("bin/version.json").is_file() {
            technic_modloader_from_version_json(&fs::read_to_string(path.join("bin/version.json"))?)
        } else {
            let mut jar = zip::ZipArchive::new(fs::File::open(path.join("bin/modpack.jar"))?)?;
            let version = if let Ok(f) = jar.by_name("version.json") {
                ensure!(f.size() <= 16 * 1024 * 1024, "Technic metadata too large");
                Some(serde_json::from_reader::<_, Value>(f)?)
            } else {
                None
            };
            if let Some(v) = version {
                technic_modloader_from_version_json(&serde_json::to_string(&v)?)
            } else {
                technic_modloader_from_legacy_modpack_jar(&mut jar)
            }
        }?;
        s.game_version = parsed.0;
        s.loader = Some(parsed.1);
        s.loader_version = parsed.2;
        if s.game_version.is_none() {
            s.warnings
                .push("Technic did not save the Minecraft version this pack needs.".into());
        }
        return Ok(vec![s]);
    }
    bail!("No supported launcher metadata found in {}", path.display())
}

fn technic_registry(root: &Path) -> Result<Vec<ImportSource>> {
    let registry = json(root.join("installedPacks"))?;
    let packs = registry
        .get("installedPacks")
        .and_then(Value::as_object)
        .context("Invalid Technic installedPacks registry")?;
    let mut sources = vec![];
    for (slug, pack) in packs {
        let directory =
            string(pack, &["/directory"]).unwrap_or_else(|| format!("%MODPACKS%/{slug}"));
        let normalized = directory.replace('\\', "/");
        let path = if let Some(rest) = normalized.strip_prefix("%MODPACKS%") {
            root.join("modpacks").join(rest.trim_start_matches('/'))
        } else {
            let p = PathBuf::from(&normalized);
            if p.is_absolute() {
                p
            } else {
                root.join(p)
            }
        };
        // Do not recurse into another registry; only inspect concrete Technic instances.
        if !(path.join("bin/version.json").is_file() || path.join("bin/modpack.jar").is_file()) {
            continue;
        }
        if let Ok(mut found) = inspect_source(&path) {
            for source in &mut found {
                source.name =
                    string(pack, &["/displayName", "/name"]).unwrap_or_else(|| slug.clone());
            }
            sources.extend(found);
        }
    }
    Ok(sources)
}

// Successful lookups are reused for this launch, without writing into the source.
static OFFICIAL_IMPORT_MANIFEST: OnceLock<Value> = OnceLock::new();

fn official_manifest() -> Result<Value> {
    if let Some(manifest) = OFFICIAL_IMPORT_MANIFEST.get() {
        return Ok(manifest.clone());
    }
    // Discovery runs on the service's blocking worker. A private runtime also
    // allows library callers already inside a runtime to inspect safely.
    let manifest = std::thread::spawn(|| -> Result<Value> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let client = metadata_http_client_with_timeout(Duration::from_secs(5))?;
                let mut response = client
                    .get(VERSION_MANIFEST_URL)
                    .send()
                    .await?
                    .error_for_status()?;
                let mut body = Vec::new();
                while let Some(chunk) = response.chunk().await? {
                    ensure!(
                        body.len().saturating_add(chunk.len()) <= 16 * 1024 * 1024,
                        "Minecraft version manifest exceeds 16 MiB"
                    );
                    body.extend_from_slice(&chunk);
                }
                Ok(serde_json::from_slice::<Value>(&body)?)
            })
    })
    .join()
    .map_err(|_| anyhow!("Minecraft manifest lookup failed"))??;
    let _ = OFFICIAL_IMPORT_MANIFEST.set(manifest.clone());
    Ok(manifest)
}

fn official_alias(version: &str) -> Option<(&'static str, &'static str)> {
    match version {
        "latest-release" => Some(("release", "Latest release")),
        "latest-snapshot" => Some(("snapshot", "Latest snapshot")),
        _ => None,
    }
}

fn official_latest(manifest: &Value, key: &str) -> Option<String> {
    string(manifest, &[&format!("/latest/{key}")]).filter(|v| looks_like_minecraft_version(v))
}

fn official(path: &Path) -> Result<Vec<ImportSource>> {
    official_with_manifest(path, || official_manifest().ok())
}

fn official_with_manifest(
    path: &Path,
    mut fetch_manifest: impl FnMut() -> Option<Value>,
) -> Result<Vec<ImportSource>> {
    // At most one network attempt per inspection, even if it fails.
    let mut fetched_manifest: Option<Option<Value>> = None;
    let metadata = [
        "launcher_profiles.json",
        "launcher_profiles_microsoft_store.json",
    ]
    .iter()
    .map(|p| path.join(p))
    .find(|p| p.is_file())
    .context("missing official profiles")?;
    let v = json(metadata)?;
    let profiles = v
        .get("profiles")
        .and_then(Value::as_object)
        .context("missing official profiles map")?;
    let mut out = vec![];
    let mut default_profile: Option<(bool, ImportSource)> = None;
    for (id, p) in profiles {
        let mut s = base(path, ImportFormat::Official);
        s.id.push_str(&format!(":{id}"));
        let kind = string(p, &["/type"]).unwrap_or_default();
        let alias = official_alias(&kind);
        s.name = string(p, &["/name"]).unwrap_or_else(|| {
            alias
                .map(|(_, label)| label.to_owned())
                .unwrap_or_else(|| "Minecraft".into())
        });
        let requested = string(p, &["/lastVersionId"]).or_else(|| alias.map(|_| kind.clone()));
        let alias_key = requested.as_deref().and_then(official_alias);
        let version = if let Some((key, label)) = alias_key {
            s.version_label = Some(label.into());
            // Prefer the source's offline metadata; fetch only missing/invalid aliases.
            // Pin the result now so preview and import use exactly the same version.
            [
                "version_manifest_v2.json",
                "version_manifest.json",
                "versions/version_manifest_v2.json",
                "versions/version_manifest.json",
            ]
            .iter()
            .filter_map(|name| json(path.join(name)).ok())
            .find_map(|manifest| official_latest(&manifest, key))
            .or_else(|| {
                fetched_manifest
                    .get_or_insert_with(&mut fetch_manifest)
                    .as_ref()
                    .and_then(|manifest| official_latest(manifest, key))
            })
        } else {
            requested
        };
        s.game_version = version.clone().filter(|v| looks_like_minecraft_version(v));
        if let Some(version) = version {
            ensure_safe_path_segment(&version, "official version id")?;
            let version_path = path
                .join("versions")
                .join(&version)
                .join(format!("{version}.json"));
            if let Ok(v) = json(version_path) {
                s.game_version = string(&v, &["/inheritsFrom"]).or(s.game_version);
                if let Some(libs) = v.get("libraries").and_then(Value::as_array) {
                    for l in libs {
                        if let Some(n) = l.get("name").and_then(Value::as_str) {
                            let parts: Vec<_> = n.split(':').collect();
                            if parts.len() >= 3 {
                                let kind = match parts[0] {
                                    "net.fabricmc" if parts[1] == "fabric-loader" => Some("fabric"),
                                    "org.quiltmc" if parts[1] == "quilt-loader" => Some("quilt"),
                                    "net.minecraftforge" if parts[1] == "forge" => Some("forge"),
                                    "net.neoforged" => Some("neoforge"),
                                    _ => None,
                                };
                                if let Some(k) = kind {
                                    let mc = s.game_version.clone();
                                    loader(
                                        &mut s,
                                        Some(k.into()),
                                        Some(if k == "forge" {
                                            parts[2]
                                                .strip_prefix(&format!(
                                                    "{}-",
                                                    mc.as_deref().unwrap_or_default()
                                                ))
                                                .unwrap_or(parts[2])
                                                .into()
                                        } else {
                                            parts[2].into()
                                        }),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        s.loader.get_or_insert(ModLoader::Vanilla);
        if let Some(dir) = string(p, &["/gameDir"]) {
            let dir = PathBuf::from(dir);
            s.game_dir = display_path(&if dir.is_absolute() {
                dir
            } else {
                path.join(dir)
            });
        }
        s.resolution = p
            .get("resolution")
            .and_then(|r| serde_json::from_value(r.clone()).ok());
        s.java_path = string(p, &["/javaDir"]);
        args(&mut s, string(p, &["/javaArgs"]));
        s.last_played = string(p, &["/lastUsed"]);
        if alias.is_some() && string(p, &["/gameDir"]).is_none() {
            // These built-ins share one .minecraft tree. Keep it discoverable
            // once, unselected like other sources, rather than importing it twice.
            s.name = "Minecraft (default)".into();
            s.warnings.push(
                "This copy includes worlds and settings shared by your Minecraft installations."
                    .into(),
            );
            let is_release = kind == "latest-release";
            if default_profile
                .as_ref()
                .is_none_or(|(release, _)| is_release && !release)
            {
                default_profile = Some((is_release, s));
            }
        } else {
            out.push(s);
        }
    }
    if let Some((_, source)) = default_profile {
        out.push(source);
    }
    Ok(out)
}

fn read_modrinth_db(path: &Path) -> Result<Vec<ImportSource>> {
    // Work on a private snapshot, including WAL. Never create SHM, checkpoint or migrate the source.
    let tmp = tempfile::tempdir()?;
    let dst = tmp.path().join("snapshot.db");
    fs::copy(path, &dst)?;
    for suffix in ["-wal", "-shm"] {
        let original = PathBuf::from(format!("{}{suffix}", path.display()));
        if original.is_file() {
            fs::copy(
                original,
                PathBuf::from(format!("{}{suffix}", dst.display())),
            )?;
        }
    }
    let db = Connection::open_with_flags(&dst, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let current: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='instances')",
        [],
        |r| r.get(0),
    )?;
    let query = if current {
        "SELECT i.path,i.name,c.game_version,c.loader,c.loader_version,i.icon_path,i.last_played,i.submitted_time_played+i.recent_time_played,i.id FROM instances i LEFT JOIN instance_content_sets c ON c.id=i.applied_content_set_id"
    } else {
        "SELECT path,name,game_version,mod_loader,mod_loader_version,icon_path,last_played,submitted_time_played+recent_time_played,path FROM profiles"
    };
    let mut stmt = db
        .prepare(query)
        .context("unsupported Modrinth database schema")?;
    let mut rows = stmt.query([])?;
    let mut out = vec![];
    let root = path.parent().context("missing database parent")?;
    while let Some(r) = rows.next()? {
        let relative: String = r.get(0)?;
        let p = PathBuf::from(&relative);
        let game = if p.is_absolute() {
            p
        } else {
            root.join("profiles").join(&p)
        };
        let mut s = base(&game, ImportFormat::Modrinth);
        s.game_dir = display_path(&game);
        s.path = display_path(&game);
        s.name = r.get(1)?;
        s.game_version = r.get(2)?;
        loader(&mut s, r.get(3)?, r.get(4)?);
        icon(&mut s, r.get(5)?);
        s.last_played = r.get::<_, Option<i64>>(6)?.map(|n| n.to_string());
        s.playtime_seconds = r.get(7)?;
        let key: String = r.get(8)?;
        if current {
            if let Ok(text)=db.query_row("SELECT json(overrides) FROM instance_launch_overrides WHERE instance_id=?1",[&key],|r|r.get::<_,String>(0)) {
                if let Ok(v)=serde_json::from_str::<Value>(&text) { s.memory_mb=number(&v,&["/memory/maximum"]).and_then(|n|n.try_into().ok()); s.java_path=string(&v,&["/java_path"]); s.jvm_args=v.get("extra_launch_args").and_then(Value::as_array).map(|a|a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(); }
            }
        } else if let Ok((memory,java,arguments))=db.query_row("SELECT override_mc_memory_max,override_java_path,json(override_extra_launch_args) FROM profiles WHERE path=?1",[&relative],|r|Ok((r.get::<_,Option<u32>>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?))) {
            s.memory_mb=memory; s.java_path=java; s.jvm_args=arguments.and_then(|a|serde_json::from_str::<Vec<String>>(&a).ok()).unwrap_or_default();
        }
        s.warnings.push(
            "Close Modrinth before copying so the pack stays unchanged during import.".into(),
        );
        out.push(s);
    }
    Ok(out)
}

/// OS-specific data roots. A portable install can be selected explicitly.
pub fn default_source_roots() -> Vec<PathBuf> {
    let mut roots = default_import_roots();
    for key in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "THESEUS_CONFIG_DIR"] {
        if let Some(v) = env::var_os(key) {
            roots.push(v.into());
        }
    }
    if let Some(home) = env::var_os("HOME") {
        let h = PathBuf::from(home);
        roots.extend([
            h.join(".local/share"),
            h.join(".config"),
            h.join("Library/Application Support"),
            h.join("Documents"),
            h.join(".var/app"),
            h.join(".var/app/org.prismlauncher.PrismLauncher/data"),
            h.join(".var/app/com.modrinth.ModrinthApp/data"),
            h.join(".var/app/com.atlauncher.ATLauncher/data"),
            h.join(".var/app/org.multimc.MultiMC/data"),
        ]);
    }
    roots.sort();
    roots.dedup();
    roots
}

/// Discovery is best effort. Select a source manually to see precise schema errors.
pub fn scan_sources_in_roots(
    roots: impl IntoIterator<Item = PathBuf>,
) -> Result<Vec<ImportSource>> {
    let mut out = BTreeMap::new();
    let mut visited = BTreeSet::new();
    let mut visit = |path: &Path, multimc: bool| {
        if !visited.insert(path.to_owned()) {
            return;
        }
        let Ok(sources) = inspect_source(path) else {
            return;
        };
        let database =
            path.is_file() || path.join("app.db").is_file() || path.join("theseus.db").is_file();
        for mut source in sources {
            if multimc && source.format == ImportFormat::Prism {
                source.format = ImportFormat::MultiMc;
            }
            // Modrinth upgrades can leave a stale profile.json alongside a live database record.
            if source.format == ImportFormat::Modrinth && !database {
                out.entry(source.id.clone()).or_insert(source);
            } else {
                out.insert(source.id.clone(), source);
            }
        }
    };
    for root in roots {
        let mut locations = vec![root.clone()];
        for p in [
            "PrismLauncher/instances",
            "prismlauncher/instances",
            "MultiMC/instances",
            "multimc/instances",
            "ModrinthApp",
            "com.modrinth.theseus",
            "com.modrinth.ModrinthApp",
            "com.atlauncher.ATLauncher/instances",
            "modrinth-app",
            "ModrinthApp/profiles",
            "com.modrinth.theseus/profiles",
            "modrinth-app/profiles",
            "com.modrinth.ModrinthApp/profiles",
            "profiles",
            ".minecraft",
            "minecraft",
            "CurseForge/minecraft/Instances",
            "curseforge/minecraft/Instances",
            "ATLauncher/instances",
            "atlauncher/instances",
            "GDLauncher/instances",
            "gdlauncher_next/instances",
            "GDLauncher_next/instances",
            "gdlauncher_carbon/data/instances",
            ".ftba/instances",
            ".ftb/instances",
            "FTBA/instances",
            "ftb-app/instances",
            ".technic",
            "technic",
            ".technic/modpacks",
            "technic/modpacks",
        ] {
            locations.push(root.join(p));
        }
        for override_file in [
            root.join("gdlauncher_carbon/runtime_path_override"),
            root.join("runtime_path_override"),
        ] {
            if let Ok(path) = fs::read_to_string(override_file) {
                let p = PathBuf::from(path.trim());
                if p.is_absolute() {
                    locations.push(p.join("instances"));
                }
            }
        }
        for location in locations {
            let multimc = location
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("multimc");
            visit(&location, multimc);
            if let Ok(entries) = fs::read_dir(&location) {
                for entry in entries.flatten() {
                    if entry.file_type().is_ok_and(|ty| ty.is_dir()) {
                        visit(&entry.path(), multimc);
                    }
                }
            }
        }
    }
    Ok(out.into_values().collect())
}

fn is_archive(format: &ImportFormat) -> bool {
    matches!(
        format,
        ImportFormat::Mrpack | ImportFormat::CurseForgeZip | ImportFormat::PrismZip
    )
}
fn checked_relative(text: &str) -> Result<PathBuf> {
    ensure!(
        !text.is_empty() && !text.contains('\\') && !text.contains(':') && !text.contains('\0'),
        "unsafe relative path {text}"
    );
    let p = PathBuf::from(text);
    ensure!(
        p.components().all(|c| matches!(c, Component::Normal(_))),
        "unsafe relative path {text}"
    );
    Ok(p)
}
fn hash_file_checked(path: &Path, check: &mut impl FnMut() -> Result<()>) -> Result<String> {
    hash_import_file(path, false, check)
}
fn hash_import_file(
    path: &Path,
    managed: bool,
    check: &mut impl FnMut() -> Result<()>,
) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut object_hash = managed.then(sha2::Sha512::new);
    let mut buffer = [0u8; 65536];
    loop {
        check()?;
        let n = f.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        if let Some(object_hash) = &mut object_hash {
            object_hash.update(&buffer[..n]);
        }
    }
    if let Some(object_hash) = object_hash {
        let actual = format!("{:x}", object_hash.finalize());
        ensure!(
            path.file_name().is_some_and(|name| name == actual.as_str()),
            "A shared Modrinth file has changed. Repair this pack in Modrinth and try again."
        );
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn blocked_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        "accounts.json"
            | "launcher_accounts.json"
            | "launcher_msa_credentials.bin"
            | "launcher_profiles.json"
            | "launcher_profiles_microsoft_store.json"
            | "usercache.json"
            | "session.lock"
            | "instance.cfg"
            | "mmc-pack.json"
            | "instance.json"
            | "minecraftinstance.json"
            | ".lock"
            | ".ds_store"
    ) || n.contains("access_token")
        || n.contains("accesstoken")
        || n.contains("refresh_token")
        || n.ends_with(".key")
        || n.ends_with(".pem")
}
fn excluded_root(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "config.json"
            | "profile.json"
            | "import-metadata.json"
            | "imported-mods.json"
            | "packinfo.json"
            | ".theboys"
            | "assets"
            | "libraries"
            | "versions"
            | "runtime"
            | "runtimes"
            | "natives"
            | "bin"
            | "logs"
            | "crash-reports"
            | ".git"
            | ".ftbapp"
            | ".modrinth"
            | ".technic"
            | ".launcher"
            | "launcher"
            | "cache"
            | "caches"
            | ".cache"
            | "installers"
    )
}
fn collect_files(
    root: &Path,
    dir: &Path,
    modrinth: bool,
    files: &mut Vec<ImportFile>,
    warnings: &mut Vec<String>,
    check: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    check()?;
    let relative = dir.strip_prefix(root)?;
    ensure!(
        relative.components().count() < 128,
        "source directory nesting exceeds 128"
    );
    for entry in fs::read_dir(dir)? {
        check()?;
        let entry = entry?;
        let p = entry.path();
        let ty = entry.file_type()?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if blocked_name(&name) || (dir == root && excluded_root(&name)) {
            continue;
        }
        let path = p.strip_prefix(root)?;
        let object = if modrinth && ty.is_symlink() {
            modrinth::object(root, path)
        } else {
            None
        };
        if ty.is_symlink() && object.is_none() {
            // Skipping even one region or mod can make a world unsafe to open.
            let folder = path
                .iter()
                .next()
                .and_then(|part| part.to_str())
                .unwrap_or("");
            if folder.eq_ignore_ascii_case("mods") || folder.eq_ignore_ascii_case("saves") {
                bail!(
                    "This pack uses linked mods or world files. Make a separate copy with the actual files in place of links, then import that copy. Found a link at {}.",
                    path.display()
                );
            }
            warnings.push(format!(
                "Skipped symbolic link {}. Copy its target into the instance first if needed.",
                path.display()
            ));
            continue;
        }
        if ty.is_dir() {
            collect_files(root, &p, modrinth, files, warnings, check)?;
        } else if ty.is_file() || object.is_some() {
            ensure!(
                files.len() < 1_000_000,
                "instance exceeds one million files"
            );
            let mut rel = display_path(path);
            if rel.starts_with("disabledmods/") {
                rel = format!("mods/{}.disabled", &rel[13..]);
            }
            checked_relative(&rel)?;
            let data = object.as_deref().unwrap_or(&p);
            files.push(ImportFile {
                source: display_path(&p),
                relative_path: rel,
                bytes: fs::metadata(data)?.len(),
                sha256: hash_import_file(data, object.is_some(), check)?,
            });
        } else {
            bail!("special files cannot be imported {}", p.display());
        }
    }
    Ok(())
}

// Treat heap flags as settings. Passing them through would override automatic
// memory selection and fail profile validation before the pack can be copied.
fn heap_mb(value: &str) -> Option<u32> {
    let value = value.to_ascii_lowercase();
    let mb = if let Some(g) = value.strip_suffix('g') {
        g.parse::<u32>().ok()?.checked_mul(1024)?
    } else {
        value.strip_suffix('m')?.parse().ok()?
    };
    (MIN_MEMORY_MB..=MAX_MEMORY_MB).contains(&mb).then_some(mb)
}

/// Dry run. No source or destination writes, network requests or account migration.
/// Duplicate names allocate a new suffix, existing destination content is never merged.
pub fn plan_import(
    request: FullImportRequest,
    directories: &LauncherDirectories,
) -> Result<FullImportPlan> {
    plan_import_in_batch(request, directories, &BTreeSet::new(), || Ok(()))
}

/// Reserve a unique destination before hashing the files. The caller adds each
/// successful plan's profile ID to the batch and can interrupt long checks.
pub fn plan_import_in_batch(
    request: FullImportRequest,
    directories: &LauncherDirectories,
    reserved_ids: &BTreeSet<String>,
    mut check: impl FnMut() -> Result<()>,
) -> Result<FullImportPlan> {
    check()?;
    ensure!(
        request.mode == ImportMode::Copy,
        "Only copying is supported to protect your original pack."
    );
    let name = request.name.trim();
    ensure!(!name.is_empty(), "Choose a name for the imported instance");
    ensure!(name.len() <= 200, "instance name is too long");
    let mut source = request.source;
    let mut heap = None;
    source.jvm_args.retain(|arg| {
        let arg = arg.trim();
        if let Some(value) = arg.strip_prefix("-Xmx") {
            heap = heap_mb(value);
            false
        } else {
            !arg.starts_with("-Xms")
        }
    });
    source.memory_mb = source.memory_mb.filter(|mb| *mb != 0).or(heap);
    let version = source.game_version.as_ref().filter(|v| !v.is_empty())
        .context("We couldn’t find this pack’s Minecraft version. Open it in the original launcher and try again.")?;
    let kind = source
        .loader
        .clone()
        .context("We couldn’t identify the mod loader this pack needs.")?;
    if kind != ModLoader::Vanilla {
        let pin = source
            .loader_version
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .context("This pack is missing its exact mod loader version. A different version could break it.")?;
        ensure_safe_path_segment(pin, "imported loader version")?;
    }
    let mut id = profile_id_from_name(name);
    let base_id = id.clone();
    let profiles_path = Path::new(&directories.config_dir).join("profiles.json");
    let existing = if profiles_path.is_file() {
        load_profiles_from_path(&profiles_path)?
    } else {
        vec![]
    };
    let mut suffix = 2;
    while reserved_ids.contains(&id)
        || profile_data_dir(directories, &id)?.exists()
        || existing.iter().any(|p| p.id == id)
    {
        check()?;
        id = format!("{base_id}-{suffix}");
        suffix += 1;
    }
    let name = if suffix == 2 {
        name.to_owned()
    } else {
        format!("{name} ({})", suffix - 1)
    };
    let dest = profile_data_dir(directories, &id)?;
    let source_root = Path::new(&source.game_dir).canonicalize()?;
    // Resolve a not-yet-existing destination through its nearest existing ancestor.
    let target = absolute_resolved(&dest)?;
    ensure!(
        !target.starts_with(&source_root) && !source_root.starts_with(&target),
        "source and destination overlap"
    );
    let mut warnings = source.warnings.clone();
    let mut files = vec![];
    let mut archive_contents = None;
    if is_archive(&source.format) {
        archive_contents = Some(validate_archive(Path::new(&source.path), &mut check)?);
        let p = Path::new(&source.path);
        files.push(ImportFile {
            source: source.path.clone(),
            relative_path: "__archive__".into(),
            bytes: fs::metadata(p)?.len(),
            sha256: hash_file_checked(p, &mut check)?,
        });
        warnings.push("Archive sizes include all unpacked files. Extra downloads and temporary copies need more space.".into());
    } else {
        collect_files(
            &source_root,
            &source_root,
            source.format == ImportFormat::Modrinth,
            &mut files,
            &mut warnings,
            &mut check,
        )?;
    }
    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    let mut names = BTreeSet::new();
    for f in &files {
        check()?;
        ensure!(
            names.insert(f.relative_path.to_ascii_lowercase()),
            "case-insensitive destination conflict {}",
            f.relative_path
        );
    }
    let mut profile = ProfileSummary {
        id,
        name,
        loader: kind,
        game_version: version.clone(),
        installed_pack_version: None,
        last_played: source.last_played.clone(),
        memory_mb: source.memory_mb.unwrap_or(4096).max(512),
        jvm_args: source.jvm_args.clone(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: crate::available_profile_java_path(source.java_path.as_deref())
            .map(str::to_owned),
    };
    validate_profiles(std::slice::from_ref(&profile))?;
    if let Some(size) = source.resolution.clone() {
        profile.resolution = Some(size);
        if validate_profiles(std::slice::from_ref(&profile)).is_err() {
            profile.resolution = None;
            warnings.push(
                "The original window size is unsupported. Minecraft will use its default size."
                    .into(),
            );
        }
    }
    if !profile.jvm_args.is_empty() || profile.java_runtime_override_path.is_some() {
        warnings.push(
            "This pack uses custom Java settings that can run programs. Check them before playing."
                .into(),
        );
    }
    warnings.push("Only import packs you trust. Mods can run code on your computer. Accounts and launcher files stay behind.".into());
    let total_bytes = files.iter().try_fold(0u64, |n, f| {
        n.checked_add(f.bytes).context("instance size overflow")
    })?;
    Ok(FullImportPlan {
        source,
        profile,
        destination_path: display_path(&dest),
        files,
        total_bytes,
        archive_contents,
        warnings,
    })
}
pub(super) fn absolute_resolved(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        env::current_dir()?.join(path)
    };
    let mut missing = vec![];
    let mut cursor = absolute.as_path();
    while !cursor.exists() {
        missing.push(
            cursor
                .file_name()
                .context("invalid destination")?
                .to_os_string(),
        );
        cursor = cursor.parent().context("invalid destination")?;
    }
    let mut out = cursor.canonicalize()?;
    for part in missing.into_iter().rev() {
        ensure!(part != ".." && part != ".", "unsafe destination");
        out.push(part);
    }
    Ok(out)
}

fn validate_archive(
    path: &Path,
    check: &mut impl FnMut() -> Result<()>,
) -> Result<ArchiveContents> {
    let mut archive = zip::ZipArchive::new(fs::File::open(path)?)?;
    ensure!(archive.len() <= 100_000, "archive has too many entries");
    let mut contents = ArchiveContents::default();
    let mut names = BTreeSet::new();
    for i in 0..archive.len() {
        check()?;
        let f = archive.by_index(i)?;
        let name = f.name().trim_end_matches('/');
        if name.is_empty() {
            continue;
        }
        checked_relative(name)?;
        ensure!(
            names.insert(name.to_ascii_lowercase()),
            "duplicate archive entry {name}"
        );
        if let Some(mode) = f.unix_mode() {
            ensure!(
                mode & 0o170000 == 0 || mode & 0o170000 == 0o100000 || mode & 0o170000 == 0o040000,
                "archive symlink or special file {name}"
            );
        }
        if f.is_file() {
            contents.files += 1;
        }
        contents.bytes = contents
            .bytes
            .checked_add(f.size())
            .context("archive size overflow")?;
        ensure!(
            contents.bytes <= 64 * 1024 * 1024 * 1024,
            "archive exceeds 64 GiB extraction limit"
        );
    }
    Ok(contents)
}
fn archive_json(archive: &mut zip::ZipArchive<fs::File>, name: &str) -> Result<Value> {
    let f = archive.by_name(name)?;
    ensure!(
        f.size() <= 16 * 1024 * 1024,
        "archive metadata exceeds 16 MiB"
    );
    serde_json::from_reader(f).context("invalid archive metadata")
}
fn inspect_archive(path: &Path) -> Result<ImportSource> {
    validate_archive(path, &mut || Ok(()))?;
    let mut zip = zip::ZipArchive::new(fs::File::open(path)?)?;
    let names: Vec<String> = zip.file_names().map(str::to_owned).collect();
    if names.iter().any(|p| p == "modrinth.index.json") {
        let v = archive_json(&mut zip, "modrinth.index.json")?;
        let mut s = base(path, ImportFormat::Mrpack);
        s.name = string(&v, &["/name"]).unwrap_or(s.name);
        s.game_version = string(&v, &["/dependencies/minecraft"]);
        for (key, l) in [
            ("fabric-loader", ModLoader::Fabric),
            ("quilt-loader", ModLoader::Quilt),
            ("forge", ModLoader::Forge),
            ("neoforge", ModLoader::Neoforge),
        ] {
            if let Some(v) = v
                .pointer(&format!("/dependencies/{key}"))
                .and_then(Value::as_str)
            {
                s.loader = Some(l);
                s.loader_version = Some(v.into());
            }
        }
        s.loader.get_or_insert(ModLoader::Vanilla);
        return Ok(s);
    }
    if names.iter().any(|p| p == "manifest.json") {
        let v = archive_json(&mut zip, "manifest.json")?;
        ensure!(
            v.get("manifestType").and_then(Value::as_str) == Some("minecraftModpack"),
            "Not a CurseForge modpack archive"
        );
        let mut s = base(path, ImportFormat::CurseForgeZip);
        s.name = string(&v, &["/name"]).unwrap_or(s.name);
        s.game_version = string(&v, &["/minecraft/version"]);
        if let Some(loaders) = v.pointer("/minecraft/modLoaders").and_then(Value::as_array) {
            if let Some(l) = loaders
                .iter()
                .find(|l| l.get("primary").and_then(Value::as_bool) == Some(true))
                .or_else(|| loaders.first())
            {
                loader(&mut s, string(l, &["/id"]), None);
            }
        }
        s.loader.get_or_insert(ModLoader::Vanilla);
        return Ok(s);
    }
    let configs: Vec<_> = names
        .iter()
        .filter(|p| p.as_str() == "instance.cfg" || p.ends_with("/instance.cfg"))
        .collect();
    ensure!(
        configs.len() == 1,
        "Choose a single pack exported from Modrinth, CurseForge, Prism or MultiMC."
    );
    // Metadata only extraction to a private temporary directory. No target/source changes.
    let temp = tempfile::tempdir()?;
    let prefix = configs[0].strip_suffix("instance.cfg").unwrap_or_default();
    for name in ["instance.cfg", "mmc-pack.json"] {
        let full = format!("{prefix}{name}");
        if let Ok(mut f) = zip.by_name(&full) {
            ensure!(f.size() <= 16 * 1024 * 1024, "archive metadata too large");
            let mut out = fs::File::create(temp.path().join(name))?;
            std::io::copy(&mut f, &mut out)?;
        }
    }
    let mut s = inspect_source(temp.path())?.remove(0);
    s.id = base(path, ImportFormat::PrismZip).id;
    s.path = display_path(path);
    s.game_dir = display_path(path);
    s.format = ImportFormat::PrismZip;
    s.icon_path = None;
    Ok(s)
}

/// Copies into a private sibling staging area, verifies hashes, and exclusively
/// reserves the final directory. Does not register the profile in profiles.json.
/// The caller can persist report.profile after successful completion.
pub async fn execute_import(
    plan: &FullImportPlan,
    directories: &LauncherDirectories,
) -> Result<ImportReport> {
    execute_import_with_progress(plan, directories, |_, _| Ok(())).await
}

/// Copy-only import with cancellation checkpoints. An error from the callback rolls back
/// staging, before the destination is published. The source is never changed.
pub async fn execute_import_with_progress<F>(
    plan: &FullImportPlan,
    directories: &LauncherDirectories,
    mut progress: F,
) -> Result<ImportReport>
where
    F: FnMut(&str, u8) -> Result<()> + Send,
{
    progress("Checking source files", 0)?;
    validate_profiles(std::slice::from_ref(&plan.profile))?;
    let dest = profile_data_dir(directories, &plan.profile.id)?;
    ensure!(
        absolute_resolved(&dest)? == absolute_resolved(Path::new(&plan.destination_path))?,
        "plan destination mismatch"
    );
    ensure!(
        !dest.exists(),
        "Destination already exists; preview the import again"
    );
    let src = Path::new(&plan.source.game_dir).canonicalize()?;
    let resolved = absolute_resolved(&dest)?;
    ensure!(
        !resolved.starts_with(&src) && !src.starts_with(&resolved),
        "source and destination overlap"
    );
    let root = profile_data_root(directories);
    fs::create_dir_all(&root)?;
    let temp = tempfile::Builder::new()
        .prefix(".import-")
        .tempdir_in(&root)?;
    let staged = temp.path().join("instance");
    fs::create_dir(&staged)?;
    let mut extracted = Vec::new();
    let archive_output;
    let (files, source_root, step, start) = if is_archive(&plan.source.format) {
        ensure!(
            plan.files.len() == 1 && plan.files[0].source == plan.source.path,
            "invalid archive plan"
        );
        ensure!(
            hash_file_checked(Path::new(&plan.source.path), &mut || progress(
                "Checking archive",
                0
            ))? == plan.files[0].sha256,
            "Archive changed since preview; preview again"
        );
        // Freeze the archive before any downloads/extraction to close the source-change window.
        let frozen = temp.path().join("source.zip");
        let mut input = fs::File::open(&plan.source.path)?;
        let mut output = fs::File::create(&frozen)?;
        copy_checked(&mut input, &mut output, &mut |_| {
            progress("Copying archive", 5)
        })?;
        drop(output);
        ensure!(
            hash_file_checked(&frozen, &mut || progress("Checking copied archive", 10))?
                == plan.files[0].sha256,
            "Archive changed while copying"
        );
        execute_archive(
            &frozen,
            &plan.source.format,
            &plan.profile,
            temp.path(),
            directories,
            &mut progress,
        )
        .await?;
        archive_output = temp
            .path()
            .join("archive-data/profiles")
            .join(&plan.profile.id);
        collect_files(
            &archive_output,
            &archive_output,
            false,
            &mut extracted,
            &mut Vec::new(),
            &mut || progress("Checking extracted files", 65),
        )?;
        (&extracted, &archive_output, "Copying extracted files", 65u8)
    } else {
        (&plan.files, &src, "Copying pack files", 0u8)
    };

    // Archive previews describe the container. Measure the actual expanded files.
    let total = files
        .iter()
        .map(|file| u128::from(file.bytes))
        .sum::<u128>()
        .max(1);
    let mut copied_bytes = 0u64;
    for file in files {
        copy_verified(
            file,
            source_root,
            plan.source.format == ImportFormat::Modrinth,
            &staged,
            &mut |bytes| {
                let done = u128::from(copied_bytes) + u128::from(bytes);
                let percent = start + (done.min(total) * u128::from(85 - start) / total) as u8;
                progress(step, percent)
            },
        )?;
        copied_bytes = copied_bytes
            .checked_add(file.bytes)
            .context("copied size overflow")?;
    }
    progress("Identifying copied mods", 90)?;
    let mut warnings = plan.warnings.clone();
    // Identity resolution is best-effort and never changes copied mod bytes.
    if let Err(error) = tokio::time::timeout(
        Duration::from_secs(8),
        resolve_imported_mods(&staged, &plan.source.curseforge_files),
    )
    .await
    .unwrap_or_else(|_| Err(anyhow!("Mod identity lookup timed out")))
    {
        warnings.push(format!("Mod identity lookup unavailable: {error}. Copied mods remain usable, but unresolved mods are not managed."));
    }
    // Keep non-native metadata without ever importing launcher hooks/accounts.
    let meta = serde_json::json!({"schemaVersion":1,"sourceFormat":plan.source.format,"sourceId":plan.source.id,"loader":plan.profile.loader,"gameVersion":plan.profile.game_version,"loaderVersion":plan.source.loader_version,"playtimeSeconds":plan.source.playtime_seconds,"lastPlayed":plan.source.last_played,"files":plan.files,"warnings":warnings});
    fs::write(
        staged.join("import-metadata.json"),
        serde_json::to_vec_pretty(&meta)?,
    )?;
    if let Some(icon) = &plan.source.icon_path {
        let p = Path::new(icon);
        if let Ok(p) = p.canonicalize() {
            let source = Path::new(&plan.source.path);
            if source.is_dir()
                && p.starts_with(source.canonicalize()?)
                && p.is_file()
                && fs::metadata(&p)?.len() <= 4 * 1024 * 1024
            {
                fs::copy(p, staged.join("icon.png"))?;
            }
        }
    }
    progress("Saving copied pack", 98)?;
    // create_dir is exclusive on every supported platform, unlike exists + rename.
    fs::create_dir(&dest)
        .context("Destination appeared during import; no existing files were changed")?;
    let publish = (|| -> Result<()> {
        for e in fs::read_dir(&staged)? {
            let e = e?;
            fs::rename(e.path(), dest.join(e.file_name()))?;
        }
        Ok(())
    })();
    if let Err(error) = publish {
        let _ = fs::remove_dir_all(&dest);
        return Err(error.context("Import rolled back before profile registration"));
    }
    Ok(ImportReport {
        profile: plan.profile.clone(),
        destination_path: display_path(&dest),
        files_copied: files.len(),
        bytes_copied: copied_bytes,
        warnings,
    })
}
fn copy_checked(
    input: &mut impl std::io::Read,
    output: &mut impl std::io::Write,
    progress: &mut impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    let mut bytes = 0u64;
    let mut buffer = [0u8; 65536];
    loop {
        progress(bytes)?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n])?;
        bytes += n as u64;
    }
    Ok(())
}
fn copy_verified(
    file: &ImportFile,
    source_root: &Path,
    modrinth: bool,
    stage: &Path,
    progress: &mut impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    let rel = checked_relative(&file.relative_path)?;
    let source = Path::new(&file.source);
    let source = if fs::symlink_metadata(source)?.file_type().is_symlink() {
        ensure!(
            modrinth && display_path(&source_root.join(&rel)) == file.source,
            "source became a symbolic link"
        );
        modrinth::object(source_root, &rel)
            .context("A shared Modrinth file changed. Check the pack again.")?
    } else {
        let resolved = source.canonicalize()?;
        ensure!(
            resolved.starts_with(source_root.canonicalize()?),
            "source file escapes instance"
        );
        resolved
    };
    let target = stage.join(rel);
    fs::create_dir_all(target.parent().context("missing target parent")?)?;
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)?;
    let mut input = fs::File::open(&source)?;
    copy_checked(&mut input, &mut out, progress)?;
    out.sync_all()?;
    ensure!(
        fs::metadata(&target)?.len() == file.bytes
            && hash_file_checked(&target, &mut || progress(file.bytes))? == file.sha256,
        "Source changed since preview {}. Close the source launcher and preview again.",
        source.display()
    );
    Ok(())
}
async fn execute_archive<F>(
    path: &Path,
    format: &ImportFormat,
    profile: &ProfileSummary,
    temp: &Path,
    directories: &LauncherDirectories,
    progress: &mut F,
) -> Result<()>
where
    F: FnMut(&str, u8) -> Result<()> + Send,
{
    progress("Extracting archive", 15)?;
    validate_archive(path, &mut || progress("Extracting archive", 15))?;
    let dirs = LauncherDirectories {
        data_dir: display_path(&temp.join("archive-data")),
        config_dir: display_path(&temp.join("config")),
        cache_dir: display_path(&temp.join("cache")),
        log_dir: directories.log_dir.clone(),
    };
    // Reserve the rest for checking, copying and publishing the extracted data.
    let mut download_percent = 20u8;
    let mut on_download = |event: LauncherEvent| {
        if let Some(percent) = event.progress_percent {
            download_percent =
                download_percent.max(20 + (u16::from(percent.min(100)) * 45 / 100) as u8);
        }
        progress("Downloading pack files", download_percent)
    };
    match format {
        ImportFormat::Mrpack => {
            let mut p =
                build_modrinth_modpack_archive_install_plan(path, Some(&profile.name), &dirs)?;
            p.profile.id = profile.id.clone();
            // Rebuild paths for a duplicate-name suffix rather than using the builder's slug.
            let index = read_modrinth_modpack_index_from_archive(path)?;
            p.file_download_plan = build_modrinth_modpack_file_download_plan(
                &index,
                &profile.id,
                &profile_data_dir(&dirs, &profile.id)?,
            )?;
            extract_modrinth_modpack_archive(path, &p, &dirs)?;
            execute_download_plan_with_event_callback(&p.file_download_plan, &mut on_download)
                .await?;
        }
        ImportFormat::CurseForgeZip => {
            let mut p =
                build_curseforge_modpack_archive_install_plan(path, Some(&profile.name), &dirs)?;
            p.profile.id = profile.id.clone();
            extract_curseforge_modpack_archive(path, &p, &dirs)?;
            let download = resolve_curseforge_modpack_mod_download_plan(path, &p, &dirs).await?;
            execute_download_plan_with_event_callback(&download, &mut on_download).await?;
        }
        ImportFormat::PrismZip => {
            let output = profile_data_dir(&dirs, &profile.id)?;
            fs::create_dir_all(&output)?;
            let mut zip = zip::ZipArchive::new(fs::File::open(path)?)?;
            let config = zip
                .file_names()
                .find(|n| *n == "instance.cfg" || n.ends_with("/instance.cfg"))
                .context("missing Prism instance")?
                .to_owned();
            let prefix = config.strip_suffix("instance.cfg").unwrap_or_default();
            let game_prefix = ["minecraft/", ".minecraft/"]
                .iter()
                .map(|s| format!("{prefix}{s}"))
                .find(|p| zip.file_names().any(|n| n.starts_with(p)))
                .context("Prism archive is missing its minecraft directory")?;
            let entries = zip.len();
            for i in 0..entries {
                let mut f = zip.by_index(i)?;
                let Some(rel) = f.name().strip_prefix(&game_prefix) else {
                    continue;
                };
                if f.is_dir() || rel.is_empty() {
                    continue;
                }
                let rel = checked_relative(rel)?;
                if rel
                    .components()
                    .any(|c| blocked_name(&c.as_os_str().to_string_lossy()))
                {
                    continue;
                }
                let dest = output.join(rel);
                fs::create_dir_all(dest.parent().context("archive entry missing parent")?)?;
                let mut out = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(dest)?;
                copy_checked(&mut f, &mut out, &mut |_| {
                    progress("Extracting archive", 15 + (i * 50 / entries) as u8)
                })?;
            }
        }
        _ => bail!("not an archive import"),
    }
    Ok(())
}

/// Imported loader pins apply only while Minecraft and loader still match.
/// Called by every core loader-plan path, including explicit-version(None).
pub fn imported_loader_version(
    profile: &ProfileSummary,
    dirs: &LauncherDirectories,
) -> Result<Option<String>> {
    let path = profile_data_dir(dirs, &profile.id)?.join("import-metadata.json");
    if !path.is_file() {
        return Ok(None);
    }
    let v = json(path)?;
    let kind: Option<ModLoader> = v
        .get("loader")
        .cloned()
        .and_then(|l| serde_json::from_value(l).ok());
    if kind.as_ref() != Some(&profile.loader)
        || v.get("gameVersion").and_then(Value::as_str) != Some(&profile.game_version)
    {
        return Ok(None);
    }
    let version = string(&v, &["/loaderVersion"]);
    ensure!(profile.loader==ModLoader::Vanilla || version.is_some(),"Imported modded profile lost its exact loader pin; preview import again rather than substituting latest");
    if let Some(version) = &version {
        ensure_safe_path_segment(version, "imported loader version")?;
    }
    Ok(version)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeIdentity {
    pub project_id: u64,
    pub file_id: u64,
}

// Local launcher metadata is advisory. Never use these IDs as permission to
// download or execute anything. Conflicting mappings are left unresolved.
fn curseforge_files(instance: &Value) -> BTreeMap<String, CurseForgeIdentity> {
    let mut files = BTreeMap::new();
    let Some(addons) = instance.get("installedAddons").and_then(Value::as_array) else {
        return BTreeMap::new();
    };
    for addon in addons {
        let Some(project_id) = number(addon, &["/addonID"]).filter(|id| *id > 0) else {
            continue;
        };
        let Some(file_id) = number(addon, &["/installedFile/id"]).filter(|id| *id > 0) else {
            continue;
        };
        let Some(hashes) = addon
            .pointer("/installedFile/hashes")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for hash in hashes {
            let Some(value) = hash.get("value").and_then(Value::as_str) else {
                continue;
            };
            if number(hash, &["/algo"]) != Some(1)
                || value.len() != 40
                || !value.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let id = CurseForgeIdentity {
                project_id,
                file_id,
            };
            files
                .entry(value.to_ascii_lowercase())
                .and_modify(|existing: &mut Option<CurseForgeIdentity>| {
                    if existing.as_ref() != Some(&id) {
                        *existing = None;
                    }
                })
                .or_insert(Some(id));
        }
    }
    files
        .into_iter()
        .filter_map(|(k, v)| Some((k, v?)))
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedModIdentity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge: Option<CurseForgeIdentity>,
    pub relative_path: String,
    pub sha1: String,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub version_number: Option<String>,
}

fn apply_modrinth_identities(mods: &mut [ImportedModIdentity], response: &Value) {
    for m in mods {
        let Some(v) = response.get(&m.sha1) else {
            continue;
        };
        // Require the returned version to explicitly contain the queried file hash.
        let verified = v
            .get("files")
            .and_then(Value::as_array)
            .is_some_and(|files| {
                files.iter().any(|f| {
                    f.pointer("/hashes/sha1").and_then(Value::as_str) == Some(m.sha1.as_str())
                })
            });
        if verified && string(v, &["/project_id"]).is_some() && string(v, &["/id"]).is_some() {
            m.project_id = string(v, &["/project_id"]);
            m.version_id = string(v, &["/id"]);
            m.version_number = string(v, &["/version_number"]);
        }
    }
}

/// Offline reading for future mod-management UI. Unmatched hashes have no identity.
pub fn load_imported_mod_identities(
    profile: &ProfileSummary,
    dirs: &LauncherDirectories,
) -> Result<Vec<ImportedModIdentity>> {
    let p = profile_data_dir(dirs, &profile.id)?.join("imported-mods.json");
    if !p.is_file() {
        return Ok(vec![]);
    }
    Ok(serde_json::from_value(json(p)?)?)
}

fn inventory_mods(
    stage: &Path,
    curseforge: &BTreeMap<String, CurseForgeIdentity>,
) -> Result<Vec<ImportedModIdentity>> {
    let mut mods = vec![];
    if let Ok(entries) = fs::read_dir(stage.join("mods")) {
        for e in entries {
            let e = e?;
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if !e.file_type()?.is_file()
                || !(name.ends_with(".jar") || name.ends_with(".jar.disabled"))
            {
                continue;
            }
            let mut file = fs::File::open(&p)?;
            let mut hash = Sha1::new();
            let mut bytes = [0u8; 65536];
            loop {
                let n = file.read(&mut bytes)?;
                if n == 0 {
                    break;
                }
                hash.update(&bytes[..n]);
            }
            let sha1 = format!("{:x}", hash.finalize());
            mods.push(ImportedModIdentity {
                curseforge: curseforge.get(&sha1).cloned(),
                relative_path: format!("mods/{name}"),
                sha1,
                project_id: None,
                version_id: None,
                version_number: None,
            });
        }
    }
    mods.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(mods)
}

async fn resolve_imported_mods(
    stage: &Path,
    curseforge: &BTreeMap<String, CurseForgeIdentity>,
) -> Result<()> {
    let mut mods = inventory_mods(stage, curseforge)?;
    let path = stage.join("imported-mods.json");
    // Persist unresolved local inventory before any networking, including timeouts.
    fs::write(&path, serde_json::to_vec_pretty(&mods)?)?;
    if mods.is_empty() {
        return Ok(());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("dilllxd/theboyslauncher (import identity lookup)")
        .build()?;
    for batch in mods.chunks_mut(200) {
        let hashes: Vec<_> = batch.iter().map(|m| m.sha1.clone()).collect();
        let mut response = client
            .post("https://api.modrinth.com/v2/version_files")
            .json(&serde_json::json!({"hashes":hashes,"algorithm":"sha1"}))
            .send()
            .await?
            .error_for_status()?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                body.len() + chunk.len() <= 16 * 1024 * 1024,
                "mod identity response too large"
            );
            body.extend_from_slice(&chunk);
        }
        apply_modrinth_identities(batch, &serde_json::from_slice::<Value>(&body)?);
    }
    fs::write(path, serde_json::to_vec_pretty(&mods)?)?;
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod official_dynamic_tests {
    use super::*;

    fn fixture(profiles: Value) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("launcher_profiles.json"),
            serde_json::to_vec(&serde_json::json!({ "profiles": profiles })).unwrap(),
        )
        .unwrap();
        root
    }

    fn manifest() -> Value {
        serde_json::json!({"latest":{"release":"1.21.11","snapshot":"25w45a"}})
    }

    #[test]
    fn uncached_dynamic_versions_resolve_once_without_changing_sources() {
        let root = fixture(serde_json::json!({
            "release": {"name":"My release","lastVersionId":"latest-release","gameDir":"release"},
            "snapshot": {"name":"My snapshot","lastVersionId":"latest-snapshot","gameDir":"snapshot"}
        }));
        let before = fs::read(root.path().join("launcher_profiles.json")).unwrap();
        let mut calls = 0;
        let sources = official_with_manifest(root.path(), || {
            calls += 1;
            Some(manifest())
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(sources[0].name, "My release");
        assert_eq!(sources[0].game_version.as_deref(), Some("1.21.11"));
        assert_eq!(sources[1].game_version.as_deref(), Some("25w45a"));
        assert_eq!(
            fs::read(root.path().join("launcher_profiles.json")).unwrap(),
            before
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn offline_cached_aliases_and_profile_type_fallback() {
        let root = fixture(serde_json::json!({
            "release": {"type":"latest-release","gameDir":"release"},
            "snapshot": {"type":"latest-snapshot","lastVersionId":"","gameDir":"snapshot"}
        }));
        fs::create_dir(root.path().join("versions")).unwrap();
        fs::write(
            root.path().join("versions/version_manifest.json"),
            serde_json::to_vec(&manifest()).unwrap(),
        )
        .unwrap();
        let sources =
            official_with_manifest(root.path(), || panic!("cache must avoid network")).unwrap();
        assert_eq!(sources[0].name, "Latest release");
        assert_eq!(sources[0].game_version.as_deref(), Some("1.21.11"));
        assert_eq!(sources[1].game_version.as_deref(), Some("25w45a"));
    }

    #[test]
    fn explicit_and_custom_versions_do_not_follow_profile_type() {
        let root = fixture(serde_json::json!({
            "explicit": {"name":"Pinned","type":"latest-release","lastVersionId":"1.20.1","gameDir":"pinned"},
            "custom": {"name":"Fabric worlds","type":"latest-release","lastVersionId":"fabric-custom","gameDir":"fabric"}
        }));
        fs::create_dir_all(root.path().join("versions/fabric-custom")).unwrap();
        fs::write(root.path().join("versions/fabric-custom/fabric-custom.json"),
            r#"{"inheritsFrom":"1.20.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#).unwrap();
        let sources =
            official_with_manifest(root.path(), || panic!("explicit versions must not fetch"))
                .unwrap();
        let custom = sources.iter().find(|s| s.name == "Fabric worlds").unwrap();
        assert_eq!(custom.game_version.as_deref(), Some("1.20.1"));
        assert_eq!(custom.loader, Some(ModLoader::Fabric));
        assert_eq!(custom.loader_version.as_deref(), Some("0.16.10"));
        let pinned = sources.iter().find(|s| s.name == "Pinned").unwrap();
        assert_eq!(pinned.game_version.as_deref(), Some("1.20.1"));
        assert!(pinned.version_label.is_none());
    }

    #[test]
    fn invalid_cache_fetches_but_offline_failure_never_guesses() {
        let root = fixture(serde_json::json!({
            "release": {"type":"latest-release","gameDir":"release"},
            "snapshot": {"type":"latest-snapshot","gameDir":"snapshot"}
        }));
        fs::write(
            root.path().join("version_manifest_v2.json"),
            r#"{"latest":{"release":"../escape","snapshot":"latest-snapshot"}}"#,
        )
        .unwrap();
        let mut attempts = 0;
        let unresolved = official_with_manifest(root.path(), || {
            attempts += 1;
            None
        })
        .unwrap();
        assert_eq!(attempts, 1);
        assert!(unresolved.iter().all(|s| s.game_version.is_none()));
        assert!(unresolved.iter().all(|s| s.version_label.is_some()));
        let resolved = official_with_manifest(root.path(), || Some(manifest())).unwrap();
        assert_eq!(resolved[0].game_version.as_deref(), Some("1.21.11"));
        assert_eq!(resolved[1].game_version.as_deref(), Some("25w45a"));
    }

    #[tokio::test]
    async fn dynamic_import_pins_version_and_cancellation_leaves_source_untouched() {
        let root = fixture(serde_json::json!({
            "release": {"name":"My worlds","type":"latest-release"}
        }));
        fs::create_dir_all(root.path().join("saves/world")).unwrap();
        fs::write(root.path().join("saves/world/level.dat"), b"world").unwrap();
        let source = official_with_manifest(root.path(), || Some(manifest()))
            .unwrap()
            .remove(0);
        let destination = tempfile::tempdir().unwrap();
        let dirs = LauncherDirectories {
            data_dir: display_path(&destination.path().join("data")),
            cache_dir: display_path(&destination.path().join("cache")),
            config_dir: display_path(&destination.path().join("config")),
            log_dir: display_path(&destination.path().join("logs")),
        };
        let plan = plan_import(
            FullImportRequest {
                name: source.name.clone(),
                source,
                mode: ImportMode::Copy,
            },
            &dirs,
        )
        .unwrap();
        assert_eq!(plan.profile.game_version, "1.21.11");
        let mut cancelled = false;
        let result = execute_import_with_progress(&plan, &dirs, |label, _| {
            if label == "Copying pack files" {
                cancelled = true;
                bail!("cancelled");
            }
            Ok(())
        })
        .await;
        assert!(cancelled);
        assert!(result.is_err());
        assert!(!Path::new(&plan.destination_path).exists());
        assert_eq!(
            fs::read(root.path().join("saves/world/level.dat")).unwrap(),
            b"world"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }
}
