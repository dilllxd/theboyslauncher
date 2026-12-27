use crate::atlauncher::search_atlauncher_modpacks;
use crate::curseforge::search_curseforge_modpacks;
use crate::ftb::{search_ftb_legacy_modpacks, search_ftb_modpacks, search_ftb_private_modpacks};
use crate::modrinth::{modrinth_results_into_discover_results, search_modrinth_modpacks};
use crate::technic::search_technic_modpacks;
use crate::{ensure_safe_path_segment, DISCOVER_SEARCH_PROVIDERS};
use anyhow::{anyhow, ensure, Result};
use shared::DiscoverModpackSearchResult;

pub async fn search_discover_modpacks(
    provider: impl AsRef<str>,
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let provider = provider.as_ref().trim().to_ascii_lowercase();
    let query = query.as_ref().trim().to_owned();
    if let Some(link_result) = discover_provider_result_from_query(&query)? {
        if provider == "all" || provider == link_result.provider {
            return Ok(vec![link_result]);
        }
    }
    if provider == "all" {
        return search_all_discover_modpacks(query, limit).await;
    }
    search_single_discover_provider(&provider, query, limit).await
}

async fn search_single_discover_provider(
    provider: &str,
    query: String,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    if let Some(link_result) = discover_provider_result_from_query(&query)? {
        if link_result.provider == provider {
            return Ok(vec![link_result]);
        }
    }
    match provider {
        "curseforge" => search_curseforge_modpacks(query, limit).await,
        "modrinth" => search_modrinth_modpacks(query, limit)
            .await
            .map(modrinth_results_into_discover_results),
        "atlauncher" => search_atlauncher_modpacks(query, limit).await,
        "ftb" => search_ftb_modpacks(query, limit).await,
        "ftb_legacy" => search_ftb_legacy_modpacks(query, limit).await,
        "ftb_private" => search_ftb_private_modpacks(query, limit).await,
        "technic" => search_technic_modpacks(query, limit).await,
        other => Err(anyhow!("unsupported discover provider '{other}'")),
    }
}

