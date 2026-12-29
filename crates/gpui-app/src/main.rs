#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account_switcher;
mod branding;
mod cache;
mod console;
mod create_pack;
mod editor;
mod effects;
mod hub;
mod icons;
mod import_batch;
mod import_ui;
mod import_view;
mod input;
mod install_view;
mod library;
mod mod_metadata;
mod mod_options;
mod model;
mod multiplayer;
mod onboarding;
mod packwiz;
mod path_display;
mod ram;
mod service;
mod store;
mod store_update;
mod theme;
mod titlebar;
mod toast;

use gpui::{prelude::*, *};
use input::TextInput;
use launcher_core::recovery;
use model::{Load, Page};
use service::{Command, Message, Service};
use shared::*;
use std::sync::Arc;

use theme::{BG, EDGE, MUTED, PANEL, TEXT};
const LIME: u32 = theme::ACCENT;
const RED: u32 = 0xffa3a3;
const SELECT: u32 = theme::SELECTED;

#[derive(Clone, PartialEq)]
enum Act {
    Page(Page),
    OpenProfile(usize),
    EditProfile,
    Back,
    EditorDone,
    ToggleAuto,
    SetMemory(u32),
    PickMod,
    RetryMods,
    RetryLibrary,
    PickIcon,
    ToggleMod(String),
    RemoveMod(String),
    Duplicate,
    Delete,
    ConfirmDelete,
    Recovery,
    Restore(uuid::Uuid),
    OpenFolder,
    StoreDetail(usize),
    StoreInstall,
    UpdatePack,
    StopForUpdate,
    ConfirmStore,
    ToggleSource(bool),
    Category(String),
    Version(usize),
    OpenData,
    MoreActions,
    ToggleMotion,
    ToggleSeason,
    Advanced,
    Danger,
    ShowRequired,
    UpdateChannel,
    RetryUpdateCheck,
    ConfirmStable,
    CancelStable,
    Uninstall,
    ConfirmUninstall,
    RestartUpdate,

    ConsoleOpen,
    ConsoleClose,
    ConsoleFollow,
    ConsoleCopy,
    ConsoleShare,
    ConsoleShareCrash,
    ConsoleCopyLink,
    ConsoleFolder,
    LibraryFilter(views::grid::Filter),
    SortLibrary,
    Favorite(String),
    ReplayWelcome,
    ExitWelcome,
    OpenImport,
    ImportToggle(usize),
    ImportAll(bool),
    ImportPickFolder,
    ImportPickArchive,
    ImportCancelCheck,
    ImportCheck,
    ImportRun,
    InstallationDetails(String),
    RetryInstallation(String),
    DismissImports,
    ToggleHistory,
    ImportBack,
    ImportClose,
    Provider(usize),
    Search,
    Login,
    CancelLogin,
    CopySignInLink,
    Join(multiplayer::Destination),
    JoinOptions(Option<multiplayer::Destination>),
    Hub,
    ConfirmHub(uuid::Uuid),
    CheckServer(multiplayer::Destination),
    Play,
    Prepare,
    Stop,
    ConfirmStop,
    Refresh,
    New,
    Create,
    ConfirmInstall,
    Close,
    Quit,
    ConfirmQuit,
}

#[derive(Clone, Copy, PartialEq)]
enum Modal {
    Hub(uuid::Uuid),
    New,
    Install,
    Quit,
    StopGame,
    CloseForUpdate,
    Delete,
    Store,
    Uninstall,
}

impl Modal {
    fn confirmation(self) -> Act {
        match self {
            Self::Hub(account) => Act::ConfirmHub(account),
            Self::New => Act::Create,
            Self::Install => Act::ConfirmInstall,
            Self::Quit => Act::ConfirmQuit,
            Self::StopGame => Act::ConfirmStop,
            Self::CloseForUpdate => Act::StopForUpdate,
            Self::Delete => Act::ConfirmDelete,
            Self::Store => Act::ConfirmStore,
            Self::Uninstall => Act::ConfirmUninstall,
        }
    }
    fn can_confirm(self, busy: bool, pack_ready: bool) -> bool {
        matches!(self, Self::Quit | Self::StopGame) || (!busy && (self != Self::New || pack_ready))
    }
    fn allows(self, action: &Act, busy: bool, pack_ready: bool) -> bool {
        matches!(action, Act::Close | Act::Quit)
            || (*action == self.confirmation() && self.can_confirm(busy, pack_ready))
    }
}

struct Desktop {
    onboarding: onboarding::Flow,
    replaying_welcome: bool,
    welcome_scan: u64,
    cancel_login: Option<tokio::sync::oneshot::Sender<()>>,
    updater: Option<launcher_update::Updater>,
    update_state: launcher_update::State,
    confirm_stable: bool,
    root_focus: FocusHandle,
    memory_focus: FocusHandle,
    page_scroll: ScrollHandle,
    grid: views::grid::Grid,
    started: std::time::Instant,
    startup_report: bool,
    first_frame_queued: bool,
    library_loaded: bool,
    recovery: Option<Vec<recovery::Entry>>,
    page: Page,
    profiles: Vec<ProfileSummary>,
    hits: Load<Vec<DiscoverModpackSearchResult>>,
    discovery_origins: std::collections::HashMap<String, (String, String)>,
    settings: LauncherSettings,
    account: Option<String>,
    switcher: account_switcher::State,
    selected: usize,
    provider: usize,
    busy: bool,
    import_batch: import_batch::Batch,
    show_playtime: bool,
    install_foreground: Option<String>,
    install_error_details: Option<String>,
    delete_target: Option<String>,
    pending_installs: std::collections::HashMap<String, ProfileSummary>,
    install_aliases: std::collections::HashMap<String, String>,
    toasts: toast::Toasts,
    toast_epoch: std::time::Instant,
    toast_seen: String,
    toast_wake: Option<Task<()>>,
    preparations: std::collections::HashMap<String, (String, Option<u8>, bool)>,
    error: bool,
    status: String,
    progress: Option<u8>,
    auth_url: Option<String>,
    modal: Option<Modal>,
    install_pending: Option<DiscoverModpackSearchResult>,
    preview: bool,
    title_drag_origin: Option<Point<Pixels>>,
    preferences: store::Preferences,
    packs: Vec<store::Pack>,
    catalog_status: &'static str,
    catalog_loading: bool,
    detail: Option<usize>,
    category: String,
    version: usize,
    editing: Option<String>,
    edit_fields: [Entity<TextInput>; 7],
    mods: Load<Vec<library::ModFile>>,
    mod_generation: u64,
    memory_policy: ram::Policy,
    machine: ram::Machine,
    app_mark: Arc<Image>,
    pack_details: std::collections::HashMap<String, library::PackDetails>,
    store_pending: Option<(store::Pack, bool)>,
    store_changes: String,

