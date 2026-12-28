//! Opt-in compatibility trial for one reviewed Store release. No friend routing.
use crate::{library, packwiz};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use shared::{ModLoader, ProfileSummary, ServerLaunchTarget};
use std::path::Path;

pub const ID: &str = "voicevanish-mic-test";
pub const URL: &str = "https://modpacks.dylan.lol/voicevanish-mic-test/pack.toml";
const INDEX: &str = "https://modpacks.dylan.lol/voicevanish-mic-test/index.toml";
const MANIFEST_HASH: &str = "96e3aaed3cb4f1bb6dafd83124a61f3ab8fa8580720d1564fe71c18918ad6813";
const INDEX_HASH: &str = "50827b3f02011ae5e516aad2606bf3b9dfb18341a81a5966557e7f55e35549ff";
const HOST: &str = "hub.dylan.lol";

pub fn matches_release(p: &ProfileSummary) -> bool {
    p.id == ID
        && p.installed_pack_version.as_deref() == Some("0.2.0")
        && p.game_version == "26.3"
        && p.loader == ModLoader::Fabric
}

pub fn target() -> ServerLaunchTarget {
    // Minecraft performs SRV resolution. An explicit proxy port changes client policy.
    ServerLaunchTarget {
        name: None,
        address: HOST.into(),
        port: None,
    }
}

#[derive(serde::Deserialize)]
struct Index {
    files: Vec<Entry>,
}
#[derive(serde::Deserialize)]
struct Entry {
    file: String,
    hash: String,
}

fn checked(bytes: &[u8], expected: &str) -> Result<()> {
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == expected,
        "VoiceVanish changed in the Store. Wait for the next Hub test."
    );
    Ok(())
}

async fn fetch(client: &reqwest::Client, url: &str, expected: &str) -> Result<Vec<u8>> {
    let response = client.get(url).send().await?.error_for_status()?;
    let data = crate::cache::body(response, 128 * 1024).await?;
    checked(&data, expected)?;
    Ok(data)
}

fn files(root: &Path, index: &Index) -> Result<()> {
    let ledger = packwiz::load(root)?;
    ensure!(
        ledger.source == URL && ledger.version == "0.2.0",
        "Install VoiceVanish from TheBoysStore first."
    );
    for item in &index.files {
        let path = library::child(root, Path::new(&item.file))?;
        ensure!(
            ledger.files.get(&item.file) == Some(&item.hash)
                && path.is_file()
                && packwiz::digest(&path)? == item.hash,
            "VoiceVanish files changed. Use an unmodified copy for this test."
        );
    }
    for entry in std::fs::read_dir(library::child(root, Path::new("mods"))?)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("Unknown mod filename")?;
        ensure!(
            entry.file_type()?.is_file()
                && index.files.iter().any(|e| e.file == format!("mods/{name}")),
            "Extra mods found. Use an unmodified copy for this test."
        );
    }
    Ok(())
}

fn java25(release: &str) -> bool {
    release
        .lines()
        .any(|l| l == "JAVA_VERSION=\"25\"" || l.starts_with("JAVA_VERSION=\"25."))
        && release.lines().any(|l| {
            matches!(
                l,
                "OS_ARCH=\"amd64\""
                    | "OS_ARCH=\"x86_64\""
                    | "OS_ARCH=\"aarch64\""
                    | "OS_ARCH=\"arm64\""
            )
        })
}

async fn reviewed_index() -> Result<Index> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(12))
        .build()?;
    fetch(&client, URL, MANIFEST_HASH).await?;
    let data = fetch(&client, INDEX, INDEX_HASH).await?;
    let mut index: Index = toml::from_str(std::str::from_utf8(&data)?)?;
    // Packwiz installs the manifest and index alongside the listed files.
    for (file, hash) in [("pack.toml", MANIFEST_HASH), ("index.toml", INDEX_HASH)] {
        index.files.push(Entry {
            file: file.into(),
            hash: hash.into(),
        });
    }
    Ok(index)
}

fn launch_args(args: &[String]) -> Result<()> {
    let mut loaders = args
        .windows(2)
        .filter(|pair| matches!(pair[0].as_str(), "-cp" | "-classpath" | "--class-path"))
        .flat_map(|pair| std::env::split_paths(&pair[1]))
        .filter(|path| {
            path.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("fabric-loader-"))
        });
    ensure!(
        loaders
            .next()
            .is_some_and(|path| path.ends_with("fabric-loader-0.20.1.jar"))
            && loaders.next().is_none(),
        "VoiceVanish needs Fabric Loader 0.20.1. Repair the pack and try again."
    );
    ensure!(
        args.ends_with(&["--quickPlayMultiplayer".into(), HOST.into()]),
        "Minecraft needs Quick Play support to join the Hub."
    );
    Ok(())
}

