use shared::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Library,
    Discover,
    Settings,
}
impl Page {
    pub const ALL: [Self; 4] = [Self::Home, Self::Library, Self::Discover, Self::Settings];
    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Library => "Library",
            Self::Discover => "Discover",
            Self::Settings => "Settings",
        }
    }
    pub fn from_name(s: &str) -> Self {
        match s {
            "library" => Self::Library,
            "discover" => Self::Discover,
            "settings" => Self::Settings,
            _ => Self::Home,
        }
    }
}
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(2048)
        .collect()
}
pub fn default_settings() -> LauncherSettings {
    LauncherSettings {
        min_memory_mb: 1024,
        max_memory_mb: 4096,
        offline_username: "Player".into(),
        telemetry_enabled: false,
        java_runtime_override_path: None,
    }
}
pub fn loader(l: &ModLoader) -> &'static str {
    match l {
        ModLoader::Vanilla => "Vanilla",
        ModLoader::Fabric => "Fabric",
        ModLoader::Forge => "Forge",
        ModLoader::Quilt => "Quilt",
        ModLoader::Neoforge => "NeoForge",
    }
}
pub fn initial(name: Option<&str>) -> String {
    name.and_then(|n| n.chars().find(|c| c.is_alphanumeric()))
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
}
pub type Preparation = (String, Option<u8>, bool);
pub fn install_label(percent: Option<u8>) -> String {
    match percent {
        Some(value) => format!("Installing {value}%"),
        None => "Installing…".into(),
    }
}
pub fn install_line((text, percent, active): &Preparation) -> Option<String> {
    if *active {
        Some(match percent {
            Some(value) => format!("Installing {value}%. {text}"),
            None => text.clone(),
        })
    } else if text.is_empty() || text == "Ready to play" {
        None
    } else {
        Some("Installation incomplete".into())
    }
}
pub fn downloads(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M downloads", n as f64 / 1_000_000.)
    } else if n >= 1_000 {
        format!("{}K downloads", n / 1_000)
    } else {
        format!("{n} downloads")
    }
}
pub fn sample_profiles() -> Vec<ProfileSummary> {
    [
        ("WinterPack", "1.20.1", ModLoader::Forge),
        ("Dylans-Modpack", "1.21.1", ModLoader::Fabric),
        ("A fresh start", "1.21.8", ModLoader::Vanilla),
        ("Creative sandbox", "1.21.8", ModLoader::Vanilla),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, version, loader))| ProfileSummary {
        id: name.to_lowercase().replace(' ', "-"),
        name: name.into(),
        loader,
        game_version: version.into(),
        installed_pack_version: None,
        last_played: match i {
            0 => Some("2026-12-05T21:45:00Z".into()),
            1 => Some("2026-12-03T20:10:00Z".into()),
            _ => None,
        },
        memory_mb: 4096,
        jvm_args: vec![],
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    })
    .collect()
}
pub fn sample_hits() -> Vec<DiscoverModpackSearchResult> {
    [
        (
            "Fabulously Optimized",
            "Performance without compromise.",
            "Fabulously Optimized",
            18_400_000,
        ),
        (
            "Adrenaline",
            "A lightweight performance modpack for a smoother world.",
            "Devin",
            12_600_000,
        ),
        (
            "Simply Optimized",
            "A minimal, carefully tuned collection of optimizations.",
            "HyperSoop",
            9_200_000,
        ),
        (
            "Create Unlimited",
            "Build a factory. Get distracted. Repeat.",
            "The community",
            6_300_000,
        ),
    ]
    .into_iter()
    .map(
        |(title, description, author, downloads)| DiscoverModpackSearchResult {
            provider: "modrinth".into(),
            project_id: title.into(),
            slug: title.into(),
            title: title.into(),
            description: description.into(),
            author: author.into(),
            icon_url: None,
            downloads,
            follows: 0,
            game_versions: vec!["1.21.8".into()],
            loaders: vec!["fabric".into()],
            latest_version_id: None,
            install_available: true,
            install_note: None,
        },
    )
    .collect()
}

// An install can replace a placeholder before the selected pack in the list.
pub fn register_profile(
    profiles: &mut Vec<ProfileSummary>,
    selected: usize,
    old: &str,
    profile: ProfileSummary,
) -> usize {
    let selected_id = profiles.get(selected).map(|p| {
        if p.id == old {
            profile.id.clone()
        } else {
            p.id.clone()
        }
    });
    if old != profile.id {
        profiles.retain(|p| p.id != old);
    }
    if let Some(p) = profiles.iter_mut().find(|p| p.id == profile.id) {
        *p = profile;
    } else {
        profiles.push(profile);
    }
    selected_id
        .and_then(|id| profiles.iter().position(|p| p.id == id))
        .unwrap_or(selected.min(profiles.len() - 1))
}

