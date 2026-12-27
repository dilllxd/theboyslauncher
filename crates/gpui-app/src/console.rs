use super::*;
use crate::store_update::profile_of;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const SHARE_ENDPOINT: &str = "https://logs.dylan.lol/api/upload";
pub const SHARE_HOST: &str = "logs.dylan.lol";
const MAX_SHARE_BYTES: usize = 25 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_LINES: usize = 20_000;
const MAX_LINE_CHARS: usize = 4_000;
const VISIBLE_LINES: usize = 1_000;
const SLIDE: Duration = Duration::from_millis(220);
pub const PANEL_HEIGHT: f32 = 340.;
const AMBER: u32 = 0xe3c06b;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

pub fn classify(stream: &ProcessOutputStream, line: &str) -> Level {
    let upper = line.to_ascii_uppercase();
    if upper.contains("/FATAL]")
        || upper.contains("/ERROR]")
        || upper.contains(" ERROR ")
        || upper.contains("EXCEPTION")
        || upper.contains("CRASH")
        || line.trim_start().starts_with("at ") && line.contains('(') && line.contains(".java")
        || line.starts_with("Caused by:")
    {
        Level::Error
    } else if upper.contains("/WARN]") || upper.contains(" WARN ") || upper.contains("WARNING") {
        Level::Warn
    } else if *stream == ProcessOutputStream::Stderr && upper.contains("FAIL") {
        Level::Error
    } else {
        Level::Info
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub level: Level,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Share {
    Idle,
    Sending,
    Done(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    pub process: String,
    pub path: PathBuf,
    pub name: String,
}

pub struct State {
    pub open: bool,
    pub pack: Option<(String, String)>,
    pub lines: VecDeque<Line>,
    pub follow: bool,
    pub share: Share,
    pub share_crash: bool,
    pub work_dir: Option<String>,
    pub crash: Option<Crash>,
    pub copied: Option<Instant>,
    pub scroll: ScrollHandle,
    process: Option<String>,
    seen: u64,
    anim: Option<(bool, Instant)>,
    pub crash_hint: Option<&'static str>,
}
impl State {
    pub fn new() -> Self {
        Self {
            open: false,
            pack: None,
            lines: VecDeque::new(),
            follow: true,
            share: Share::Idle,
            share_crash: false,
            work_dir: None,
            crash: None,
            copied: None,
            scroll: ScrollHandle::new(),
            process: None,
            seen: 0,
            anim: None,
            crash_hint: None,
        }
    }
    pub fn toggle(&mut self, open: bool, reduce_motion: bool) {
        if self.open == open {
            return;
        }
        self.open = open;
        self.anim = if reduce_motion {
            None
        } else {
            Some((open, Instant::now()))
        };
        if open {
            self.follow = true;
        }
    }
    /// Fraction of the panel that is visible, 0 to 1.
    pub fn visible(&mut self) -> f32 {
        match self.anim {
            Some((opening, at)) => {
                let t = (at.elapsed().as_secs_f32() / SLIDE.as_secs_f32()).min(1.);
                if t >= 1. {
                    self.anim = None;
                    return if opening { 1. } else { 0. };
                }
                let eased = 1. - (1. - t).powi(3);
                if opening {
                    eased
                } else {
                    1. - eased
                }
            }
            None => {
                if self.open {
                    1.
                } else {
                    0.
                }
            }
        }
    }
    pub fn animating(&self) -> bool {
        self.anim.is_some()
    }
    pub fn reset(&mut self) {
        self.lines.clear();
        self.seen = 0;
        self.follow = true;
        self.share = Share::Idle;
        self.share_crash = false;
        self.crash = None;
        self.crash_hint = None;
    }
    fn push(&mut self, level: Level, text: &str) {
        let text: String = text
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .take(MAX_LINE_CHARS)
            .collect();
        if self.lines.len() >= MAX_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(Line { level, text });
    }
    /// Adds only the lines this process printed since the last call. Returns true when something changed.
    pub fn ingest(&mut self, process: &ManagedProcessSummary) -> bool {
        let id = process.id.to_string();
        if self.process.as_deref() != Some(&id) {
            self.reset();
            self.process = Some(id);
        }
        let total = process.total_output_line_count;
        let fresh = total.saturating_sub(self.seen);
        if fresh == 0 {
            return false;
        }
        let take = (fresh as usize).min(process.output.len());
        let missed = fresh as usize - take;
        if missed > 0 && self.seen > 0 {
            self.push(Level::Warn, &format!("{missed} lines were skipped."));
        }
        let start = process.output.len() - take;
        for line in &process.output[start..] {
            let level = classify(&line.stream, &line.line);
            self.push(level, &line.line);
        }
        self.seen = total;
        true
    }
    pub fn text(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            out.push_str(&line.text);
            out.push('\n');
        }
        out
    }
    /// An exit can arrive before the last pipe read. Refresh the hint if more lines arrive.
    fn update_crash_hint(&mut self, process: &ManagedProcessSummary, fresh: bool) -> bool {
        if !crashed(process) || (self.crash_hint.is_some() && !fresh) {
            return false;
        }
        let hint = self
            .lines
            .iter()
            .rev()
            .take(256)
            .find_map(|line| crash_hint(&line.text))
            .unwrap_or("Minecraft closed unexpectedly. Check the log or share it for help.");
        let changed = self.crash_hint != Some(hint);
        self.crash_hint = Some(hint);
        changed
    }
}

// Keep raw paths, usernames and mod-supplied text out of the advice.
fn crash_hint(line: &str) -> Option<&'static str> {
    if line.contains("java.lang.OutOfMemoryError: Java heap space")
        || line.contains("java.lang.OutOfMemoryError: GC overhead limit exceeded")
    {
        Some("Minecraft ran out of memory. Open Edit pack → Memory and try Auto if you set a limit manually.")
    } else if line.contains("Could not reserve enough space for") {
        Some("Java couldn’t reserve enough memory. Close other apps or turn on Auto under Edit pack → Memory.")
    } else if line.contains("java.lang.UnsupportedClassVersionError") {
        Some("Java couldn’t load this version of the game or a mod. Check Edit pack → Advanced options → Java location and undo recent mod changes.")
    } else if line
        .trim_end()
        .ends_with("Could not find or load main class net.minecraft.client.main.Main")
    {
        Some("Java couldn’t find Minecraft’s game files. Open Edit pack → Repair or remove pack → Repair game files.")
    } else if line.contains("Invalid maximum heap size:")
        || line.contains("Invalid initial heap size:")
    {
        Some("Java rejected the memory setting. Turn on Auto under Edit pack → Memory and check Extra Java options for memory limits.")
    } else if line.contains("Unrecognized VM option") || line.starts_with("Unrecognized option:") {
        Some("Java rejected a startup option. Check Edit pack → Advanced options → Extra Java options and undo recent changes.")
    } else if line.contains("DuplicateModsFoundException") || line.contains("Found duplicate mods:")
    {
        Some("The loader found duplicate mods. Open Edit pack and check for two copies of the same mod.")
    } else if line.contains("Mod '")
        && line.contains(" requires ")
        && line.contains("which is missing!")
    {
        Some("A required mod is missing. Open Edit pack to check which mod you need or undo the last mod change.")
    } else if line.contains("cannot access the file because it is being used by another process") {
        Some("Another app is using a game file. Close other copies of Minecraft and any open pack files, then try again.")
    } else if line.contains("GLFW error 65542") || line.contains("GLFW error 65543") {
        Some("Minecraft couldn’t start its graphics. Check for a graphics driver update and try again.")
    } else if line.contains("Incompatible mods found!") || line.contains("Incompatible mod set!") {
        Some("Some mods don’t work together. Open Edit pack to check for conflicts and undo recent mod changes.")
    } else if line.contains("No space left on device")
        || line.contains("There is not enough space on the disk")
    {
        Some("Your drive ran out of space. Free up space before starting Minecraft again.")
    } else {
        None
    }
}

/// The process whose log the console should show: the pack's newest run, or the newest running one.
pub fn pick<'a>(
    processes: &'a [ManagedProcessSummary],
    pack: Option<&str>,
) -> Option<&'a ManagedProcessSummary> {
    processes
        .iter()
        .filter(|p| profile_of(p).is_some_and(|id| pack.is_none_or(|wanted| wanted == id)))
        .max_by_key(|p| {
            (
                pack.is_none() && p.state == ManagedProcessState::Running,
                p.started_at_unix_seconds,
            )
        })
}

