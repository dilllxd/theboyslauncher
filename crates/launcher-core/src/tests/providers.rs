use super::*;
use crate::atlauncher::{
    atlauncher_install_plan_from_config_json, atlauncher_search_results_from_json,
    latest_atlauncher_version_id_from_packs_json,
};
use crate::curseforge::{
    curseforge_download_plan_from_file, curseforge_exact_project_file_download_plan,
    curseforge_exact_project_id_query, curseforge_file_from_file_json,
    curseforge_keyless_search_results, curseforge_manifest_download_item_from_resolved_file,
    curseforge_project_id_from_search_json, curseforge_search_result_from_project_json,
    curseforge_search_results_from_json, curseforge_slug_file_download_plan,
    curseforge_slug_latest_download_plan, CurseForgeFileHashResponse, CurseForgeFileResponse,
    CurseForgeManifestFile,
};
use crate::discovery::{
    discover_provider_result_from_query, ftb_private_code_from_all_sources_query,
    interleave_discover_provider_results,
};
use crate::ftb::{
    ftb_install_plan_from_version_json, ftb_legacy_metadata_from_xml,
    ftb_legacy_search_results_from_xml, ftb_modpack_ids_from_index_json,
    ftb_search_result_from_pack_json, latest_ftb_version_id_from_pack_json,
};
use crate::modrinth::{
    modrinth_archive_resolution_from_version_json, modrinth_archive_resolution_from_versions_json,
    modrinth_search_results_from_json,
};
use crate::technic::{
    extract_technic_zip_root_to_profile, technic_search_results_from_json,
    technic_solder_download_plan_from_build_json, TechnicModpackMetadata,
};
use shared::{
    DiscoverModpackSearchResult, DownloadKind, DownloadPlan, InstallDiscoveredModpackRequest,
    LauncherOperation,
};

#[test]
fn modrinth_search_results_keep_modpack_hits_and_loader_summary() {
    let results = modrinth_search_results_from_json(
        r#"{
              "hits": [
                {
                  "project_id": "5FFgwNNP",
                  "project_type": "modpack",
                  "slug": "cobblemon-fabric",
                  "author": "CobbledStudios",
                  "title": "Cobblemon Official Modpack [Fabric]",
                  "description": "The official modpack of the Cobblemon mod, for Fabric!",
                  "categories": ["adventure", "fabric", "multiplayer", "fabric"],
                  "versions": ["1.20.1", "1.21.1"],
                  "downloads": 8260045,
                  "follows": 2433,
                  "icon_url": "https://cdn.modrinth.com/data/5FFgwNNP/icon.png",
                  "latest_version": "Lydu1ZNo"
                },
                {
                  "project_id": "sodium",
                  "project_type": "mod",
                  "slug": "sodium",
                  "author": "JellySquid",
                  "title": "Sodium",
                  "description": "Not a modpack",
                  "categories": ["fabric"],
                  "versions": ["1.21.1"]
                }
              ],
              "offset": 0,
              "limit": 2,
              "total_hits": 2
            }"#,
    )
    .expect("search response should parse");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].project_id, "5FFgwNNP");
    assert_eq!(results[0].title, "Cobblemon Official Modpack [Fabric]");
    assert_eq!(results[0].loaders, vec!["fabric"]);
    assert_eq!(results[0].game_versions, vec!["1.20.1", "1.21.1"]);
    assert_eq!(results[0].latest_version_id.as_deref(), Some("Lydu1ZNo"));
}

#[test]
fn curseforge_search_results_select_downloadable_modpack_file() {
    let results = curseforge_search_results_from_json(
            r#"{
              "data": [
                {
                  "id": 890405,
                  "name": "Enigmatica 9 Expert",
                  "slug": "enigmatica9expert",
                  "summary": "An expert pack.",
                  "downloadCount": 2400000,
                  "authors": [{ "name": "EnigmaticaModpacks" }],
                  "logo": {
                    "thumbnailUrl": "https://media.forgecdn.net/avatars/890/icon.png"
                  },
                  "latestFiles": [
                    {
                      "id": 5650506,
                      "displayName": "1.27.0",
                      "fileName": "Enigmatica9Expert-1.27.0.zip",
                      "downloadUrl": "https://edge.forgecdn.net/files/5650/506/Enigmatica9Expert-1.27.0.zip",
                      "gameVersions": ["1.19.2", "Forge"],
                      "hashes": [{ "value": "0123456789abcdef0123456789abcdef01234567", "algo": 1 }]
                    }
                  ]
                }
              ]
            }"#,
        )
        .expect("CurseForge search response should parse");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].provider, "curseforge");
    assert_eq!(results[0].project_id, "890405");
    assert_eq!(results[0].latest_version_id.as_deref(), Some("5650506"));
    assert_eq!(results[0].game_versions, vec!["1.19.2"]);
    assert_eq!(results[0].loaders, vec!["forge"]);
    assert!(results[0].install_available);
}

#[test]
fn curseforge_search_results_keep_pack_files_without_direct_download_url() {
    let results = curseforge_search_results_from_json(
        r#"{
              "data": [
                {
                  "id": 890405,
                  "name": "Enigmatica 9 Expert",
                  "slug": "enigmatica9expert",
                  "summary": "An expert pack.",
                  "downloadCount": 2400000,
                  "authors": [{ "name": "EnigmaticaModpacks" }],
                  "latestFiles": [
                    {
                      "id": 5650506,
                      "displayName": "1.27.0",
                      "fileName": "Enigmatica9Expert-1.27.0.zip",
                      "gameVersions": ["1.19.2", "Forge"],
                      "hashes": [{ "value": "0123456789abcdef0123456789abcdef01234567", "algo": 1 }]
                    }
                  ]
                }
              ]
            }"#,
    )
    .expect("CurseForge search response should parse");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].latest_version_id.as_deref(), Some("5650506"));
    assert!(results[0].install_available);
}

#[test]
fn curseforge_project_id_resolves_from_slug_search_results() {
    let project_id = curseforge_project_id_from_search_json(
        r#"{
              "data": [
                {
                  "id": 890405,
                  "name": "Enigmatica 9 Expert",
                  "slug": "enigmatica9expert",
                  "summary": "An expert pack."
                },
                {
                  "id": 123,
                  "name": "Different Pack",
                  "slug": "different-pack",
                  "summary": "Not the requested pack."
                }
              ]
            }"#,
        "enigmatica9expert",
    )
    .expect("CurseForge slug should resolve");

    assert_eq!(project_id, 890405);
}

#[test]
fn curseforge_exact_project_id_query_accepts_prism_style_hash_id() {
    assert_eq!(
        curseforge_exact_project_id_query("#890405").expect("exact project query should parse"),
        Some(890405)
    );
    assert_eq!(
        curseforge_exact_project_id_query("enigmatica").expect("non exact query should parse"),
        None
    );
}

