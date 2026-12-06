mod input;
mod library;
mod model;
mod packwiz;
mod ram;
mod service;
mod store;

use gpui::{prelude::*, *};
use input::TextInput;
use model::{Page, SettingsDraft};
use service::{Command, Message, Service};
use shared::*;
use std::sync::Arc;

const BG: u32 = 0x111513;
const PANEL: u32 = 0x1b211d;
const EDGE: u32 = 0x343e35;
const TEXT: u32 = 0xe1e9e3;
const MUTED: u32 = 0x90a199;
const LIME: u32 = 0xc3f26b;
const SELECT: u32 = 0x27372b;
const RED: u32 = 0xff8b7c;

#[derive(Clone)]
enum Act {
    Page(Page),
    OpenProfile(usize),
    EditProfile,
    Back,
    SaveProfile,
    ToggleAuto,
    SetMemory(u32),
    PickMod,
    PickIcon,
    ToggleMod(String),
    RemoveMod(String),
    Duplicate,
    Delete,
    ConfirmDelete,
    OpenFolder,
    StoreDetail(usize),
    StoreInstall,
    UpdatePack,
    ConfirmStore,
    ToggleSource(bool),
    Category(String),
    Version(usize),
    OpenData,
    MoreActions,
    UpdateChannel,
    Uninstall,
    ToggleRemoveSettings,
    ConfirmUninstall,
    RestartUpdate,

    Select(usize),
    Provider(usize),
    Search,
    Login,
    Browser,
    CopyAuth,
    Play,
    Prepare,
    Stop,
    Refresh,
    New,
    Create,
    Install,
    ConfirmInstall,
    Save,
    Close,
    Quit,
    ConfirmQuit,
}
#[derive(Clone, Copy, PartialEq)]
enum Modal {
    New,
    Install,
    Quit,
    Delete,
    Store,
    Uninstall,
}

struct Desktop {
    remove_settings: bool,
    updater: Option<launcher_update::Updater>,
    update_state: launcher_update::State,
    root_focus: FocusHandle,
    page_scroll: ScrollHandle,
    started: std::time::Instant,
    startup_report: bool,
    first_frame_queued: bool,
    page: Page,
    profiles: Vec<ProfileSummary>,
    hits: Vec<DiscoverModpackSearchResult>,
    settings: LauncherSettings,
    account: Option<String>,
    selected: usize,
    provider: usize,
    busy: bool,
    error: bool,
    status: String,
    progress: Option<u8>,
    auth_url: Option<String>,
    modal: Option<Modal>,
    install_pending: Option<DiscoverModpackSearchResult>,
    preview: bool,
    preferences: store::Preferences,
    packs: Vec<store::Pack>,
    catalog_status: String,
    detail: Option<usize>,
    category: String,
    version: usize,
    editing: bool,
    edit_fields: [Entity<TextInput>; 7],
    mod_files: Vec<library::ModFile>,
    memory_policy: ram::Policy,
    machine: ram::Machine,
    catalog_field: Entity<TextInput>,
    illustrations: [Arc<Image>; 2],
    icons: std::collections::HashMap<String, std::path::PathBuf>,
    store_pending: Option<(store::Pack, bool)>,

