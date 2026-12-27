//! Bounded, non-executing reads of mod manifests and embedded icons. Never extracts a JAR.
pub mod checks;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};
#[derive(Default, Serialize, Deserialize)]
pub struct Info {
    pub name: Option<String>,
    pub icon: Option<String>,
    pub manifest: checks::Manifest,
}
fn entry<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>> {
    let f = zip.by_name(name)?;
    ensure!(f.size() <= limit, "Mod metadata too large");
    let mut b = Vec::new();
    f.take(limit + 1).read_to_end(&mut b)?;
    ensure!(b.len() as u64 <= limit, "Mod metadata too large");
    Ok(b)
}
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .take(96)
        .collect()
}
pub fn inspect(root: &Path, jar: &Path) -> Result<Info> {
    let meta = std::fs::metadata(jar)?;
    ensure!(
        meta.len() <= 512 * 1024 * 1024,
        "Mod is too large to inspect"
    );
    let key = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "v2:{}:{}:{:?}",
                jar.file_name()
                    .context("Missing mod name")?
                    .to_string_lossy(),
                meta.len(),
                meta.modified()?
            )
            .as_bytes()
        )
    );
    let dir = crate::library::child(root, Path::new(".mod-icons"))?;
    let cache = crate::library::child(root, Path::new(&format!(".mod-icons/{key}.json")))?;
    if let Some(bytes) = crate::cache::read(&cache, 32 * 1024) {
        if let Ok(info) = serde_json::from_slice::<Info>(&bytes) {
            return Ok(info);
        }
    }
    let mut z = zip::ZipArchive::new(std::fs::File::open(jar)?)?;
    ensure!(z.len() <= 20000, "Too many JAR entries");
    let mut info = Info::default();
    let mut logo = None;
    if let Ok(bytes) = entry(&mut z, "fabric.mod.json", 128 * 1024) {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            info.manifest = checks::Manifest::fabric(&v);
            info.name = v["name"].as_str().map(clean);
            logo = v["icon"].as_str().map(str::to_owned).or_else(|| {
                v["icon"]
                    .as_object()?
                    .values()
                    .find_map(|v| v.as_str().map(str::to_owned))
            });
        }
    }
    if info.name.is_none() {
        if let Ok(bytes) = entry(&mut z, "quilt.mod.json", 128 * 1024) {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                let v = &v["quilt_loader"]["metadata"];
                info.name = v["name"].as_str().map(clean);
                logo = v["icon"].as_str().map(str::to_owned);
            }
        }
    }
    if info.name.is_none() {
        for path in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
            if let Ok(bytes) = entry(&mut z, path, 128 * 1024) {
                if let Ok(v) = std::str::from_utf8(&bytes)?.parse::<toml::Value>() {
                    info.manifest = checks::Manifest::forge(
                        &v,
                        path == "META-INF/neoforge.mods.toml",
                        z.by_name("META-INF/jarjar/metadata.json").is_ok(),
                    );
                    if let Some(v) = v
                        .get("mods")
                        .and_then(|a| a.as_array())
                        .and_then(|a| a.first())
                    {
                        info.name = v.get("displayName").and_then(|s| s.as_str()).map(clean);
                        logo = v
                            .get("logoFile")
                            .and_then(|s| s.as_str())
                            .map(str::to_owned);
                    }
                }
            }
            if info.name.is_some() {
                break;
            }
        }
    }
    if let Some(name) = logo {
        if let Ok(bytes) = entry(&mut z, &name, 256 * 1024) {
            let mut reader =
                image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(1024);
            limits.max_image_height = Some(1024);
            limits.max_alloc = Some(8 * 1024 * 1024);
            reader.limits(limits);
            if let Ok(image) = reader.decode() {
                std::fs::create_dir_all(&dir)?;
                let relative = format!(".mod-icons/{key}.png");
                let destination = crate::library::child(root, Path::new(&relative))?;
                image.thumbnail(64, 64).save(&destination)?;
                info.icon = Some(relative);
            }
        }
    }
    std::fs::create_dir_all(&dir)?;
    crate::store::atomic_json(&cache, &info)?;
    Ok(info)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_fabric_and_forge_names_without_executing_or_extracting() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        for (i, manifest, body, name) in [
            (
                0,
                "fabric.mod.json",
                r#"{"name":"Sodium","icon":"../../bad.png"}"#,
                "Sodium",
            ),
            (
                1,
                "META-INF/mods.toml",
                "[[mods]]\nmodId='jade'\ndisplayName='Jade'",
                "Jade",
            ),
        ] {
            let path = root.path().join(format!("{i}.jar"));
            let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            z.start_file(manifest, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(body.as_bytes()).unwrap();
            z.finish().unwrap();
            let info = inspect(root.path(), &path).unwrap();
            assert_eq!(info.name.as_deref(), Some(name));
            assert!(info.icon.is_none());
        }
        assert_eq!(clean("A\u{202e}\nB"), "AB");
    }
}