#[test]
fn curseforge_project_response_builds_search_result_with_icon() {
    let result = curseforge_search_result_from_project_json(
            r#"{
              "data": {
                "id": 890405,
                "name": "Enigmatica 9 Expert",
                "slug": "enigmatica9expert",
                "summary": "An expert pack.",
                "downloadCount": 2400000,
                "authors": [{ "name": "EnigmaticaModpacks" }],
                "logo": {
                  "title": "icon.png",
                  "thumbnailUrl": "https://media.forgecdn.net/avatars/890/icon.png",
                  "url": "https://media.forgecdn.net/avatars/890/full.png"
                },
                "latestFiles": [
                  {
                    "id": 5650506,
                    "displayName": "1.27.0",
                    "fileName": "Enigmatica9Expert-1.27.0.zip",
                    "downloadUrl": "https://edge.forgecdn.net/files/5650/506/Enigmatica9Expert-1.27.0.zip",
                    "gameVersions": ["1.19.2", "Forge"]
                  }
                ]
              }
            }"#,
        )
        .expect("CurseForge project response should parse");

    assert_eq!(result.provider, "curseforge");
    assert_eq!(result.project_id, "890405");
    assert_eq!(result.slug, "enigmatica9expert");
    assert_eq!(
        result.icon_url.as_deref(),
        Some("https://media.forgecdn.net/avatars/890/icon.png")
    );
    assert_eq!(result.latest_version_id.as_deref(), Some("5650506"));
    assert!(result.install_available);
}

#[test]
fn curseforge_keyless_search_browses_seed_packs_without_api_key() {
    let results = curseforge_keyless_search_results("", 2)
        .expect("keyless CurseForge browse should return seed packs");

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].provider, "curseforge");
    assert_eq!(results[0].project_id, "enigmatica9expert");
    assert_eq!(results[0].title, "Enigmatica 9 Expert");
    assert!(results[0].install_available);
    assert!(results[0].latest_version_id.is_none());
    assert_eq!(results[0].loaders, vec!["forge"]);
}

#[test]
fn curseforge_keyless_search_matches_known_pack_query() {
    let results = curseforge_keyless_search_results("enigmatica", 12)
        .expect("keyless CurseForge search should match known packs");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].project_id, "enigmatica9expert");
    assert_eq!(results[0].game_versions, vec!["1.19.2"]);
}

#[test]
fn curseforge_keyless_search_accepts_public_pack_page_url() {
    let results = curseforge_keyless_search_results(
        "https://www.curseforge.com/minecraft/modpacks/enigmatica9expert",
        12,
    )
    .expect("keyless CurseForge search should parse pack page links");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].project_id, "enigmatica9expert");
    assert_eq!(results[0].title, "Enigmatica 9 Expert");
}

#[test]
fn curseforge_keyless_search_builds_installable_slug_guess() {
    let results = curseforge_keyless_search_results("Some New Pack", 12)
        .expect("keyless CurseForge search should build a slug suggestion");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].project_id, "some-new-pack");
    assert_eq!(results[0].title, "Some New Pack");
    assert!(results[0].install_available);
}

#[test]
fn curseforge_file_response_builds_archive_download_plan() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let file = curseforge_file_from_file_json(
            r#"{
              "data": {
                "id": 5650506,
                "displayName": "1.27.0",
                "fileName": "Enigmatica9Expert-1.27.0.zip",
                "fileLength": 123456,
                "downloadUrl": "https://edge.forgecdn.net/files/5650/506/Enigmatica9Expert-1.27.0.zip",
                "gameVersions": ["1.19.2", "Forge"],
                "hashes": [
                  { "value": "0123456789abcdef0123456789abcdef01234567", "algo": 1 },
                  { "value": "0123456789abcdef0123456789abcdef", "algo": 2 }
                ]
              }
            }"#,
        )
        .expect("CurseForge file should parse");

    let plan = curseforge_download_plan_from_file(
        890405,
        Some("Enigmatica 9 Expert"),
        &file,
        &directories,
    )
    .expect("download plan should build");

    assert_eq!(plan.project_id, 890405);
    assert_eq!(plan.file_id, 5650506);
    assert_eq!(plan.name, "Enigmatica 9 Expert");
    assert_eq!(plan.archive_download_plan.items.len(), 1);
    let item = &plan.archive_download_plan.items[0];
    assert_eq!(
        item.url,
        "https://edge.forgecdn.net/files/5650/506/Enigmatica9Expert-1.27.0.zip"
    );
    assert_eq!(
        item.sha1.as_deref(),
        Some("0123456789abcdef0123456789abcdef01234567")
    );
    assert_eq!(
        item.md5.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );
    assert!(item.destination.ends_with(
        "cache/modpack-archives/curseforge-890405-5650506/Enigmatica9Expert-1.27.0.zip"
    ));
}

#[test]
fn curseforge_manifest_resolved_file_builds_mod_download_item() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let profile_root = root.path().join("profiles/stoneblock-4");
    let mods_dir = profile_root.join("mods");
    let manifest_file = CurseForgeManifestFile {
        project_id: 12345,
        file_id: 67890,
        file_name: None,
        download_url: None,
        required: true,
    };
    let resolved = CurseForgeFileResponse {
        id: 67890,
        display_name: Some("Example Mod".to_owned()),
        file_name: Some("example-neoforge.jar".to_owned()),
        file_length: Some(42),
        download_url: Some(
            "https://edge.forgecdn.net/files/67/890/example-neoforge.jar".to_owned(),
        ),
        game_versions: vec!["1.21.1".to_owned(), "NeoForge".to_owned()],
        hashes: vec![
            CurseForgeFileHashResponse {
                value: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                algo: 1,
            },
            CurseForgeFileHashResponse {
                value: "0123456789abcdef0123456789abcdef".to_owned(),
                algo: 2,
            },
        ],
    };

    let item = curseforge_manifest_download_item_from_resolved_file(
        &manifest_file,
        &resolved,
        &profile_root,
        &mods_dir,
    )
    .expect("resolved CurseForge file should build a mod download item");

    assert_eq!(item.id, "curseforge-mod-12345-67890");
    assert_eq!(item.kind, DownloadKind::PackFile);
    assert_eq!(
        item.url,
        "https://edge.forgecdn.net/files/67/890/example-neoforge.jar"
    );
    assert_eq!(
        item.sha1.as_deref(),
        Some("0123456789abcdef0123456789abcdef01234567")
    );
    assert_eq!(
        item.md5.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );
    assert_eq!(item.size, Some(42));
    assert!(item
        .destination
        .ends_with("profiles/stoneblock-4/mods/example-neoforge.jar"));
}

#[test]
fn curseforge_manifest_resolved_file_falls_back_to_public_download_url() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let profile_root = root.path().join("profiles/stoneblock-4");
    let mods_dir = profile_root.join("mods");
    let manifest_file = CurseForgeManifestFile {
        project_id: 448233,
        file_id: 8287097,
        file_name: None,
        download_url: None,
        required: true,
    };
    let resolved = CurseForgeFileResponse {
        id: 8287097,
        display_name: None,
        file_name: Some("entityculling-neoforge-1.10.5-mc1.21.1.jar".to_owned()),
        file_length: Some(123),
        download_url: None,
        game_versions: Vec::new(),
        hashes: Vec::new(),
    };

    let item = curseforge_manifest_download_item_from_resolved_file(
        &manifest_file,
        &resolved,
        &profile_root,
        &mods_dir,
    )
    .expect("resolved CurseForge file without direct URL should use public fallback");

    assert_eq!(
        item.url,
        "https://www.curseforge.com/api/v1/mods/448233/files/8287097/download"
    );
    assert!(item
        .destination
        .ends_with("profiles/stoneblock-4/mods/entityculling-neoforge-1.10.5-mc1.21.1.jar"));
    assert_eq!(item.size, Some(123));
}

