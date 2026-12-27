use super::*;
use crate::curseforge::curseforge_download_url;
use crate::modrinth::{modrinth_version_api_url, modrinth_version_download_item_from_json};
use crate::packwiz::{
    build_packwiz_pack_file_download_plan_from_index, fetch_packwiz_index,
    packwiz_metafile_download_item, packwiz_metafile_local_resolution, parse_packwiz_index_toml,
    parse_packwiz_metafile_toml, parse_packwiz_pack_toml,
};
use shared::{DownloadItem, DownloadKind, DownloadPlan};

#[test]
fn packwiz_pack_toml_parses_standard_manifest_versions() {
    let pack = parse_packwiz_pack_toml(
        r#"name = "WinterPack"
author = "Dylan"
version = "2.3.7"
pack-format = "packwiz:1.1.0"

[index]
file = "index.toml"
hash-format = "sha256"
hash = "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701"

[versions]
forge = "47.4.0"
minecraft = "1.20.1"
"#,
    )
    .expect("pack.toml should parse");

    assert_eq!(pack.name.as_deref(), Some("WinterPack"));
    assert_eq!(pack.author.as_deref(), Some("Dylan"));
    assert_eq!(pack.pack_version, "2.3.7");
    assert_eq!(pack.pack_format.as_deref(), Some("packwiz:1.1.0"));
    assert_eq!(pack.minecraft_version, "1.20.1");
    assert_eq!(pack.loader, ModLoader::Forge);
    assert_eq!(pack.loader_version.as_deref(), Some("47.4.0"));
    assert_eq!(pack.index_file.as_deref(), Some("index.toml"));
    assert_eq!(pack.index_hash_format.as_deref(), Some("sha256"));
}

#[test]
fn packwiz_pack_toml_rejects_multiple_modloaders() {
    assert!(parse_packwiz_pack_toml(
        r#"version = "1.0.0"

[versions]
minecraft = "1.20.1"
forge = "47.4.0"
fabric = "0.16.10"
"#,
    )
    .is_err());
}

#[test]
fn packwiz_index_toml_parses_file_entries() {
    let index = parse_packwiz_index_toml(
        r#"hash-format = "sha256"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

[[files]]
file = "mods/example.pw.toml"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
alias = "mods/example.jar"
metafile = true
preserve = true
"#,
    )
    .expect("index should parse");

    assert_eq!(index.hash_format, "sha256");
    assert_eq!(index.files.len(), 2);
    assert_eq!(index.files[0].file, "config/example.toml");
    assert_eq!(index.files[1].alias.as_deref(), Some("mods/example.jar"));
    assert!(index.files[1].metafile);
    assert!(index.files[1].preserve);
}

#[test]
fn packwiz_index_toml_rejects_escaping_file_paths() {
    assert!(parse_packwiz_index_toml(
        r#"hash-format = "sha256"

[[files]]
file = "../escape.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
    )
    .is_err());
}

#[tokio::test]
async fn packwiz_index_fetch_rejects_pack_manifest_hash_mismatch() {
    let index_body = r#"hash-format = "sha256"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#;
    let (pack_url, request_count) = serve_http_responses(vec![http_response("200 OK", index_body)]);
    let pack_info = PackwizPackInfo {
        name: Some("WinterPack".to_owned()),
        author: None,
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "1.20.1".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: Some("index.toml".to_owned()),
        index_hash_format: Some("sha256".to_owned()),
        index_hash: Some(
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
        ),
    };

    let error = fetch_packwiz_index(&format!("{pack_url}/pack.toml"), &pack_info)
        .await
        .expect_err("index hash mismatch should fail before parsing plan files");

    assert!(
        error.to_string().contains("sha256 mismatch"),
        "expected index hash mismatch error, got {error:#}"
    );
    assert_eq!(request_count.load(Ordering::SeqCst), 1);
}

