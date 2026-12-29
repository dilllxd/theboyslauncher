//! Advisory checks on declarations already read by the editor. No guesses from
//! filenames, no mod execution, and no automatic removal of conflicting files.
use crate::library::ModFile;
use serde::{Deserialize, Serialize};
use shared::ModLoader;
use std::collections::{HashMap, HashSet};

#[derive(Default, Serialize, Deserialize)]
pub struct Manifest {
    ids: Vec<String>,
    aliases: Vec<String>,
    requires: Vec<String>,
    minecraft: Option<String>,
    excludes: Vec<String>,
    bundled: bool,
    server_only: bool,
    loader: Option<ModLoader>,
}

fn id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

impl Manifest {
    pub(super) fn fabric(v: &serde_json::Value) -> Self {
        let mut info = Self {
            loader: Some(ModLoader::Fabric),
            server_only: v["environment"] == "server",
            bundled: v["jars"].as_array().is_some_and(|a| !a.is_empty()),
            ..Default::default()
        };
        if let Some(name) = v["id"].as_str().filter(|s| id(s)) {
            info.ids.push(name.to_owned());
        }
        if let Some(aliases) = v["provides"].as_array() {
            info.aliases.extend(
                aliases
                    .iter()
                    .filter_map(|a| a.as_str())
                    .filter(|s| id(s))
                    .map(str::to_owned),
            );
        }
        if let Some(required) = v["depends"].as_object() {
            info.minecraft = required
                .get("minecraft")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            info.requires
                .extend(required.keys().filter(|s| id(s)).cloned());
        }
        // Versioned breaks and soft conflicts are outside these checks.
        if let Some(breaks) = v["breaks"].as_object() {
            for (name, range) in breaks {
                if id(name) && range == "*" {
                    info.excludes.push(name.clone());
                }
            }
        }
        info
    }

    pub(super) fn forge(v: &toml::Value, neo: bool, bundled: bool) -> Self {
        let mut info = Self {
            loader: Some(if neo {
                ModLoader::Neoforge
            } else {
                ModLoader::Forge
            }),
            bundled,
            ..Default::default()
        };
        let Some(mods) = v.get("mods").and_then(|v| v.as_array()) else {
            return info;
        };
        for item in mods {
            let Some(owner) = item.get("modId").and_then(|v| v.as_str()).filter(|s| id(s)) else {
                continue;
            };
            info.ids.push(owner.to_owned());
            let Some(deps) = v
                .get("dependencies")
                .and_then(|d| d.get(owner))
                .and_then(|v| v.as_array())
            else {
                continue;
            };
            for dep in deps {
                let field = |key: &str| dep.get(key).and_then(|v| v.as_str());
                let Some(name) = field("modId").filter(|s| id(s)) else {
                    continue;
                };
                if !matches!(field("side"), None | Some("BOTH" | "CLIENT")) {
                    continue;
                }
                let required = if neo {
                    matches!(field("type"), None | Some("required"))
                        && dep.get("mandatory").and_then(|v| v.as_bool()) != Some(false)
                } else {
                    dep.get("mandatory").and_then(|v| v.as_bool()) == Some(true)
                };
                if required {
                    if name == "minecraft" {
                        info.minecraft = field("versionRange").map(str::to_owned);
                    }
                    info.requires.push(name.into());
                } else if neo
                    && field("type") == Some("incompatible")
                    && matches!(field("versionRange"), None | Some("*"))
                {
                    info.excludes.push(name.into());
                }
            }
        }
        info
    }
}

// Only decide on ordinary numeric releases and simple loader predicates.
// Unknown syntax, alternative ranges and snapshots are left to the loader.
fn release(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    parts.next().is_none().then_some([major, minor, patch])
}