#[test]
fn curseforge_exact_project_file_links_build_keyless_download_plan() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let request = InstallDiscoveredModpackRequest {
        provider: "curseforge".to_owned(),
        project_id: "890405".to_owned(),
        version_id: Some("5650506".to_owned()),
        name: Some("Enigmatica 9 Expert".to_owned()),
    };

    let plan = curseforge_exact_project_file_download_plan(&request, &directories)
        .expect("exact project file request should plan")
        .expect("numeric project/file request should use keyless direct plan");

    assert_eq!(plan.project_id, 890405);
    assert_eq!(plan.file_id, 5650506);
    assert_eq!(plan.name, "Enigmatica 9 Expert");
    assert_eq!(plan.file_name, "curseforge-890405-5650506.zip");
    let item = &plan.archive_download_plan.items[0];
    assert_eq!(
        item.url,
        "https://www.curseforge.com/api/v1/mods/890405/files/5650506/download"
    );
    assert!(item.sha1.is_none());
    assert!(item.md5.is_none());
    assert!(item.destination.ends_with(
        "cache/modpack-archives/curseforge-890405-5650506/curseforge-890405-5650506.zip"
    ));
}

#[test]
fn curseforge_slug_file_links_build_keyless_download_plan() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let request = InstallDiscoveredModpackRequest {
        provider: "curseforge".to_owned(),
        project_id: "enigmatica9expert".to_owned(),
        version_id: Some("5650506".to_owned()),
        name: Some("Enigmatica 9 Expert".to_owned()),
    };

    let plan = curseforge_slug_file_download_plan(&request, &directories)
        .expect("slug file request should plan")
        .expect("slug/file request should use keyless web download plan");

    assert_eq!(plan.project_id, 0);
    assert_eq!(plan.file_id, 5650506);
    assert_eq!(plan.name, "Enigmatica 9 Expert");
    assert_eq!(plan.file_name, "curseforge-enigmatica9expert-5650506.zip");
    let item = &plan.archive_download_plan.items[0];
    assert_eq!(
        item.url,
        "https://www.curseforge.com/minecraft/modpacks/enigmatica9expert/download/5650506"
    );
    assert!(item.sha1.is_none());
    assert!(item.md5.is_none());
    assert!(item.destination.ends_with(
            "cache/modpack-archives/curseforge-enigmatica9expert-5650506/curseforge-enigmatica9expert-5650506.zip"
        ));
}

#[test]
fn curseforge_plain_slug_links_build_keyless_latest_download_plan() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let request = InstallDiscoveredModpackRequest {
        provider: "curseforge".to_owned(),
        project_id: "enigmatica9expert".to_owned(),
        version_id: None,
        name: Some("Enigmatica 9 Expert".to_owned()),
    };

    let plan = curseforge_slug_latest_download_plan(&request, &directories)
        .expect("plain slug request should plan")
        .expect("plain slug request should use keyless latest download plan");

    assert_eq!(plan.project_id, 0);
    assert_eq!(plan.file_id, 0);
    assert_eq!(plan.name, "Enigmatica 9 Expert");
    assert_eq!(plan.file_name, "curseforge-enigmatica9expert-latest.zip");
    let item = &plan.archive_download_plan.items[0];
    assert_eq!(
        item.url,
        "https://www.curseforge.com/minecraft/modpacks/enigmatica9expert/download"
    );
    assert!(item.sha1.is_none());
    assert!(item.md5.is_none());
    assert!(item.destination.ends_with(
            "cache/modpack-archives/curseforge-enigmatica9expert-latest/curseforge-enigmatica9expert-latest.zip"
        ));
}

#[test]
fn all_discover_search_uses_public_catalog_providers() {
    assert_eq!(
        DISCOVER_SEARCH_PROVIDERS,
        &[
            "curseforge",
            "modrinth",
            "atlauncher",
            "ftb",
            "ftb_legacy",
            "technic"
        ]
    );
    assert!(
        !DISCOVER_SEARCH_PROVIDERS.contains(&"ftb_private"),
        "private FTB packs require a code and should not be queried by All sources"
    );
}

#[test]
fn all_discover_search_extracts_private_ftb_shortcut_codes() {
    assert_eq!(
        ftb_private_code_from_all_sources_query("private:FamilyCode"),
        Some("FamilyCode".to_owned())
    );
    assert_eq!(
        ftb_private_code_from_all_sources_query("ftb private FamilyCode"),
        Some("FamilyCode".to_owned())
    );
    assert_eq!(
        ftb_private_code_from_all_sources_query("ftb-private FamilyCode"),
        Some("FamilyCode".to_owned())
    );
    assert_eq!(
        ftb_private_code_from_all_sources_query("ftb_private FamilyCode"),
        Some("FamilyCode".to_owned())
    );
    assert_eq!(ftb_private_code_from_all_sources_query("private:"), None);
    assert_eq!(
        ftb_private_code_from_all_sources_query("private:family code"),
        None
    );
    assert_eq!(ftb_private_code_from_all_sources_query("family code"), None);
}

#[test]
fn all_discover_search_interleaves_provider_results_before_truncating() {
    let results = interleave_discover_provider_results(
        vec![
            vec![
                discover_test_result("curseforge", "curseforge-one"),
                discover_test_result("curseforge", "curseforge-two"),
                discover_test_result("curseforge", "curseforge-three"),
            ],
            vec![
                discover_test_result("modrinth", "modrinth-one"),
                discover_test_result("modrinth", "modrinth-two"),
            ],
            vec![discover_test_result("technic", "technic-one")],
        ],
        5,
    );

    assert_eq!(
        results
            .iter()
            .map(|result| format!("{}:{}", result.provider, result.slug))
            .collect::<Vec<_>>(),
        vec![
            "curseforge:curseforge-one",
            "modrinth:modrinth-one",
            "technic:technic-one",
            "curseforge:curseforge-two",
            "modrinth:modrinth-two",
        ]
    );
}

#[test]
fn discover_provider_query_recognizes_provider_page_links() {
    let cases = [
            (
                "https://modrinth.com/modpack/fabulously-optimized/version/abc123",
                "modrinth",
                "fabulously-optimized",
                Some("abc123"),
            ),
            (
                "https://www.curseforge.com/minecraft/modpacks/enigmatica9expert/files/5650506",
                "curseforge",
                "enigmatica9expert",
                Some("5650506"),
            ),
            (
                "https://atlauncher.com/pack/SevTechAges/versions/3.2.3",
                "atlauncher",
                "SevTechAges",
                Some("3.2.3"),
            ),
            (
                "https://feed-the-beast.com/modpacks/126-ftb-presents-direwolf20-1-21/versions/12482",
                "ftb",
                "126",
                Some("12482"),
            ),
            (
                "https://dist.creeper.host/FTB2/modpacks/FTBAcademy/1_1_0/FTBAcademy.zip",
                "ftb_legacy",
                "public:FTBAcademy:FTBAcademy.zip",
                Some("1.1.0"),
            ),
            (
                "https://www.technicpack.net/modpack/tekxit-3-official-1122.123456",
                "technic",
                "tekxit-3-official-1122",
                None,
            ),
            (
                "prismlauncher://install?platform=modrinth&projectId=fabulously-optimized&versionId=preview",
                "modrinth",
                "fabulously-optimized",
                Some("preview"),
            ),
            (
                "multimc://install?platform=flame&addonId=890405&fileId=5650506",
                "curseforge",
                "890405",
                Some("5650506"),
            ),
            (
                "prismlauncher://install?platform=atlauncher&pack=SevTechAges&version=3.2.3",
                "atlauncher",
                "SevTechAges",
                Some("3.2.3"),
            ),
            (
                "prismlauncher://install?platform=ftb&packId=126&versionId=12482",
                "ftb",
                "126",
                Some("12482"),
            ),
            (
                "prismlauncher://install?platform=ftb-legacy&pack=FTBAcademy&file=FTBAcademy.zip&version=1.1.0",
                "ftb_legacy",
                "public:FTBAcademy:FTBAcademy.zip",
                Some("1.1.0"),
            ),
            (
                "prismlauncher://install?platform=ftb-private&code=familycode",
                "ftb_private",
                "familycode",
                None,
            ),
            (
                "prismlauncher://install?platform=technic&slug=hexxit&build=1.0.10",
                "technic",
                "hexxit",
                Some("1.0.10"),
            ),
        ];

    for (url, provider, project_id, version_id) in cases {
        let result = discover_provider_result_from_query(url)
            .expect("provider link should parse")
            .expect("provider link should return a result");
        assert_eq!(result.provider, provider);
        assert_eq!(result.project_id, project_id);
        assert_eq!(result.latest_version_id.as_deref(), version_id);
        assert!(result.install_available);
    }
}