pub(super) fn discover_provider_result_from_query(
    query: &str,
) -> Result<Option<DiscoverModpackSearchResult>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(None);
    }
    let Ok(parsed) = reqwest::Url::parse(query) else {
        return Ok(None);
    };

    if let Some(launcher_result) = discover_launcher_install_result_from_url(&parsed)? {
        return Ok(Some(launcher_result));
    }

    if parsed.scheme() == "curseforge" && parsed.host_str().unwrap_or_default() == "install" {
        let project_id = parsed
            .query_pairs()
            .find(|(key, _)| key == "addonId" || key == "projectId")
            .map(|(_, value)| value.into_owned())
            .unwrap_or_default();
        let file_id = parsed
            .query_pairs()
            .find(|(key, _)| key == "fileId")
            .map(|(_, value)| value.into_owned());
        if !project_id.is_empty() && project_id.chars().all(|ch| ch.is_ascii_digit()) {
            return Ok(Some(discover_provider_link_result(
                "curseforge",
                &project_id,
                &project_id,
                &format!("CurseForge project {project_id}"),
                "CurseForge modpack install link.",
                "CurseForge",
                file_id.as_deref(),
            )?));
        }
        return Ok(None);
    }

    if parsed.scheme() != "https" {
        return Ok(None);
    }
    let host = parsed
        .host_str()
        .unwrap_or_default()
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    let parts = parsed
        .path_segments()
        .map(|segments| {
            segments
                .filter(|part| !part.trim().is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if parts.is_empty() {
        return Ok(None);
    }

    if host == "modrinth.com" && parts.first().map(String::as_str) == Some("modpack") {
        if let Some(project_id) = parts.get(1) {
            let version = value_after_path_segment(&parts, &["version"]);
            return Ok(Some(discover_provider_link_result(
                "modrinth",
                project_id,
                project_id,
                &provider_slug_title(project_id),
                "Modrinth modpack link.",
                "Modrinth",
                version.as_deref(),
            )?));
        }
    }

    if host.ends_with("curseforge.com")
        && parts.first().map(String::as_str) == Some("minecraft")
        && parts.get(1).map(String::as_str) == Some("modpacks")
    {
        if let Some(slug) = parts.get(2) {
            let file_id = value_after_path_segment(&parts, &["files", "download"]);
            let mut result = discover_provider_link_result(
                "curseforge",
                slug,
                slug,
                &provider_slug_title(slug),
                "CurseForge modpack link.",
                "CurseForge",
                file_id.as_deref(),
            )?;
            if file_id.is_none() {
                result.install_note = Some(
                    "The launcher will try CurseForge's latest pack export automatically."
                        .to_owned(),
                );
            }
            return Ok(Some(result));
        }
    }

    if host.ends_with("curseforge.com")
        && parts.first().map(String::as_str) == Some("projects")
        && parts
            .get(1)
            .is_some_and(|part| part.chars().all(|ch| ch.is_ascii_digit()))
    {
        let project_id = &parts[1];
        let file_id = value_after_path_segment(&parts, &["files", "download"]);
        return Ok(Some(discover_provider_link_result(
            "curseforge",
            project_id,
            project_id,
            &format!("CurseForge project {project_id}"),
            "CurseForge modpack link.",
            "CurseForge",
            file_id.as_deref(),
        )?));
    }

    if host == "atlauncher.com"
        && matches!(parts.first().map(String::as_str), Some("pack" | "packs"))
    {
        if let Some(safe_name) = parts.get(1) {
            let version = value_after_path_segment(&parts, &["version", "versions"]);
            return Ok(Some(discover_provider_link_result(
                "atlauncher",
                safe_name,
                safe_name,
                &provider_slug_title(safe_name),
                "ATLauncher pack link.",
                "ATLauncher",
                version.as_deref(),
            )?));
        }
    }

    if (host == "feed-the-beast.com" || host == "ftb.team")
        && matches!(
            parts.first().map(String::as_str),
            Some("modpacks" | "packs")
        )
    {
        if let Some(raw_id) = parts.get(1) {
            if let Some(id) = raw_id.split('-').next().filter(|part| {
                !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
            }) {
                let title_slug = raw_id.trim_start_matches(id).trim_start_matches('-');
                let version = value_after_path_segment(&parts, &["version", "versions"]);
                return Ok(Some(discover_provider_link_result(
                    "ftb",
                    id,
                    id,
                    &provider_slug_title(title_slug),
                    "FTB modpack link.",
                    "FTB Team",
                    version.as_deref(),
                )?));
            }
        }
    }

    if host == "api.modpacks.ch"
        && parts.first().map(String::as_str) == Some("public")
        && parts.get(1).map(String::as_str) == Some("modpack")
        && parts.get(2).is_some()
    {
        let project_id = &parts[2];
        let version = parts.get(3).map(String::as_str);
        return Ok(Some(discover_provider_link_result(
            "ftb",
            project_id,
            project_id,
            &format!("FTB pack {project_id}"),
            "FTB modpack link.",
            "FTB Team",
            version,
        )?));
    }

    if host == "dist.creeper.host"
        && parts.first().map(String::as_str) == Some("FTB2")
        && parts.get(1).map(String::as_str) == Some("modpacks")
    {
        if let (Some(directory), Some(version_path), Some(file_name)) =
            (parts.get(2), parts.get(3), parts.get(4))
        {
            if file_name.to_ascii_lowercase().ends_with(".zip") {
                return Ok(Some(discover_provider_link_result(
                    "ftb_legacy",
                    &format!("public:{directory}:{file_name}"),
                    directory,
                    &provider_slug_title(directory),
                    "FTB Legacy pack link.",
                    "The FTB Team",
                    Some(&version_path.replace('_', ".")),
                )?));
            }
        }
    }

    if (host == "technicpack.net" || host == "api.technicpack.net")
        && parts.first().map(String::as_str) == Some("modpack")
    {
        if let Some(raw_slug) = parts.get(1) {
            let slug = raw_slug.split('.').next().unwrap_or(raw_slug).trim();
            if !slug.is_empty() {
                let version = value_after_path_segment(&parts, &["version", "versions", "build"]);
                return Ok(Some(discover_provider_link_result(
                    "technic",
                    slug,
                    slug,
                    &provider_slug_title(slug),
                    "Technic modpack link.",
                    "Technic",
                    version.as_deref(),
                )?));
            }
        }
    }

    Ok(None)
}

fn discover_launcher_install_result_from_url(
    parsed: &reqwest::Url,
) -> Result<Option<DiscoverModpackSearchResult>> {
    if !matches!(
        parsed.scheme(),
        "prismlauncher" | "multimc" | "theboyslauncher"
    ) || parsed.host_str().unwrap_or_default() != "install"
    {
        return Ok(None);
    }

    let platform = query_param_value(parsed, &["platform", "provider", "source"])
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_default();
    if platform.is_empty() {
        return Ok(None);
    }

    match platform.as_str() {
        "curseforge" | "curse" | "flame" => {
            let project_id = query_param_value(
                parsed,
                &["addonId", "modId", "projectId", "pack", "id", "slug"],
            )
            .unwrap_or_default();
            let file_id = query_param_value(parsed, &["fileId", "versionId", "version"]);
            if !project_id.chars().all(|ch| ch.is_ascii_digit())
                || file_id
                    .as_deref()
                    .is_none_or(|file_id| !file_id.chars().all(|ch| ch.is_ascii_digit()))
            {
                return Ok(None);
            }
            Ok(Some(discover_provider_link_result(
                "curseforge",
                &project_id,
                &project_id,
                &format!("CurseForge project {project_id}"),
                "CurseForge modpack install link.",
                "CurseForge",
                file_id.as_deref(),
            )?))
        }
        "modrinth" => {
            let Some(project_id) = query_param_value(
                parsed,
                &["projectId", "modpackId", "pack", "packId", "id", "slug"],
            ) else {
                return Ok(None);
            };
            Ok(Some(discover_provider_link_result(
                "modrinth",
                &project_id,
                &project_id,
                &provider_slug_title(&project_id),
                "Modrinth modpack install link.",
                "Modrinth",
                query_param_value(parsed, &["versionId", "fileId", "version"]).as_deref(),
            )?))
        }
        "atlauncher" | "atlauncherpack" => {
            let Some(safe_name) =
                query_param_value(parsed, &["pack", "packId", "projectId", "id", "slug"])
            else {
                return Ok(None);
            };
            Ok(Some(discover_provider_link_result(
                "atlauncher",
                &safe_name,
                &safe_name,
                &provider_slug_title(&safe_name),
                "ATLauncher pack install link.",
                "ATLauncher",
                query_param_value(parsed, &["version", "versionId"]).as_deref(),
            )?))
        }
        "ftb" | "feedthebeast" => {
            let Some(pack_id) =
                query_param_value(parsed, &["pack", "packId", "projectId", "id", "slug"])
            else {
                return Ok(None);
            };
            if !pack_id.chars().all(|ch| ch.is_ascii_digit()) {
                return Ok(None);
            }
            Ok(Some(discover_provider_link_result(
                "ftb",
                &pack_id,
                &pack_id,
                &format!("FTB pack {pack_id}"),
                "FTB modpack install link.",
                "FTB Team",
                query_param_value(parsed, &["version", "versionId"]).as_deref(),
            )?))
        }
        "ftb_legacy" | "ftb-legacy" | "ftblegacy" => {
            let Some(directory) =
                query_param_value(parsed, &["pack", "packId", "projectId", "id", "slug"])
            else {
                return Ok(None);
            };
            let file_name = query_param_value(parsed, &["file", "fileName", "archive"]);
            let project_id = file_name
                .as_deref()
                .map(|file_name| format!("public:{directory}:{file_name}"))
                .unwrap_or_else(|| directory.clone());
            Ok(Some(discover_provider_link_result(
                "ftb_legacy",
                &project_id,
                &directory,
                &provider_slug_title(&directory),
                "FTB Legacy pack install link.",
                "The FTB Team",
                query_param_value(parsed, &["version", "versionId"]).as_deref(),
            )?))
        }
        "ftb_private" | "ftb-private" | "ftbprivate" | "private" => {
            let Some(code) = query_param_value(
                parsed,
                &["code", "privateCode", "pack", "packId", "id", "slug"],
            ) else {
                return Ok(None);
            };
            ensure_safe_path_segment(&code, "FTB private pack code")?;
            let directory = query_param_value(parsed, &["dir", "directory"]);
            let file_name = query_param_value(parsed, &["file", "fileName", "archive"]);
            let project_id = match (directory.as_deref(), file_name.as_deref()) {
                (Some(directory), Some(file_name)) => {
                    format!("private:{code}:{directory}:{file_name}")
                }
                _ => code.clone(),
            };
            Ok(Some(discover_provider_link_result(
                "ftb_private",
                &project_id,
                &code,
                &provider_slug_title(&code),
                "Private FTB Legacy pack install link.",
                "Private FTB Legacy",
                query_param_value(parsed, &["version", "versionId"]).as_deref(),
            )?))
        }
        "technic" | "technicpack" => {
            let Some(slug) =
                query_param_value(parsed, &["slug", "pack", "packId", "projectId", "id"])
            else {
                return Ok(None);
            };
            Ok(Some(discover_provider_link_result(
                "technic",
                &slug,
                &slug,
                &provider_slug_title(&slug),
                "Technic modpack install link.",
                "Technic",
                query_param_value(parsed, &["version", "versionId", "build"]).as_deref(),
            )?))
        }
        _ => Ok(None),
    }
}

fn query_param_value(parsed: &reqwest::Url, names: &[&str]) -> Option<String> {
    parsed
        .query_pairs()
        .find(|(key, value)| {
            !value.trim().is_empty()
                && names
                    .iter()
                    .any(|name| key.as_ref().eq_ignore_ascii_case(name))
        })
        .map(|(_, value)| value.trim().to_owned())
}

fn value_after_path_segment(parts: &[String], segment_names: &[&str]) -> Option<String> {
    parts
        .iter()
        .position(|part| segment_names.iter().any(|name| part == name))
        .and_then(|index| parts.get(index + 1))
        .filter(|value| !value.trim().is_empty())
        .cloned()
}

fn discover_provider_link_result(
    provider: &str,
    project_id: &str,
    slug: &str,
    title: &str,
    description: &str,
    author: &str,
    latest_version_id: Option<&str>,
) -> Result<DiscoverModpackSearchResult> {
    ensure_safe_path_segment(provider, "discover provider")?;
    ensure!(
        !project_id.trim().is_empty(),
        "discover project id is required"
    );
    ensure!(!slug.trim().is_empty(), "discover slug is required");
    Ok(DiscoverModpackSearchResult {
        provider: provider.to_owned(),
        project_id: project_id.to_owned(),
        slug: slug.to_owned(),
        title: if title.trim().is_empty() {
            provider_slug_title(slug)
        } else {
            title.to_owned()
        },
        description: description.to_owned(),
        author: author.to_owned(),
        icon_url: None,
        downloads: 0,
        follows: 0,
        game_versions: Vec::new(),
        loaders: Vec::new(),
        latest_version_id: latest_version_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        install_available: true,
        install_note: None,
    })
}

fn provider_slug_title(slug: &str) -> String {
    let title = slug
        .replace(['-', '_'], " ")
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() {
        "Modpack".to_owned()
    } else {
        title
    }
}

pub async fn search_all_discover_modpacks(
    query: impl AsRef<str>,
    limit: usize,
) -> Result<Vec<DiscoverModpackSearchResult>> {
    let query = query.as_ref().trim().to_owned();
    if let Some(private_code) = ftb_private_code_from_all_sources_query(&query) {
        return search_ftb_private_modpacks(private_code, limit).await;
    }
    let result_limit = limit.clamp(1, 48);
    let per_provider_limit = result_limit.min(24);
    let mut handles = Vec::new();

    for provider in DISCOVER_SEARCH_PROVIDERS {
        let provider = (*provider).to_owned();
        let query = query.clone();
        handles.push(tokio::spawn(async move {
            let result =
                search_single_discover_provider(&provider, query, per_provider_limit).await;
            (provider, result)
        }));
    }

    let mut provider_result_sets = Vec::new();
    let mut failures = Vec::new();
    for handle in handles {
        let (provider, result) = handle
            .await
            .map_err(|error| anyhow!("discover provider task failed: {error}"))?;
        match result {
            Ok(provider_results) => provider_result_sets.push(provider_results),
            Err(error) => failures.push(format!("{provider}: {error}")),
        }
    }

    if provider_result_sets.iter().all(Vec::is_empty) && !failures.is_empty() {
        return Err(anyhow!(
            "all discover sources are unavailable: {}",
            failures.join("; ")
        ));
    }

    Ok(interleave_discover_provider_results(
        provider_result_sets,
        result_limit,
    ))
}

pub(super) fn ftb_private_code_from_all_sources_query(query: &str) -> Option<String> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let lower = query.to_ascii_lowercase();
    let prefix_len = ["private:", "ftb private ", "ftb-private ", "ftb_private "]
        .iter()
        .find_map(|prefix| lower.starts_with(prefix).then_some(prefix.len()))?;
    let code = query[prefix_len..].trim();
    if code.is_empty() || code.contains(char::is_whitespace) {
        return None;
    }
    Some(code.to_owned())
}

pub(super) fn interleave_discover_provider_results(
    provider_result_sets: Vec<Vec<DiscoverModpackSearchResult>>,
    limit: usize,
) -> Vec<DiscoverModpackSearchResult> {
    let limit = limit.clamp(1, 48);
    let mut results = Vec::new();
    let mut indexes = vec![0usize; provider_result_sets.len()];

    while results.len() < limit {
        let mut added_this_round = false;
        for (provider_index, provider_results) in provider_result_sets.iter().enumerate() {
            let Some(result) = provider_results.get(indexes[provider_index]) else {
                continue;
            };
            results.push(result.clone());
            indexes[provider_index] += 1;
            added_this_round = true;
            if results.len() >= limit {
                break;
            }
        }
        if !added_this_round {
            break;
        }
    }

    results
}

pub(super) fn provider_slug_from_search_query(query: &str) -> String {
    query
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

pub(super) fn provider_slug_to_search_name(slug: &str) -> String {
    slug.replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn discover_result_matches_query(
    result: &DiscoverModpackSearchResult,
    query: &str,
) -> bool {
    let haystack = format!(
        "{} {} {} {}",
        result.title, result.slug, result.description, result.author
    )
    .to_lowercase();
    haystack.contains(query)
}

pub(super) fn url_path_segment_encode(segment: &str) -> String {
    let mut encoded = String::new();
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}