#[test]
fn packwiz_index_download_plan_resolves_manifest_index_and_files() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let catalog = ModpackCatalogEntry {
        id: "winterpack".to_owned(),
        display_name: Some("WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
        instance_name: "WinterPack".to_owned(),
        description: None,
        author: None,
        tags: Vec::new(),
        last_updated: None,
        category: None,
        min_ram: None,
        recommended_ram: None,
        default_server: None,
        changelog: None,
        default: false,
    };
    let pack = PackwizPackInfo {
        name: Some("WinterPack".to_owned()),
        author: None,
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "1.20.1".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: Some("index.toml".to_owned()),
        index_hash_format: Some("sha256".to_owned()),
        index_hash: Some(
            "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701".to_owned(),
        ),
    };
    let index = parse_packwiz_index_toml(
        r#"hash-format = "sha256"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

[[files]]
file = "mods/example.pw.toml"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
alias = "mods/example.jar"
metafile = true
"#,
    )
    .expect("index should parse");

    let plan =
        build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
            .expect("download plan should build");

    assert_eq!(plan.version_id, "winterpack");
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/pack.toml"
        && item.url == "https://modpacks.dylan.lol/winterpack-modpack/pack.toml"));
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/index.toml"
        && item.url == "https://modpacks.dylan.lol/winterpack-modpack/index.toml"
        && item.sha256.as_deref()
            == Some("e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701")));
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/config/example.toml"
        && item.url == "https://modpacks.dylan.lol/winterpack-modpack/config/example.toml"
        && item.sha256.as_deref()
            == Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")));
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/mods/example.jar"
        && item.url == "https://modpacks.dylan.lol/winterpack-modpack/mods/example.pw.toml"));
}

#[test]
fn packwiz_index_download_plan_marks_preserved_files() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let catalog = ModpackCatalogEntry {
        id: "winterpack".to_owned(),
        display_name: Some("WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
        instance_name: "WinterPack".to_owned(),
        description: None,
        author: None,
        tags: Vec::new(),
        last_updated: None,
        category: None,
        min_ram: None,
        recommended_ram: None,
        default_server: None,
        changelog: None,
        default: false,
    };
    let pack = PackwizPackInfo {
        name: Some("WinterPack".to_owned()),
        author: None,
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "1.20.1".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: Some("index.toml".to_owned()),
        index_hash_format: Some("sha256".to_owned()),
        index_hash: Some(
            "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701".to_owned(),
        ),
    };
    let index = parse_packwiz_index_toml(
        r#"hash-format = "sha256"

[[files]]
file = "config/user-options.txt"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
preserve = true
"#,
    )
    .expect("index should parse");

    let plan =
        build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
            .expect("download plan should build");

    let preserved = plan
        .items
        .iter()
        .find(|item| item.destination == "C:/data/profiles/winterpack/config/user-options.txt")
        .expect("preserved config should be planned");
    assert_eq!(preserved.kind, DownloadKind::PreservedPackFile);
    assert_eq!(
        preserved.sha256.as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
}

#[test]
fn packwiz_index_download_plan_preserves_sha1_hashes() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let catalog = ModpackCatalogEntry {
        id: "winterpack".to_owned(),
        display_name: Some("WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
        instance_name: "WinterPack".to_owned(),
        description: None,
        author: None,
        tags: Vec::new(),
        last_updated: None,
        category: None,
        min_ram: None,
        recommended_ram: None,
        default_server: None,
        changelog: None,
        default: false,
    };
    let pack = PackwizPackInfo {
        name: Some("WinterPack".to_owned()),
        author: None,
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "1.20.1".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: Some("index.toml".to_owned()),
        index_hash_format: Some("sha1".to_owned()),
        index_hash: Some("1111111111111111111111111111111111111111".to_owned()),
    };
    let index = parse_packwiz_index_toml(
        r#"hash-format = "sha1"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
    )
    .expect("sha1 index should parse");

    let plan =
        build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
            .expect("download plan should build");

    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/index.toml"
        && item.sha1.as_deref() == Some("1111111111111111111111111111111111111111")
        && item.sha256.is_none()));
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/config/example.toml"
        && item.sha1.as_deref() == Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        && item.sha256.is_none()));
}