#[test]
fn discover_provider_query_recognizes_curseforge_install_scheme() {
    let result =
        discover_provider_result_from_query("curseforge://install?addonId=890405&fileId=5650506")
            .expect("curseforge install link should parse")
            .expect("curseforge install link should return a result");

    assert_eq!(result.provider, "curseforge");
    assert_eq!(result.project_id, "890405");
    assert_eq!(result.latest_version_id.as_deref(), Some("5650506"));
    assert!(result.install_available);
}

fn discover_test_result(provider: &str, slug: &str) -> DiscoverModpackSearchResult {
    DiscoverModpackSearchResult {
        provider: provider.to_owned(),
        project_id: slug.to_owned(),
        slug: slug.to_owned(),
        title: slug.to_owned(),
        description: "Test modpack.".to_owned(),
        author: "Test".to_owned(),
        icon_url: None,
        downloads: 0,
        follows: 0,
        game_versions: Vec::new(),
        loaders: Vec::new(),
        latest_version_id: None,
        install_available: true,
        install_note: None,
    }
}

#[test]
fn atlauncher_search_results_filter_public_packs() {
    let results = atlauncher_search_results_from_json(
        r#"{
              "error": false,
              "code": 200,
              "data": [
                {
                  "id": 468,
                  "name": "SevTech: Ages",
                  "safeName": "SevTechAges",
                  "type": "public",
                  "versions": [
                    { "version": "3.2.2", "minecraft": "1.12.2", "published": 1639190275 },
                    { "version": "3.2.3", "minecraft": "1.12.2", "published": 1639772583 }
                  ]
                },
                {
                  "id": 11,
                  "name": "Private Server",
                  "safeName": "PrivateServer",
                  "type": "private",
                  "versions": []
                }
              ]
            }"#,
        "sevtech",
        12,
    )
    .expect("ATLauncher response should parse");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].provider, "atlauncher");
    assert_eq!(results[0].project_id, "SevTechAges");
    assert_eq!(results[0].title, "SevTech: Ages");
    assert_eq!(results[0].game_versions, vec!["1.12.2"]);
    assert_eq!(results[0].latest_version_id.as_deref(), Some("3.2.3"));
    assert!(results[0].install_available);
    assert!(results[0].install_note.is_none());
}

#[test]
fn atlauncher_latest_version_resolves_from_pack_index() {
    let version = latest_atlauncher_version_id_from_packs_json(
        r#"{
              "data": [
                {
                  "name": "SevTech: Ages",
                  "safeName": "SevTechAges",
                  "type": "public",
                  "versions": [
                    { "version": "3.2.2", "minecraft": "1.12.2", "published": 1639190275 },
                    { "version": "3.2.3", "minecraft": "1.12.2", "published": 1639772583 }
                  ]
                }
              ]
            }"#,
        "sevtechages",
    )
    .expect("ATLauncher latest version should resolve");

    assert_eq!(version, "3.2.3");
}

#[test]
fn atlauncher_install_plan_builds_profile_and_downloads() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let plan = atlauncher_install_plan_from_config_json(
        "SevTechAges",
        "3.2.3",
        Some("SevTech: Ages"),
        &directories,
        r#"{
              "version": "3.2.3",
              "minecraft": "1.12.2",
              "loader": {
                "type": "forge",
                "metadata": {
                  "minecraft": "1.12.2",
                  "version": "14.23.5.2860",
                  "rawVersion": "1.12.2-14.23.5.2860"
                }
              },
              "mods": [
                {
                  "name": "No World Gen 5 You",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/SevTechAges/files/3.2.3/NoWorldgen5You-1.12.2-1.0.6.jar",
                  "file": "NoWorldgen5You-1.12.2-1.0.6.jar",
                  "md5": "232105adbce120e493bb7f53ccdb232b",
                  "filesize": 16882,
                  "client": true,
                  "server": true,
                  "optional": false
                },
                {
                  "name": "Server Script",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/SevTechAges/files/3.2.3/server-only.jar",
                  "file": "server-only.jar",
                  "client": false,
                  "server": true,
                  "optional": false
                },
                {
                  "name": "Optional Client Mod",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/SevTechAges/files/3.2.3/optional.jar",
                  "file": "optional.jar",
                  "client": true,
                  "optional": true
                }
              ]
            }"#,
    )
    .expect("ATLauncher install plan should parse");

    assert_eq!(plan.profile.id, "atlauncher-sevtechages");
    assert_eq!(plan.profile.name, "SevTech: Ages");
    assert_eq!(plan.profile.loader, ModLoader::Forge);
    assert_eq!(plan.profile.game_version, "1.12.2");
    assert_eq!(plan.loader_version.as_deref(), Some("14.23.5.2860"));
    assert_eq!(plan.file_download_plan.items.len(), 1);
    let item = &plan.file_download_plan.items[0];
    assert_eq!(item.kind, DownloadKind::PackFile);
    assert_eq!(
            item.url,
            "https://download.nodecdn.net/containers/atl/packs/SevTechAges/files/3.2.3/NoWorldgen5You-1.12.2-1.0.6.jar"
        );
    assert_eq!(
        item.md5.as_deref(),
        Some("232105adbce120e493bb7f53ccdb232b")
    );
    assert!(item
        .destination
        .replace('\\', "/")
        .ends_with("data/profiles/atlauncher-sevtechages/mods/NoWorldgen5You-1.12.2-1.0.6.jar"));
}

