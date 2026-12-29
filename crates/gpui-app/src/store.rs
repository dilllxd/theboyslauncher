//! Backwards-compatible first-party catalog and opt-in provider registry.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use shared::ModpackCatalogEntry;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};

pub const DEFAULT_CATALOG: &str = "https://modpacks.dylan.lol/modpacks.json";
pub const BUNDLED: &str = include_str!("../assets/catalog.json");

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pack {
    #[serde(flatten)]
    pub entry: ModpackCatalogEntry,
    #[serde(default)]
    pub art: Option<String>,
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default)]
    pub versions: Vec<PackVersion>,
    #[serde(default)]
    pub featured: bool,
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub effect: Option<crate::theme::Effect>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackVersion {
    pub id: String,
    pub pack_url: String,
}
impl Pack {
    pub fn name(&self) -> String {
        self.entry
            .display_name
            .clone()
            .unwrap_or_else(|| self.entry.instance_name.clone())
    }
    pub fn featured(&self) -> bool {
        self.featured || self.entry.default || self.entry.tags.iter().any(|t| t == "featured")
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub favorites: std::collections::BTreeSet<String>,
    pub importer_checked: bool,
    pub onboarding_pending: bool,
    pub modrinth: bool,
    pub curseforge: bool,
    pub reduce_motion: bool,
    pub season: crate::theme::Season,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Boys,
    Modrinth,
    CurseForge,
}
impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Boys => "TheBoysStore",
            Self::Modrinth => "Modrinth",
            Self::CurseForge => "CurseForge",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Boys => "boys",
            Self::Modrinth => "modrinth",
            Self::CurseForge => "curseforge",
        }
    }
}
pub fn providers(p: &Preferences) -> Vec<Provider> {
    let mut all = vec![Provider::Boys];
    if p.modrinth {
        all.push(Provider::Modrinth);
    }
    if p.curseforge {
        all.push(Provider::CurseForge);
    }
    all
}
pub fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
pub fn https_url(s: &str) -> Result<reqwest::Url> {
    let u = reqwest::Url::parse(s)?;
    ensure!(
        u.scheme() == "https"
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none(),
        "Use a public HTTPS URL without credentials"
    );
    Ok(u)
}
pub fn parse(bytes: &[u8]) -> Result<Vec<Pack>> {
    ensure!(bytes.len() <= 2 * 1024 * 1024, "Catalog is too large");
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Doc {
        Entries(Vec<Pack>),
        Wrapped {
            #[serde(alias = "packs")]
            modpacks: Vec<Pack>,
        },
    }
    let packs = match serde_json::from_slice(bytes)? {
        Doc::Entries(p) => p,
        Doc::Wrapped { modpacks } => modpacks,
    };
    validate_packs(&packs)?;
    Ok(packs)
}
fn validate_packs(packs: &[Pack]) -> Result<()> {
    ensure!(packs.len() <= 1000, "Too many catalog entries");
    let mut ids = HashSet::new();
    for p in packs {
        ensure!(
            safe_id(&p.entry.id) && ids.insert(p.entry.id.clone()),
            "Invalid or duplicate pack id"
        );
        https_url(&p.entry.pack_url)?;
        ensure!(!p.name().trim().is_empty(), "Pack name is empty");
        for v in &p.versions {
            https_url(&v.pack_url)?;
        }
        for a in [&p.art, &p.banner].into_iter().flatten() {
            https_url(a)?;
        }
    }
    Ok(())
}
fn path(name: &str) -> Result<PathBuf> {
    Ok(Path::new(&launcher_core::prepare_launcher_directories()?.config_dir).join(name))
}
pub fn load_preferences(config: &Path) -> Preferences {
    std::fs::read(config.join("desktop.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
impl Preferences {
    pub fn change(
        &mut self,
        edit: impl FnOnce(&mut Self),
        save: impl FnOnce(&Self) -> Result<()>,
    ) -> Result<()> {
        let mut next = self.clone();
        edit(&mut next);
        save(&next)?;
        *self = next;
        Ok(())
    }
}

pub fn save_preferences(p: &Preferences) -> Result<()> {
    atomic_json(&path("desktop.json")?, p)
}

pub fn stage_json(path: &Path, value: &impl Serialize) -> Result<tempfile::NamedTempFile> {
    crate::cache::stage(path, &serde_json::to_vec_pretty(value)?)
}

pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    crate::cache::write(path, &serde_json::to_vec_pretty(value)?)
}
#[derive(Deserialize, Serialize)]
struct Cache {
    url: String,
    packs: Vec<Pack>,
}
// Cache files are local, but still bounded and revalidated before use. Reading an
// older catalog must never bypass the URL/id checks applied to live responses.
fn read_cache(cache: &Path, url: &str) -> Option<Vec<Pack>> {
    let bytes = crate::cache::read(cache, 16 * 1024 * 1024)?;
    let cache: Cache = serde_json::from_slice(&bytes).ok()?;
    if cache.url != url || validate_packs(&cache.packs).is_err() {
        return None;
    }
    Some(cache.packs)
}
/// Read on the background service, before awaiting a potentially slow network.
pub fn cached() -> Option<Vec<Pack>> {
    https_url(DEFAULT_CATALOG).ok()?;
    read_cache(&path("store-cache.json").ok()?, DEFAULT_CATALOG)
}
pub async fn fetch() -> Result<Vec<Pack>> {
    https_url(DEFAULT_CATALOG)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 || attempt.url().scheme() != "https" {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()?;
    let response = client
        .get(DEFAULT_CATALOG)
        .send()
        .await?
        .error_for_status()?;
    let bytes = crate::cache::body(response, 2 * 1024 * 1024).await?;
    let snapshot = Cache {
        url: DEFAULT_CATALOG.into(),
        packs: parse(&bytes)?,
    };
    if let Ok(cache) = path("store-cache.json") {
        let _ = atomic_json(&cache, &snapshot);
    }
    Ok(snapshot.packs)
}

// A refresh can reorder the catalog or remove an explicitly selected version.
// Never silently substitute a different pack or version at the same index.
pub fn restored_selection(
    old: &[Pack],
    detail: Option<usize>,
    version: usize,
    next: &[Pack],
) -> Option<(usize, usize)> {
    let pack = old.get(detail?)?;
    let index = next.iter().position(|p| p.entry.id == pack.entry.id)?;
    if version == 0 {
        return Some((index, 0));
    }
    let selected = pack.versions.get(version - 1)?;
    next[index]
        .versions
        .iter()
        .position(|v| v.id == selected.id && v.pack_url == selected.pack_url)
        .map(|v| (index, v + 1))
}

pub fn filter<'a>(packs: &'a [Pack], query: &str, category: &str) -> Vec<(usize, &'a Pack)> {
    let q = query.trim().to_lowercase();
    packs
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            // Scrolling/repainting an unfiltered catalog needs no search strings.
            // Keep the original combined-field matching for nonempty queries.
            let matches_query = q.is_empty() || {
                let text = format!(
                    "{} {} {}",
                    p.name(),
                    p.entry.description.as_deref().unwrap_or(""),
                    p.entry.tags.join(" ")
                )
                .to_lowercase();
                text.contains(&q)
            };
            matches_query
                && (category == "All packs"
                    || p.entry
                        .tags
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(category))
                    || p.entry.category.as_deref() == Some(category))
        })
        .collect()
}
#[cfg(test)]
mod tests {
    #[test]
    fn failed_replace_preserves_destination_and_cleans_staging_file() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("desktop.json");
        std::fs::create_dir(&destination).unwrap();
        assert!(atomic_json(&destination, &Preferences::default()).is_err());
        assert!(destination.is_dir());
        assert_eq!(root.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn failed_store_opt_in_does_not_leak_into_a_later_save() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("desktop.json");
        let mut preferences = Preferences::default();
        atomic_json(&path, &preferences).unwrap();
        assert!(preferences
            .change(|p| p.modrinth = true, |_| anyhow::bail!("disk full"))
            .is_err());
        assert!(!preferences.modrinth);
        preferences
            .change(|p| p.reduce_motion = true, |p| atomic_json(&path, p))
            .unwrap();
        let saved: Preferences = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(saved.reduce_motion);
        assert!(!saved.modrinth);
    }