    hovered_play: Option<String>,
    stop_target: Option<(String, Vec<String>)>,
    running_ids: Vec<String>,
    game_wake: Option<Task<()>>,
    status_process: Option<uuid::Uuid>,
    server_check: Option<multiplayer::Check>,
    join_menu: Option<multiplayer::JoinMenu>,
    join_focus: FocusHandle,
    console: console::State,
    burst_play: Option<(String, std::time::Instant, u64)>,
    effect_nonce: u64,
    editor_saved: String,
    editor_saving: Option<String>,
    editor_save_task: Option<Task<()>>,
    editor_save_error: Option<String>,
    editor_wants_done: bool,
    show_required: bool,
    advanced: bool,
    danger: bool,
    import: Option<import_ui::State>,
    more_actions: bool,
    library_search: Entity<TextInput>,
    search: Entity<TextInput>,
    pack: create_pack::Form,
    service: Service,
    result_tx: std::sync::mpsc::SyncSender<Message>,
    runtime: Arc<tokio::runtime::Runtime>,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Desktop {
    fn new(
        runtime: Arc<tokio::runtime::Runtime>,
        started: std::time::Instant,
        startup: Startup,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        let (ui_tx, ui_rx) = async_channel::bounded(128);
        std::thread::spawn(move || {
            while let Ok(message) = rx.recv() {
                if ui_tx.send_blocking(message).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(message) = ui_rx.recv().await {
                if this.update(cx, |app, cx| app.receive(message, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let settings = model::default_settings();
        let Startup {
            args,
            preview,
            config,
            updater,
        } = startup;
        let requested = args
            .windows(2)
            .find(|w| w[0] == "--page")
            .map(|w| w[1].as_str())
            .unwrap_or("home");
        let page = Page::from_name(requested);
        let mut preferences = config
            .as_deref()
            .map(store::load_preferences)
            .unwrap_or_default();
        let mut packs = store::parse(store::BUNDLED.as_bytes()).unwrap_or_default();
        if preview {
            // Screenshot/animation fixtures cannot perform real installs or launches.
            if args.iter().any(|a| a == "--preview-no-season") {
                preferences.season = theme::Season::Off;
            }
            if args.iter().any(|a| a == "--preview-reduced-motion") {
                preferences.reduce_motion = true;
            }
            if let Some(effect) = args
                .windows(2)
                .find(|w| w[0] == "--preview-effect")
                .map(|w| w[1].clone())
            {
                for p in &mut packs {
                    p.effect = Some(match effect.as_str() {
                        "snow" => theme::Effect::Snow,
                        "boo" => theme::Effect::Boo,
                        _ => theme::Effect::None,
                    });
                }
            }
        }
        let mut update_state = updater.as_ref().map(|u| u.snapshot()).unwrap_or_default();
        if preview {
            update_state.text = "Ready when you are. Your game can keep running.".into();
            update_state.ready = true;
        } else if updater.is_none() {
            update_state.text = "Updates are unavailable. Check that the launcher can save files in its folder, then reopen it.".into();
        }
        if let Some(u) = &updater {
            u.start();
            let tick = tx.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if tick.send(Message::UpdateTick).is_err() {
                    break;
                }
            });
        }
        let mut console = console::State::new();
        if preview {
            if let Some(w) = args.iter().find(|a| a.starts_with("--preview-console")) {
                console.load_preview(w.strip_prefix("--preview-console=").unwrap_or(""));
            }
        }
        let onboarding = onboarding::Flow::initial(config.as_deref(), &preferences);
        let mut app = Self {
            onboarding,
            replaying_welcome: false,
            welcome_scan: 0,
            cancel_login: None,
            updater,
            update_state,
            confirm_stable: false,
            root_focus: cx.focus_handle(),
            memory_focus: cx.focus_handle().tab_stop(true),
            page_scroll: ScrollHandle::new(),
            grid: Default::default(),
            started,
            startup_report: args.iter().any(|a| a == "--startup-report"),
            first_frame_queued: false,
            library_loaded: preview,
            recovery: None,
            page,
            profiles: vec![],
            hits: Load::Ready(Vec::new()),
            discovery_origins: Default::default(),
            settings,
            account: None,
            switcher: Default::default(),
            selected: 0,
            provider: 0,
            busy: false,
            import_batch: Default::default(),
            show_playtime: false,
            install_foreground: None,
            install_error_details: None,
            delete_target: None,
            pending_installs: Default::default(),
            install_aliases: Default::default(),
            toasts: Default::default(),
            toast_epoch: std::time::Instant::now(),
            toast_seen: String::new(),
            toast_wake: None,
            preparations: Default::default(),
            error: false,
            status: "Ready when you are.".into(),
            progress: None,
            auth_url: None,
            modal: None,
            install_pending: None,
            preview,
            title_drag_origin: None,
            preferences,
            packs,
            catalog_status: if preview {
                "Bundled catalog · preview"
            } else {
                "Loading your store"
            },
            catalog_loading: false,
            detail: if requested == "pack-detail" {
                Some(0)
            } else {
                None
            },
            category: "All packs".into(),
            version: 0,
            editing: None,
            edit_fields: std::array::from_fn(|_| cx.new(|cx| TextInput::new("", "", cx))),
            mods: Load::Loading,
            mod_generation: 0,
            memory_policy: ram::Policy::default(),
            machine: if preview {
                ram::Machine {
                    total: 16384,
                    available: 14336,
                }
            } else {
                ram::Machine::detect()
            },
            app_mark: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                branding::SMALL_PNG.to_vec(),
            )),
            pack_details: Default::default(),
            store_pending: None,
            store_changes: String::new(),

            hovered_play: None,
            stop_target: None,
            running_ids: vec![],
            game_wake: None,
            status_process: None,
            server_check: None,
            join_menu: None,
            join_focus: cx.focus_handle(),
            console,
            burst_play: None,
            effect_nonce: 0,
            editor_saved: String::new(),
            editor_saving: None,
            editor_save_task: None,
            editor_save_error: None,
            editor_wants_done: false,
            show_required: false,
            advanced: false,
            danger: false,
            import: None,
            more_actions: false,
            library_search: cx.new(|cx| TextInput::new("", "Find a pack…", cx)),
            search: cx.new(|cx| TextInput::new("", "Search for a modpack", cx)),
            pack: create_pack::Form::new(cx),
            service: Service::new(tx.clone()),
            result_tx: tx,
            runtime,
            task: None,
        };
        cx.observe(&app.search, |_, _, cx| cx.notify()).detach();
        cx.observe(&app.library_search, |app, _, cx| {
            app.grid.reset_scroll();
            cx.notify();
        })
        .detach();
        for field in &app.edit_fields {
            cx.observe(field, |app, _, cx| app.queue_autosave(cx))
                .detach();
        }
        if preview {
            if std::env::var("TBL_PREVIEW_EFFECT").as_deref() == Ok("boo") {
                if let Some(pack) = app.packs.first_mut() {
                    pack.effect = Some(theme::Effect::Boo);
                }
            }
            app.profiles = model::sample_profiles();
            if requested == "library-grid" {
                app.page = Page::Library;
                let sample = app.profiles.clone();
                for (n, name) in [
                    "Skybound",
                    "StoneBlock 4",
                    "Meadow",
                    "Better MC",
                    "Create Together",
                    "26.1.2",
                    "Ocean World",
                    "All the Mods 10",
                    "Cobblemon",
                    "Nomad",
                    "Valley SMP",
                    "Redstone Lab",
                    "SkyFactory 4",
                    "Industrial Village",
                    "Vanilla Plus",
                    "Hearth",
                    "Simply Optimized",
                    "Cottage Life",
                    "Beyond Earth",
                    "Sodium",
                    "Enigmatica 9",
                    "DawnCraft",
                    "Skyblock",
                    "Builder’s World",
                    "Adventure Plus",
                    "Origins",
                    "Old Survival",
                ]
                .into_iter()
                .enumerate()
                {
                    let mut pack = sample[n % sample.len()].clone();
                    pack.id = format!("sample-{n}");
                    pack.name = name.into();
                    if name == "26.1.2" {
                        pack.game_version = name.into();
                        pack.loader = ModLoader::Vanilla;
                    }
                    pack.last_played = None;
                    app.profiles.push(pack);
                }
            }
            if requested == "hub" {
                app.grid.details = true;
                app.page = Page::Library;
                let p = &mut app.profiles[0];
                p.id = hub::ID.into();
                p.name = "VoiceVanish".into();
                p.game_version = "26.3".into();
                p.installed_pack_version = Some("0.2.0".into());
                p.loader = ModLoader::Fabric;
            }
            if requested == "multiplayer" {
                app.page = Page::Home;
                app.profiles[0].default_server =
                    launcher_core::multiplayer::parse("play.example.com").ok();
                if let Some(target) = multiplayer::Destination::saved(&app.profiles[0]) {
                    app.check_server(target);
                }
            }
            if !args.iter().any(|a| a == "--preview-signed-out") {
                app.account = Some("Preview".into());
            }
            if matches!(
                requested,
                "install-complete" | "install-progress" | "install-retry"
            ) {
                app.page = Page::Library;
                if let Some(p) = app.profiles.get(1) {
                    let id = p.id.clone();
                    let state = match requested {
                        "install-progress" => {
                            ("Downloading speech recognition model · 142.0 MB of 565.5 MB · 8.3 MB/s · ~51s left".into(), Some(93), true)
                        }
                        "install-retry" => ("The download was interrupted.".into(), None, false),
                        _ => ("Ready to play".into(), Some(100), false),
                    };
                    app.preparations.insert(id.clone(), state);
                    app.install_foreground = Some(id);
                }
            }
            if requested == "import-results" {
                app.page = Page::Settings;
                app.import_batch
                    .start(app.profiles.iter().take(3).map(|p| p.id.clone()));
                for (p, state) in app.profiles.iter().zip([
                    ("Ready to play".into(), Some(100), false),
                    ("The download was interrupted.".into(), None, false),
                    ("Copying files".into(), Some(40), true),
                ]) {
                    app.preparations.insert(p.id.clone(), state);
                }
                app.pack_details
                    .entry(app.profiles[0].id.clone())
                    .or_default()
                    .imported_seconds = Some(18360);
            }
            if requested == "library-dev7" {
                app.page = Page::Library;
                let mut template = app.profiles[0].clone();
                template.last_played = None;
                app.profiles.clear();
                for (id, name, loader) in [
                    ("winterpack", "WinterPack", shared::ModLoader::Forge),
                    (
                        "dylans-modpack",
                        "Dylans-Modpack",
                        shared::ModLoader::Fabric,
                    ),
                    ("ready-pack", "Ready Pack", shared::ModLoader::Fabric),
                    ("active-pack", "Active Pack", shared::ModLoader::Fabric),
                    ("error-pack", "Error Pack", shared::ModLoader::Fabric),
                    ("fresh-start", "Fresh start", shared::ModLoader::Vanilla),
                    ("no-prep", "No preparation", shared::ModLoader::Vanilla),
                    ("eclair", "\u{e9}clair world", shared::ModLoader::Fabric),
                ] {
                    let mut p = template.clone();
                    p.id = id.into();
                    p.name = name.into();
                    p.loader = loader;
                    app.profiles.push(p);
                }
                app.preparations.insert(
                    "ready-pack".into(),
                    ("Ready to play".into(), Some(100), false),
                );
                app.preparations.insert(
                    "active-pack".into(),
                    ("Downloading mods".into(), Some(42), true),
                );
                app.preparations
                    .insert("error-pack".into(), ("Failed".into(), Some(10), false));
            }
            let hits = model::sample_hits();
            if requested == "discover-modrinth" {
                app.page = Page::Discover;
                app.preferences.modrinth = true;
                app.provider = 1;
                // Exact-identity fixture. First two results are uninstalled; the third
                // is installed under a different local name to prove title independence.
                if let (Some(hit), Some(template)) = (hits.get(2), app.profiles.first()) {
                    let mut profile = template.clone();
                    profile.id = "preview-external-installed".into();
                    profile.name = "Renamed external pack".into();
                    app.discovery_origins.insert(
                        profile.id.clone(),
                        (hit.provider.clone(), hit.project_id.clone()),
                    );
                    app.profiles.push(profile);
                }
            }
            app.hits = Load::Ready(hits);
            app.status = "Preview only. Sample worlds are not installed.".into();
        }
        if preview && requested.starts_with("welcome") {
            app.preview_welcome(requested);
        }
        // Start the local read on the worker while GPUI creates the window.
        // Catalog fetch and update health still wait for the first frame.
        if !preview {
            app.dispatch(Command::Refresh, cx);
        }
        if preview && requested.starts_with("library-import") {
            app.page = Page::Settings;
            app.import = Some(import_ui::State::new());
            app.import_fixture(requested);
        }
        if requested == "library-edit" {
            app.grid.details = true;
            app.page = Page::Library;
        }
        if requested == "pack-detail" {
            app.page = Page::Discover;
        }
        if let Some(notice) = config.as_deref().and_then(launcher_update::take_notice) {
            app.status = notice;
        }
        if requested == "library-edit" {
            app.load_editor(cx);
        }
        // Visual acceptance fixture only. Never create sample notifications in
        // an installed user's session or perform network / filesystem work.
        if preview && args.iter().any(|arg| arg == "--preview-toast") {
            app.show_toast("Could not sign in. Try again.".into(), true, cx);
            app.show_toast("WinterPack. Ready to play".into(), false, cx);
            app.show_toast("A longer notification checks wrapping without covering the launcher controls. Hover pauses its remaining time, and Close dismisses it.".into(), false, cx);
        }
        app
    }
    fn schedule_game_poll(&mut self, cx: &mut Context<Self>) {
        self.game_wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |app, cx| app.poll_games(false, cx));
        }));
    }

    // A registry snapshot clones retained logs, including logs from previous runs.
    // Poll only while a game is active, with a final read for buffered output.
    fn poll_games(&mut self, launched: bool, cx: &mut Context<Self>) {
        let Ok(processes) = self.service.processes.list() else {
            // A transient error reading process status must not strand the Stop button.
            self.schedule_game_poll(cx);
            return;
        };
        let old_hint = self.console.crash_hint;
        let changed = self.console_sync(&processes);
        let ids = store_update::running_profiles(&processes);
        if launched || !ids.is_empty() || !self.running_ids.is_empty() {
            self.schedule_game_poll(cx);
        }
        let mut redraw = launched
            || ids != self.running_ids
            || old_hint != self.console.crash_hint
            || (changed && self.console.open);
        self.running_ids = ids;
        if let Some((status, error)) = self
            .status_process
            .and_then(|id| console::exit_status(&processes, id, &self.status))
        {
            self.status_process = None;
            self.status = status.into();
            self.error = error;
            redraw = true;
        }
        if redraw {
            cx.notify();
        }
    }

    fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Recovery(items) => {
                if self.recovery.is_some() {
                    self.recovery = Some(items);
                }
            }
            Message::ModsChanged(id) => {
                if self.editing.as_deref() == Some(id.as_str()) {
                    self.request_mods(cx);
                }
            }
            Message::Mods(id, generation, result) => {
                if self.editing.as_deref() == Some(id.as_str()) && generation == self.mod_generation
                {
                    self.mods = match result {
                        Ok(mods) => Load::Ready(mods),
                        Err(error) => Load::Failed(error),
                    };
                }
            }
            Message::LogShared(result) => self.console_shared(result, cx),
            Message::GameStarted(id, process_id) => {
                self.status_process = Some(process_id);
                // A pack can fail before the first poll, so select it immediately.
                let name = self
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| id.clone());
                self.console.pack = Some((id, name));
                self.poll_games(true, cx);
                return;
            }
            Message::UpdateTick => {
                let Some(u) = &self.updater else { return };
                let next = u.snapshot();
                if self.update_state == next {
                    return;
                }
                self.update_state = next;
            }
            Message::StoreUpdateAvailable(pack, changes) => {
                self.store_changes = changes;
                self.store_pending = Some((pack, true));
                self.modal = Some(Modal::Store);
            }
            Message::StoreUpdateBlocked(pack) => {
                self.store_pending = Some((pack, true));
                self.modal = Some(Modal::CloseForUpdate);
            }
            Message::CachedCatalog(packs) => {
                self.replace_catalog(packs);
                self.catalog_status = "Saved store. Checking for updates.";
            }
            Message::Catalog(result) => {
                self.catalog_loading = false;
                if let Some(packs) = result {
                    self.replace_catalog(packs);
                    self.catalog_status = "Up to date";
                } else {
                    // Keep the last visible catalog, including any cached copy.
                    self.catalog_status =
                        "Couldn’t refresh the store. Try again when you’re online.";
                }
            }
            Message::PackDetails(details) => self.pack_details = details,
            Message::Artwork(id, details) => {
                self.pack_details.insert(id, details);
            }
            Message::ProfileEdited(profile, policy) => {
                if let Some(p) = self.profiles.iter_mut().find(|p| p.id == profile.id) {
                    self.pack_details
                        .entry(profile.id.clone())
                        .or_default()
                        .memory = policy;
                    *p = profile;
                }
            }
            Message::Snapshot(profiles, settings, account) => {
                let selected_id = self.profiles.get(self.selected).map(|p| p.id.clone());
                self.library_loaded = true;
                self.profiles = profiles;
                for p in self.pending_installs.values() {
                    if !self.profiles.iter().any(|x| x.id == p.id) {
                        self.profiles.push(p.clone());
                    }
                }
                model::sort_recent(&mut self.profiles);
                if selected_id
                    .as_ref()
                    .is_some_and(|id| !self.profiles.iter().any(|p| &p.id == id))
                {
                    self.grid.details = false;
                }
                self.selected = selected_id
                    .and_then(|id| self.profiles.iter().position(|p| p.id == id))
                    .unwrap_or(self.selected.min(self.profiles.len().saturating_sub(1)));
                self.check_editor_target(cx);
                self.settings = settings;
                self.account = account;
            }
            Message::DiscoveryOrigins(origins) => self.discovery_origins = origins,
            Message::AccountHeads(heads) => self.switcher.apply_heads(heads),
            Message::Accounts(accounts) => self.switcher.accounts = accounts,
            Message::Search(hits) => {
                self.hits = Load::Ready(hits);
                self.selected = 0;
            }
            Message::PendingPreparations(ids) => {
                for id in ids {
                    self.preparations.entry(id).or_insert((
                        "Installation incomplete. Retry to finish.".into(),
                        None,
                        false,
                    ));
                }
            }
            Message::PreparationStarted(id) => {
                if self.install_error_details.as_ref() == Some(&id) {
                    self.install_error_details = None;
                }
                self.preparations
                    .insert(id.clone(), ("Preparing pack".into(), Some(0), true));
                if self.install_foreground.as_ref().is_none_or(|current| {
                    !self
                        .preparations
                        .get(current)
                        .is_some_and(|(_, _, active)| *active)
                }) {
                    self.install_foreground = Some(id);
                    self.page = Page::Library;
                }
            }
            Message::InstallRemoved(id) => {
                self.pending_installs.remove(&id);
                self.install_aliases
                    .retain(|key, value| *key != id && *value != id);
                self.preparations.remove(&id);
                self.import_batch.removed(&id);
                if self.install_foreground.as_ref() == Some(&id) {
                    self.install_foreground = None;
                }
            }
            Message::InstallQueued(profile) => {
                let id = profile.id.clone();
                self.pending_installs.insert(id.clone(), profile.clone());
                if !self.profiles.iter().any(|p| p.id == id) {
                    self.profiles.push(profile);
                }
                self.preparations.insert(
                    id.clone(),
                    ("Reading pack information".into(), Some(0), true),
                );
                if self.install_foreground.as_ref().is_none_or(|current| {
                    !self
                        .preparations
                        .get(current)
                        .is_some_and(|(_, _, active)| *active)
                }) {
                    self.install_foreground = Some(id);
                }
                self.page = Page::Library;
                if self.onboarding.importing() {
                    self.finish_welcome();
                }
                self.import = None;
                self.modal = None;
            }
            Message::InstallRegistered(old, profile) => {
                let id = profile.id.clone();
                self.pending_installs.remove(&old);
                self.import_batch.registered(&old, &id);
                if old != id {
                    self.install_aliases.insert(old.clone(), id.clone());
                    if let Some(state) = self.preparations.remove(&old) {
                        self.preparations.insert(id.clone(), state);
                    }
                    if self.install_foreground.as_deref() == Some(&old) {
                        self.install_foreground = Some(id.clone());
                    }
                }
                self.selected =
                    model::register_profile(&mut self.profiles, self.selected, &old, profile);
                self.check_editor_target(cx);
            }
            Message::UpdateRestored(id, reason) => {
                self.pending_installs.remove(&id);
                self.preparations.remove(&id);
                if self.install_foreground.as_ref() == Some(&id) {
                    self.install_foreground = None;
                }
                self.show_toast(
                    format!(
                        "Update stopped. You can still play the previous version. {}",
                        model::clean(&reason)
                    ),
                    true,
                    cx,
                );
            }
            Message::Preparation(id, text, percent, active) => {
                let id = self.install_aliases.get(&id).cloned().unwrap_or(id);
                let new = !self.preparations.contains_key(&id);
                if active && new && self.install_foreground.is_none() {
                    self.install_foreground = Some(id.clone());
                    self.page = Page::Library;
                }
                if !active {
                    let name = self
                        .profiles
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| p.name.as_str())
                        .unwrap_or("Pack");
                    let error = text != "Ready to play";
                    let message = if error {
                        format!("{name}. {}", install_view::failure_summary(&text))
                    } else {
                        format!("{name}. Ready to play")
                    };
                    self.show_toast(message, error, cx);
                }
                let previous = self
                    .preparations
                    .get(&id)
                    .and_then(|(_, percent, _)| *percent);
                let percent = percent.or(previous);
                self.preparations
                    .insert(id, (model::clean(&text), percent, active));
            }
            Message::Progress(text, percent) => {
                self.status = model::clean(&text);
                self.progress = percent;
            }
            Message::ServerChecked(target, text) => self.server_checked(target, text),
            Message::WelcomeSources(scan, found) => {
                if scan != self.welcome_scan {
                    return;
                }
                if let onboarding::Flow::Welcome(sources) = &mut self.onboarding {
                    *sources = Some(found);
                }
            }
            Message::ImportFound(found) => {
                if let Some(s) = self.import.as_mut() {
                    s.set_found(found);
                }
            }
            Message::ImportPlans(plans, summary) => {
                if let Some(s) = self.import.as_mut() {
                    s.finish_check(plans, summary);
                }
            }
            Message::AuthReceived => {
                self.auth_url = None;
                self.status = "Finishing sign-in…".into();
            }
            Message::AuthUrl(url) => self.auth_url = Some(url),
            Message::Done(result) => {
                // Commands are single-flight. A successful search sends its results before Done.
                if matches!(self.hits, Load::Loading) {
                    if let Err(error) = &result {
                        self.hits = Load::Failed(model::clean(error));
                    }
                }
                if let Some(s) = self.import.as_mut() {
                    match s.stage {
                        import_ui::Stage::Running => {
                            if let Err(error) = &result {
                                s.stage = import_ui::Stage::Choose;
                                s.notice = Some(model::clean(error));
                            } else {
                                s.stage = import_ui::Stage::Done;
                                s.result = Some(result.clone());
                            }
                        }
                        import_ui::Stage::Checking if result.is_err() => {
                            s.stage = import_ui::Stage::Choose;
                            s.result = Some(result.clone());
                        }
                        _ => s.scanning = false,
                    }
                }
                self.busy = false;
                self.progress = None;
                self.auth_url = None;
                self.error = result.is_err();
                self.status = model::clean(&result.unwrap_or_else(|e| e));
                // The game may have exited while the launch worker refreshed the library.
                // Its last scheduled poll could already have run before this message.
                if self.status_process.is_some() && !self.error {
                    self.poll_games(false, cx);
                }
                if let Some(fingerprint) = self.editor_saving.take() {
                    if self.error {
                        self.editor_save_error = Some(self.status.clone());
                        self.editor_wants_done = false;
                    } else {
                        self.editor_saved = fingerprint;
                        if self.editor_dirty(cx) {
                            self.queue_autosave(cx);
                        } else if self.editor_wants_done {
                            self.editing = None;
                            self.editor_wants_done = false;
                        }
                    }
                } else if self.editor_dirty(cx) && self.editor_save_error.is_none() {
                    self.queue_autosave(cx);
                }
                self.cancel_login = None;
                self.after_first_read();
            }
        }
        cx.notify();
    }
    fn replace_catalog(&mut self, packs: Vec<store::Pack>) {
        let selection = store::restored_selection(&self.packs, self.detail, self.version, &packs);
        self.detail = selection.map(|s| s.0);
        self.version = selection.map_or(0, |s| s.1);
        if !packs
            .iter()
            .any(|p| p.entry.category.as_ref() == Some(&self.category))
        {
            self.category = "All packs".into();
        }
        self.packs = packs;
    }

    // A slow store should never hold the service busy or overwrite the result
    // of a foreground operation like sign-in, Play or a settings save.
    fn refresh_catalog(&mut self, initial: bool) {
        if self.preview || self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.catalog_status = "Checking for updates…";
        let tx = self.result_tx.clone();
        self.runtime.spawn(async move {
            if initial {
                if let Some(packs) = store::cached() {
                    let _ = tx.send(Message::CachedCatalog(packs));
                }
            }
            let _ = tx.send(Message::Catalog(store::fetch().await.ok()));
        });
    }

    fn dispatch(&mut self, command: Command, cx: &mut Context<Self>) {
        if self.preview {
            self.status = match &command {
                Command::Play(_, Some(_)) => "Preview only. No server contacted.".into(),
                Command::Play(p, None) => format!("Preview: Play {}", p.name),
                _ => "Preview only. Open without --preview to use your real library.".into(),
            };
        } else if self.busy {
            self.status = "Please wait for the current task to finish.".into();
        } else {
            self.busy = true;
            self.status_process = None;
            self.error = false;
            self.progress = None;
            if matches!(command, Command::Search(..)) {
                self.hits = Load::Loading;
            }
            self.status = "Working…".into();
            let service = self.service.clone();
            let result_tx = self.result_tx.clone();
            self.task = Some(self.runtime.spawn(async move {
                use futures_util::FutureExt;
                let result = std::panic::AssertUnwindSafe(service.run(command))
                    .catch_unwind()
                    .await;
                if result.is_err() {
                    let _ = result_tx.send(Message::Done(Err(
                        "Operation ended unexpectedly. Refresh and try again.".into(),
                    )));
                }
            }));
        }
        cx.notify();
    }
    fn is_running(&self, id: &str) -> bool {
        self.running_ids.iter().any(|running| running == id)
    }
    fn working(&self) -> bool {
        self.busy || self.preparations.values().any(|(_, _, active)| *active)
    }
    fn active(&self) -> bool {
        self.working() || !self.running_ids.is_empty()
    }
    // Recheck the registry at the moment of a destructive action. Render paths
    // only use the most recent tick, which can lag a new game by half a second.
    fn active_now(&self) -> bool {
        self.working()
            || self.service.processes.list().map_or(true, |rows| {
                rows.iter().any(|p| p.state != ManagedProcessState::Exited)
            })
    }
    fn allow_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editor_dirty(cx) {
            self.flush_editor(cx);
            cx.notify();
            false
        } else if self.active_now() {
            self.modal = Some(Modal::Quit);
            window.focus(&self.root_focus);
            cx.notify();
            false
        } else {
            true
        }
    }

    fn change_preferences(&mut self, edit: impl FnOnce(&mut store::Preferences)) -> bool {
        if self.preview {
            edit(&mut self.preferences);
            return true;
        }
        if self
            .preferences
            .change(edit, store::save_preferences)
            .is_err()
        {
            self.error = true;
            self.status =
                "Couldn’t save that setting. Your previous choice is still in use.".into();
            return false;
        }
        true
    }

    fn act(&mut self, action: Act, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .modal
            .is_some_and(|modal| !modal.allows(&action, self.busy, self.pack.ready()))
        {
            return;
        }

        if self.editor_dirty(cx) && matches!(action, Act::Page(_) | Act::OpenProfile(_) | Act::Back)
        {
            self.flush_editor(cx);
            if self.editor_dirty(cx) {
                self.error = self.editor_save_error.is_some();
                self.status = self.editor_save_error.clone().unwrap_or_else(|| {
                    "Saving changes. Please stay here until they’re ready.".into()
                });
                cx.notify();
                return;
            }
        }
        self.error = false;
        self.dismiss_join_menu(window);
        if !matches!(action, Act::MoreActions) {
            self.more_actions = false;
        }
        if matches!(
            action,
            Act::Page(_) | Act::Back | Act::StoreDetail(_) | Act::OpenProfile(_) | Act::EditProfile
        ) {
            self.page_scroll.set_offset(point(px(0.), px(0.)));
            self.recovery = None;
        }
        if self.onboarding.welcoming() && matches!(action, Act::Page(Page::Discover) | Act::New) {
            self.finish_welcome();
        }
        match action {
            Act::ToggleMotion => {
                self.change_preferences(|p| p.reduce_motion = !p.reduce_motion);
            }
            Act::ToggleSeason => {
                self.change_preferences(|p| p.season = p.season.next());
            }
            Act::ToggleSource(modrinth) => {
                if self.change_preferences(|p| {
                    let enabled = if modrinth {
                        &mut p.modrinth
                    } else {
                        &mut p.curseforge
                    };
                    *enabled = !*enabled;
                }) {
                    self.provider = 0;
                }
            }
            Act::Advanced => self.advanced = !self.advanced,
            Act::ShowRequired => self.show_required = !self.show_required,
            Act::Danger => self.danger = !self.danger,
            Act::Uninstall => {
                if self.active_now() || self.update_state.working {
                    return;
                }
                window.focus(&self.root_focus);
                self.modal = Some(Modal::Uninstall);
            }
            Act::ConfirmUninstall => {
                if self.update_state.working {
                    self.error = true;
                    self.status = "Wait for the update to finish.".into();
                } else if self.active_now() {
                    self.error = true;
                    self.status =
                        "Wait for the game or current task to finish before uninstalling.".into();
                } else if let Some(reason) = external_blocker() {
                    self.error = true;
                    self.status = reason.into();
                } else if self.preview {
                    self.modal = None;
                    self.status = "Preview only. Nothing removed.".into();
                } else {
                    let result = launcher_core::prepare_launcher_directories().and_then(|d| {
                        launcher_update::uninstall(
                            std::path::Path::new(&d.config_dir),
                            std::path::Path::new(&d.data_dir),
                        )
                    });
                    match result {
                        Ok(()) => cx.quit(),
                        Err(e) => {
                            self.error = true;
                            self.status = e.to_string();
                        }
                    }
                }
            }
            Act::RetryUpdateCheck => {
                if let Some(updater) = &self.updater {
                    updater.retry();
                    self.update_state = updater.snapshot();
                }
            }
            Act::CancelStable => self.confirm_stable = false,
            Act::UpdateChannel | Act::ConfirmStable => {
                if matches!(action, Act::UpdateChannel)
                    && self.update_state.channel == launcher_update::Channel::Dev
                {
                    self.confirm_stable = true;
                    cx.notify();
                    return;
                }
                self.confirm_stable = false;
                let next = if matches!(action, Act::ConfirmStable) {
                    launcher_update::Channel::Stable
                } else if self.update_state.channel == launcher_update::Channel::Stable {
                    launcher_update::Channel::Dev
                } else {
                    launcher_update::Channel::Stable
                };
                if let Some(u) = &self.updater {
                    if let Err(e) = u.switch(next) {
                        self.status = e.to_string();
                        self.error = true;
                    }
                    self.update_state = u.snapshot();
                } else if self.preview {
                    self.update_state.channel = next;
                }
            }
            Act::RestartUpdate => {
                if let Some(u) = &self.updater {
                    if let Some(reason) = external_blocker() {
                        self.status = reason.into();
                        self.error = true;
                    } else if let Err(e) = u.apply(self.active_now()) {
                        self.status = e.to_string();
                        self.error = true;
                    }
                }
            }
            Act::MoreActions => self.more_actions = !self.more_actions,
            Act::Page(page) => {
                self.page = page;
                self.grid.details = false;
                self.selected = 0;
                self.editing = None;
                self.detail = None;
            }
            Act::LibraryFilter(filter) => {
                self.grid.filter = filter;
                self.grid.reset_scroll();
            }
            Act::SortLibrary => {
                self.grid.alphabetical = !self.grid.alphabetical;
                self.grid.reset_scroll();
            }
            Act::Favorite(id) => {
                self.change_preferences(|prefs| {
                    if !prefs.favorites.remove(&id) {
                        prefs.favorites.insert(id);
                    }
                });
            }
            Act::Provider(i) => {
                self.provider = i;
                self.hits = Load::Ready(Vec::new());
                self.selected = 0;
                self.detail = None;
                if i > 0 {
                    self.act(Act::Search, window, cx);
                }
            }
            Act::Search => {
                if self.provider == 0 {
                    self.detail = None;
                    self.status = format!(
                        "{} packs in your store",
                        store::filter(&self.packs, &self.search.read(cx).content, &self.category)
                            .len()
                    );
                } else if let Some(provider) =
                    store::providers(&self.preferences).get(self.provider)
                {
                    self.dispatch(
                        Command::Search(
                            provider.key().into(),
                            self.search.read(cx).content.to_string(),
                        ),
                        cx,
                    );
                }
            }
            Act::CopySignInLink => {
                if let Some(url) = &self.auth_url {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                    self.status = "Link copied. Open it in a browser on this computer.".into();
                    self.error = false;
                }
            }
            Act::Login => {
                if self.auth_url.is_some() {
                    self.open_browser();
                } else if self.preview && self.onboarding.welcoming() {
                    if self.replaying_welcome {
                        self.account = Some("Alex".into());
                    } else {
                        self.preview_welcome("welcome-found");
                    }
                } else if !self.busy && !self.preview {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    self.cancel_login = Some(tx);
                    self.dispatch(Command::Login(rx), cx);
                }
            }
            Act::CancelLogin => {
                if let Some(tx) = self.cancel_login.take() {
                    let _ = tx.send(());
                }
            }
            Act::Refresh => self.refresh_catalog(false),
            Act::Hub => {
                if let Some(account) = self.hub_account() {
                    self.modal = Some(Modal::Hub(account));
                }
            }
            Act::ConfirmHub(account) => {
                self.modal = None;
                if self.hub_account() == Some(account) {
                    self.dispatch(
                        Command::JoinHub(self.profiles[self.selected].clone(), account),
                        cx,
                    );
                } else {
                    self.show_toast("The account or pack changed. Try again.".into(), true, cx);
                }
            }
            Act::JoinOptions(target) => {
                if let Some(target) = target {
                    self.join_menu = Some(multiplayer::JoinMenu {
                        target,
                        trigger: window.focused(cx),
                    });
                    window.focus(&self.join_focus);
                }
            }
            Act::Join(target) => self.quick_join(target, cx),
            Act::CheckServer(target) => self.check_server(target),
            Act::Play | Act::Prepare => {
                if let Some(p) = self.profiles.get(self.selected).cloned() {
                    self.dispatch(
                        if matches!(action, Act::Play) {
                            Command::Play(p, None)
                        } else {
                            Command::Prepare(p)
                        },
                        cx,
                    );
                }
            }
            Act::Stop | Act::StopForUpdate => {
                let id = if matches!(action, Act::StopForUpdate) {
                    self.store_pending
                        .as_ref()
                        .map(|(pack, _)| pack.entry.id.clone())
                } else {
                    self.profiles.get(self.selected).map(|p| p.id.clone())
                };
                if let Some(id) = id {
                    let ids = store_update::stop_targets(
                        &self.service.processes.list().unwrap_or_default(),
                        &id,
                    );
                    if !ids.is_empty() {
                        self.stop_target = Some((id, ids));
                        self.modal = Some(Modal::StopGame);
                        window.focus(&self.root_focus);
                    } else {
                        self.modal = None;
                        self.status =
                            "Minecraft is closed. Check for updates again to continue.".into();
                    }
                }
            }
            Act::ConfirmStop => {
                self.modal = None;
                let target = self.stop_target.take();
                if self.preview {
                    return;
                }
                if let Some((profile_id, ids)) = target {
                    for process in self.service.processes.list().unwrap_or_default() {
                        if ids.contains(&process.id.to_string())
                            && store_update::owns_running_process(&process, &profile_id)
                        {
                            self.status = match self.service.processes.stop(process.id) {
                                Ok(_) => {
                                    self.status_process = Some(process.id);
                                    "Stopping Minecraft…".into()
                                }
                                Err(_) => "Could not stop the game.".into(),
                            };
                        }
                    }
                }
            }
            Act::ReplayWelcome => {
                if !self.active_now() && self.library_loaded && self.import.is_none() {
                    self.replaying_welcome = true;
                    self.start_welcome();
                }
            }
            Act::ExitWelcome => {
                if self.replaying_welcome && !self.busy {
                    self.finish_welcome();
                    self.page = Page::Settings;
                }
            }
            Act::OpenImport => {
                if !self.busy {
                    self.page = Page::Settings;
                    self.page_scroll.set_offset(point(px(0.), px(0.)));
                    let state = self.import.insert(import_ui::State::new());
                    if let onboarding::Flow::Welcome(Some(found)) = &mut self.onboarding {
                        state.set_found(std::mem::take(found));
                        self.onboarding = onboarding::Flow::Importing;
                    } else if self.preview {
                        self.import_fixture("library-import");
                    } else {
                        self.dispatch(Command::ImportScan, cx);
                    }
                }
            }
            Act::ImportToggle(i) => {
                if let Some(s) = self
                    .import
                    .as_mut()
                    .filter(|s| s.stage == import_ui::Stage::Choose)
                {
                    s.toggle(i);
                }
            }
            Act::ImportAll(on) => {
                if let Some(s) = self
                    .import
                    .as_mut()
                    .filter(|s| s.stage == import_ui::Stage::Choose)
                {
                    s.set_all(on);
                }
            }
            Act::ImportPickFolder => self.pick_import(false, cx),
            Act::ImportPickArchive => self.pick_import(true, cx),
            Act::ImportCancelCheck => {
                if let Some(s) = self
                    .import
                    .as_ref()
                    .filter(|s| s.stage == import_ui::Stage::Checking)
                {
                    s.cancel_check();
                }
            }
            Act::ImportCheck => {
                if let Some(s) = self.import.as_mut().filter(|_| !self.busy) {
                    let list: Vec<_> = s.selected().into_iter().map(|r| r.src.clone()).collect();
                    if !list.is_empty() && s.stage == import_ui::Stage::Choose {
                        let cancel = s.start_check();
                        if self.preview {
                            self.import_fixture("interactive-review");
                        } else {
                            self.dispatch(Command::ImportCheck(list, cancel), cx);
                        }
                    }
                }
            }
            Act::ToggleHistory => self.show_playtime = !self.show_playtime,
            Act::DismissImports => self.import_batch = Default::default(),
            Act::RetryInstallation(id) => {
                if !self.busy && !self.is_running(&id) {
                    if let Some(p) = self.profiles.iter().find(|p| p.id == id).cloned() {
                        self.begin_install(&p, cx);
                    }
                }
            }
            Act::InstallationDetails(id) => {
                if let Some(i) = self.profiles.iter().position(|p| p.id == id) {
                    self.selected = i;
                    self.install_error_details = Some(id.clone());
                    self.install_foreground = Some(id);
                }
            }
            Act::ImportRun => {
                if let Some(s) = self
                    .import
                    .as_mut()
                    .filter(|s| !self.busy && s.can_import())
                {
                    s.stage = import_ui::Stage::Running;
                    if self.preview {
                        self.status = "Preview only. No files changed.".into();
                        if self.onboarding.importing() {
                            self.profiles
                                .extend(s.take_plans().into_iter().map(|p| p.profile));
                            self.import = None;
                            self.page = Page::Library;
                            self.finish_welcome();
                        } else {
                            s.stage = import_ui::Stage::Preview;
                        }
                    } else {
                        let plans = s.take_plans();
                        self.import_batch
                            .start(plans.iter().map(|p| p.profile.id.clone()));
                        self.dispatch(Command::ImportRun(plans), cx);
                    }
                }
            }
            Act::ImportBack => {
                if let Some(s) = self
                    .import
                    .as_mut()
                    .filter(|s| s.stage == import_ui::Stage::Preview)
                {
                    s.stage = import_ui::Stage::Choose;
                }
            }
            Act::ImportClose => {
                if !self.busy || self.preview {
                    if self.onboarding.importing() {
                        let found = self
                            .import
                            .take()
                            .map(|state| state.rows.into_iter().map(|row| row.src).collect());
                        self.onboarding = onboarding::Flow::Welcome(found);
                        self.page = Page::Home;
                    }
                    self.import = None;
                }
            }
            Act::New => {
                if !self.busy {
                    self.modal = Some(Modal::New);
                    self.pack_open(window, cx);
                }
            }
            Act::Create => self.pack_submit(cx),
            Act::ConfirmInstall => {
                self.modal = None;
                if let Some(hit) = self.install_pending.take() {
                    self.dispatch(Command::Install(hit), cx);
                }
            }
            Act::OpenProfile(i) => {
                self.grid.details = true;
                self.selected = i;
                self.page = Page::Library;
                self.editing = None;
            }
            Act::EditProfile => {
                self.load_editor(cx);
            }
            Act::Back => {
                if self.page == Page::Library && self.editing.is_none() {
                    self.grid.details = false;
                }
                self.editing = None;
                self.detail = None;
            }
            Act::EditorDone => self.editor_done(cx),
            Act::ToggleAuto => {
                self.machine = if self.preview {
                    self.machine
                } else {
                    ram::Machine::detect()
                };
                self.memory_policy.manual_mb = if self.memory_policy.manual_mb.is_some() {
                    None
                } else {
                    Some(self.memory_choice().heap)
                };
                let value = self.memory_choice().heap.to_string();
                self.edit_fields[3].update(cx, |f, cx| {
                    f.set(value);
                    cx.notify();
                });
            }
            Act::SetMemory(mb) => {
                self.memory_policy.manual_mb = Some(mb);
                self.edit_fields[3].update(cx, |f, cx| {
                    f.set(mb.to_string());
                    cx.notify();
                });
            }
            Act::RetryMods => self.request_mods(cx),
            Act::RetryLibrary => {
                if !self.library_loaded && !self.busy {
                    self.dispatch(Command::Refresh, cx);
                }
            }
            Act::PickMod | Act::PickIcon => {
                self.pick_file(matches!(action, Act::PickIcon), cx);
            }
            Act::ToggleMod(name) => {
                if let Some(p) = self.profiles.get(self.selected) {
                    self.dispatch(Command::ModToggle(p.id.clone(), name), cx);
                }
            }
            Act::RemoveMod(name) => {
                if let Some(p) = self.profiles.get(self.selected) {
                    self.dispatch(Command::ModRemove(p.id.clone(), name), cx);
                }
            }
            Act::Duplicate => {
                if let Some(p) = self.profiles.get(self.selected) {
                    self.dispatch(Command::Duplicate(p.clone()), cx);
                }
            }
            Act::Recovery => {
                if !self.busy {
                    self.page_scroll.set_offset(point(px(0.), px(0.)));
                    self.recovery = Some(vec![]);
                    self.dispatch(Command::Recovery, cx);
                }
            }
            Act::Restore(key) => {
                if let Some(item) = self.recovery.iter().flatten().find(|item| item.key == key) {
                    self.dispatch(Command::Restore(item.clone()), cx);
                }
            }
            Act::Delete => {
                if self.editor_dirty(cx) {
                    self.flush_editor(cx);
                    return;
                }
                if !self.busy {
                    self.delete_target = self.profiles.get(self.selected).map(|p| p.id.clone());
                    self.modal = Some(Modal::Delete);
                }
            }
            Act::ConfirmDelete => {
                self.editing = None;
                self.editor_save_task = None;
                self.modal = None;
                if let Some(id) = self.delete_target.take() {
                    if let Some(p) = self.profiles.iter().find(|p| p.id == id) {
                        self.dispatch(Command::Delete(p.clone()), cx);
                    }
                }
            }
            Act::OpenFolder => {
                if !self.preview {
                    if let Some(p) = self.profiles.get(self.selected) {
                        match library::profile_root(&p.id) {
                            Ok(path) => cx.reveal_path(&path),
                            Err(e) => {
                                self.error = true;
                                self.status = e.to_string();
                            }
                        }
                    }
                }
            }
            Act::StoreDetail(i) => {
                self.detail = Some(i);
                self.version = 0;
            }
            Act::Version(i) => {
                self.version = i;
            }
            Act::StoreInstall => {
                if let Some(pack) = self.detail.and_then(|i| self.packs.get(i)).cloned() {
                    let mut pack = pack;
                    if self.version > 0 {
                        if let Some(v) = pack.versions.get(self.version - 1) {
                            pack.entry.pack_url = v.pack_url.clone();
                        }
                    }
                    self.store_pending = Some((pack, false));
                    self.modal = Some(Modal::Store);
                }
            }
            Act::UpdatePack => {
                if let Some(p) = self.profiles.get(self.selected) {
                    if let Some(pack) = self.packs.iter().find(|s| s.entry.id == p.id).cloned() {
                        self.dispatch(Command::StoreCheckUpdates(pack), cx);
                    } else {
                        self.status="This is a personal pack. Check files or edit its Minecraft version instead.".into();
                    }
                }
            }
            Act::ConfirmStore => {
                self.modal = None;
                if let Some((pack, update)) = self.store_pending.take() {
                    if update && self.is_running(&pack.entry.id) {
                        let name = self
                            .profiles
                            .iter()
                            .find(|p| p.id == pack.entry.id)
                            .map(|p| p.name.clone())
                            .unwrap_or_else(|| pack.name());
                        self.status = store_update::close_to_update(&name);
                        self.store_pending = Some((pack, update));
                        self.modal = Some(Modal::CloseForUpdate);
                    } else {
                        self.dispatch(Command::StoreInstall(pack, update), cx);
                    }
                }
            }
            Act::Category(category) => {
                self.category = category;
                self.detail = None;
            }
            Act::ConsoleOpen => {
                let pack = self
                    .running_ids
                    .first()
                    .cloned()
                    .or_else(|| self.console.pack.as_ref().map(|(id, _)| id.clone()));
                if self.console.open {
                    let reduce = self.preferences.reduce_motion;
                    self.console.toggle(false, reduce);
                } else {
                    self.console_open(pack);
                }
            }
            Act::ConsoleClose => {
                let reduce = self.preferences.reduce_motion;
                self.console.toggle(false, reduce);
            }
            Act::ConsoleFollow => {
                self.console.follow = true;
            }
            Act::ConsoleCopy => {
                let text = tbl_log_redact::redact(&self.console.text());
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.console.copied = Some(std::time::Instant::now());
                self.status = "Log copied. Private details were hidden.".into();
            }
            Act::ConsoleShare => self.console_share(false, cx),
            Act::ConsoleShareCrash => self.console_share(true, cx),
            Act::ConsoleCopyLink => {
                if let console::Share::Done(url) = &self.console.share {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                    self.console.copied = Some(std::time::Instant::now());
                }
            }
            Act::ConsoleFolder => self.console_folder(cx),
            Act::OpenData => {
                if !self.preview {
                    if let Ok(d) = launcher_core::prepare_launcher_directories() {
                        cx.reveal_path(std::path::Path::new(&d.data_dir));
                    }
                }
            }
            Act::Close => {
                self.modal = None;
                self.stop_target = None;
                self.delete_target = None;
                self.install_pending = None;
            }
            Act::Quit => {
                if self.allow_window_close(window, cx) {
                    cx.quit();
                }
            }
            Act::ConfirmQuit => {
                if let Some(job) = self.task.take() {
                    job.abort();
                }
                self.service.stop_all();
                cx.quit();
            }
        }
        cx.notify();
    }
    fn open_browser(&mut self) {
        if let Some(url) = &self.auth_url {
            if service::open_url(url).is_err() {
                self.error = true;
                self.status =
                    "Could not open a browser. Copy the sign-in link below into your browser."
                        .into();
            }
        }
    }
    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: Act,
        primary: bool,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let key_action = action.clone();
        div()
            .id(id)
            .tab_index(0)
            .tab_stop(enabled)
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                if enabled && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    app.act(key_action.clone(), window, cx);
                    cx.stop_propagation();
                }
            }))
            .focus(|d| d.border_color(rgb(LIME)))
            .flex_shrink_0()
            .h(px(44.))
            .px_5()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .border_1()
            .border_color(rgb(if primary { LIME } else { theme::DIVIDER }))
            .bg(rgb(if primary { LIME } else { theme::RAISED }))
            .text_color(rgb(if primary { BG } else { TEXT }))
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(!enabled, |d| {
                d.text_color(rgb(MUTED))
                    .bg(rgb(PANEL))
                    .border_color(rgb(theme::DIVIDER))
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(rgb(if primary { 0xf5f5f4 } else { SELECT })))
            })
            .on_click(cx.listener(move |app, event, window, cx| {
                // The explicit key-down handler already handles Enter and Space.
                if enabled && !matches!(event, ClickEvent::Keyboard(_)) {
                    app.act(action.clone(), window, cx);
                }
            }))
            .child(label.into())
    }
    fn preview_mods() -> Vec<library::ModFile> {
        [
            "Embeddium-0.3.31.jar",
            "FerriteCore-6.0.1.jar",
            "Jade-11.12.0.jar",
            "JourneyMap-5.10.3.jar",
            "SnowRealMagic-10.6.1.jar",
            "Example-optional.jar.disabled",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, n)| library::ModFile {
            issue: None,
            name: n.into(),
            enabled: n.ends_with(".jar"),
            title: [
                "Embeddium",
                "FerriteCore",
                "Jade",
                "JourneyMap",
                "Snow! Real Magic!",
                "Example optional mod",
            ][i]
                .into(),
            optional: i >= 2,
            icon: None,
        })
        .collect()
    }
    fn memory_choice(&self) -> ram::Choice {
        ram::pick(self.machine, self.memory_policy)
    }
    fn request_mods(&mut self, cx: &mut Context<Self>) {
        self.mod_generation = self.mod_generation.wrapping_add(1);
        if self.preview {
            self.mods = Load::Ready(Self::preview_mods());
            return;
        }
        let Some(profile) = self.profiles.get(self.selected).cloned() else {
            return;
        };
        // Never expose a previous pack's mod actions while this scan runs.
        self.mods = Load::Loading;
        let generation = self.mod_generation;
        let tx = self.result_tx.clone();
        self.runtime.spawn_blocking(move || {
            let result = library::mods(&profile).map_err(|_| {
                "Couldn’t read this pack’s mods. Check that the pack folder is available."
                    .to_owned()
            });
            let _ = tx.send(Message::Mods(profile.id, generation, result));
        });
        cx.notify();
    }
    fn load_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.profiles.get(self.selected) {
            self.editing = Some(p.id.clone());
            self.memory_policy = if self.preview {
                ram::Policy {
                    min_mb: Some(4096),
                    recommended_mb: Some(6144),
                    manual_mb: None,
                }
            } else {
                self.pack_details
                    .get(&p.id)
                    .map(|d| d.memory)
                    .unwrap_or_else(|| ram::load(&p.id))
            };
            if let Some(pack) = self.packs.iter().find(|s| s.entry.id == p.id) {
                self.memory_policy.min_mb = pack.entry.min_ram.or(self.memory_policy.min_mb);
                self.memory_policy.recommended_mb = pack
                    .entry
                    .recommended_ram
                    .or(self.memory_policy.recommended_mb);
            }
            let values = [
                p.name.clone(),
                p.game_version.clone(),
                model::loader(&p.loader).into(),
                self.memory_choice().heap.to_string(),
                p.java_runtime_override_path.clone().unwrap_or_default(),
                p.jvm_args.join(" "),
                p.default_server
                    .as_ref()
                    .map(launcher_core::multiplayer::address)
                    .unwrap_or_default(),
            ];
            for (f, v) in self.edit_fields.iter().zip(values) {
                f.update(cx, |f, cx| {
                    f.set(v);
                    cx.notify();
                });
            }
            self.request_mods(cx);
        }
        self.show_required = false;
        self.editor_saved = self.editor_fingerprint(cx);
        self.editor_save_error = None;
        self.editor_wants_done = false;
        self.advanced = false;
        self.danger = false;
    }
    fn pick_import(&mut self, archive: bool, cx: &mut Context<Self>) {
        if self.preview
            || self.busy
            || self
                .import
                .as_ref()
                .is_none_or(|s| s.stage != import_ui::Stage::Choose)
        {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: archive,
            directories: !archive,
            multiple: false,
            prompt: Some(
                if archive {
                    "Choose a .mrpack or .zip file"
                } else {
                    "Choose a Minecraft folder to import"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picker.await {
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        if archive
                            && !path
                                .extension()
                                .and_then(|ext| ext.to_str())
                                .is_some_and(|ext| {
                                    ext.eq_ignore_ascii_case("mrpack")
                                        || ext.eq_ignore_ascii_case("zip")
                                })
                        {
                            return Err("Choose a .mrpack or .zip file.".to_string());
                        }
                        launcher_core::imports::inspect_source(&path).map_err(|e| format!("{e:#}"))
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let Some(s) = app
                        .import
                        .as_mut()
                        .filter(|s| s.stage == import_ui::Stage::Choose)
                    else {
                        return;
                    };
                    match found {
                        Ok(list) => {
                            let n = s.add_custom(list);
                            s.notice = Some(if n == 0 {
                                "Those packs are already in the list.".into()
                            } else {
                                format!("Added {n} pack{}.", if n == 1 { "" } else { "s" })
                            });
                        }
                        Err(e) => {
                            s.notice = Some(format!(
                                "We could not read that {}. {}",
                                if archive { "file" } else { "folder" },
                                model::clean(&e)
                            ));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
    fn pick_file(&mut self, icon: bool, cx: &mut Context<Self>) {
        if self.preview {
            self.status = "Preview only. No files changed.".into();
            return;
        }
        if self.busy {
            return;
        }
        let Some(p) = self.profiles.get(self.selected) else {
            return;
        };
        let id = p.id.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: !icon,
            prompt: Some(
                if icon {
                    "Choose pack art"
                } else {
                    "Add trusted .jar mods"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picker.await {
                let _ = this.update(cx, |app, cx| {
                    // UI serializes core work. Multiple-selection import is handled
                    // one at a time to avoid silently dropping queued files.
                    if paths.len() > 1 {
                        app.status = "Choose one mod at a time.".into();
                        cx.notify();
                        return;
                    }
                    if let Some(path) = paths.into_iter().next() {
                        app.dispatch(
                            if icon {
                                Command::Icon(id, path)
                            } else {
                                Command::ModAdd(id, path)
                            },
                            cx,
                        );
                    }
                });
            }
        })
        .detach();
    }
    fn hub_account(&self) -> Option<uuid::Uuid> {
        let p = self.profiles.get(self.selected)?;
        if !hub::matches_release(p) || !self.join_enabled(p) {
            return None;
        }
        if self.preview {
            return Some(uuid::Uuid::nil());
        }
        if !cfg!(feature = "hub-staging") {
            return None;
        }
        self.switcher
            .accounts
            .iter()
            .find(|a| a.active)
            .map(|a| a.uuid)
    }

    fn modal_view(&self, cx: &mut Context<Self>) -> Div {
        let modal = self.modal.unwrap();
        let (title, description, label) = match modal {
            Modal::Hub(_) => (
                "Test VoiceVanish with your microphone?".into(),
                "This opens the public Hub. Choose VoiceVanish there. During a game, listening can start automatically on this device. Recognized block IDs can go to the server. Use /vlocal stop to stop listening. Cancel to skip this test.",
                "Allow mic test and join",
            ),
            Modal::New => ("Create a pack".to_owned(), "", "Create pack"),
            Modal::Install => (
                format!("Install {}?", self.install_pending.as_ref()
                    .map(|h| model::clean(&h.title))
                    .unwrap_or_default()),
                "We'll download the pack and everything it needs. Your existing worlds will not be changed. Packs contain code from other people. Only install packs you trust.",
                "Install pack",
            ),
            Modal::Store => (
                format!("{} {}?", if self.store_pending.as_ref().is_some_and(|(_, update)| *update) {
                    "Update"
                } else {
                    "Install"
                }, self.store_pending.as_ref().map(|(p, _)| p.name()).unwrap_or_default()),
                "Only install packs you trust. Updates keep your worlds, settings and personal mods.",
                "Continue",
            ),
            Modal::CloseForUpdate => (
                store_update::close_to_update(&self.store_pending.as_ref()
                    .map(|(p, _)| self.profiles.iter().find(|v| v.id == p.entry.id)
                        .map(|v| v.name.clone()).unwrap_or_else(|| p.name()))
                    .unwrap_or_else(|| "this pack".into())),
                "Close this pack's Minecraft window, or stop it here. Your other packs will keep running.",
                "Stop Minecraft",
            ),
            Modal::StopGame => (
                "Stop Minecraft?".into(),
                "Unsaved progress may be lost.",
                "Stop Minecraft",
            ),
            Modal::Delete => (
                "Remove this pack?".into(),
                "You can restore this pack and its worlds from Library → Recovery for 30 days. After that, they’re permanently deleted.",
                "Remove pack",
            ),
            Modal::Uninstall => (
                "Uninstall the launcher?".into(),
                "Your packs, worlds, settings and sign-in data will stay on this computer.",
                "Uninstall",
            ),
            Modal::Quit => (
                "Close the launcher?".into(),
                "Downloads will be cancelled. Games started by this launcher will be stopped.",
                "Close launcher",
            ),
        };
        let mut card = div()
            .w(px(560.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LIME))
            .p_7()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .text_size(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(
                modal == Modal::Store
                    && self
                        .store_pending
                        .as_ref()
                        .is_some_and(|(_, update)| *update),
                |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.store_changes.clone()),
                    )
                },
            )
            .when(!description.is_empty(), |d| {
                d.child(div().text_color(rgb(MUTED)).child(description))
            });
        if modal == Modal::New {
            card = card.child(
                div()
                    .id("create-pack-scroll")
                    .max_h(px(560.))
                    .overflow_y_scroll()
                    .child(self.pack_form(cx)),
            );
        }
        if self.error {
            card = card.child(div().text_color(rgb(RED)).child(self.status.clone()));
        }
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x000000bb))
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                card.child(
                    div()
                        .flex()
                        .gap_3()
                        .mt_3()
                        .child(self.button(
                            "confirm",
                            label,
                            modal.confirmation(),
                            true,
                            modal.can_confirm(self.busy, self.pack.ready()),
                            cx,
                        ))
                        .child(self.button(
                            "cancel",
                            if modal == Modal::Quit {
                                "Stay"
                            } else {
                                "Cancel"
                            },
                            Act::Close,
                            false,
                            true,
                            cx,
                        )),
                ),
            )
    }
}
mod views;
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // When a setup step replaces its focused button, keep Tab working without a click.
        if self.onboarding.welcoming() || self.onboarding.importing() {
            let root = self.root_focus.clone();
            window.on_next_frame(move |window, cx| {
                if !root.contains_focused(window, cx) {
                    window.focus(&root);
                }
            });
        }
        // A failed first read already has a persistent retry card on Library.
        if self.library_loaded || self.page != Page::Library || self.modal.is_some() {
            self.sync_status_toast(cx);
        }
        let toast = self.toast_layer(cx);
        div()
            .size_full()
            .relative()
            .child(self.render_shell(window, cx))
            .children(toast)
    }
}