pub async fn verify(executable: String, args: &[String]) -> Result<()> {
    launch_args(args)?;
    let index = reviewed_index().await?;
    tokio::task::spawn_blocking(move || -> Result<()> {
        let java =
            std::fs::canonicalize(executable).context("Select a 64-bit Java 25 installation.")?;
        let home = java
            .parent()
            .and_then(Path::parent)
            .context("Unknown Java location")?;
        ensure!(
            java25(&std::fs::read_to_string(home.join("release")).unwrap_or_default()),
            "Select 64-bit Java 25 to join the Hub."
        );
        files(&library::profile_root(ID)?, &index)
            .context("Couldn’t verify VoiceVanish. Use an unmodified Store installation.")
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "Downloads the reviewed Store files into a disposable directory without starting Minecraft"]
    async fn live_hub_installation() -> Result<()> {
        let index = reviewed_index().await?;
        let response = reqwest::get(crate::store::DEFAULT_CATALOG)
            .await?
            .error_for_status()?;
        let pack = crate::store::parse(&crate::cache::body(response, 2 * 1024 * 1024).await?)?
            .into_iter()
            .find(|p| p.entry.id == ID && p.entry.pack_url == URL)
            .context("Missing Hub release")?;
        let tmp = tempfile::tempdir()?;
        let r = tmp.path().display();
        let dirs = shared::LauncherDirectories {
            data_dir: format!("{r}/data"),
            cache_dir: format!("{r}/cache"),
            config_dir: format!("{r}/config"),
            log_dir: format!("{r}/logs"),
        };
        let mut resolved = packwiz::resolve(&pack, &dirs).await?;
        assert!(matches_release(&resolved.profile));
        assert_eq!(resolved.loader_version.as_deref(), Some("0.20.1"));
        let root = Path::new(&dirs.data_dir).join("profiles").join(ID);
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(tmp.path().join("records"))?;
        assert_eq!(resolved.files.items.len(), index.files.len());
        for item in &mut resolved.files.items {
            let relative = Path::new(&item.destination).strip_prefix(&root)?;
            if relative == Path::new("pack.toml") {
                item.sha256 = Some(MANIFEST_HASH.into());
            }
            assert!(index
                .files
                .iter()
                .any(|f| Path::new(&f.file) == relative && item.sha256.as_ref() == Some(&f.hash)));
        }
        packwiz::apply(
            &root,
            &tmp.path().join("records"),
            &resolved.files,
            URL,
            "0.2.0",
            |_, _| Ok(()),
        )
        .await?;
        files(&root, &index)
    }
    #[test]
    fn launcher_checks_the_actual_loader_and_address() {
        let mut args = [
            "-cp",
            "libraries/fabric-loader-0.20.1.jar",
            "--quickPlayMultiplayer",
            HOST,
        ]
        .map(str::to_string);
        assert!(launch_args(&args).is_ok());
        args[3] = "hub.dylan.lol:42565".into();
        assert!(launch_args(&args).is_err());
        args[3] = HOST.into();
        args[1] = "libraries/fabric-loader-0.19.3.jar".into();
        assert!(launch_args(&args).is_err());
    }
    #[test]
    fn only_reviewed_release_and_bare_host() {
        let mut p = crate::model::sample_profiles().remove(0);
        p.id = ID.into();
        p.game_version = "26.3".into();
        p.loader = ModLoader::Fabric;
        assert!(!matches_release(&p));
        p.installed_pack_version = Some("0.2.0".into());
        assert!(matches_release(&p));
        p.id = "custom".into();
        assert!(!matches_release(&p));
        assert_eq!(
            launcher_core::multiplayer::address(&target()),
            "hub.dylan.lol"
        );
        assert!(checked(b"drift", MANIFEST_HASH).is_err());
        assert!(java25("JAVA_VERSION=\"25.0.1\"\nOS_ARCH=\"amd64\""));
        assert!(!java25("JAVA_VERSION=\"25\"\nOS_ARCH=\"x86\""));
    }
    #[test]
    fn changed_or_extra_mod_blocks_join_without_touching_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        std::fs::create_dir(root.join("mods"))?;
        let name = "mods/test.jar";
        let path = root.join(name);
        std::fs::write(&path, b"test")?;
        let hash = packwiz::digest(&path)?;
        let index = Index {
            files: vec![Entry {
                file: name.into(),
                hash: hash.clone(),
            }],
        };
        std::fs::write(
            root.join(".packwiz-ledger.json"),
            serde_json::to_vec(
                &serde_json::json!({"source": URL,"version":"0.2.0","files":{(name):hash}}),
            )?,
        )?;
        files(root, &index)?;
        std::fs::write(&path, b"changed")?;
        assert!(files(root, &index).is_err());
        std::fs::write(&path, b"test")?;
        std::fs::write(root.join("mods/extra.jar"), b"extra")?;
        assert!(files(root, &index).is_err());
        assert_eq!(std::fs::read(root.join("mods/extra.jar"))?, b"extra");
        Ok(())
    }
}