    #[test]
    fn older_preferences_get_one_time_import_discovery() {
        let mut p: super::Preferences = serde_json::from_str("{}").unwrap();
        assert!(!p.importer_checked);
        assert!(!p.reduce_motion);
        assert_eq!(p.season, crate::theme::Season::Auto);
        p.importer_checked = true;
        let saved = serde_json::to_string(&p).unwrap();
        assert!(
            serde_json::from_str::<super::Preferences>(&saved)
                .unwrap()
                .importer_checked
        );
    }

    use super::*;
    #[test]
    fn existing_catalog_is_supported_without_new_fields() {
        let p = parse(BUNDLED.as_bytes()).unwrap();
        assert_eq!(p[0].entry.id, "winterpack");
        assert!(p[0].featured());
        assert!(p[0].art.is_none());
        assert_eq!(providers(&Preferences::default()), vec![Provider::Boys]);
        assert_eq!(filter(&p, "WINTER", "All packs").len(), 1);
    }
    #[test]
    fn optional_extensions_and_wrapped_legacy_format() {
        let mut v: serde_json::Value = serde_json::from_str(BUNDLED).unwrap();
        v[0]["banner"] = "https://example.com/banner.png".into();
        v[0]["versions"] =
            serde_json::json!([{"id":"2","packUrl":"https://example.com/pack.toml"}]);
        assert_eq!(
            parse(&serde_json::to_vec(&serde_json::json!({"modpacks":v})).unwrap()).unwrap()[0]
                .versions
                .len(),
            1
        );
    }
    #[test]
    fn empty_search_keeps_category_filtering_and_source_indices() {
        let mut packs = parse(BUNDLED.as_bytes()).unwrap();
        packs[0].entry.tags = vec!["cozy".into()];
        assert_eq!(filter(&packs, "  ", "All packs").len(), packs.len());
        assert_eq!(filter(&packs, "", "COZY")[0].0, 0);
        assert!(filter(&packs, "", "missing").is_empty());
        let original = format!(
            "{} {} {}",
            packs[0].name(),
            packs[0].entry.description.as_deref().unwrap_or(""),
            packs[0].entry.tags.join(" ")
        );
        assert!(!filter(&packs, &original, "All packs").is_empty());
    }
    #[test]
    fn refresh_follows_pack_and_version_by_identity_or_closes_detail() {
        let mut old = parse(BUNDLED.as_bytes()).unwrap();
        old[0].versions = ["a", "b"]
            .map(|id| PackVersion {
                id: id.into(),
                pack_url: format!("https://example.invalid/{id}"),
            })
            .into();
        let mut next = old.clone();
        let mut other = next[0].clone();
        other.entry.id = "other".into();
        next.insert(0, other);
        next[1].versions.reverse();
        assert_eq!(restored_selection(&old, Some(0), 0, &next), Some((1, 0)));
        assert_eq!(restored_selection(&old, Some(0), 1, &next), Some((1, 2)));
        next[1].versions.pop();
        assert_eq!(restored_selection(&old, Some(0), 1, &next), None);
        assert_eq!(restored_selection(&old, Some(0), 0, &[]), None);
    }
    #[test]
    fn saved_catalog_is_url_scoped_and_revalidated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let mut cache = Cache {
            url: DEFAULT_CATALOG.into(),
            packs: parse(BUNDLED.as_bytes()).unwrap(),
        };
        atomic_json(&path, &cache).unwrap();
        assert_eq!(
            read_cache(&path, DEFAULT_CATALOG).unwrap().len(),
            cache.packs.len()
        );
        assert!(read_cache(&path, "https://other.example/catalog.json").is_none());
        cache.packs[0].entry.id = "../escape".into();
        atomic_json(&path, &cache).unwrap();
        assert!(read_cache(&path, DEFAULT_CATALOG).is_none());
        std::fs::write(&path, "not json").unwrap();
        assert!(read_cache(&path, DEFAULT_CATALOG).is_none());
    }
    #[test]
    fn oversized_saved_catalog_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(16 * 1024 * 1024 + 1).unwrap();
        assert!(read_cache(&path, DEFAULT_CATALOG).is_none());
    }
    #[test]
    fn rejects_unsafe_ids_duplicates_and_urls() {
        let mut p = parse(BUNDLED.as_bytes()).unwrap();
        p[0].entry.id = "../escape".into();
        assert!(parse(&serde_json::to_vec(&p).unwrap()).is_err());
        for u in [
            "file:///tmp/pack",
            "http://host/p",
            "https://user:pass@host/p",
        ] {
            assert!(https_url(u).is_err());
        }
    }

    #[test]
    fn old_custom_catalog_is_ignored_and_not_saved() {
        let preferences: Preferences = serde_json::from_str(
            r#"{"catalogUrl":"https://untrusted.example/packs.json","modrinth":true}"#,
        )
        .unwrap();
        assert!(preferences.modrinth);
        let saved = serde_json::to_value(preferences).unwrap();
        assert!(saved.get("catalogUrl").is_none());
        assert_eq!(DEFAULT_CATALOG, "https://modpacks.dylan.lol/modpacks.json");
    }
}