pub fn crashed(process: &ManagedProcessSummary) -> bool {
    process.state == ManagedProcessState::Exited
        && !process.stop_requested
        && process.exit_code.is_some_and(|c| c != 0)
}

/// Only the run named by the current status can finish it. A different pack's
/// log may be visible, and a refresh or sign-in can replace the status meanwhile.
pub(super) fn exit_status(
    processes: &[ManagedProcessSummary],
    id: uuid::Uuid,
    status: &str,
) -> Option<(&'static str, bool)> {
    if !status.ends_with(" is running") && status != "Stopping Minecraft…" {
        return None;
    }
    let process = processes
        .iter()
        .find(|p| p.id == id && p.state == ManagedProcessState::Exited)?;
    if crashed(process) {
        Some(("Minecraft closed unexpectedly.", true))
    } else {
        Some(("Minecraft closed.", false))
    }
}

fn report_for(process: &ManagedProcessSummary) -> Option<Crash> {
    let root = library::profile_root(profile_of(process)?).ok()?;
    let path = find_crash(
        &root,
        &process.command.working_dir,
        process.started_at_unix_seconds,
    )?;
    Some(Crash {
        process: process.id.to_string(),
        name: path.file_name()?.to_string_lossy().into_owned(),
        path,
    })
}

/// Newest crash report written by this run, only from inside the selected pack's own folder.
pub fn find_crash(pack_root: &Path, working_dir: &str, started_unix: u64) -> Option<PathBuf> {
    let root = std::fs::canonicalize(pack_root).ok()?;
    let mut dirs = vec![root.clone()];
    if let Ok(work) = std::fs::canonicalize(working_dir) {
        if work.starts_with(&root) && work != root {
            dirs.push(work);
        }
    }
    let since = std::time::UNIX_EPOCH + Duration::from_secs(started_unix.saturating_sub(5));
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for dir in dirs {
        let candidates = [
            (dir.join("crash-reports"), "crash-", ".txt"),
            (dir.clone(), "hs_err_pid", ".log"),
        ];
        for (folder, prefix, suffix) in candidates {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten().take(500) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with(prefix) || !name.ends_with(suffix) {
                    continue;
                }
                let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                    continue;
                };
                if !meta.is_file() || meta.len() as usize > MAX_SHARE_BYTES {
                    continue;
                }
                let Ok(real) = std::fs::canonicalize(entry.path()) else {
                    continue;
                };
                if !real.starts_with(&root) {
                    continue;
                }
                let Ok(modified) = meta.modified() else {
                    continue;
                };
                if modified < since {
                    continue;
                }
                if best.as_ref().is_none_or(|(t, _)| modified > *t) {
                    best = Some((modified, real));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

pub fn latest_log_text(root: &Path, work_dir: &Path) -> Result<Option<String>, String> {
    let root =
        std::fs::canonicalize(root).map_err(|_| "Could not read the game log.".to_owned())?;
    for base in [root.join("logs"), work_dir.join("logs")] {
        let file = base.join("latest.log");
        let meta = match std::fs::symlink_metadata(&file) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err("Could not read the game log.".into()),
        };
        if !meta.is_file() {
            return Err("The game log is not a regular file.".into());
        }
        let real =
            std::fs::canonicalize(&file).map_err(|_| "Could not read the game log.".to_owned())?;
        if !real.starts_with(&root) {
            return Err("The game log is outside this pack. Nothing was shared.".into());
        }
        return read_bounded(&real).map(Some);
    }
    Ok(None)
}

pub fn read_bounded(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|_| "Could not read that file.".to_owned())?;
    let mut bytes = Vec::new();
    file.take(MAX_SHARE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read that file.".to_owned())?;
    if bytes.len() > MAX_SHARE_BYTES {
        return Err("This log is over 25 MB. Nothing was shared.".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(serde::Deserialize)]
struct Shared {
    url: String,
}

pub fn validate_share_url(url: &str, host: &str) -> Result<String, String> {
    let bad = || "The log service sent back a link that could not be trusted.".to_owned();
    let parsed = reqwest::Url::parse(url).map_err(|_| bad())?;
    let id = parsed.path().trim_start_matches('/');
    let ok = parsed.scheme() == "https"
        && parsed.host_str() == Some(host)
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
    if ok {
        Ok(parsed.to_string())
    } else {
        Err(bad())
    }
}

pub fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|_| "Could not start sharing.".to_owned())
}

pub fn prepare(text: &str) -> Result<Vec<u8>, String> {
    use std::io::Write;
    if text.trim().is_empty() {
        return Err("There is nothing to share yet.".into());
    }
    if text.len() > MAX_SHARE_BYTES {
        return Err("This log is over 25 MB. Nothing was shared.".into());
    }
    let clean = tbl_log_redact::redact(text);
    if clean.len() > MAX_SHARE_BYTES {
        return Err("The filtered log is over 25 MB. Nothing was shared.".into());
    }
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(clean.as_bytes())
        .map_err(|_| "Could not prepare the log.".to_owned())?;
    gzip.finish()
        .map_err(|_| "Could not prepare the log.".to_owned())
}

pub async fn upload(
    client: &reqwest::Client,
    endpoint: &str,
    allowed_host: &str,
    text: &str,
) -> Result<String, String> {
    let body = prepare(text)?;
    let mut response = client
        .post(endpoint)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Content-Encoding", "gzip")
        .body(body)
        .send()
        .await
        .map_err(|_| {
            "Could not reach the log service. Check your connection and try again.".to_owned()
        })?;
    if !response.status().is_success() {
        return Err(format!(
            "The log service couldn't take this log ({}).",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "The log service stopped responding.".to_owned())?
    {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_RESPONSE_BYTES {
            return Err("The log service sent back too much data.".into());
        }
    }
    let shared: Shared = serde_json::from_slice(&bytes)
        .map_err(|_| "The log service sent back something unexpected.".to_owned())?;
    validate_share_url(&shared.url, allowed_host)
}

pub async fn share(text: String) -> Result<String, String> {
    upload(&client()?, SHARE_ENDPOINT, SHARE_HOST, &text).await
}

impl Desktop {
    pub(super) fn console_open(&mut self, pack: Option<String>) {
        if let Some(id) = pack {
            let name = self
                .profiles
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| id.clone());
            self.console.pack = Some((id, name));
        }
        let reduce = self.preferences.reduce_motion;
        self.console.toggle(true, reduce);
        if !self.preview {
            if let Ok(processes) = self.service.processes.list() {
                self.console_sync(&processes);
            }
        }
    }
    pub(super) fn console_sync(&mut self, processes: &[ManagedProcessSummary]) -> bool {
        let mut pack = self.console.pack.as_ref().map(|(id, _)| id.clone());
        if let Some(running) = pick(processes, None) {
            if running.state == ManagedProcessState::Running
                && profile_of(running) != pack.as_deref()
            {
                pack = profile_of(running).map(str::to_owned);
                self.console.pack = None;
            }
        }
        let Some(process) = pick(processes, pack.as_deref()) else {
            return false;
        };
        if self.console.pack.is_none() {
            if let Some(id) = profile_of(process) {
                let name = self
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| id.to_owned());
                self.console.pack = Some((id.to_owned(), name));
            }
        }
        self.console.work_dir = Some(process.command.working_dir.clone());
        let mut changed = self.console.ingest(process);
        if self.console.update_crash_hint(process, changed) {
            changed = true;
            self.console.crash = report_for(process);
        }
        changed
    }
    pub(super) fn console_share(&mut self, crash: bool, cx: &mut Context<Self>) {
        if self.console.share == Share::Sending {
            return;
        }
        if crash && self.console.crash.is_none() {
            return;
        }
        let path = self.console.crash.as_ref().map(|c| c.path.clone());
        let text = if crash {
            None
        } else {
            Some(self.console.text())
        };
        let pack = self.console.pack.as_ref().map(|(id, _)| id.clone());
        let work = self.console.work_dir.clone();
        if self.preview {
            self.console.share = Share::Done("https://logs.dylan.lol/preview".into());
            return;
        }
        self.console.share = Share::Sending;
        self.console.share_crash = crash;
        let tx = self.result_tx.clone();
        self.runtime.spawn(async move {
            let result = match (text, path) {
                (Some(history), _) => {
                    let found = tokio::task::spawn_blocking(move || match pack {
                        Some(id) => {
                            let root = library::profile_root(&id)
                                .map_err(|_| "Could not read the game log.".to_owned())?;
                            latest_log_text(&root, Path::new(work.as_deref().unwrap_or("")))
                        }
                        None => Ok(None),
                    })
                    .await
                    .unwrap_or_else(|_| Err("Could not read the game log.".to_owned()));
                    match found {
                        Ok(Some(full)) => share(full).await,
                        Ok(None) => share(history).await,
                        Err(e) => Err(e),
                    }
                }
                (None, Some(path)) => {
                    match tokio::task::spawn_blocking(move || read_bounded(&path)).await {
                        Ok(Ok(text)) => share(text).await,
                        Ok(Err(e)) => Err(e),
                        Err(_) => Err("Could not read that file.".to_owned()),
                    }
                }
                _ => Err("There is nothing to share yet.".to_owned()),
            };
            let _ = tx.send(Message::LogShared(result));
        });
        cx.notify();
    }
    pub(super) fn console_shared(
        &mut self,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(url) => {
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                self.console.copied = Some(Instant::now());
                self.console.share = Share::Done(url);
            }
            Err(e) => self.console.share = Share::Failed(e),
        }
    }
    pub(super) fn console_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let visible = self.console.visible();
        if visible <= 0. {
            return None;
        }
        if self.console.animating() {
            window.request_animation_frame();
        }
        let max = f32::from(self.console.scroll.max_offset().height);
        let offset = -f32::from(self.console.scroll.offset().y);
        if self.console.follow {
            if max > 0. && offset < max - 1. {
                self.console.scroll.set_offset(point(px(0.), px(-max)));
            }
        } else if max > 0. && offset >= max - 2. {
            self.console.follow = true;
        }
        let copied = self
            .console
            .copied
            .is_some_and(|t| t.elapsed() < Duration::from_secs(4));
        if copied {
            window.request_animation_frame();
        }
        let skip = self.console.lines.len().saturating_sub(VISIBLE_LINES);
        let mut list = div()
            .id("console-lines")
            .track_scroll(&self.console.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_4()
            .py_2()
            .font_family("monospace")
            .text_size(px(12.))
            .line_height(relative(1.45))
            .on_scroll_wheel(cx.listener(|app, event: &ScrollWheelEvent, _, cx| {
                let up = match event.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y) > 0.,
                    ScrollDelta::Lines(l) => l.y > 0.,
                };
                if up {
                    app.console.follow = false;
                    cx.notify();
                }
            }));
        if self.console.lines.is_empty() {
            list = list.child(
                div()
                    .text_color(rgb(MUTED))
                    .child(if self.console.pack.is_some() {
                        "Nothing has been printed yet."
                    } else {
                        "Start a pack to see its log here."
                    }),
            );
        }
        for (i, line) in self.console.lines.iter().enumerate().skip(skip) {
            let color = match line.level {
                Level::Info => TEXT,
                Level::Warn => AMBER,
                Level::Error => RED,
            };
            list = list.child(
                div()
                    .id(("log-line", i))
                    .min_h(px(17.))
                    .text_color(rgb(color))
                    .when(line.level != Level::Info, |d| {
                        d.border_l_2()
                            .border_color(rgb(color))
                            .pl_2()
                            .bg(rgb(0x1e1e1e))
                    })
                    .child(if line.text.is_empty() {
                        " ".to_owned()
                    } else {
                        line.text.clone()
                    }),
            );
        }
        let title = self
            .console
            .pack
            .as_ref()
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| "Game log".into());
        let sharing = self.console.share == Share::Sending;
        let mut header = div()
            .h(px(44.))
            .flex_shrink_0()
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgb(EDGE))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().flex_1());
        if !self.console.follow {
            header = header.child(
                self.button(
                    "console-follow",
                    "Follow",
                    Act::ConsoleFollow,
                    false,
                    true,
                    cx,
                )
                .h(px(30.))
                .px_3()
                .text_xs(),
            );
        }
        header = header
            .child(
                self.button(
                    "console-copy",
                    "Copy log",
                    Act::ConsoleCopy,
                    false,
                    !self.console.lines.is_empty(),
                    cx,
                )
                .h(px(30.))
                .px_3()
                .text_xs(),
            )
            .child(
                self.button(
                    "console-share",
                    if sharing { "Sharing..." } else { "Share log" },
                    Act::ConsoleShare,
                    true,
                    !sharing && !self.console.lines.is_empty(),
                    cx,
                )
                .h(px(30.))
                .px_3()
                .text_xs(),
            )
            .child(
                self.button(
                    "console-folder",
                    "Open log folder",
                    Act::ConsoleFolder,
                    false,
                    self.console.pack.is_some(),
                    cx,
                )
                .h(px(30.))
                .px_3()
                .text_xs(),
            )
            .child(
                self.button("console-close", "Close", Act::ConsoleClose, false, true, cx)
                    .h(px(30.))
                    .px_3()
                    .text_xs(),
            );
        let mut notes = div().flex().flex_col();
        if let Some(hint) = self.console.crash_hint {
            notes = notes.child(
                div()
                    .px_4()
                    .py_2()
                    .bg(rgb(0x241a1a))
                    .text_sm()
                    .text_color(rgb(RED))
                    .child(hint),
            );
        }
        if let Some(crash) = &self.console.crash {
            notes = notes.child(
                div()
                    .px_4()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .bg(rgb(0x241a1a))
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .text_xs()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(RED))
                            .child(format!("Crash report · {}", crash.name)),
                    )
                    .child(
                        self.button(
                            "console-share-crash",
                            "Share crash report",
                            Act::ConsoleShareCrash,
                            false,
                            !sharing,
                            cx,
                        )
                        .h(px(28.))
                        .px_3()
                        .text_xs(),
                    ),
            );
        }
        match &self.console.share {
            Share::Done(url) => {
                notes = notes.child(
                    div()
                        .px_4()
                        .py_2()
                        .flex()
                        .items_center()
                        .gap_3()
                        .border_b_1()
                        .border_color(rgb(EDGE))
                        .text_xs()
                        .child(div().text_color(rgb(LIME)).child(if copied {
                            "Copied"
                        } else {
                            "Link ready"
                        }))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(rgb(TEXT))
                                .child(url.clone()),
                        )
                        .child(
                            self.button(
                                "console-copy-link",
                                "Copy link",
                                Act::ConsoleCopyLink,
                                false,
                                true,
                                cx,
                            )
                            .h(px(28.))
                            .px_3()
                            .text_xs(),
                        ),
                );
            }
            Share::Failed(e) => {
                notes = notes.child(
                    div()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(EDGE))
                        .text_xs()
                        .text_color(rgb(RED))
                        .child(e.clone()),
                );
            }
            _ => {}
        }
        let height = PANEL_HEIGHT * visible;
        Some(
            div()
                .id("console")
                .w_full()
                .h(px(height))
                .flex_shrink_0()
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .h(px(PANEL_HEIGHT))
                        .flex()
                        .flex_col()
                        .bg(rgb(0x141414))
                        .border_t_1()
                        .border_color(rgb(EDGE))
                        .child(header)
                        .child(notes)
                        .child(list),
                )
                .into_any_element(),
        )
    }
    pub(super) fn console_folder(&mut self, cx: &mut Context<Self>) {
        if self.preview {
            return;
        }
        let Some((id, _)) = self.console.pack.clone() else {
            return;
        };
        match library::profile_root(&id) {
            Ok(root) => {
                let logs = root.join("logs");
                cx.reveal_path(if logs.is_dir() { &logs } else { &root });
            }
            Err(e) => {
                self.error = true;
                self.status = e.to_string();
            }
        }
    }
}