#[test]
fn atlauncher_install_plan_downloads_and_extracts_configs_bundle() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let plan = atlauncher_install_plan_from_config_json(
        "SevTechAges",
        "3.2.3",
        Some("SevTech: Ages"),
        &directories,
        r#"{
              "version": "3.2.3",
              "minecraft": "1.12.2",
              "loader": {
                "type": "forge",
                "metadata": {
                  "minecraft": "1.12.2",
                  "version": "14.23.5.2860",
                  "rawVersion": "1.12.2-14.23.5.2860"
                }
              },
              "mods": [
                {
                  "name": "No World Gen 5 You",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/SevTechAges/files/3.2.3/NoWorldgen5You-1.12.2-1.0.6.jar",
                  "file": "NoWorldgen5You-1.12.2-1.0.6.jar",
                  "client": true,
                  "optional": false
                }
              ],
              "configs": {
                "sha1": "d7ab58e918e97e30e751df6c2a58383c432d4185",
                "filesize": 20926719
              }
            }"#,
    )
    .expect("ATLauncher install plan should parse configs");

    let config_archive = plan
        .extract_archives
        .iter()
        .find(|archive| archive.label == "config files")
        .expect("config archive path should be planned");
    let config_item = plan
        .file_download_plan
        .items
        .iter()
        .find(|item| item.id == "atlauncher-configs-atlauncher-sevtechages")
        .expect("configs download should be included");
    assert_eq!(
        config_item.url,
        "https://download.nodecdn.net/containers/atl/packs/SevTechAges/versions/3.2.3/Configs.zip"
    );
    assert_eq!(
        config_item.sha1.as_deref(),
        Some("d7ab58e918e97e30e751df6c2a58383c432d4185")
    );
    assert_eq!(config_item.size, Some(20926719));

    write_zip_archive(
        &config_archive.archive_path,
        &[
            ("config/example.cfg", b"enabled=true"),
            ("scripts/main.zs", b"print('hi');"),
        ],
    );
    let extraction =
        extract_atlauncher_archives(&plan.extract_archives, &plan.profile, &directories)
            .expect("configs should extract");

    assert_eq!(extraction.operation, LauncherOperation::ImportProfile);
    assert!(root
        .path()
        .join("data/profiles/atlauncher-sevtechages/config/example.cfg")
        .is_file());
    assert!(root
        .path()
        .join("data/profiles/atlauncher-sevtechages/scripts/main.zs")
        .is_file());
}

#[test]
fn atlauncher_install_plan_extracts_client_archive_entries() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let plan = atlauncher_install_plan_from_config_json(
        "ExtractPack",
        "1.0.0",
        Some("Extract Pack"),
        &directories,
        r#"{
              "version": "1.0.0",
              "minecraft": "1.12.2",
              "loader": {
                "type": "forge",
                "metadata": { "version": "14.23.5.2860" }
              },
              "mods": [
                {
                  "name": "Client Scripts",
                  "type": "extract",
                  "extractTo": "root",
                  "extractFolder": "overrides",
                  "download": "server",
                  "url": "packs/ExtractPack/files/1.0.0/client-scripts.zip",
                  "file": "client-scripts.zip",
                  "md5": "0123456789abcdef0123456789abcdef",
                  "filesize": 1234,
                  "client": true,
                  "optional": false
                },
                {
                  "name": "Normal Mod",
                  "type": "mods",
                  "download": "server",
                  "url": "packs/ExtractPack/files/1.0.0/normal.jar",
                  "file": "normal.jar",
                  "client": true,
                  "optional": false
                }
              ]
            }"#,
    )
    .expect("ATLauncher extract entry should plan");

    let extract_archive = plan
        .extract_archives
        .iter()
        .find(|archive| archive.label == "Client Scripts")
        .expect("extract archive should be planned");
    assert_eq!(extract_archive.destination_dir, PathBuf::new());
    assert_eq!(extract_archive.strip_prefix.as_deref(), Some("overrides"));
    let extract_item = plan
        .file_download_plan
        .items
        .iter()
        .find(|item| {
            item.id
                .starts_with("atlauncher-extract-atlauncher-extractpack")
        })
        .expect("extract archive download should be included");
    assert_eq!(
            extract_item.url,
            "https://download.nodecdn.net/containers/atl/packs/ExtractPack/files/1.0.0/client-scripts.zip"
        );
    assert_eq!(
        extract_item.md5.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );

    write_zip_archive(
        &extract_archive.archive_path,
        &[
            ("overrides/scripts/main.zs", b"print('hi');"),
            ("overrides/config/example.cfg", b"enabled=true"),
            ("server-only/skip.txt", b"skip"),
        ],
    );
    extract_atlauncher_archives(&plan.extract_archives, &plan.profile, &directories)
        .expect("extract archive should unpack");

    assert!(root
        .path()
        .join("data/profiles/atlauncher-extractpack/scripts/main.zs")
        .is_file());
    assert!(root
        .path()
        .join("data/profiles/atlauncher-extractpack/config/example.cfg")
        .is_file());
    assert!(!root
        .path()
        .join("data/profiles/atlauncher-extractpack/server-only/skip.txt")
        .exists());
}

#[test]
fn ftb_search_result_extracts_latest_version_targets() {
    let result = ftb_search_result_from_pack_json(
        r#"{
              "id": 126,
              "name": "FTB Presents Direwolf20 1.21",
              "synopsis": "Join Direwolf20 for an immersive Minecraft journey.",
              "installs": 47091,
              "plays": 239067,
              "authors": [{ "id": 8, "name": "FTB Team", "type": "team" }],
              "versions": [
                {
                  "id": 12482,
                  "name": "1.0.0",
                  "updated": 1726343594,
                  "targets": [
                    { "version": "21.1.51", "name": "neoforge", "type": "modloader" },
                    { "version": "1.21.1", "name": "minecraft", "type": "game" }
                  ]
                }
              ],
              "art": [
                { "url": "https://apps.modpacks.ch/modpacks/art/115/logo.png", "type": "square" }
              ]
            }"#,
    )
    .expect("FTB pack response should parse");

    assert_eq!(result.provider, "ftb");
    assert_eq!(result.project_id, "126");
    assert_eq!(result.title, "FTB Presents Direwolf20 1.21");
    assert_eq!(result.author, "FTB Team");
    assert_eq!(result.game_versions, vec!["1.21.1"]);
    assert_eq!(result.loaders, vec!["neoforge"]);
    assert_eq!(result.latest_version_id.as_deref(), Some("12482"));
    assert_eq!(
        result.icon_url.as_deref(),
        Some("https://apps.modpacks.ch/modpacks/art/115/logo.png")
    );
    assert!(result.install_available);
}

#[test]
fn ftb_search_index_keeps_only_ftb_pack_ids() {
    let pack_ids = ftb_modpack_ids_from_index_json(
        r#"{
              "packs": [14, 24, 31],
              "curseforge": [281999, 1103362],
              "total": 5,
              "limit": 10,
              "refreshed": 1782935236
            }"#,
    )
    .expect("FTB search index should parse");

    assert_eq!(pack_ids, vec![14, 24, 31]);
}

#[test]
fn ftb_latest_version_resolves_from_pack_detail() {
    let version = latest_ftb_version_id_from_pack_json(
        r#"{
              "id": 126,
              "name": "FTB Presents Direwolf20 1.21",
              "versions": [
                { "id": 12000, "updated": 1700000000, "targets": [] },
                { "id": 12482, "updated": 1726343594, "targets": [] }
              ]
            }"#,
    )
    .expect("FTB latest version should resolve");

    assert_eq!(version, "12482");
}