fn external_blocker() -> Option<&'static str> {
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::All,
        sysinfo::ProcessRefreshKind::new(),
    );
    system.processes().values().find_map(process_blocker)
}

fn process_blocker(process: &sysinfo::Process) -> Option<&'static str> {
    // On Linux sysinfo lists worker threads under their own IDs. They can
    // inherit the launcher name even though only one launcher is open.
    if process.pid().as_u32() == std::process::id()
        || process.thread_kind().is_some()
        || process.status() == sysinfo::ProcessStatus::Zombie
    {
        return None;
    }
    match process
        .name()
        .to_string_lossy()
        .to_ascii_lowercase()
        .as_str()
    {
        "java" | "javaw" | "java.exe" | "javaw.exe" => {
            Some("Java is still running. Close Minecraft or other Java apps and try again.")
        }
        "tbl-desktop" | "tbl-desktop.exe" => Some("Close the other launcher window and try again."),
        _ => None,
    }
}

struct Startup {
    args: Vec<String>,
    preview: bool,
    config: Option<std::path::PathBuf>,
    updater: Option<launcher_update::Updater>,
}

impl Startup {
    fn load(args: Vec<String>) -> Self {
        let preview = args.iter().any(|arg| arg == "--preview");
        let config = if preview {
            None
        } else {
            launcher_core::prepare_launcher_directories()
                .ok()
                .map(|dirs| std::path::PathBuf::from(dirs.config_dir))
        };
        let updater = config
            .as_ref()
            .and_then(|path| launcher_update::Updater::new(path.clone()).ok());
        if let Some(updater) = &updater {
            if !args.iter().any(|arg| arg == "--launcher-update-health") {
                if let Err(error) = updater.startup_apply(|| external_blocker().is_some()) {
                    eprintln!("Update deferred: {error:#}");
                }
            }
        }
        Self {
            args,
            preview,
            config,
            updater,
        }
    }
}