fn game_matches(game: &str, range: &str, loader: &ModLoader) -> Option<bool> {
    let version = release(game)?;
    let range = range.trim();
    if *loader == ModLoader::Fabric {
        let mut matches = true;
        for term in range.split_whitespace() {
            let i = term.find(|ch: char| ch.is_ascii_digit())?;
            let n = release(&term[i..])?;
            matches &= match &term[..i] {
                "" | "=" => version == n,
                ">=" => version >= n,
                ">" => version > n,
                "<=" => version <= n,
                "<" => version < n,
                _ => return None,
            };
        }
        return Some(matches);
    }
    // NeoForge’s VersionSupportMatrix also accepts mods targeting 1.21
    // when the game is 1.21.1. Only warn if both versions are excluded.
    if *loader == ModLoader::Neoforge
        && version == [1, 21, 1]
        && game_matches("1.21", range, loader) == Some(true)
    {
        return Some(true);
    }
    // Maven bare versions are recommendations. Only bracketed limits bind.
    let inner = range.strip_prefix(['[', '('])?.strip_suffix([']', ')'])?;
    if let Some((lo, hi)) = inner.split_once(',') {
        let lower = if lo.is_empty() {
            true
        } else {
            let n = release(lo.trim())?;
            version > n || (range.starts_with('[') && version == n)
        };
        let upper = if hi.is_empty() {
            true
        } else {
            let n = release(hi.trim())?;
            version < n || (range.ends_with(']') && version == n)
        };
        Some(lower && upper)
    } else if range.starts_with('[') && range.ends_with(']') {
        Some(version == release(inner)?)
    } else {
        None
    }
}

pub fn annotate(files: &mut [ModFile], manifests: &[Manifest], profile: &shared::ProfileSummary) {
    // Only the matching loader's declarations describe this client session.
    let loader = &profile.loader;
    let built_in = match loader {
        ModLoader::Fabric => "fabricloader",
        ModLoader::Forge => "forge",
        ModLoader::Neoforge => "neoforge",
        _ => return,
    };
    let active = |m: &Manifest| m.loader.as_ref() == Some(loader) && !m.server_only;
    let mut owners = HashMap::<&str, usize>::new();
    let mut present = HashSet::from(["minecraft", built_in]);
    if *loader == ModLoader::Fabric {
        present.insert("java");
    }
    let mut complete = true;
    for (file, m) in files.iter().zip(manifests) {
        if !file.enabled || m.server_only {
            continue;
        }
        // An unreadable or mixed-loader JAR, or a nested library, can supply
        // an apparently missing dependency. Suppress absence claims in that case.
        if !active(m) || m.bundled || m.ids.is_empty() {
            complete = false;
        }
        if !active(m) {
            continue;
        }
        let ids: HashSet<_> = m.ids.iter().map(String::as_str).collect();
        for name in ids {
            *owners.entry(name).or_default() += 1;
            present.insert(name);
        }
        present.extend(m.aliases.iter().map(String::as_str));
    }

    for (file, m) in files.iter_mut().zip(manifests) {
        if !file.enabled || !active(m) {
            continue;
        }
        if m.ids
            .iter()
            .any(|name| owners.get(name.as_str()).copied().unwrap_or(0) > 1)
        {
            file.issue = Some(format!(
                "Duplicate mod. Keep only one copy. This file is {}.",
                super::clean(&file.name)
            ));
        } else if m
            .minecraft
            .as_deref()
            .and_then(|range| game_matches(&profile.game_version, range, loader))
            == Some(false)
        {
            file.issue = Some(format!(
                "This mod needs a different Minecraft version. Find a mod release for {}.",
                super::clean(&profile.game_version)
            ));
        } else if let Some(name) = m
            .excludes
            .iter()
            .find(|name| id(name) && present.contains(name.as_str()))
        {
            file.issue = Some(format!(
                "Doesn’t work with {name}. Use only one of these mods."
            ));
        } else if complete {
            if let Some(name) = m
                .requires
                .iter()
                .find(|name| id(name) && !present.contains(name.as_str()))
            {
                file.issue = Some(format!("Needs {name}. Turn it on or add it to this pack."));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_definite_game_version_mismatches_trigger_advice() {
        let game = "1.21.1";
        for (loader, range, expected) in [
            (ModLoader::Forge, "[1.21.1]", Some(true)),
            (ModLoader::Neoforge, "[1.20,1.21.1)", Some(true)),
            (ModLoader::Neoforge, "[1.21, 1.21.1)", Some(true)),
            (ModLoader::Neoforge, "[1.20,1.21)", Some(false)),
            (ModLoader::Forge, "[1.21,1.21.1)", Some(false)),
            (ModLoader::Forge, "(,1.21.1]", Some(true)),
            (ModLoader::Forge, "[1.21.2,)", Some(false)),
            (ModLoader::Forge, "[1.18],[1.21.1]", None),
            (ModLoader::Fabric, ">=1.20 <1.21", Some(false)),
            (ModLoader::Fabric, "=1.21.1", Some(true)),
            (ModLoader::Fabric, "~1.21", None),
            (ModLoader::Fabric, "1.21.x", None),
            (ModLoader::Fabric, "1.22-pre1", None),
        ] {
            assert_eq!(game_matches(game, range, &loader), expected, "{range}");
        }
    }
}
