//! Backwards-compatible first-party catalog and opt-in provider registry.
use anyhow::{ensure, Context, Result};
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
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub catalog_url: String,
    pub modrinth: bool,
    pub curseforge: bool,
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default)]
    pub season: crate::theme::Season,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            catalog_url: DEFAULT_CATALOG.into(),
            modrinth: false,
            curseforge: false,
            reduce_motion: false,
            season: crate::theme::Season::Auto,
        }
    }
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
            Self::Boys => "TheBoys Store",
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
    ensure!(packs.len() <= 1000, "Too many catalog entries");
    let mut ids = HashSet::new();
    for p in &packs {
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
    Ok(packs)
}
fn path(name: &str) -> Result<PathBuf> {
    Ok(Path::new(&launcher_core::prepare_launcher_directories()?.config_dir).join(name))
}
pub fn load_preferences() -> Preferences {
    path("desktop.json")
        .ok()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub fn save_preferences(p: &Preferences) -> Result<()> {
    https_url(&p.catalog_url)?;
    atomic_json(&path("desktop.json")?, p)
}
pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    // Windows does not replace existing files with rename.
    #[cfg(windows)]
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    std::fs::rename(tmp, path)?;
    Ok(())
}
pub async fn fetch(p: &Preferences) -> Result<(Vec<Pack>, String)> {
    https_url(&p.catalog_url)?;
    let cache = path("store-cache.json")?;
    #[derive(Deserialize, Serialize)]
    struct Cache {
        url: String,
        packs: Vec<Pack>,
    }
    let remote = async {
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
        let mut response = client
            .get(&p.catalog_url)
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= 2 * 1024 * 1024,
                "Catalog is too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        parse(&bytes)
    }
    .await;
    match remote {
        Ok(packs) => {
            let _ = atomic_json(
                &cache,
                &Cache {
                    url: p.catalog_url.clone(),
                    packs: packs.clone(),
                },
            );
            Ok((packs, "Live catalog".into()))
        }
        Err(_) => {
            if let Ok(bytes) = std::fs::read(&cache) {
                if let Ok(c) = serde_json::from_slice::<Cache>(&bytes) {
                    if c.url == p.catalog_url {
                        let packs = parse(&serde_json::to_vec(&c.packs)?)?;
                        return Ok((packs, "Saved catalog. You are offline.".into()));
                    }
                }
            }
            Ok((
                parse(BUNDLED.as_bytes()).context("Bundled catalog")?,
                "Bundled catalog. Connect to refresh.".into(),
            ))
        }
    }
}
pub fn filter<'a>(packs: &'a [Pack], query: &str, category: &str) -> Vec<(usize, &'a Pack)> {
    let q = query.trim().to_lowercase();
    packs
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            let text = format!(
                "{} {} {}",
                p.name(),
                p.entry.description.as_deref().unwrap_or(""),
                p.entry.tags.join(" ")
            )
            .to_lowercase();
            text.contains(&q)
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
}
