use crate::service::{Command, Message, Service};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::{layout::Rect, widgets::ListState};
use shared::*;
use std::{
    collections::VecDeque,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

pub const PAGES: [&str; 4] = ["Home", "Library", "Find packs", "Settings"];
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Page(usize),
    Select(usize),
    Play,
    Prepare,
    Stop,
    New,
    Search,
    SearchFocus,
    Provider(usize),
    Install,
    Login,
    Refresh,
    SettingsField(usize),
    Save,
    ModalField(usize),
    Submit,
    Close,
    Quit,
    Help,
    OpenBrowser,
}
#[derive(Default, Clone)]
pub struct Input {
    pub text: String,
    pub cursor: usize,
}
impl Input {
    pub fn new(s: impl Into<String>) -> Self {
        let text = s.into();
        let cursor = text.chars().count();
        Self { text, cursor }
    }
    pub fn key(&mut self, key: KeyEvent) {
        let mut chars: Vec<char> = self.text.chars().collect();
        match key.code {
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                chars.clear();
                self.cursor = 0;
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && !c.is_control()
                    && chars.len() < 512 =>
            {
                chars.insert(self.cursor, c);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                chars.remove(self.cursor);
            }
            KeyCode::Delete if self.cursor < chars.len() => {
                chars.remove(self.cursor);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(chars.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = chars.len(),
            _ => {}
        }
        self.text = chars.into_iter().collect();
    }
}
pub enum Modal {
    New { fields: [Input; 3], field: usize },
    Install(DiscoverModpackSearchResult),
    Help,
    Quit,
}
pub struct App {
    pub page: usize,
    pub profiles: Vec<ProfileSummary>,
    pub settings: LauncherSettings,
    pub account: Option<String>,
    pub selected: usize,
    pub list: ListState,
    pub search: Input,
    pub typing: bool,
    pub provider: usize,
    pub hits: Vec<DiscoverModpackSearchResult>,
    pub fields: [Input; 3],
    pub field: Option<usize>,
    pub modal: Option<Modal>,
    pub status: String,
    pub error: bool,
    pub busy: bool,
    pub progress: Option<u8>,
    pub logs: VecDeque<String>,
    pub log_scroll: u16,
    pub logs_area: Rect,
    pub list_area: Rect,
    pub targets: Vec<(Rect, Action)>,
    pub auth_url: Option<String>,
    pub quit: bool,
    pub preview: bool,
    pub running: Vec<String>,
    service: Service,
    rx: Receiver<Message>,
    job: Option<tokio::task::JoinHandle<()>>,
    last_click: Option<(usize, usize, Instant)>,
}
impl App {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        let service = Service::new(tx.clone());
        let settings = LauncherSettings {
            min_memory_mb: 1024,
            max_memory_mb: 4096,
            offline_username: "Player".into(),
            telemetry_enabled: false,
            java_runtime_override_path: None,
        };
        Self {
            page: 0,
            profiles: vec![],
            fields: settings_inputs(&settings),
            settings,
            account: None,
            selected: 0,
            list: ListState::default().with_selected(Some(0)),
            search: Input::default(),
            typing: false,
            provider: 0,
            hits: vec![],
            field: None,
            modal: None,
            status: "Ready".into(),
            error: false,
            busy: false,
            progress: None,
            logs: VecDeque::from(["Welcome. Sign in or choose a world to get started.".into()]),
            log_scroll: 0,
            logs_area: Rect::default(),
            list_area: Rect::default(),
            targets: vec![],
            auth_url: None,
            quit: false,
            preview: false,
            running: vec![],
            service,
            rx,
            job: None,
            last_click: None,
        }
    }
    pub fn wake(&self) -> std::sync::Arc<tokio::sync::Notify> {
        self.service.wake.clone()
    }
    pub fn dispatch(&mut self, command: Command) {
        if self.preview {
            self.notice(
                "Preview only. Run tbl to use real launcher operations.",
                false,
            );
            return;
        }
        if self.busy {
            self.notice("Wait for the current operation to finish.", false);
            return;
        }
        self.busy = true;
        self.error = false;
        self.progress = None;
        self.status = "Working".into();
        let service = self.service.clone();
        self.job = Some(tokio::spawn(async move {
            struct WakeOnDrop(std::sync::Arc<tokio::sync::Notify>);
            impl Drop for WakeOnDrop {
                fn drop(&mut self) {
                    self.0.notify_one();
                }
            }
            let _guard = WakeOnDrop(service.wake.clone());
            service.run(command).await;
        }));
    }
    pub fn drain(&mut self) {
        let finished = self.job.as_ref().is_some_and(|j| j.is_finished());
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Snapshot(profiles, settings, account) => {
                    self.profiles = profiles;
                    self.fields = settings_inputs(&settings);
                    self.settings = settings;
                    self.account = account;
                    self.clamp();
                }
                Message::Search(hits) => {
                    self.hits = hits;
                    self.selected = 0;
                    self.clamp();
                }
                Message::Progress(text, progress) => {
                    self.progress = progress;
                    self.status = clean(&text);
                    if self.logs.back() != Some(&self.status) {
                        self.logs.push_back(self.status.clone());
                    }
                }
                Message::AuthUrl(url) => {
                    self.auth_url = Some(url);
                }
                Message::Done(result) => {
                    self.busy = false;
                    self.progress = None;
                    self.auth_url = None;
                    match result {
                        Ok(s) => self.notice(&s, false),
                        Err(e) => self.notice(&e, true),
                    }
                }
            }
            while self.logs.len() > 200 {
                self.logs.pop_front();
            }
        }
        if self.busy && finished {
            self.busy = false;
            self.notice("Operation ended unexpectedly. Refresh and try again.", true);
        }
        if let Ok(processes) = self.service.processes.list() {
            self.running = processes
                .iter()
                .filter(|p| p.state == ManagedProcessState::Running)
                .flat_map(|p| {
                    p.command
                        .env
                        .iter()
                        .filter(|e| e.key == "THEBOYSLAUNCHER_PROFILE_ID")
                        .map(|e| e.value.clone())
                })
                .collect();
        }
    }
    pub fn notice(&mut self, s: &str, error: bool) {
        self.status = clean(s);
        self.error = error;
        self.logs.push_back(self.status.clone());
        while self.logs.len() > 200 {
            self.logs.pop_front();
        }
    }
    pub fn count(&self) -> usize {
        match self.page {
            2 => self.hits.len(),
            _ => self.profiles.len(),
        }
    }
    pub fn clamp(&mut self) {
        self.selected = self.selected.min(self.count().saturating_sub(1));
        self.list.select(Some(self.selected));
    }
    fn move_row(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.count().saturating_sub(1));
        self.list.select(Some(self.selected));
    }
    pub fn event(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.kind != crossterm::event::KeyEventKind::Release => self.key(key),
            Event::Mouse(mouse) => {
                let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
                match mouse.kind {
                    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                        let down = mouse.kind == MouseEventKind::ScrollDown;
                        if self.modal.is_some() {
                            return;
                        }
                        if self.logs_area.contains(pos) {
                            self.log_scroll = if down {
                                self.log_scroll.saturating_sub(3)
                            } else {
                                self.log_scroll
                                    .saturating_add(3)
                                    .min(self.logs.len().saturating_sub(1) as u16)
                            };
                        } else if self.list_area.contains(pos) {
                            self.move_row(if down { 1 } else { -1 });
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some((_, action)) = self
                            .targets
                            .iter()
                            .rev()
                            .find(|(r, _)| r.contains(pos))
                            .cloned()
                        {
                            if let Action::Select(i) = action {
                                let double = self.last_click.is_some_and(|(page, row, at)| {
                                    page == self.page
                                        && row == i
                                        && at.elapsed() < Duration::from_millis(450)
                                });
                                self.last_click = Some((self.page, i, Instant::now()));
                                self.action(Action::Select(i));
                                if double && self.page <= 1 {
                                    self.action(Action::Play);
                                }
                            } else {
                                self.last_click = None;
                                self.action(action);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::Paste(text) => {
                let input = if let Some(Modal::New { fields, field }) = self.modal.as_mut() {
                    Some(&mut fields[*field])
                } else if self.modal.is_some() {
                    None
                } else if self.typing {
                    Some(&mut self.search)
                } else if let Some(i) = self.field {
                    Some(&mut self.fields[i])
                } else {
                    None
                };
                if let Some(input) = input {
                    for c in text.chars().filter(|c| !c.is_control()).take(512) {
                        input.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
                    }
                }
            }
            _ => {}
        }
    }
    fn key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.action(Action::Quit);
            return;
        }
        if self.modal.is_some() {
            if key.code == KeyCode::Esc {
                self.modal = None;
                return;
            }
            match self.modal.as_mut().unwrap() {
                Modal::New { fields, field } => match key.code {
                    KeyCode::Tab | KeyCode::Down => *field = (*field + 1) % 3,
                    KeyCode::BackTab | KeyCode::Up => *field = (*field + 2) % 3,
                    KeyCode::Enter => self.action(Action::Submit),
                    _ => fields[*field].key(key),
                },
                Modal::Install(_) | Modal::Quit => {
                    if key.code == KeyCode::Enter {
                        self.action(Action::Submit);
                    }
                }
                Modal::Help => {
                    self.modal = None;
                }
            }
            return;
        }
        if self.typing {
            match key.code {
                KeyCode::Esc => self.typing = false,
                KeyCode::Enter => {
                    self.typing = false;
                    self.action(Action::Search);
                }
                _ => self.search.key(key),
            }
            return;
        }
        if let Some(i) = self.field {
            match key.code {
                KeyCode::Esc => self.field = None,
                KeyCode::Tab | KeyCode::Down => self.field = Some((i + 1) % 3),
                KeyCode::BackTab | KeyCode::Up => self.field = Some((i + 2) % 3),
                KeyCode::Enter => {
                    self.field = None;
                    self.action(Action::Save);
                }
                _ => self.fields[i].key(key),
            }
            return;
        }
        match key.code {
            KeyCode::Char('q') => self.action(Action::Quit),
            KeyCode::Char('?') => self.action(Action::Help),
            KeyCode::Char(c @ '1'..='4') => self.action(Action::Page(c as usize - '1' as usize)),
            KeyCode::Tab => self.action(Action::Page((self.page + 1) % PAGES.len())),
            KeyCode::BackTab => {
                self.action(Action::Page((self.page + PAGES.len() - 1) % PAGES.len()))
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_row(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_row(-1),
            KeyCode::Home | KeyCode::Char('g') => {
                self.selected = 0;
                self.clamp();
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.selected = self.count().saturating_sub(1);
                self.clamp();
            }
            KeyCode::PageDown => self.move_row(8),
            KeyCode::PageUp => self.move_row(-8),
            KeyCode::Char('p') | KeyCode::Enter if self.page <= 1 => self.action(Action::Play),
            KeyCode::Char('r') if self.page <= 1 => self.action(Action::Prepare),
            KeyCode::Char('x') if self.page <= 1 => self.action(Action::Stop),
            KeyCode::Char('n') => self.action(Action::New),
            KeyCode::Char('/') if self.page == 2 => self.action(Action::SearchFocus),
            KeyCode::Char('s') | KeyCode::Enter if self.page == 2 => self.action(Action::Search),
            KeyCode::Char('m') if self.page == 2 => self.action(Action::Provider(0)),
            KeyCode::Char('c') if self.page == 2 => self.action(Action::Provider(1)),
            KeyCode::Char('i') if self.page == 2 => self.action(Action::Install),
            KeyCode::Char('e') if self.page == 3 => self.action(Action::SettingsField(0)),
            KeyCode::Char('s') if self.page == 3 => self.action(Action::Save),
            KeyCode::Char('l') => self.action(Action::Login),
            KeyCode::Char('o') => self.action(Action::OpenBrowser),
            KeyCode::Char('R') => self.action(Action::Refresh),
            _ => {}
        }
    }
    pub fn action(&mut self, action: Action) {
        match action {
            Action::Page(page) => {
                self.page = page.min(PAGES.len() - 1);
                self.selected = 0;
                self.list = ListState::default();
                self.clamp();
                self.field = None;
                self.typing = false;
            }
            Action::Select(row) => {
                self.selected = row;
                self.clamp();
            }
            Action::Play | Action::Prepare => {
                if let Some(p) = self.profiles.get(self.selected).cloned() {
                    self.dispatch(if action == Action::Play {
                        Command::Play(p)
                    } else {
                        Command::Prepare(p)
                    });
                } else {
                    self.notice("Create a world first, or find a modpack.", false);
                }
            }
            Action::Stop => self.stop_selected(),
            Action::New => {
                if !self.busy {
                    self.modal = Some(Modal::New {
                        fields: [
                            Input::new("New world"),
                            Input::new(
                                self.profiles
                                    .get(self.selected)
                                    .map(|p| p.game_version.clone())
                                    .unwrap_or_default(),
                            ),
                            Input::new(self.settings.max_memory_mb.to_string()),
                        ],
                        field: 0,
                    });
                }
            }
            Action::SearchFocus => self.typing = true,
            Action::Search => {
                self.typing = false;
                self.dispatch(Command::Search(
                    ["modrinth", "curseforge"][self.provider].into(),
                    self.search.text.clone(),
                ));
            }
            Action::Provider(i) => {
                self.provider = i.min(1);
                self.hits.clear();
                self.selected = 0;
                self.clamp();
            }
            Action::Install => {
                if let Some(hit) = self.hits.get(self.selected).cloned() {
                    if hit.install_available {
                        self.modal = Some(Modal::Install(hit));
                    } else {
                        self.notice("This pack cannot be installed automatically.", true);
                    }
                }
            }
            Action::Login => {
                if self.busy && self.auth_url.is_some() {
                    self.action(Action::OpenBrowser);
                } else {
                    self.page = 3;
                    self.field = None;
                    self.typing = false;
                    self.dispatch(Command::Login);
                }
            }
            Action::OpenBrowser => {
                if let Some(url) = &self.auth_url {
                    if crate::service::open_url(url).is_err() {
                        self.notice("Browser unavailable. Open the sign-in link shown below on this machine.", true);
                    }
                }
            }
            Action::Refresh => self.dispatch(Command::Refresh),
            Action::SettingsField(i) => self.field = Some(i.min(2)),
            Action::Save => {
                let result = self.settings_from_fields();
                match result {
                    Ok(s) => {
                        self.field = None;
                        self.dispatch(Command::Settings(s));
                    }
                    Err(e) => self.notice(&e, true),
                }
            }
            Action::ModalField(i) => {
                if let Some(Modal::New { field, .. }) = self.modal.as_mut() {
                    *field = i.min(2);
                }
            }
            Action::Close => self.modal = None,
            Action::Submit => match self.modal.take() {
                Some(Modal::New { fields, field }) => match fields[2].text.parse::<u32>() {
                    Ok(memory)
                        if (512..=131072).contains(&memory)
                            && !fields[0].text.trim().is_empty() =>
                    {
                        self.dispatch(Command::Create(CreateProfileRequest {
                            name: fields[0].text.trim().into(),
                            game_version: fields[1].text.trim().into(),
                            memory_mb: memory,
                            loader: ModLoader::Vanilla,
                        }))
                    }
                    _ => {
                        self.modal = Some(Modal::New { fields, field });
                        self.notice(
                            "Add a world name and memory between 512 and 131072 MB.",
                            true,
                        );
                    }
                },
                Some(Modal::Install(hit)) => self.dispatch(Command::Install(hit)),
                Some(Modal::Quit) => self.quit = true,
                _ => {}
            },
            Action::Quit => {
                if self.busy || !self.running.is_empty() {
                    self.modal = Some(Modal::Quit);
                } else {
                    self.quit = true;
                }
            }
            Action::Help => self.modal = Some(Modal::Help),
        }
    }
    fn settings_from_fields(&self) -> Result<LauncherSettings, String> {
        let mut s = self.settings.clone();
        s.offline_username = self.fields[0].text.trim().into();
        if s.offline_username.is_empty() {
            return Err("Offline name cannot be blank".into());
        }
        let memory: u32 = self.fields[1]
            .text
            .trim()
            .parse()
            .map_err(|_| "Memory must be a number in MB")?;
        if !(512..=131072).contains(&memory) {
            return Err("Memory must be between 512 and 131072 MB".into());
        }
        s.max_memory_mb = memory;
        s.min_memory_mb = s.min_memory_mb.min(memory);
        s.java_runtime_override_path = if self.fields[2].text.trim().is_empty() {
            None
        } else {
            Some(self.fields[2].text.trim().into())
        };
        Ok(s)
    }
    fn stop_selected(&mut self) {
        if self.preview {
            return;
        }
        if let Some(profile) = self.profiles.get(self.selected) {
            if let Ok(rows) = self.service.processes.list() {
                for p in rows {
                    if p.state == ManagedProcessState::Running
                        && p.command
                            .env
                            .iter()
                            .any(|e| e.key == "THEBOYSLAUNCHER_PROFILE_ID" && e.value == profile.id)
                    {
                        match self.service.processes.stop(p.id) {
                            Ok(_) => self.notice("Game stopped", false),
                            Err(_) => self.notice("Could not stop game", true),
                        }
                        return;
                    }
                }
            }
        }
        self.notice("No running game for this instance", false);
    }
    pub fn shutdown(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort();
        }
        self.service.stop_all();
    }
    #[cfg(any(test, feature = "snapshots"))]
    pub fn preview() -> Self {
        let mut a = Self::new();
        a.preview = true;
        a.profiles = vec![
            sample_profile("Heartbound", "1.21.8", ModLoader::Vanilla),
            sample_profile("Create a little chaos", "1.21.1", ModLoader::Fabric),
            sample_profile("Better adventures", "1.20.1", ModLoader::Forge),
            sample_profile("The quiet world", "1.21.8", ModLoader::Vanilla),
        ];
        a.logs = VecDeque::from([
            "Local library loaded".into(),
            "Java runtime discovery ready".into(),
            "No active downloads".into(),
            "Everything is ready for your next session.".into(),
        ]);
        a.status = "Preview only. These sample worlds are not installed.".into();
        a.hits = vec![
            sample_hit(
                "Fabulously Optimized",
                "Performance without compromise.",
                "Fabulously Optimized",
                18400000,
            ),
            sample_hit(
                "Adrenaline",
                "A lightweight performance modpack for a smoother world.",
                "Devin",
                12600000,
            ),
            sample_hit(
                "Simply Optimized",
                "A minimal, carefully tuned collection of optimizations.",
                "HyperSoop",
                9200000,
            ),
            sample_hit(
                "Create Unlimited",
                "Build a factory. Get distracted. Repeat.",
                "The community",
                6300000,
            ),
        ];
        a
    }
}
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}
fn settings_inputs(s: &LauncherSettings) -> [Input; 3] {
    [
        Input::new(&s.offline_username),
        Input::new(s.max_memory_mb.to_string()),
        Input::new(s.java_runtime_override_path.clone().unwrap_or_default()),
    ]
}
#[cfg(any(test, feature = "snapshots"))]
fn sample_profile(name: &str, version: &str, loader: ModLoader) -> ProfileSummary {
    ProfileSummary {
        id: name.to_lowercase().replace(' ', "-"),
        name: name.into(),
        loader,
        game_version: version.into(),
        installed_pack_version: None,
        last_played: None,
        memory_mb: 4096,
        jvm_args: vec![],
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }
}
#[cfg(any(test, feature = "snapshots"))]
fn sample_hit(
    title: &str,
    description: &str,
    author: &str,
    downloads: u64,
) -> DiscoverModpackSearchResult {
    DiscoverModpackSearchResult {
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
    }
}
