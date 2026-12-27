use launcher_core::imports::{FullImportPlan, ImportFormat, ImportSource};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stage {
    Choose,
    Checking,
    Preview,
    Running,
    Done,
}
#[derive(Clone)]
pub struct Row {
    pub src: ImportSource,
    pub checked: bool,
}
pub type Plans = Vec<(String, Result<FullImportPlan, String>)>;
pub struct State {
    pub stage: Stage,
    pub scanning: bool,
    cancel_check: Arc<AtomicBool>,
    pub rows: Vec<Row>,
    pub plans: Plans,
    pub summary: Summary,
    pub result: Option<Result<String, String>>,
    pub notice: Option<String>,
}
impl State {
    pub fn new() -> Self {
        Self {
            stage: Stage::Choose,
            scanning: true,
            cancel_check: Arc::default(),
            rows: vec![],
            plans: vec![],
            summary: Summary::default(),
            result: None,
            notice: None,
        }
    }
    pub fn set_found(&mut self, found: Vec<ImportSource>) {
        self.scanning = false;
        let old: Vec<(String, bool)> = self
            .rows
            .iter()
            .map(|r| (r.src.id.clone(), r.checked))
            .collect();
        let custom: Vec<Row> = self
            .rows
            .iter()
            .filter(|r| !found.iter().any(|f| f.id == r.src.id))
            .filter(|r| r.checked)
            .cloned()
            .collect();
        self.rows = found
            .into_iter()
            .map(|src| {
                let checked = old
                    .iter()
                    .find(|(p, _)| *p == src.id)
                    .is_some_and(|(_, c)| *c);
                Row { src, checked }
            })
            .collect();
        self.rows.extend(custom);
    }
    /// Adds packs from a folder or file the person picked. Returns how many were new.
    pub fn add_custom(&mut self, found: Vec<ImportSource>) -> usize {
        let mut added = 0;
        for src in found {
            if self.rows.iter().all(|r| r.src.id != src.id) {
                self.rows.push(Row { src, checked: true });
                added += 1;
            }
        }
        added
    }
    pub fn toggle(&mut self, i: usize) {
        if let Some(r) = self.rows.get_mut(i) {
            r.checked = !r.checked;
        }
    }
    pub fn set_all(&mut self, on: bool) {
        self.rows.iter_mut().for_each(|r| r.checked = on);
    }
    pub fn selected(&self) -> Vec<&Row> {
        self.rows.iter().filter(|r| r.checked).collect()
    }
    pub fn all_checked(&self) -> bool {
        !self.rows.is_empty() && self.rows.iter().all(|r| r.checked)
    }
    pub fn start_check(&mut self) -> Arc<AtomicBool> {
        self.stage = Stage::Checking;
        self.result = None;
        self.notice = None;
        self.plans.clear();
        self.summary = Summary::default();
        self.cancel_check = Arc::default();
        self.cancel_check.clone()
    }
    pub fn cancel_check(&self) {
        self.cancel_check.store(true, Ordering::Relaxed);
    }
    pub fn cancelling(&self) -> bool {
        self.cancel_check.load(Ordering::Relaxed)
    }
    pub fn finish_check(&mut self, plans: Plans, summary: Summary) {
        if self.stage == Stage::Checking {
            if self.cancelling() {
                self.stage = Stage::Choose;
                self.notice = Some("Check cancelled. Nothing was copied.".into());
            } else {
                self.summary = summary;
                self.plans = plans;
                self.stage = Stage::Preview;
            }
        }
    }
    pub fn take_plans(&mut self) -> Vec<FullImportPlan> {
        self.plans.drain(..).filter_map(|(_, p)| p.ok()).collect()
    }
    pub fn can_import(&self) -> bool {
        self.stage == Stage::Preview && self.plans.iter().any(|(_, p)| p.is_ok())
    }
}

