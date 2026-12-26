use shared::*;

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
#[allow(dead_code)] // kept for legacy settings tests; the UI has no settings text fields
pub struct SettingsDraft {
    values: [String; 3],
}
#[allow(dead_code)]
impl From<&LauncherSettings> for SettingsDraft {
    fn from(s: &LauncherSettings) -> Self {
        Self::new([
            s.offline_username.clone(),
            s.max_memory_mb.to_string(),
            s.java_runtime_override_path.clone().unwrap_or_default(),
        ])
    }
}
fn memory(s: &str) -> Result<u32, String> {
    let value = s
        .trim()
        .parse::<u32>()
        .map_err(|_| "Memory must be a number in MB.")?;
    if !(512..=131072).contains(&value) {
        return Err("Memory must be between 512 and 131072 MB.".into());
    }
    Ok(value)
}
#[allow(dead_code)]
impl SettingsDraft {
    pub fn new(values: [String; 3]) -> Self {
        Self { values }
    }
    pub fn values(self) -> [String; 3] {
        self.values
    }
    pub fn apply(self, old: &LauncherSettings) -> Result<LauncherSettings, String> {
        let [name, ram, java] = self.values;
        let name = name.trim();
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            return Err("Enter a player name of 1 to 64 characters.".into());
        }
        let mut s = old.clone();
        s.offline_username = name.into();
        s.max_memory_mb = memory(&ram)?;
        s.min_memory_mb = s.min_memory_mb.min(s.max_memory_mb);
        s.java_runtime_override_path = if java.trim().is_empty() {
            None
        } else {
            Some(java.trim().into())
        };
        Ok(s)
    }
}
pub fn new_profile(values: [String; 3]) -> Result<CreateProfileRequest, String> {
    let [name, version, ram] = values;
    let name = name.trim();
    if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err("Enter a world name of 1 to 128 characters.".into());
    }
    if version.len() > 64 || version.chars().any(char::is_control) {
        return Err("Enter a valid Minecraft version.".into());
    }
    Ok(CreateProfileRequest {
        name: name.into(),
        game_version: version.trim().into(),
        loader: ModLoader::Vanilla,
        memory_mb: memory(&ram)?,
    })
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
pub fn install_line((text, percent, active): &Preparation) -> Option<String> {
    if *active {
        Some(format!("Installing {}%. {text}", percent.unwrap_or(0)))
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

pub fn last_played(value: Option<&str>) -> String {
    match value.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) {
        Some(date) => format!("Last played {}", date.format("%b %-d")),
        None if value.is_some() => "Played before".into(),
        None => "Not played yet".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_roundtrip_keeps_unrelated_fields() {
        let old = default_settings();
        let saved = SettingsDraft::from(&old).apply(&old).unwrap();
        assert_eq!(saved, old);
    }
    #[test]
    fn settings_validate_memory_and_name() {
        for invalid in ["511", "131073", "-1", "oops", "4294967296"] {
            assert!(
                SettingsDraft::new(["Player".into(), invalid.into(), "".into()])
                    .apply(&default_settings())
                    .is_err()
            );
        }
        assert!(SettingsDraft::new([" ".into(), "4096".into(), "".into()])
            .apply(&default_settings())
            .is_err());
    }
    #[test]
    fn settings_clamp_minimum_and_clear_java() {
        let mut old = default_settings();
        old.java_runtime_override_path = Some("/java".into());
        let saved = SettingsDraft::new(["Alex".into(), "512".into(), " ".into()])
            .apply(&old)
            .unwrap();
        assert_eq!(saved.min_memory_mb, 512);
        assert_eq!(saved.java_runtime_override_path, None);
    }
    #[test]
    fn new_world_accepts_latest_and_rejects_empty_name() {
        let r = new_profile(["World".into(), "".into(), "4096".into()]).unwrap();
        assert!(r.game_version.is_empty());
        assert!(new_profile([" ".into(), "".into(), "4096".into()]).is_err());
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