#[test]
fn ftb_legacy_search_results_parse_public_feed() {
    let results = ftb_legacy_search_results_from_xml(
        r#"<modpacks>
              <modpack
                author="The FTB Team"
                description="Learn modded Minecraft.&lt;br&gt;Quest-guided."
                name="FTB Academy"
                version="1.1.0"
                mcVersion="1.12.2"
                dir="FTBAcademy"
                url="FTBAcademy.zip"
                oldVersions="1.1.0;1.0.0" />
              <modpack
                author="Broken"
                description="No version."
                name="Broken Pack"
                version=""
                mcVersion="1.12.2"
                dir="Broken"
                url="Broken.zip"
                oldVersions="" />
            </modpacks>"#,
        "public",
        None,
    )
    .expect("FTB Legacy feed should parse");

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(result.provider, "ftb_legacy");
    assert_eq!(result.project_id, "public:FTBAcademy:FTBAcademy.zip");
    assert_eq!(result.slug, "FTBAcademy");
    assert_eq!(result.title, "FTB Academy");
    assert_eq!(result.author, "The FTB Team");
    assert_eq!(result.game_versions, vec!["1.12.2"]);
    assert_eq!(result.latest_version_id.as_deref(), Some("1.1.0"));
    assert!(result.install_available);
    assert!(result
        .install_note
        .as_deref()
        .unwrap_or_default()
        .contains("common FTB Legacy zips"));
    assert_eq!(result.description, "Learn modded Minecraft. Quest-guided.");
}

#[test]
fn ftb_private_search_results_preserve_private_code() {
    let results = ftb_legacy_search_results_from_xml(
        r#"<modpacks>
              <modpack
                author=""
                description="Shared with friends."
                name="Family Pack"
                version="1.0.0"
                mcVersion="1.12.2"
                dir="FamilyPack"
                url="FamilyPack.zip"
                oldVersions="" />
            </modpacks>"#,
        "private",
        Some("familycode"),
    )
    .expect("FTB private feed should parse");

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(result.provider, "ftb_private");
    assert_eq!(
        result.project_id,
        "private:familycode:FamilyPack:FamilyPack.zip"
    );
    assert_eq!(result.author, "Private FTB Legacy");
    assert_eq!(result.latest_version_id.as_deref(), Some("1.0.0"));
    assert!(result.install_available);
}

#[test]
fn technic_search_results_parse_list_and_single_pack() {
    let results = technic_search_results_from_json(
        r#"{
              "modpacks": [
                {
                  "id": "552552",
                  "name": "Hexxit",
                  "slug": "hexxit",
                  "url": "https://www.technicpack.net/modpack/hexxit.552552",
                  "iconUrl": "https://cdn.technicpack.net/platform2/pack-icons/552552.png"
                },
                {
                  "id": "vanilla",
                  "name": "Vanilla",
                  "slug": "vanilla",
                  "iconUrl": "https://cdn.technicpack.net/platform2/pack-icons/vanilla.png"
                }
              ]
            }"#,
        12,
    )
    .expect("Technic search response should parse");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].provider, "technic");
    assert_eq!(results[0].project_id, "hexxit");
    assert_eq!(results[0].title, "Hexxit");
    assert!(!results[0].install_available);
    assert!(results[0]
        .install_note
        .as_deref()
        .unwrap_or_default()
        .contains("metadata/download resolution"));

    let single = technic_search_results_from_json(
        r#"{
              "id": 552552,
              "name": "hexxit",
              "displayName": "Hexxit",
              "user": "sct",
              "minecraft": "1.4.7",
              "version": "1.0.11",
              "url": "https://downloads.example.com/hexxit.zip",
              "installs": 7792104,
              "runs": 51297193,
              "description": "Gear up and set forth.",
              "icon": { "url": "https://cdn.technicpack.net/platform2/pack-icons/552552.png" }
            }"#,
        12,
    )
    .expect("Technic single response should parse");

    assert_eq!(single.len(), 1);
    assert_eq!(single[0].slug, "hexxit");
    assert_eq!(single[0].game_versions, vec!["1.4.7"]);
    assert_eq!(single[0].latest_version_id.as_deref(), Some("1.0.11"));
    assert_eq!(single[0].downloads, 7_792_104);
    assert!(single[0].install_available);
    assert!(single[0]
        .install_note
        .as_deref()
        .unwrap_or_default()
        .contains("direct Technic zip"));

    let solder = technic_search_results_from_json(
        r#"{
              "name": "the-1122-pack",
              "displayName": "The 1.12.2 Pack",
              "minecraft": "1.12.2",
              "solder": "https://solder.technicpack.net/api/"
            }"#,
        12,
    )
    .expect("Technic Solder response should parse");
    assert_eq!(solder.len(), 1);
    assert!(solder[0].install_available);
    assert!(solder[0]
        .install_note
        .as_deref()
        .unwrap_or_default()
        .contains("Solder"));
}

#[test]
fn technic_archive_builds_install_plan_and_extracts_files() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let archive_path = root.path().join("tekxit.zip");
    write_zip_archive(
        &archive_path,
        &[
            (
                "bin/version.json",
                br#"{
                      "inheritsFrom": "1.12.2",
                      "libraries": [
                        { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }
                      ]
                    }"#,
            ),
            ("mods/example.jar", b"mod"),
            ("config/example.cfg", b"config"),
        ],
    );
    let download_plan = TechnicModpackDownloadPlan {
        slug: "tekxit-3-official-1122".to_owned(),
        name: "Tekxit 3 [Official]".to_owned(),
        minecraft_version: "1.12.2".to_owned(),
        pack_version: Some("1.3".to_owned()),
        archive_download_plan: DownloadPlan {
            version_id: "technic-archive-test".to_owned(),
            items: Vec::new(),
        },
        archive_path: archive_path.clone(),
        module_archive_paths: Vec::new(),
        source_kind: TechnicModpackDownloadKind::DirectZip,
    };

    let plan = build_technic_modpack_archive_install_plan(
        &archive_path,
        &download_plan,
        None,
        &directories,
    )
    .expect("Technic archive should build an install plan");
    assert_eq!(plan.profile.id, "technic-tekxit-3-official-1122");
    assert_eq!(plan.profile.loader, ModLoader::Forge);
    assert_eq!(plan.profile.game_version, "1.12.2");
    assert_eq!(plan.loader_version.as_deref(), Some("14.23.5.2860"));
    assert_eq!(plan.profile.installed_pack_version.as_deref(), Some("1.3"));

    extract_technic_modpack_archive(&archive_path, &plan, &directories)
        .expect("Technic archive should extract");
    let profile_root =
        profile_data_dir(&directories, &plan.profile.id).expect("profile root should resolve");
    assert!(profile_root.join("mods/example.jar").exists());
    assert!(profile_root.join("config/example.cfg").exists());
}