#[test]
fn packwiz_index_download_plan_preserves_sha512_and_md5_hashes() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let catalog = ModpackCatalogEntry {
        id: "winterpack".to_owned(),
        display_name: Some("WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
        instance_name: "WinterPack".to_owned(),
        description: None,
        author: None,
        tags: Vec::new(),
        last_updated: None,
        category: None,
        min_ram: None,
        recommended_ram: None,
        default_server: None,
        changelog: None,
        default: false,
    };
    let pack = PackwizPackInfo {
        name: Some("WinterPack".to_owned()),
        author: None,
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "1.20.1".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: Some("index.toml".to_owned()),
        index_hash_format: Some("md5".to_owned()),
        index_hash: Some("0123456789abcdef0123456789abcdef".to_owned()),
    };
    let index = parse_packwiz_index_toml(
            r#"hash-format = "sha512"

[[files]]
file = "config/example.toml"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
        )
        .expect("sha512 index should parse");

    let plan =
        build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
            .expect("download plan should build");

    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/index.toml"
        && item.md5.as_deref() == Some("0123456789abcdef0123456789abcdef")
        && item.sha1.is_none()
        && item.sha256.is_none()
        && item.sha512.is_none()));
    assert!(plan.items.iter().any(|item| item.destination
            == "C:/data/profiles/winterpack/config/example.toml"
            && item.sha512.as_deref()
                == Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            && item.sha1.is_none()
            && item.sha256.is_none()
            && item.md5.is_none()));
}

#[test]
fn packwiz_index_download_plan_preserves_murmur2_hashes() {
    let directories = LauncherDirectories {
        data_dir: "C:/data".to_owned(),
        config_dir: "C:/config".to_owned(),
        cache_dir: "C:/cache".to_owned(),
        log_dir: "C:/logs".to_owned(),
    };
    let catalog = ModpackCatalogEntry {
        id: "winterpack".to_owned(),
        display_name: Some("WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
        instance_name: "WinterPack".to_owned(),
        description: None,
        author: None,
        tags: Vec::new(),
        last_updated: None,
        category: None,
        min_ram: None,
        recommended_ram: None,
        default_server: None,
        changelog: None,
        default: false,
    };
    let pack = PackwizPackInfo {
        name: Some("WinterPack".to_owned()),
        author: None,
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "1.20.1".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: Some("index.toml".to_owned()),
        index_hash_format: Some("murmur2".to_owned()),
        index_hash: Some("1234567890".to_owned()),
    };
    let index = parse_packwiz_index_toml(
        r#"hash-format = "murmur2"

[[files]]
file = "mods/example.jar"
hash = "987654321"
"#,
    )
    .expect("murmur2 index should parse");

    let plan =
        build_packwiz_pack_file_download_plan_from_index(&catalog, &pack, &index, &directories)
            .expect("download plan should build");

    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/index.toml"
        && item.murmur2.as_deref() == Some("1234567890")
        && item.sha1.is_none()
        && item.sha256.is_none()
        && item.sha512.is_none()
        && item.md5.is_none()));
    assert!(plan.items.iter().any(|item| item.destination
        == "C:/data/profiles/winterpack/mods/example.jar"
        && item.murmur2.as_deref() == Some("987654321")
        && item.sha1.is_none()
        && item.sha256.is_none()
        && item.sha512.is_none()
        && item.md5.is_none()));
}