fn main() {
    // Include staged update checks in --startup-report's first-frame time.
    let started = std::time::Instant::now();
    match launcher_update::early_start() {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("Update recovery failed: {e:#}");
            return;
        }
    }
    velopack_start();
    let startup = Startup::load(std::env::args().collect());
    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("background runtime"),
    );
    let application = Application::new().with_assets(icons::Icons);
    application.run(move |cx: &mut App| {
        input::bind(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some(branding::APP_ID.into()),
                window_min_size: Some(size(px(1080.), px(720.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("TheBoysLauncher".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.), px(11.))),
                }),
                window_decorations: Some(WindowDecorations::Client),
                ..Default::default()
            },
            move |window, cx| {
                if let Err(error) = branding::set_native_icon(window) {
                    eprintln!("Could not set app icon: {error:#}");
                }
                let view = cx.new(|cx| Desktop::new(runtime, started, startup, cx));
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |app, cx| app.allow_window_close(window, cx))
                        .unwrap_or(false)
                });
                view
            },
        )
        .expect("open launcher window");
        cx.activate(true);
    });
}

fn velopack_start() {
    launcher_update::initialize();
}

#[cfg(test)]
mod tests {
    use super::{Act, Modal};

    // Exercise the actual OS process table, including executable suffixes and
    // the self PID exclusion. The child only runs this test, never the desktop.
    #[test]
    fn restart_guard_distinguishes_self_other_launchers_and_java() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            process::{Command, Stdio},
        };
        const CHILD: &str = "TBL_RESTART_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let mut system = sysinfo::System::new();
            let id = sysinfo::get_current_pid().unwrap();
            system.refresh_processes_specifics(
                sysinfo::ProcessesToUpdate::Some(&[id]),
                sysinfo::ProcessRefreshKind::new(),
            );
            assert_eq!(super::process_blocker(system.process(id).unwrap()), None);
            println!("guard-ready");
            std::io::stdout().flush().unwrap();
            let _ = std::io::stdin().read(&mut [0]);
            return;
        }
        let root = tempfile::tempdir().unwrap();
        for (name, expected) in [
            ("tbl-desktop", Some("Close the other launcher")),
            ("java", Some("Java is still running")),
            ("javaw", Some("Java is still running")),
            ("unrelated", None),
        ] {
            let path = root
                .path()
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            std::fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
            let mut child = Command::new(&path)
                .args([
                    "--exact",
                    "tests::restart_guard_distinguishes_self_other_launchers_and_java",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut output = BufReader::new(child.stdout.take().unwrap());
            let ready = output
                .by_ref()
                .lines()
                .map_while(Result::ok)
                .any(|line| line.contains("guard-ready"));
            let id = sysinfo::Pid::from_u32(child.id());
            let mut system = sysinfo::System::new();
            system.refresh_processes_specifics(
                sysinfo::ProcessesToUpdate::All,
                sysinfo::ProcessRefreshKind::new(),
            );
            drop(child.stdin.take());
            let status = child.wait().unwrap();
            assert!(ready && status.success(), "{name} helper failed: {status}");
            let process = system.process(id).unwrap();
            let blocked = super::process_blocker(process);
            assert_eq!(
                blocked.is_some(),
                expected.is_some(),
                "{name} reported as {:?}",
                process.name()
            );
            if let Some(prefix) = expected {
                assert!(blocked.unwrap().starts_with(prefix));
            }
            std::fs::remove_file(path).unwrap();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn launcher_named_worker_does_not_block_restart() {
        std::thread::Builder::new()
            .name("tbl-desktop".into())
            .spawn(|| {
                let mut system = sysinfo::System::new();
                system.refresh_processes_specifics(
                    sysinfo::ProcessesToUpdate::All,
                    sysinfo::ProcessRefreshKind::new(),
                );
                let tid = std::fs::read_link("/proc/thread-self").unwrap();
                let id = tid
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .parse::<sysinfo::Pid>()
                    .unwrap();
                let worker = system.process(id).unwrap();
                assert_eq!(worker.name(), "tbl-desktop");
                assert_eq!(super::process_blocker(worker), None);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn hub_confirmation_is_for_one_account_and_never_ordinary_play() {
        let user = uuid::Uuid::new_v4();
        let dialog = Modal::Hub(user);
        assert!(dialog.allows(&Act::ConfirmHub(user), false, false));
        assert!(!dialog.allows(&Act::ConfirmHub(uuid::Uuid::new_v4()), false, false));
        assert!(!dialog.allows(&Act::ConfirmHub(user), true, false));
        assert!(!dialog.allows(&Act::Play, false, false));
        assert!(dialog.allows(&Act::Close, false, false));
    }
    #[test]
    fn stop_confirmation_works_during_launch_and_rejects_other_dialog_actions() {
        assert!(Modal::CloseForUpdate.allows(&Act::StopForUpdate, false, false));
        assert!(Modal::StopGame.allows(&Act::ConfirmStop, true, false));
        assert!(!Modal::StopGame.allows(&Act::ConfirmDelete, false, false));
        assert!(!Modal::Store.allows(&Act::ConfirmStore, true, true));
        assert!(!Modal::New.allows(&Act::Create, false, false));
        assert!(Modal::New.allows(&Act::Close, true, false));
    }
}