#[test]
fn technic_legacy_modpack_jar_reads_forge_properties() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let nested_jar = root.path().join("modpack.jar");
    write_zip_archive(
            &nested_jar,
            &[(
                "forgeversion.properties",
                b"forge.major.number=7\nforge.minor.number=8\nforge.revision.number=1\nforge.build.number=738\n",
            )],
        );
    let nested_bytes = fs::read(&nested_jar).expect("nested jar should read");
    let archive_path = root.path().join("tekkit-lite.zip");
    write_zip_archive(
        &archive_path,
        &[
            ("bin/modpack.jar", nested_bytes.as_slice()),
            ("mods/example.jar", b"mod"),
            ("config/example.cfg", b"config"),
        ],
    );
    let download_plan = TechnicModpackDownloadPlan {
        slug: "tekkit-lite".to_owned(),
        name: "Tekkit Lite".to_owned(),
        minecraft_version: "1.4.7".to_owned(),
        pack_version: Some("0.6.6".to_owned()),
        archive_download_plan: DownloadPlan {
            version_id: "technic-legacy-archive-test".to_owned(),
            items: Vec::new(),
        },
        archive_path: archive_path.clone(),
        module_archive_paths: Vec::new(),
        source_kind: TechnicModpackDownloadKind::DirectZip,
    };

    let plan = build_technic_modpack_archive_install_plan(
        &archive_path,
        &download_plan,
        None,
        &directories,
    )
    .expect("Technic legacy archive should build an install plan");
    assert_eq!(plan.profile.loader, ModLoader::Forge);
    assert_eq!(plan.profile.game_version, "1.4.7");
    assert_eq!(plan.loader_version.as_deref(), Some("7.8.1.738"));

    extract_technic_modpack_archive(&archive_path, &plan, &directories)
        .expect("Technic legacy archive should extract");
    let profile_root =
        profile_data_dir(&directories, &plan.profile.id).expect("profile root should resolve");
    assert!(profile_root.join("bin/modpack.jar").exists());
    assert!(profile_root.join("mods/example.jar").exists());
    assert!(profile_root.join("config/example.cfg").exists());
}

#[test]
fn technic_archive_rejects_unsafe_paths() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let archive_path = root.path().join("unsafe.zip");
    write_zip_archive(&archive_path, &[("../escape.txt", b"bad")]);

    let result = extract_technic_zip_root_to_profile(&archive_path, &root.path().join("profile"));
    assert!(result.is_err());
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("Technic archive path"));
}

#[test]
fn technic_solder_modules_build_plan_and_extract() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let modules_root = root.path().join("modules");
    let core_module = modules_root.join("core.zip");
    let files_module = modules_root.join("files.zip");
    let nested_version = root.path().join("modpack.jar");
    write_zip_archive(
        &nested_version,
        &[(
            "version.json",
            br#"{
                  "inheritsFrom": "1.12.2",
                  "libraries": [
                    { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }
                  ]
                }"#,
        )],
    );
    let nested_bytes = fs::read(&nested_version).expect("nested jar should read");
    write_zip_archive(
        &core_module,
        &[("bin/modpack.jar", nested_bytes.as_slice())],
    );
    write_zip_archive(
        &files_module,
        &[
            ("mods/example.jar", b"mod"),
            ("config/example.cfg", b"config"),
        ],
    );
    let metadata = TechnicModpackMetadata {
        slug: "the-1122-pack".to_owned(),
        name: "The 1.12.2 Pack".to_owned(),
        minecraft_version: "1.12.2".to_owned(),
        pack_version: Some("1.6.6".to_owned()),
        archive_url: None,
        solder_url: Some("https://solder.technicpack.net/api/".to_owned()),
    };
    let solder_plan = technic_solder_download_plan_from_build_json(
        &metadata,
        "The 1.12.2 Pack",
        "1.6.6",
        &modules_root,
        "test",
        r#"{
              "minecraft": "1.12.2",
              "mods": [
                {
                  "name": "core",
                  "version": "1.0.0",
                  "md5": "0123456789abcdef0123456789abcdef",
                  "url": "https://mirror.example.com/core.zip",
                  "filesize": 120
                },
                {
                  "name": "files",
                  "version": "1.0.0",
                  "md5": "fedcba9876543210fedcba9876543210",
                  "url": "https://mirror.example.com/files.zip",
                  "filesize": 80
                }
              ]
            }"#,
    )
    .expect("Solder build should parse");
    assert_eq!(solder_plan.download_plan.items.len(), 2);
    assert_eq!(
        solder_plan.download_plan.items[0].md5.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );

    let download_plan = TechnicModpackDownloadPlan {
        slug: metadata.slug,
        name: solder_plan.name,
        minecraft_version: solder_plan.minecraft_version,
        pack_version: Some(solder_plan.pack_version),
        archive_download_plan: solder_plan.download_plan,
        archive_path: modules_root.clone(),
        module_archive_paths: vec![core_module, files_module],
        source_kind: TechnicModpackDownloadKind::SolderModules,
    };
    let plan = build_technic_modpack_archive_install_plan(
        &download_plan.archive_path,
        &download_plan,
        None,
        &directories,
    )
    .expect("Technic Solder modules should build install plan");
    assert_eq!(plan.profile.loader, ModLoader::Forge);
    assert_eq!(plan.profile.game_version, "1.12.2");
    assert_eq!(plan.loader_version.as_deref(), Some("14.23.5.2860"));

    extract_technic_modpack_archive(&download_plan.archive_path, &plan, &directories)
        .expect("Technic Solder modules should extract");
    let profile_root =
        profile_data_dir(&directories, &plan.profile.id).expect("profile root should resolve");
    assert!(profile_root.join("bin/modpack.jar").exists());
    assert!(profile_root.join("mods/example.jar").exists());
    assert!(profile_root.join("config/example.cfg").exists());
}

#[test]
fn ftb_legacy_metadata_builds_download_and_extract_plan() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let metadata = ftb_legacy_metadata_from_xml(
        r#"<modpacks>
              <modpack
                author="The FTB Team"
                name="FTB Academy"
                version="1.1.0"
                mcVersion="1.12.2"
                dir="FTBAcademy"
                url="FTBAcademy.zip"
                oldVersions="1.1.0;1.0.0" />
            </modpacks>"#,
        "public",
        "FTBAcademy",
        "FTBAcademy.zip",
    )
    .expect("FTB Legacy metadata feed should parse")
    .expect("metadata should be found");

    assert_eq!(metadata.name, "FTB Academy");
    assert_eq!(metadata.feed_kind, "public");
    assert_eq!(metadata.minecraft_version, "1.12.2");
    assert_eq!(metadata.pack_version, "1.1.0");

    let archive_path = root.path().join("FTBAcademy.zip");
    write_zip_archive(
        &archive_path,
        &[
            (
                "minecraft/pack.json",
                br#"{
                      "libraries": [
                        { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }
                      ]
                    }"#,
            ),
            ("minecraft/config/example.cfg", b"enabled=true".as_slice()),
        ],
    );
    let download_plan = FtbLegacyModpackDownloadPlan {
        name: metadata.name,
        feed_kind: metadata.feed_kind,
        directory: metadata.directory,
        file_name: metadata.file_name,
        minecraft_version: metadata.minecraft_version,
        pack_version: metadata.pack_version,
        archive_download_plan: DownloadPlan {
            version_id: "ftb-legacy-test-archive".to_owned(),
            items: Vec::new(),
        },
        archive_path: archive_path.clone(),
    };
    let plan = build_ftb_legacy_modpack_archive_install_plan(
        &archive_path,
        &download_plan,
        Some("FTB Academy"),
        &directories,
    )
    .expect("FTB Legacy archive plan should build");

    assert_eq!(plan.profile.id, "ftb-legacy-ftb-academy");
    assert_eq!(plan.profile.loader, ModLoader::Forge);
    assert_eq!(plan.profile.game_version, "1.12.2");
    assert_eq!(
        plan.profile.installed_pack_version.as_deref(),
        Some("1.1.0")
    );
    assert_eq!(plan.loader_version.as_deref(), Some("14.23.5.2860"));

    extract_ftb_legacy_modpack_archive(&archive_path, &plan, &directories)
        .expect("FTB Legacy archive should extract");
    assert!(root
        .path()
        .join("data/profiles/ftb-legacy-ftb-academy/config/example.cfg")
        .is_file());
}