#[test]
fn pack_profile_uses_catalog_and_packwiz_metadata() {
    let catalog = ModpackCatalogEntry {
        id: "winterpack".to_owned(),
        display_name: Some("WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
        instance_name: "WinterPack".to_owned(),
        description: Some("Official WinterPack release".to_owned()),
        author: Some("Dylan".to_owned()),
        tags: vec!["featured".to_owned()],
        last_updated: Some("10/30/2025".to_owned()),
        category: Some("themed".to_owned()),
        min_ram: Some(4096),
        recommended_ram: Some(6144),
        default_server: None,
        changelog: Some("Version 2.0.2".to_owned()),
        default: true,
    };
    let pack = PackwizPackInfo {
        name: Some("Pack TOML Name".to_owned()),
        author: Some("Dylan".to_owned()),
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "1.20.1".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: Some("index.toml".to_owned()),
        index_hash_format: Some("sha256".to_owned()),
        index_hash: Some(
            "e2094593a8e660f9157ceb54bec8f3cf8194f833f3e31fd55a77324fb84fe701".to_owned(),
        ),
    };

    let profile = pack_profile_from_catalog_entry_and_pack_info(&catalog, &pack)
        .expect("profile should build");

    assert_eq!(profile.id, "winterpack");
    assert_eq!(profile.name, "WinterPack");
    assert_eq!(profile.loader, ModLoader::Forge);
    assert_eq!(profile.game_version, "1.20.1");
    assert_eq!(profile.installed_pack_version.as_deref(), Some("2.3.7"));
    assert_eq!(profile.memory_mb, 6144);
}

#[test]
fn pack_profile_rejects_invalid_packwiz_minecraft_version() {
    let catalog = ModpackCatalogEntry {
        id: "winterpack".to_owned(),
        display_name: Some("WinterPack".to_owned()),
        pack_url: "https://modpacks.dylan.lol/winterpack-modpack/pack.toml".to_owned(),
        instance_name: "WinterPack".to_owned(),
        description: None,
        author: None,
        tags: Vec::new(),
        last_updated: None,
        category: None,
        min_ram: None,
        recommended_ram: None,
        default_server: None,
        changelog: None,
        default: false,
    };
    let pack = PackwizPackInfo {
        name: Some("WinterPack".to_owned()),
        author: None,
        pack_version: "2.3.7".to_owned(),
        pack_format: Some("packwiz:1.1.0".to_owned()),
        minecraft_version: "not-a-version".to_owned(),
        loader: ModLoader::Forge,
        loader_version: Some("47.4.0".to_owned()),
        index_file: None,
        index_hash_format: None,
        index_hash: None,
    };

    assert!(pack_profile_from_catalog_entry_and_pack_info(&catalog, &pack).is_err());
}

#[test]
fn profile_repair_version_comes_from_profile_catalog() {
    let profiles = vec![ProfileSummary {
        id: "latest-release".to_owned(),
        name: "Latest Release".to_owned(),
        loader: ModLoader::Vanilla,
        game_version: "1.21.8".to_owned(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }];

    let version = profile_game_version_from_profiles("latest-release", &profiles).unwrap();

    assert_eq!(version, "1.21.8");
}

#[test]
fn install_pack_rejects_unknown_packs() {
    assert!(plan_install_pack("missing-pack").is_err());
    assert!(install_pack("missing-pack").is_err());
}

#[test]
fn packwiz_metafile_resolves_direct_url_download_item() {
    let metafile_item = DownloadItem {
        id: "sodium-metafile".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://packs.example/winterpack/mods/sodium.pw.toml".to_owned(),
        sha1: None,
        sha256: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned()),
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: "C:/data/profiles/winterpack/mods/sodium.pw.toml".to_owned(),
    };
    let resolved = packwiz_metafile_download_item(
        &metafile_item,
        r#"
name = "Sodium"
filename = "sodium-fabric.jar"
side = "client"

[download]
url = "https://cdn.example/mods/sodium-fabric.jar"
hash-format = "sha256"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
"#,
    )
    .expect("metafile should resolve")
    .expect("client metafile should apply");

    assert_eq!(resolved.id, "sodium-resolved");
    assert_eq!(resolved.kind, DownloadKind::PackFile);
    assert_eq!(resolved.url, "https://cdn.example/mods/sodium-fabric.jar");
    assert_eq!(resolved.sha1, None);
    assert_eq!(
        resolved.sha256.as_deref(),
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    );
    assert_eq!(
        resolved.destination,
        "C:/data/profiles/winterpack/mods/sodium-fabric.jar"
    );
}

#[tokio::test]
async fn packwiz_metafile_fetch_rejects_index_hash_mismatch() {
    let metafile_body = r#"
name = "Sodium"
filename = "sodium-fabric.jar"
side = "client"

[download]
url = "https://cdn.example/mods/sodium-fabric.jar"
hash-format = "sha256"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
"#;
    let (url, request_count) = serve_http_responses(vec![http_response("200 OK", metafile_body)]);
    let metafile_url = format!("{url}/sodium.pw.toml");
    let plan = DownloadPlan {
        version_id: "winterpack".to_owned(),
        items: vec![DownloadItem {
            id: "sodium-metafile".to_owned(),
            kind: DownloadKind::PackFile,
            url: metafile_url,
            sha1: None,
            sha256: Some(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            ),
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(metafile_body.len() as u64),
            destination: "C:/data/profiles/winterpack/mods/sodium.pw.toml".to_owned(),
        }],
    };

    let error = fetch_packwiz_metafile_download_plan(&plan)
        .await
        .expect_err("metafile hash mismatch should fail before resolving download metadata");

    assert!(
        error.to_string().contains("sha256 mismatch"),
        "expected hash mismatch error, got {error:#}"
    );
    assert_eq!(request_count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn packwiz_client_inventory_includes_disabled_options_but_never_server_mods() {
    let body = r#"
name = "Optional client mod"
filename = "optional.jar"
side = "client"
[download]
url = "https://cdn.example/optional.jar"
hash-format = "sha256"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
[option]
optional = true
default = false
"#;
    let server = body.replace("side = \"client\"", "side = \"server\"");
    let responses = vec![
        http_response("200 OK", body),
        http_response("200 OK", &server),
        http_response("200 OK", body),
        http_response("200 OK", &server),
    ];
    let (url, requests) = serve_http_responses(responses);
    let items = [("client", body), ("server", server.as_str())]
        .into_iter()
        .map(|(name, body)| DownloadItem {
            id: name.into(),
            kind: DownloadKind::PackFile,
            url: format!("{url}/{name}.pw.toml"),
            sha1: None,
            sha256: Some(format!("{:x}", Sha256::digest(body.as_bytes()))),
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(body.len() as u64),
            destination: format!("/fixture/mods/{name}.pw.toml"),
        })
        .collect();
    let plan = DownloadPlan {
        version_id: "fixture".into(),
        items,
    };
    let mods = fetch_packwiz_client_mods(&plan).await.unwrap();
    assert_eq!(mods.len(), 1);
    assert_eq!(mods[0].name, "Optional client mod");
    assert!(mods[0].optional);
    assert!(!mods[0].default);
    assert!(mods[0].download.destination.ends_with("optional.jar"));
    assert!(fetch_packwiz_metafile_download_plan(&plan)
        .await
        .unwrap()
        .is_none());
    assert_eq!(requests.load(Ordering::SeqCst), 4);
}

#[test]
fn packwiz_metafile_skips_server_only_and_disabled_optional_files() {
    let metafile_item = DownloadItem {
        id: "server-only-metafile".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://packs.example/winterpack/mods/server-only.pw.toml".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: "C:/data/profiles/winterpack/mods/server-only.pw.toml".to_owned(),
    };

    let server_only = packwiz_metafile_download_item(
        &metafile_item,
        r#"
filename = "server-only.jar"
side = "server"

[download]
url = "https://cdn.example/mods/server-only.jar"
hash-format = "sha1"
hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
    )
    .expect("server-only metafile should parse");
    assert!(server_only.is_none());

    let disabled_optional = packwiz_metafile_download_item(
        &metafile_item,
        r#"
filename = "optional.jar"
side = "both"

[download]
url = "https://cdn.example/mods/optional.jar"
hash-format = "sha1"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

[option]
optional = true
default = false
"#,
    )
    .expect("optional metafile should parse");
    assert!(disabled_optional.is_none());
}

#[test]
fn packwiz_metafile_rejects_unsafe_filename_and_unsupported_hash() {
    let metafile_item = DownloadItem {
        id: "bad-metafile".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://packs.example/winterpack/mods/bad.pw.toml".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: "C:/data/profiles/winterpack/mods/bad.pw.toml".to_owned(),
    };

    let traversal = packwiz_metafile_download_item(
        &metafile_item,
        r#"
filename = "../bad.jar"

[download]
url = "https://cdn.example/mods/bad.jar"
hash-format = "sha256"
hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
"#,
    );
    assert!(traversal.is_err());

    let unsupported_hash = packwiz_metafile_download_item(
        &metafile_item,
        r#"
filename = "bad.jar"

[download]
url = "https://cdn.example/mods/bad.jar"
hash-format = "sha384"
hash = "1234"
"#,
    );
    assert!(unsupported_hash.is_err());
}

#[test]
fn packwiz_metafile_resolves_direct_url_murmur2_download_item() {
    let metafile_item = DownloadItem {
        id: "sodium-metafile".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://packs.example/winterpack/mods/sodium.pw.toml".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: "C:/data/profiles/winterpack/mods/sodium.pw.toml".to_owned(),
    };
    let metafile = parse_packwiz_metafile_toml(
        r#"
name = "Sodium"
filename = "sodium.jar"

[download]
url = "https://cdn.example/mods/sodium.jar"
hash-format = "murmur2"
hash = "1234567890"
"#,
    )
    .expect("murmur2 metafile should parse");

    let item = packwiz_metafile_local_resolution(&metafile_item, &metafile)
        .expect("direct resolver should succeed")
        .expect("direct resolver should return item");

    assert_eq!(
        item.destination,
        "C:/data/profiles/winterpack/mods/sodium.jar"
    );
    assert_eq!(item.murmur2.as_deref(), Some("1234567890"));
    assert!(item.sha1.is_none());
    assert!(item.sha256.is_none());
    assert!(item.sha512.is_none());
    assert!(item.md5.is_none());
}

#[test]
fn packwiz_metafile_resolves_modrinth_provider_download_item() {
    let metafile_item = DownloadItem {
        id: "iris-metafile".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://packs.example/winterpack/mods/iris.pw.toml".to_owned(),
        sha1: None,
        sha256: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned()),
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: "C:/data/profiles/winterpack/mods/iris.pw.toml".to_owned(),
    };
    let metafile = parse_packwiz_metafile_toml(
        r#"
name = "Iris"
filename = "iris-fabric.jar"
side = "both"

[update.modrinth]
mod-id = "YL57xq9U"
version = "abc_123-Version"
"#,
    )
    .expect("provider-only metafile should parse");

    assert!(packwiz_metafile_local_resolution(&metafile_item, &metafile)
        .expect("direct resolver should not fail")
        .is_none());
    assert_eq!(
        modrinth_version_api_url(
            metafile
                .update
                .as_ref()
                .and_then(|update| update.modrinth.as_ref())
                .expect("modrinth metadata")
                .version
                .as_str()
        )
        .expect("version URL should build"),
        "https://api.modrinth.com/v2/version/abc_123-Version"
    );

    let resolved = modrinth_version_download_item_from_json(
        &metafile_item,
        &metafile,
        r#"
{
  "id": "abc_123-Version",
  "files": [
    {
      "url": "https://cdn.modrinth.com/data/YL57xq9U/versions/abc/iris-fabric-sources.jar",
      "filename": "iris-fabric-sources.jar",
      "primary": false,
      "size": 10,
      "hashes": { "sha1": "1111111111111111111111111111111111111111" }
    },
    {
      "url": "https://cdn.modrinth.com/data/YL57xq9U/versions/abc/iris-fabric.jar",
      "filename": "iris-fabric.jar",
      "primary": true,
      "size": 12345,
      "hashes": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
    }
  ]
}
"#,
    )
    .expect("Modrinth response should resolve")
    .expect("download item should be produced");

    assert_eq!(resolved.id, "iris-resolved");
    assert_eq!(resolved.kind, DownloadKind::PackFile);
    assert_eq!(
        resolved.url,
        "https://cdn.modrinth.com/data/YL57xq9U/versions/abc/iris-fabric.jar"
    );
    assert_eq!(
        resolved.sha1.as_deref(),
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    );
    assert_eq!(resolved.sha256, None);
    assert_eq!(resolved.size, Some(12345));
    assert_eq!(
        resolved.destination,
        "C:/data/profiles/winterpack/mods/iris-fabric.jar"
    );
}

#[test]
fn packwiz_metafile_resolves_curseforge_provider_download_item() {
    let metafile_item = DownloadItem {
        id: "journeymap-metafile".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://packs.example/winterpack/mods/journeymap.pw.toml".to_owned(),
        sha1: None,
        sha256: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned()),
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: "C:/data/profiles/winterpack/mods/journeymap.pw.toml".to_owned(),
    };
    let resolved = packwiz_metafile_download_item(
        &metafile_item,
        r#"
name = "JourneyMap"
filename = "journeymap.jar"
side = "both"

[download]
hash-format = "sha1"
hash = "cccccccccccccccccccccccccccccccccccccccc"
mode = "metadata:curseforge"

[update.curseforge]
project-id = 32274
file-id = 5622881
"#,
    )
    .expect("CurseForge metafile should resolve")
    .expect("client metafile should apply");

    assert_eq!(resolved.id, "journeymap-resolved");
    assert_eq!(resolved.kind, DownloadKind::PackFile);
    assert_eq!(
        resolved.url,
        "https://edge.forgecdn.net/files/5622/881/journeymap.jar"
    );
    assert_eq!(
        resolved.sha1.as_deref(),
        Some("cccccccccccccccccccccccccccccccccccccccc")
    );
    assert_eq!(resolved.sha256, None);
    assert_eq!(
        resolved.destination,
        "C:/data/profiles/winterpack/mods/journeymap.jar"
    );
}

#[test]
fn curseforge_download_url_uses_file_id_path_and_encoded_filename() {
    let url = curseforge_download_url(930207, 5650506, "noisium-forge-2.3.0+mc1.20-1.20.1.jar")
        .expect("curseforge URL should build");

    assert_eq!(
        url,
        "https://edge.forgecdn.net/files/5650/506/noisium-forge-2.3.0%2Bmc1.20-1.20.1.jar"
    );
}

#[test]
fn packwiz_metafile_rejects_bad_curseforge_metadata() {
    assert!(parse_packwiz_metafile_toml(
        r#"
filename = "bad.jar"

[download]
hash-format = "sha1"
hash = "cccccccccccccccccccccccccccccccccccccccc"
mode = "metadata:curseforge"

[update.curseforge]
project-id = 0
file-id = 5622881
"#,
    )
    .is_err());

    assert!(parse_packwiz_metafile_toml(
        r#"
filename = "bad.jar"

[update.curseforge]
project-id = 32274
file-id = 5622881
"#,
    )
    .is_err());

    assert!(parse_packwiz_metafile_toml(
        r#"
filename = "bad.jar"

[download]
hash-format = "sha1"
hash = "cccccccccccccccccccccccccccccccccccccccc"
mode = "metadata:unknown"
"#,
    )
    .is_err());
}

#[test]
fn packwiz_metafile_rejects_bad_modrinth_metadata_and_response_hashes() {
    assert!(parse_packwiz_metafile_toml(
        r#"
filename = "bad.jar"

[update.modrinth]
version = "../escape"
"#,
    )
    .is_err());

    let metafile_item = DownloadItem {
        id: "bad-modrinth-metafile".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://packs.example/winterpack/mods/bad-modrinth.pw.toml".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: "C:/data/profiles/winterpack/mods/bad-modrinth.pw.toml".to_owned(),
    };
    let metafile = parse_packwiz_metafile_toml(
        r#"
filename = "bad.jar"

[update.modrinth]
version = "safeVersion"
"#,
    )
    .expect("safe provider metadata should parse");

    assert!(modrinth_version_download_item_from_json(
        &metafile_item,
        &metafile,
        r#"
{
  "id": "safeVersion",
  "files": [
    {
      "url": "https://cdn.modrinth.com/data/example/versions/safe/bad.jar",
      "filename": "bad.jar",
      "primary": true,
      "hashes": { "sha1": "not-a-valid-sha1" }
    }
  ]
}
"#,
    )
    .is_err());
}