fn played_at(value: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let value = value.trim();
    if let Some(seconds) = value.strip_prefix("unix:") {
        return chrono::DateTime::from_timestamp(seconds.parse().ok()?, 0);
    }
    // Imported launchers use either raw epoch seconds, milliseconds or RFC 3339.
    if value.bytes().all(|b| b.is_ascii_digit()) {
        return match value.len() {
            10 => chrono::DateTime::from_timestamp(value.parse().ok()?, 0),
            13 => chrono::DateTime::from_timestamp_millis(value.parse().ok()?),
            _ => None,
        };
    }
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|d| d.to_utc())
}

pub fn sort_recent(profiles: &mut [ProfileSummary]) {
    profiles.sort_by_cached_key(|p| {
        // Keep unrecognized legacy labels behind dated runs and ahead of unplayed packs.
        std::cmp::Reverse(p.last_played.as_deref().map(played_at))
    });
}

pub fn last_played(value: Option<&str>) -> String {
    match value.and_then(played_at) {
        Some(date) => format!(
            "Last played {}",
            date.with_timezone(&chrono::Local).format("%b %-d")
        ),
        None if value.is_some() => "Played before".into(),
        None => "Not played yet".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacing_pending_pack_preserves_selected_identity() {
        let mut packs = sample_profiles();
        let old = packs[0].id.clone();
        let editing = packs[1].id.clone();
        let registered = packs[2].clone();
        let mut other = packs.clone();
        let selected = register_profile(&mut packs, 1, &old, registered.clone());
        assert_eq!(packs[selected].id, editing);
        let selected = register_profile(&mut other, 0, &old, registered.clone());
        assert_eq!(other[selected].id, registered.id);
    }

    #[test]
    fn recent_packs_compare_instants_across_launcher_and_import_formats() {
        let midnight = "2024-01-01T00:00:00Z";
        for value in [
            "unix:1704067200",
            "1704067200",
            "1704067200000",
            "2023-12-31T19:00:00-05:00",
        ] {
            assert_eq!(played_at(value), played_at(midnight));
            assert_eq!(last_played(Some(value)), last_played(Some(midnight)));
        }
        let mut packs = sample_profiles();
        let dates = [
            Some("Yesterday"),
            None,
            Some("unix:1704067199"),
            Some(midnight),
        ];
        for (p, date) in packs.iter_mut().zip(dates) {
            p.last_played = date.map(str::to_owned);
        }
        sort_recent(&mut packs);
        assert_eq!(
            packs
                .iter()
                .map(|p| p.last_played.as_deref())
                .collect::<Vec<_>>(),
            [
                Some(midnight),
                Some("unix:1704067199"),
                Some("Yesterday"),
                None
            ]
        );
        assert_eq!(last_played(Some("unix:broken")), "Played before");
        assert_eq!(last_played(None), "Not played yet");
    }

    #[test]
    fn external_text_removes_controls_and_bidi() {
        assert_eq!(clean("abc\n\u{202e}def"), "abcdef");
        assert_eq!(clean(&"x".repeat(3000)).len(), 2048);
    }
    #[test]
    fn install_line_omits_ready_and_empty_but_keeps_active_and_error() {
        assert_eq!(
            install_line(&("Ready to play".into(), Some(100), false)),
            None
        );
        assert_eq!(install_line(&(String::new(), None, false)), None);
        assert_eq!(install_label(None), "Installing…");
        assert_eq!(
            install_line(&("Checking files".into(), None, true)).as_deref(),
            Some("Checking files")
        );
        assert_eq!(
            install_line(&("Downloading".into(), Some(42), true)).as_deref(),
            Some("Installing 42%. Downloading")
        );
        assert_eq!(
            install_line(&("Failed".into(), Some(10), false)).as_deref(),
            Some("Installation incomplete")
        );
    }
    #[test]
    fn vanilla_is_named_vanilla() {
        assert_eq!(loader(&ModLoader::Vanilla), "Vanilla");
    }
    #[test]
    fn initials_use_real_names() {
        assert_eq!(initial(Some("  winter pack")), "W");
        assert_eq!(initial(Some("\u{201c}\u{00e9}clair\u{201d}")), "\u{c9}");
        assert_eq!(initial(Some("\u{9f8d}\u{4e16}\u{754c}")), "\u{9f8d}");
        assert_eq!(initial(Some(" -- ")), "?");
        assert_eq!(initial(None), "?");
    }
    #[test]
    fn page_routing_has_no_friends_feature() {
        assert_eq!(Page::from_name("discover"), Page::Discover);
        assert_eq!(Page::from_name("friends"), Page::Home);
        assert_eq!(Page::ALL.len(), 4);
    }
}