#[test]
fn ftb_legacy_archive_rejects_path_traversal() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let archive_path = root.path().join("BadLegacy.zip");
    write_zip_archive(
        &archive_path,
        &[
            (
                "minecraft/pack.json",
                br#"{
                      "libraries": [
                        { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }
                      ]
                    }"#,
            ),
            ("minecraft/../escape.txt", b"bad".as_slice()),
        ],
    );
    let profile = ProfileSummary {
        id: "ftb-legacy-bad".to_owned(),
        name: "Bad Legacy".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.12.2".to_owned(),
        installed_pack_version: Some("1.0.0".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    };
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let plan = FtbLegacyModpackArchiveInstallPlan {
        profile,
        loader_version: Some("14.23.5.2860".to_owned()),
    };
    let error = extract_ftb_legacy_modpack_archive(&archive_path, &plan, &directories)
        .expect_err("path traversal should be rejected");
    assert!(error
        .to_string()
        .contains("FTB Legacy archive Minecraft path"));
}

#[test]
fn ftb_install_plan_builds_profile_and_client_file_downloads() {
    let root = tempfile::tempdir().expect("tempdir should create");
    let directories = LauncherDirectories {
        data_dir: display_path(&root.path().join("data")),
        config_dir: display_path(&root.path().join("config")),
        cache_dir: display_path(&root.path().join("cache")),
        log_dir: display_path(&root.path().join("logs")),
    };
    let plan = ftb_install_plan_from_version_json(
        "126",
        "12482",
        Some("FTB Presents Direwolf20 1.21"),
        &directories,
        r#"{
              "status": "success",
              "targets": [
                { "version": "21.1.51", "id": 10353, "name": "neoforge", "type": "modloader" },
                { "version": "1.21.1", "id": 10271, "name": "minecraft", "type": "game" }
              ],
              "specs": { "minimum": 4096, "recommended": 6144 },
              "files": [
                {
                  "id": 359393,
                  "path": "./config/CoroUtil/",
                  "url": "https://dist.modpacks.ch/modpacks/example/config/CoroUtil/sha",
                  "sha1": "3bd7d98616d2c4ff4ee7c8e12257bf7e5891d955",
                  "size": 121,
                  "serveronly": false,
                  "optional": false,
                  "name": "General.toml"
                },
                {
                  "id": 1,
                  "path": "./mods/",
                  "url": "https://dist.modpacks.ch/server-only.jar",
                  "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "size": 1,
                  "serveronly": true,
                  "optional": false,
                  "name": "server-only.jar"
                },
                {
                  "id": 2,
                  "path": "./mods/",
                  "url": "https://dist.modpacks.ch/optional.jar",
                  "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                  "size": 1,
                  "serveronly": false,
                  "optional": true,
                  "name": "optional.jar"
                }
              ]
            }"#,
    )
    .expect("FTB install plan should parse");

    assert_eq!(plan.profile.id, "ftb-126");
    assert_eq!(plan.profile.name, "FTB Presents Direwolf20 1.21");
    assert_eq!(plan.profile.loader, ModLoader::Neoforge);
    assert_eq!(plan.profile.game_version, "1.21.1");
    assert_eq!(
        plan.profile.installed_pack_version.as_deref(),
        Some("12482")
    );
    assert_eq!(plan.profile.memory_mb, 6144);
    assert_eq!(plan.loader_version.as_deref(), Some("21.1.51"));
    assert_eq!(plan.file_download_plan.items.len(), 1);
    let item = &plan.file_download_plan.items[0];
    assert_eq!(item.id, "ftb-file-359393");
    assert_eq!(item.kind, DownloadKind::PackFile);
    assert_eq!(
        item.sha1.as_deref(),
        Some("3bd7d98616d2c4ff4ee7c8e12257bf7e5891d955")
    );
    assert!(item
        .destination
        .replace('\\', "/")
        .ends_with("data/profiles/ftb-126/config/CoroUtil/General.toml"));
}

#[test]
fn modrinth_archive_resolution_prefers_primary_mrpack_file() {
    let resolution = modrinth_archive_resolution_from_versions_json(
        "1KVo5zza",
        r#"[
              {
                "id": "version-new",
                "name": "New version",
                "files": [
                  {
                    "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/new/signature.zip",
                    "filename": "signature.zip",
                    "primary": true,
                    "size": 100,
                    "hashes": { "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
                  },
                  {
                    "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/new/pack.mrpack",
                    "filename": "pack.mrpack",
                    "primary": false,
                    "size": 2048,
                    "hashes": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
                  }
                ]
              },
              {
                "id": "version-old",
                "name": "Old version",
                "files": [
                  {
                    "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/old/old.mrpack",
                    "filename": "old.mrpack",
                    "primary": true,
                    "size": 1024,
                    "hashes": { "sha1": "cccccccccccccccccccccccccccccccccccccccc" }
                  }
                ]
              }
            ]"#,
    )
    .expect("version response should resolve an archive");

    assert_eq!(resolution.project_id, "1KVo5zza");
    assert_eq!(resolution.version_id, "version-new");
    assert_eq!(resolution.file_name, "pack.mrpack");
    assert_eq!(resolution.size, Some(2048));
}

#[test]
fn modrinth_archive_resolution_rejects_missing_archives() {
    let error = modrinth_archive_resolution_from_versions_json(
        "1KVo5zza",
        r#"[{
              "id": "version-new",
              "name": "New version",
              "files": [{
                "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/new/readme.txt",
                "filename": "readme.txt",
                "primary": true,
                "hashes": { "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
              }]
            }]"#,
    )
    .expect_err("versions without .mrpack should fail");

    assert!(error.to_string().contains("no downloadable .mrpack"));
}

#[test]
fn modrinth_archive_resolution_from_version_json_uses_exact_version() {
    let resolution = modrinth_archive_resolution_from_version_json(
        "1KVo5zza",
        r#"{
              "id": "exact-version",
              "name": "Exact version",
              "files": [
                {
                  "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/exact/signature.zip",
                  "filename": "signature.zip",
                  "primary": true,
                  "size": 100,
                  "hashes": { "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
                },
                {
                  "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/exact/pack.mrpack",
                  "filename": "pack.mrpack",
                  "primary": false,
                  "size": 4096,
                  "hashes": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
                }
              ]
            }"#,
    )
    .expect("version response should resolve an archive");

    assert_eq!(resolution.project_id, "1KVo5zza");
    assert_eq!(resolution.version_id, "exact-version");
    assert_eq!(resolution.version_name, "Exact version");
    assert_eq!(resolution.file_name, "pack.mrpack");
    assert_eq!(resolution.size, Some(4096));
}

#[test]
fn modrinth_archive_resolution_from_version_json_rejects_non_https_archive() {
    let error = modrinth_archive_resolution_from_version_json(
        "1KVo5zza",
        r#"{
              "id": "bad-version",
              "name": "Bad version",
              "files": [
                {
                  "url": "http://cdn.modrinth.com/data/1KVo5zza/versions/bad/pack.mrpack",
                  "filename": "pack.mrpack",
                  "primary": true,
                  "size": 4096,
                  "hashes": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
                }
              ]
            }"#,
    )
    .expect_err("non-HTTPS Modrinth archive should fail");

    assert!(error.to_string().contains("must use HTTPS"));
}