impl State {
    pub fn load_preview(&mut self, mode: &str) {
        self.pack = Some(("winterpack".into(), "WinterPack".into()));
        for (stream, text) in preview_lines() {
            let level = classify(&stream, &text);
            self.push(level, &text);
        }
        for i in 0..6 {
            self.push(
                Level::Info,
                &format!(
                    "[17:02:{:02}] [Server thread/INFO]: Saved chunk batch {i}",
                    24 + i % 30
                ),
            );
        }
        match mode {
            "crash" => {
                self.push(
                    Level::Error,
                    "[17:03:40] [main/FATAL]: Incompatible mods found!",
                );
                self.crash_hint = crash_hint("Incompatible mods found!");
                self.crash = Some(Crash {
                    process: "preview".into(),
                    path: PathBuf::new(),
                    name: "crash-2026-12-06_17.03.40-client.txt".into(),
                });
            }
            "shared" => self.share = Share::Done("https://logs.dylan.lol/VTzKBVwHwVM0Pttd".into()),
            _ => {}
        }
        self.open = true;
    }
}

pub fn preview_lines() -> Vec<(ProcessOutputStream, String)> {
    let out = ProcessOutputStream::Stdout;
    let err = ProcessOutputStream::Stderr;
    vec![
        (
            out.clone(),
            "[17:02:11] [main/INFO]: Loading Minecraft 1.20.1 with Forge 47.2.0".into(),
        ),
        (out.clone(), "[17:02:12] [main/INFO]: Found 87 mods".into()),
        (
            out.clone(),
            "[17:02:14] [main/WARN]: Mod snowy_extras is missing an optional dependency".into(),
        ),
        (
            out.clone(),
            "[17:02:18] [Render thread/INFO]: Reloading resources".into(),
        ),
        (
            err.clone(),
            "[17:02:19] [Render thread/ERROR]: Could not load texture winter:block/frost".into(),
        ),
        (
            out.clone(),
            "[17:02:21] [Server thread/INFO]: Preparing spawn area: 84%".into(),
        ),
        (
            out,
            "[17:02:23] [Server thread/INFO]: Done (4.812s)!".into(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(total: u64, lines: &[&str]) -> ManagedProcessSummary {
        ManagedProcessSummary {
            id: uuid::Uuid::nil(),
            process_id: 1,
            command: ProcessCommandSpec {
                executable: "java".into(),
                args: vec![],
                working_dir: String::new(),
                env: vec![ProcessEnvVar {
                    key: "THEBOYSLAUNCHER_PROFILE_ID".into(),
                    value: "winterpack".into(),
                }],
            },
            state: ManagedProcessState::Running,
            stop_requested: false,
            exit_code: None,
            started_at_unix_seconds: 100,
            exited_at_unix_seconds: None,
            runtime_seconds: 0,
            total_output_line_count: total,
            dropped_output_line_count: 0,
            output: lines
                .iter()
                .map(|l| ProcessOutputLine {
                    stream: ProcessOutputStream::Stdout,
                    line: (*l).into(),
                })
                .collect(),
        }
    }

    #[::core::prelude::v1::test]
    fn a_quick_exit_replaces_only_its_own_running_or_stopping_status() {
        let mut failed = summary(0, &[]);
        failed.state = ManagedProcessState::Exited;
        failed.exit_code = Some(1);
        let mut other = summary(0, &[]);
        other.id = uuid::Uuid::new_v4();
        other.command.env[0].value = "other".into();
        let (id, other_id) = (failed.id, other.id);
        let mut runs = [other, failed];
        assert_eq!(exit_status(&runs, id, "Starting game"), None);
        assert_eq!(
            exit_status(&runs, id, "Winter is running"),
            Some(("Minecraft closed unexpectedly.", true))
        );
        assert_eq!(exit_status(&runs, other_id, "Other is running"), None);
        runs[0].state = ManagedProcessState::Exited;
        runs[0].stop_requested = true;
        runs[0].exit_code = Some(1);
        assert_eq!(
            exit_status(&runs, other_id, "Stopping Minecraft…"),
            Some(("Minecraft closed.", false))
        );
        assert_eq!(exit_status(&runs, id, "Library refreshed"), None);
    }

    #[::core::prelude::v1::test]
    fn advice_requires_a_crash_and_tracks_late_output_without_echoing_it() {
        let mut console = State::new();
        let mut run = summary(0, &[]);
        console.ingest(&run);
        assert!(!console.update_crash_hint(&run, false));
        run.state = ManagedProcessState::Exited;
        run.exit_code = Some(1);
        run.stop_requested = true;
        assert!(!console.update_crash_hint(&run, false));
        run.stop_requested = false;
        assert!(console.update_crash_hint(&run, false));
        assert!(console.crash_hint.unwrap().contains("unexpectedly"));
        assert!(!console.update_crash_hint(&run, false));
        console.push(
            Level::Error,
            "java.lang.OutOfMemoryError: Java heap space — private path",
        );
        assert!(console.update_crash_hint(&run, true));
        let hint = console.crash_hint.unwrap();
        assert!(hint.contains("memory"));
        assert!(!hint.contains("private"));
        let mut next = summary(0, &[]);
        next.id = uuid::Uuid::new_v4();
        console.ingest(&next);
        assert_eq!(console.crash_hint, None);
        assert_eq!(
            crash_hint("OutOfMemoryError: unable to create native thread"),
            None
        );
    }

    #[::core::prelude::v1::test]
    fn crash_advice_is_specific_to_the_failure_and_never_repeats_log_input() {
        for (line, next_step) in [
            (
                "Error: Could not find or load main class net.minecraft.client.main.Main",
                "Repair game files",
            ),
            ("Unrecognized VM option 'private'", "Extra Java options"),
            ("Invalid maximum heap size: -Xmxprivate", "Memory"),
            ("DuplicateModsFoundException: private", "duplicate"),
            (
                "Mod 'private' requires version 2 of library, which is missing!",
                "missing",
            ),
            (
                "The process cannot access the file because it is being used by another process",
                "Close",
            ),
        ] {
            let advice = crash_hint(line).unwrap_or_else(|| panic!("no advice for {line}"));
            assert!(advice.contains(next_step), "{advice}");
            assert!(!advice.contains("private"));
        }
        for line in [
            "ClassNotFoundException: org.example.SomeMod",
            "Error: Could not find or load main class custom.bootstrap",
            "Mod 'test' requires version 2 of library",
            "Optional resource is missing!",
        ] {
            assert_eq!(crash_hint(line), None);
        }
    }

    #[::core::prelude::v1::test]
    fn levels_are_highlighted() {
        let out = ProcessOutputStream::Stdout;
        assert_eq!(classify(&out, "[a/WARN]: slow"), Level::Warn);
        assert_eq!(classify(&out, "[a/ERROR]: bad"), Level::Error);
        assert_eq!(classify(&out, "Caused by: java.lang.Oops"), Level::Error);
        assert_eq!(classify(&out, "[a/INFO]: hello"), Level::Info);
    }

    #[::core::prelude::v1::test]
    fn tailing_adds_only_new_lines_and_notes_gaps() {
        let mut s = State::new();
        assert!(s.ingest(&summary(2, &["a", "b"])));
        assert!(!s.ingest(&summary(2, &["a", "b"])));
        assert!(s.ingest(&summary(4, &["a", "b", "c", "d"])));
        let all: Vec<_> = s.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(all, ["a", "b", "c", "d"]);
        assert!(s.ingest(&summary(10, &["x", "y"])));
        assert!(s
            .lines
            .iter()
            .any(|l| l.text.contains("4 lines were skipped")));
        assert_eq!(s.lines.back().unwrap().text, "y");
    }

    #[::core::prelude::v1::test]
    fn tail_is_bounded_and_strips_controls() {
        let mut s = State::new();
        for _ in 0..MAX_LINES + 50 {
            s.push(Level::Info, "x\u{1b}[31m");
        }
        assert_eq!(s.lines.len(), MAX_LINES);
        assert!(!s.lines[0].text.contains('\u{1b}'));
    }

    #[::core::prelude::v1::test]
    fn new_run_resets_the_log() {
        let mut s = State::new();
        s.ingest(&summary(1, &["old"]));
        let mut next = summary(1, &["new"]);
        next.id = uuid::Uuid::new_v4();
        s.ingest(&next);
        assert_eq!(s.lines.len(), 1);
        assert_eq!(s.lines[0].text, "new");
    }

    #[::core::prelude::v1::test]
    fn picks_the_selected_packs_newest_run() {
        let mut a = summary(0, &[]);
        let mut b = summary(0, &[]);
        b.started_at_unix_seconds = 200;
        b.id = uuid::Uuid::new_v4();
        a.state = ManagedProcessState::Exited;
        let list = [a, b.clone()];
        assert_eq!(pick(&list, Some("winterpack")).unwrap().id, b.id);
        assert!(pick(&list, Some("other")).is_none());
    }

    #[::core::prelude::v1::test]
    fn crash_selection_is_scoped_and_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pack");
        let outside = dir.path().join("other");
        std::fs::create_dir_all(root.join("crash-reports")).unwrap();
        std::fs::create_dir_all(outside.join("crash-reports")).unwrap();
        std::fs::write(outside.join("crash-reports/crash-x.txt"), "no").unwrap();
        assert!(find_crash(&root, "", 0).is_none());
        std::fs::write(root.join("crash-reports/crash-a.txt"), "yes").unwrap();
        std::fs::write(root.join("crash-reports/notes.txt"), "no").unwrap();
        let found = find_crash(&root, "", 0).unwrap();
        assert!(found.ends_with("crash-a.txt"));
        let future = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 10_000;
        assert!(find_crash(&root, "", future).is_none());
        #[cfg(unix)]
        {
            std::fs::remove_file(root.join("crash-reports/crash-a.txt")).unwrap();
            std::os::unix::fs::symlink(
                outside.join("crash-reports/crash-x.txt"),
                root.join("crash-reports/crash-b.txt"),
            )
            .unwrap();
            assert!(find_crash(&root, "", 0).is_none());
        }
    }

    #[::core::prelude::v1::test]
    fn only_real_crashes_are_offered() {
        let mut p = summary(0, &[]);
        p.state = ManagedProcessState::Exited;
        p.exit_code = Some(1);
        assert!(crashed(&p));
        p.stop_requested = true;
        assert!(!crashed(&p));
        p.stop_requested = false;
        p.exit_code = Some(0);
        assert!(!crashed(&p));
    }

    #[::core::prelude::v1::test]
    fn share_urls_are_validated() {
        let ok = validate_share_url("https://logs.dylan.lol/VTzKBVwHwVM0Pttd", SHARE_HOST);
        assert_eq!(ok.unwrap(), "https://logs.dylan.lol/VTzKBVwHwVM0Pttd");
        for bad in [
            "http://logs.dylan.lol/abc",
            "https://evil.example/abc",
            "https://logs.dylan.lol.evil.example/abc",
            "https://user@logs.dylan.lol/abc",
            "https://logs.dylan.lol:8443/abc",
            "https://logs.dylan.lol/abc?x=1",
            "https://logs.dylan.lol/a/b",
            "https://logs.dylan.lol/",
            "javascript:alert(1)",
        ] {
            assert!(validate_share_url(bad, SHARE_HOST).is_err(), "{bad}");
        }
    }

    #[::core::prelude::v1::test]
    fn prepared_log_is_redacted_gzip_and_bounded() {
        use std::io::Read;
        let bytes = prepare("--accessToken abc123 C:\\Users\\Dylan\\mods a@b.dev").unwrap();
        let mut text = String::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .read_to_string(&mut text)
            .unwrap();
        for secret in ["abc123", "Dylan", "a@b.dev"] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(prepare("  ").is_err());
        assert!(prepare(&"x".repeat(MAX_SHARE_BYTES + 1)).is_err());
    }

    async fn serve(response: &'static str) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/upload", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
                if n < buf.len() {
                    break;
                }
            }
            socket.write_all(response.as_bytes()).await.unwrap();
            got
        });
        (url, task)
    }

    #[tokio::test]
    async fn upload_sends_redacted_body_and_returns_checked_link() {
        let body = r#"{"id":"abc","url":"https://logs.dylan.lol/abc","raw":"x"}"#;
        let reply: &'static str = Box::leak(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .into_boxed_str(),
        );
        let (url, task) = serve(reply).await;
        let client = client().unwrap();
        let link = upload(&client, &url, SHARE_HOST, "--accessToken topsecret\nhello").await;
        assert_eq!(link.unwrap(), "https://logs.dylan.lol/abc");
        let received = task.await.unwrap();
        let text = String::from_utf8_lossy(&received);
        assert!(text.to_ascii_lowercase().contains("content-encoding: gzip"));
        assert!(!text.contains("topsecret"));
    }

    #[tokio::test]
    async fn upload_errors_are_plain_and_redirects_are_not_followed() {
        let (url, task) =
            serve("HTTP/1.1 500 Oops\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        let err = upload(&client().unwrap(), &url, SHARE_HOST, "hello")
            .await
            .unwrap_err();
        assert!(err.contains("500"));
        task.await.unwrap();
        let (url, task) = serve("HTTP/1.1 302 Found\r\nLocation: https://evil.example/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        assert!(upload(&client().unwrap(), &url, SHARE_HOST, "hello")
            .await
            .is_err());
        task.await.unwrap();
        let (url, task) =
            serve("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").await;
        assert!(upload(&client().unwrap(), &url, SHARE_HOST, "hello")
            .await
            .is_err());
        task.await.unwrap();
        assert!(upload(
            &client().unwrap(),
            "http://127.0.0.1:1/x",
            SHARE_HOST,
            "hello"
        )
        .await
        .is_err());
    }

    #[::core::prelude::v1::test]
    fn latest_log_prefers_file_falls_back_only_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pack");
        std::fs::create_dir_all(root.join("logs")).unwrap();
        assert_eq!(latest_log_text(&root, &root).unwrap(), None);
        std::fs::write(root.join("logs/latest.log"), "full log").unwrap();
        assert_eq!(
            latest_log_text(&root, &root).unwrap().as_deref(),
            Some("full log")
        );
    }

    #[::core::prelude::v1::test]
    fn latest_log_errors_do_not_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pack");
        std::fs::create_dir_all(root.join("logs")).unwrap();
        let f = root.join("logs/latest.log");
        let big = std::fs::File::create(&f).unwrap();
        big.set_len(MAX_SHARE_BYTES as u64 + 1).unwrap();
        assert!(latest_log_text(&root, &root).is_err());
        std::fs::remove_file(&f).unwrap();
        std::fs::create_dir(&f).unwrap();
        assert!(latest_log_text(&root, &root).is_err());
        #[cfg(unix)]
        {
            std::fs::remove_dir(&f).unwrap();
            let outside = dir.path().join("secret.log");
            std::fs::write(&outside, "x").unwrap();
            std::os::unix::fs::symlink(&outside, &f).unwrap();
            assert!(latest_log_text(&root, &root).is_err());
        }
    }
}