    more_actions: bool,
    library_search: Entity<TextInput>,
    search: Entity<TextInput>,
    fields: [Entity<TextInput>; 3],
    new_fields: [Entity<TextInput>; 3],
    service: Service,
    result_tx: std::sync::mpsc::SyncSender<Message>,
    runtime: Arc<tokio::runtime::Runtime>,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Desktop {
    fn new(
        runtime: Arc<tokio::runtime::Runtime>,
        started: std::time::Instant,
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
        let fields = SettingsDraft::from(&settings)
            .values()
            .map(|s| cx.new(|cx| TextInput::new(s, "", cx)));
        let new_fields = ["New world", "", "4096"].map(|s| {
            cx.new(|cx| {
                TextInput::new(
                    s.to_owned(),
                    if s.is_empty() { "Latest release" } else { "" },
                    cx,
                )
            })
        });
        let args: Vec<String> = std::env::args().collect();
        let preview = args.iter().any(|a| a == "--preview");
        let page = args
            .windows(2)
            .find(|w| w[0] == "--page")
            .map(|w| Page::from_name(&w[1]))
            .unwrap_or(Page::Home);
        let requested = args
            .windows(2)
            .find(|w| w[0] == "--page")
            .map(|w| w[1].as_str())
            .unwrap_or("home");
        let preferences = if preview {
            store::Preferences::default()
        } else {
            store::load_preferences()
        };
        let catalog_field =
            cx.new(|cx| TextInput::new(preferences.catalog_url.clone(), "Catalog URL", cx));
        let updater = if preview {
            None
        } else {
            launcher_core::prepare_launcher_directories()
                .ok()
                .and_then(|d| launcher_update::Updater::new(d.config_dir.into()).ok())
        };
        let mut update_state = updater.as_ref().map(|u| u.snapshot()).unwrap_or_default();
        if preview {
            update_state.text = "Ready when you are. Your game can keep running.".into();
            update_state.ready = true;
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
        let mut app = Self {
            remove_settings: false,
            updater,
            update_state,
            root_focus: cx.focus_handle(),
            page_scroll: ScrollHandle::new(),
            started,
            startup_report: args.iter().any(|a| a == "--startup-report"),
            first_frame_queued: false,
            page,
            profiles: vec![],
            hits: vec![],
            settings,
            account: None,
            selected: 0,
            provider: 0,
            busy: false,
            error: false,
            status: "Ready when you are.".into(),
            progress: None,
            auth_url: None,
            modal: None,
            install_pending: None,
            preview,
            preferences,
            packs: store::parse(store::BUNDLED.as_bytes()).unwrap_or_default(),
            catalog_status: if preview {
                "Bundled catalog · preview"
            } else {
                "Loading your store"
            }
            .into(),
            detail: if requested == "pack-detail" {
                Some(0)
            } else {
                None
            },
            category: "All packs".into(),
            version: 0,
            editing: requested == "library-edit",
            edit_fields: std::array::from_fn(|_| cx.new(|cx| TextInput::new("", "", cx))),
            mod_files: vec![],
            memory_policy: ram::Policy::default(),
            machine: if preview {
                ram::Machine {
                    total: 16384,
                    available: 14336,
                }
            } else {
                ram::Machine::detect()
            },
            catalog_field,
            illustrations: [
                Arc::new(Image::from_bytes(
                    ImageFormat::Jpeg,
                    include_bytes!("../assets/winter.jpg").to_vec(),
                )),
                Arc::new(Image::from_bytes(
                    ImageFormat::Jpeg,
                    include_bytes!("../assets/dylan.jpg").to_vec(),
                )),
            ],
            icons: std::collections::HashMap::new(),
            store_pending: None,

            more_actions: false,
            library_search: cx.new(|cx| TextInput::new("", "Find a pack…", cx)),
            search: cx.new(|cx| TextInput::new("", "Search for a modpack", cx)),
            fields,
            new_fields,
            service: Service::new(tx.clone()),
            result_tx: tx,
            runtime,
            task: None,
        };
        cx.observe(&app.search, |_, _, cx| cx.notify()).detach();
        cx.observe(&app.library_search, |_, _, cx| cx.notify())
            .detach();
        if preview {
            app.profiles = model::sample_profiles();
            app.hits = model::sample_hits();
            app.status = "Preview only. Sample worlds are not installed.".into();
        } else {
            app.dispatch(Command::Refresh, cx);
        }
        if requested == "library-edit" {
            app.page = Page::Library;
        }
        if requested == "pack-detail" {
            app.page = Page::Discover;
        }
        if !preview {
            if let Ok(d) = launcher_core::prepare_launcher_directories() {
                if let Some(notice) =
                    launcher_update::take_notice(std::path::Path::new(&d.config_dir))
                {
                    app.status = notice;
                }
            }
        }
        if app.editing {
            app.load_editor(cx);
        }
        app
    }
    fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::UpdateTick => {
                if let Some(u) = &self.updater {
                    self.update_state = u.snapshot();
                }
            }
            Message::Catalog(packs, source) => {
                self.packs = packs;
                self.catalog_status = source;
                self.detail = self.detail.filter(|i| *i < self.packs.len());
            }
            Message::Snapshot(profiles, settings, account) => {
                self.profiles = profiles;
                self.profiles
                    .sort_by(|a, b| b.last_played.cmp(&a.last_played));
                self.icons.clear();
                for p in &self.profiles {
                    if let (Ok(root), Some(icon)) =
                        (library::profile_root(&p.id), library::metadata(&p.id).icon)
                    {
                        if let Ok(path) = library::child(&root, std::path::Path::new(&icon)) {
                            self.icons.insert(p.id.clone(), path);
                        }
                    }
                }
                self.selected = self.selected.min(self.profiles.len().saturating_sub(1));
                for (field, value) in self
                    .fields
                    .iter()
                    .zip(SettingsDraft::from(&settings).values())
                {
                    field.update(cx, |f, cx| {
                        f.set(value);
                        cx.notify();
                    });
                }
                self.settings = settings;
                self.account = account;
            }
            Message::Search(hits) => {
                self.hits = hits;
                self.selected = 0;
            }
            Message::Progress(text, percent) => {
                self.status = model::clean(&text);
                self.progress = percent;
            }
            Message::AuthUrl(url) => self.auth_url = Some(url),
            Message::Done(result) => {
                self.busy = false;
                self.progress = None;
                self.auth_url = None;
                self.error = result.is_err();
                self.status = model::clean(&result.unwrap_or_else(|e| e));
                if let Some(p) = self.profiles.get(self.selected) {
                    self.mod_files = if self.preview {
                        Self::preview_mods()
                    } else {
                        library::mods(&p.id).unwrap_or_default()
                    };
                    if let (Ok(root), Some(icon)) =
                        (library::profile_root(&p.id), library::metadata(&p.id).icon)
                    {
                        if let Ok(path) = library::child(&root, std::path::Path::new(&icon)) {
                            self.icons.insert(p.id.clone(), path);
                        }
                    }
                }
                // Fetch the store only once after initial snapshot, without delaying
                // the first frame or making provider network requests before opt-in.
                if self.catalog_status == "Loading your store" {
                    self.catalog_status = "Refreshing catalog".into();
                    self.dispatch(Command::Catalog(self.preferences.clone()), cx);
                }
            }
        }
        cx.notify();
    }
    fn dispatch(&mut self, command: Command, cx: &mut Context<Self>) {
        if self.preview {
            self.status = "Preview only. Open without --preview to use your real library.".into();
        } else if self.busy {
            self.status = "Please wait for the current task to finish.".into();
        } else {
            self.busy = true;
            self.error = false;
            self.progress = None;
            self.status = "Working...".into();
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
        self.service
            .processes
            .list()
            .unwrap_or_default()
            .iter()
            .any(|p| {
                p.state == ManagedProcessState::Running
                    && p.command
                        .env
                        .iter()
                        .any(|e| e.key == "THEBOYSLAUNCHER_PROFILE_ID" && e.value == id)
            })
    }
    fn active(&self) -> bool {
        self.busy || self.profiles.iter().any(|p| self.is_running(&p.id))
    }
    fn act(&mut self, action: Act, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some()
            && !matches!(
                action,
                Act::Close
                    | Act::Create
                    | Act::ConfirmInstall
                    | Act::ConfirmQuit
                    | Act::ConfirmDelete
                    | Act::ConfirmStore
                    | Act::ToggleRemoveSettings
                    | Act::ConfirmUninstall
            )
        {
            return;
        }

        self.error = false;
        if !matches!(action, Act::MoreActions) {
            self.more_actions = false;
        }
        if matches!(
            action,
            Act::Page(_) | Act::Back | Act::StoreDetail(_) | Act::OpenProfile(_) | Act::EditProfile
        ) {
            self.page_scroll.set_offset(point(px(0.), px(0.)));
        }
        match action {
            Act::Uninstall => {
                self.remove_settings = false;
                self.modal = Some(Modal::Uninstall);
            }
            Act::ToggleRemoveSettings => self.remove_settings = !self.remove_settings,
            Act::ConfirmUninstall => {
                if self.active() || java_running() {
                    self.error = true;
                    self.status = "Finish playing before uninstalling.".into();
                } else if self.preview {
                    self.modal = None;
                    self.status = "Preview only. Nothing removed.".into();
                } else {
                    let result = launcher_core::prepare_launcher_directories().and_then(|d| {
                        launcher_update::uninstall(
                            std::path::Path::new(&d.config_dir),
                            self.remove_settings,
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
            Act::UpdateChannel => {
                let next = if self.update_state.channel == launcher_update::Channel::Stable {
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
                } else {
                    self.update_state.channel = next;
                }
            }
            Act::RestartUpdate => {
                if let Some(u) = &self.updater {
                    if let Err(e) = u.apply(self.active() || java_running()) {
                        self.status = e.to_string();
                        self.error = true;
                    }
                }
            }
            Act::MoreActions => self.more_actions = !self.more_actions,
            Act::Page(page) => {
                self.page = page;
                self.selected = 0;
                self.editing = false;
                self.detail = None;
            }
            Act::Select(i) => {
                self.selected = i;
                self.load_editor(cx);
            }
            Act::Provider(i) => {
                self.provider = i;
                self.hits.clear();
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
            Act::Login => {
                if self.auth_url.is_some() {
                    self.open_browser();
                } else {
                    self.dispatch(Command::Login, cx);
                }
            }
            Act::Browser => self.open_browser(),
            Act::CopyAuth => {
                if let Some(url) = &self.auth_url {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                    self.status =
                        "Sign-in link copied. Open it in a browser on this computer.".into();
                }
            }
            Act::Refresh => {
                self.catalog_status = "Loading your store".into();
                self.dispatch(Command::Refresh, cx);
            }
            Act::Play | Act::Prepare => {
                if let Some(p) = self.profiles.get(self.selected).cloned() {
                    self.dispatch(
                        if matches!(action, Act::Play) {
                            Command::Play(p)
                        } else {
                            Command::Prepare(p)
                        },
                        cx,
                    );
                }
            }
            Act::Stop => {
                if self.preview {
                    return;
                }
                if let Some(p) = self.profiles.get(self.selected) {
                    for process in self.service.processes.list().unwrap_or_default() {
                        if process.state == ManagedProcessState::Running
                            && process
                                .command
                                .env
                                .iter()
                                .any(|e| e.key == "THEBOYSLAUNCHER_PROFILE_ID" && e.value == p.id)
                        {
                            self.status = match self.service.processes.stop(process.id) {
                                Ok(_) => "Game stopped.".into(),
                                Err(_) => "Could not stop the game.".into(),
                            };
                        }
                    }
                }
            }
            Act::New => {
                if !self.busy {
                    self.modal = Some(Modal::New);
                    window.focus(&self.new_fields[0].read(cx).focus_handle(cx));
                }
            }
            Act::Create => {
                let values = self
                    .new_fields
                    .each_ref()
                    .map(|f| f.read(cx).content.to_string());
                match model::new_profile(values) {
                    Ok(request) => {
                        self.modal = None;
                        self.dispatch(Command::Create(request), cx);
                    }
                    Err(error) => {
                        self.error = true;
                        self.status = error;
                    }
                }
            }
            Act::Install => {
                if let Some(hit) = self
                    .hits
                    .get(self.selected)
                    .filter(|h| h.install_available)
                    .cloned()
                {
                    self.install_pending = Some(hit);
                    self.modal = Some(Modal::Install);
                    window.focus(&self.root_focus);
                }
            }
            Act::ConfirmInstall => {
                self.modal = None;
                if let Some(hit) = self.install_pending.take() {
                    self.dispatch(Command::Install(hit), cx);
                }
            }
            Act::Save => {
                let values = self
                    .fields
                    .each_ref()
                    .map(|f| f.read(cx).content.to_string());
                match SettingsDraft::new(values).apply(&self.settings) {
                    Ok(settings) => {
                        self.preferences.catalog_url =
                            self.catalog_field.read(cx).content.to_string();
                        if self.preview {
                            self.status = "Preview only. Settings were not saved.".into();
                        } else if let Err(e) = store::save_preferences(&self.preferences) {
                            self.error = true;
                            self.status = e.to_string();
                        } else {
                            self.catalog_status = "Loading your store".into();
                            self.dispatch(Command::Settings(settings), cx);
                        }
                    }
                    Err(error) => {
                        self.error = true;
                        self.status = error;
                    }
                }
            }
            Act::OpenProfile(i) => {
                self.selected = i;
                self.page = Page::Library;
                self.editing = false;
                self.load_editor(cx);
            }
            Act::EditProfile => {
                self.load_editor(cx);
                self.editing = true;
            }
            Act::Back => {
                self.editing = false;
                self.detail = None;
            }
            Act::SaveProfile => {
                if let Some(p) = self.profiles.get(self.selected) {
                    let values = self
                        .edit_fields
                        .each_ref()
                        .map(|f| f.read(cx).content.to_string());
                    match library::edit_request(p, values) {
                        Ok(request) => {
                            let mut policy = self.memory_policy;
                            if policy.manual_mb.is_some() {
                                policy.manual_mb = request.memory_mb;
                            }
                            self.dispatch(Command::Edit(request, policy), cx);
                        }
                        Err(e) => {
                            self.error = true;
                            self.status = e.to_string();
                        }
                    }
                }
            }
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
            Act::Delete => {
                if !self.busy {
                    self.modal = Some(Modal::Delete);
                }
            }
            Act::ConfirmDelete => {
                self.modal = None;
                if let Some(p) = self.profiles.get(self.selected) {
                    self.dispatch(Command::Delete(p.clone()), cx);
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
                        self.store_pending = Some((pack, true));
                        self.modal = Some(Modal::Store);
                    } else {
                        self.status="This is a personal pack. Check files or edit its Minecraft version instead.".into();
                    }
                }
            }
            Act::ConfirmStore => {
                self.modal = None;
                if let Some((pack, update)) = self.store_pending.take() {
                    self.dispatch(Command::StoreInstall(pack, update), cx);
                }
            }
            Act::ToggleSource(modrinth) => {
                if modrinth {
                    self.preferences.modrinth = !self.preferences.modrinth;
                } else {
                    self.preferences.curseforge = !self.preferences.curseforge;
                }
                self.provider = 0;
                if !self.preview {
                    if let Err(e) = store::save_preferences(&self.preferences) {
                        self.error = true;
                        self.status = e.to_string();
                    }
                }
            }
            Act::Category(category) => {
                self.category = category;
                self.detail = None;
            }
            Act::OpenData => {
                if !self.preview {
                    if let Ok(d) = launcher_core::prepare_launcher_directories() {
                        cx.reveal_path(std::path::Path::new(&d.data_dir));
                    }
                }
            }
            Act::Close => {
                self.modal = None;
                self.install_pending = None;
            }
            Act::Quit => {
                if self.active() {
                    self.modal = Some(Modal::Quit);
                    window.focus(&self.root_focus);
                } else {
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
            .border_color(rgb(if primary { LIME } else { EDGE }))
            .bg(rgb(if primary { LIME } else { PANEL }))
            .text_color(rgb(if primary { BG } else { TEXT }))
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(!enabled, |d| d.opacity(0.4))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(rgb(if primary { 0xd5ff8e } else { SELECT })))
            })
            .on_click(cx.listener(move |app, _, window, cx| {
                if enabled {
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
        .map(|n| library::ModFile {
            name: n.into(),
            enabled: n.ends_with(".jar"),
        })
        .collect()
    }
    fn memory_choice(&self) -> ram::Choice {
        ram::pick(self.machine, self.memory_policy)
    }
    fn load_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.profiles.get(self.selected) {
            self.memory_policy = if self.preview {
                ram::Policy {
                    min_mb: Some(4096),
                    recommended_mb: Some(6144),
                    manual_mb: None,
                }
            } else {
                ram::load(&p.id)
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
                String::new(),
            ];
            for (f, v) in self.edit_fields.iter().zip(values) {
                f.update(cx, |f, cx| {
                    f.set(v);
                    cx.notify();
                });
            }
            self.mod_files = if self.preview {
                Self::preview_mods()
            } else {
                library::mods(&p.id).unwrap_or_default()
            };
        }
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
    fn modal_view(&self, cx: &Context<Self>) -> Div {
        let modal = self.modal.unwrap();
        let (title, description, label, action) = match modal {
            Modal::New => ("Create a Minecraft world".to_owned(), "A fresh start. Leave the version blank for the latest release.", "Create world", Act::Create),
            Modal::Install => (format!("Install {}?", self.install_pending.as_ref().map(|h|model::clean(&h.title)).unwrap_or_default()), "We'll download the pack and everything it needs. Your existing worlds will not be changed. Packs contain code from other people. Only install packs you trust.", "Install pack", Act::ConfirmInstall),
            Modal::Store => (format!("{} {}?",if self.store_pending.as_ref().is_some_and(|(_,u)|*u) {"Update"}else{"Install"},self.store_pending.as_ref().map(|(p,_)|p.name()).unwrap_or_default()),"Pack files contain executable mods. Only install packs you trust. Updates keep personal files and remove only unchanged files previously installed by this pack.","Continue",Act::ConfirmStore),
            Modal::Delete => ("Delete this pack?".into(),"This permanently removes this pack and its saves. This cannot be undone. Other packs will not be changed.","Delete pack",Act::ConfirmDelete),
            Modal::Uninstall => ("Uninstall the launcher?".into(),"Your packs, worlds and Minecraft files will stay. Keep launcher settings too, unless you choose to remove them below.","Uninstall",Act::ConfirmUninstall),
            Modal::Quit => ("Close the launcher?".into(), "Downloads will be cancelled. Games started by this launcher will be stopped.", "Close launcher", Act::ConfirmQuit),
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
            .child(div().text_color(rgb(MUTED)).child(description));
        if modal == Modal::New {
            for (i, label) in ["World name", "Minecraft version", "Memory (MB)"]
                .into_iter()
                .enumerate()
            {
                card = card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(label)
                        .child(self.new_fields[i].clone()),
                );
            }
        }
        if modal == Modal::Uninstall {
            card = card.child(self.button(
                "remove-user-settings",
                if self.remove_settings {
                    "Remove launcher settings and sign-in data · On"
                } else {
                    "Remove launcher settings and sign-in data · Off"
                },
                Act::ToggleRemoveSettings,
                false,
                true,
                cx,
            ));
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
                            action,
                            true,
                            !self.busy || modal == Modal::Quit,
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
        self.render_shell(window, cx)
    }
}

fn java_running() -> bool {
    let system = sysinfo::System::new_all();
    system.processes().values().any(|p| {
        let name = p.name().to_string_lossy().to_ascii_lowercase();
        matches!(name.as_str(), "java" | "javaw" | "java.exe" | "javaw.exe")
            || (p.pid().as_u32() != std::process::id()
                && matches!(name.as_str(), "tbl-desktop" | "tbl-desktop.exe"))
    })
}
fn main() {
    match launcher_update::early_start() {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("Update recovery failed: {e:#}");
            return;
        }
    }
    velopack_start();
    if !std::env::args().any(|a| a == "--preview" || a == "--launcher-update-health") {
        if let Ok(d) = launcher_core::prepare_launcher_directories() {
            if let Ok(u) = launcher_update::Updater::new(d.config_dir.into()) {
                if let Err(e) = u.startup_apply(java_running()) {
                    eprintln!("Update deferred: {e:#}");
                }
            }
        }
    }
    let started = std::time::Instant::now();
    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("background runtime"),
    );
    Application::new().run(move |cx: &mut App| {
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
                window_min_size: Some(size(px(1080.), px(720.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("The Boys Launcher".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| Desktop::new(runtime, started, cx));
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |app, cx| {
                        if app.active() {
                            app.modal = Some(Modal::Quit);
                            window.focus(&app.root_focus);
                            cx.notify();
                            false
                        } else {
                            true
                        }
                    })
                    .unwrap_or(true)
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