#[derive(Default, Debug, PartialEq)]
pub struct Summary {
    pub packs: usize,
    pub files: u64,
    pub bytes: u64,
    pub warnings: Vec<String>,
    pub categories: Vec<(&'static str, u64, u64)>,
}
pub fn category(relative: &str) -> &'static str {
    let first = relative
        .split(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_lowercase();
    match first.as_str() {
        "saves" => "Worlds",
        "mods" => "Mods",
        "config" | "defaultconfigs" | "kubejs" => "Mod settings",
        "resourcepacks" => "Resource packs",
        "shaderpacks" => "Shader packs",
        "screenshots" => "Screenshots",
        "options.txt" | "optionsof.txt" | "servers.dat" => "Game settings",
        _ => "Other files",
    }
}
pub fn summarize(plans: &Plans) -> Summary {
    let mut s = Summary::default();
    for plan in plans.iter().filter_map(|(_, p)| p.as_ref().ok()) {
        s.packs += 1;
        for w in &plan.warnings {
            if !s.warnings.contains(w) {
                s.warnings.push(w.clone());
            }
        }
        let mut add = |name, files, bytes| {
            s.files += files;
            s.bytes += bytes;
            match s.categories.iter_mut().find(|c| c.0 == name) {
                Some(c) => {
                    c.1 += files;
                    c.2 += bytes;
                }
                None => s.categories.push((name, files, bytes)),
            }
        };
        if let Some(contents) = plan.archive_contents {
            add("Unpacked archives", contents.files, contents.bytes);
        } else {
            for f in &plan.files {
                add(category(&f.relative_path), 1, f.bytes);
            }
        }
    }
    s.categories.sort_by_key(|c| std::cmp::Reverse(c.2));
    s
}
pub fn launcher_name(f: &ImportFormat) -> &'static str {
    match f {
        ImportFormat::Prism | ImportFormat::PrismZip => "Prism Launcher",
        ImportFormat::MultiMc => "MultiMC",
        ImportFormat::Modrinth | ImportFormat::Mrpack => "Modrinth",
        ImportFormat::CurseForge | ImportFormat::CurseForgeZip => "CurseForge",
        ImportFormat::AtLauncher => "ATLauncher",
        ImportFormat::GdLauncher => "GDLauncher",
        ImportFormat::Ftb => "FTB App",
        ImportFormat::Technic => "Technic",
        ImportFormat::Official => "Minecraft Launcher",
    }
}
pub fn bytes(n: u64) -> String {
    const U: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1000.0;
    let mut u = 0;
    while v >= 1000.0 && u < 3 {
        v /= 1000.0;
        u += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", U[u])
    } else {
        format!("{v:.1} {}", U[u])
    }
}
pub fn files(n: u64) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn src(id: &str) -> ImportSource {
        serde_json::from_value(serde_json::json!({"id":id,"format":"prism","path":"/p","gameDir":"/p","name":"N","jvmArgs":[],"warnings":[]})).unwrap()
    }
    #[test]
    fn categories_by_folder() {
        assert_eq!(category("saves/World/level.dat"), "Worlds");
        assert_eq!(category("mods\\a.jar"), "Mods");
        assert_eq!(category("options.txt"), "Game settings");
        assert_eq!(category("weird/x"), "Other files");
    }
    #[test]
    fn archive_summary_counts_unpacked_entries_once() {
        use launcher_core::imports::{ArchiveContents, ImportFile};
        let plan = FullImportPlan {
            source: src("archive"),
            profile: crate::model::sample_profiles().remove(0),
            destination_path: "untouched".into(),
            files: vec![ImportFile {
                source: "file.zip".into(),
                relative_path: "__archive__".into(),
                bytes: 100,
                sha256: String::new(),
            }],
            total_bytes: 100,
            archive_contents: Some(ArchiveContents {
                files: 5,
                bytes: 420,
            }),
            warnings: vec![],
        };
        let summary = summarize(&vec![
            ("pack".into(), Ok(plan)),
            ("bad".into(), Err("skip".into())),
        ]);
        assert_eq!((summary.packs, summary.files, summary.bytes), (1, 5, 420));
        assert_eq!(summary.categories, [("Unpacked archives", 5, 420)]);
    }
    #[test]
    fn byte_text() {
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1_500_000), "1.5 MB");
        assert_eq!(bytes(250_000_000_000), "250 GB");
        assert_eq!(files(1), "1 file");
    }
    #[test]
    fn selection_survives_rescan_and_dedups() {
        let mut s = State::new();
        assert_eq!(s.add_custom(vec![src("a"), src("a"), src("b")]), 2);
        assert_eq!(s.add_custom(vec![src("a")]), 0);
        s.toggle(0);
        assert_eq!(s.selected().len(), 1);
        s.set_found(vec![src("b"), src("c")]);
        assert_eq!(s.rows.len(), 2);
        assert!(s.rows[0].checked && !s.rows[1].checked);
        s.set_all(true);
        assert!(s.all_checked());
    }
    #[test]
    fn cancelled_preview_discards_late_results_and_preserves_selection() {
        let mut state = State::new();
        state.add_custom(vec![src("a")]);
        let old = state.start_check();
        state.cancel_check();
        state.finish_check(vec![("a".into(), Err("late".into()))], Summary::default());
        assert_eq!(state.stage, Stage::Choose);
        assert!(state.plans.is_empty());
        assert_eq!(state.selected().len(), 1);
        let new = state.start_check();
        assert!(old.load(Ordering::Relaxed));
        assert!(!new.load(Ordering::Relaxed));
        state.finish_check(vec![], Summary::default());
        assert_eq!(state.stage, Stage::Preview);
    }
}
