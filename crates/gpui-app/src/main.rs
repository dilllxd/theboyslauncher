mod input;
mod model;
#[path = "../../tui/src/service.rs"]
mod service;

use gpui::{prelude::*, *};
use input::TextInput;
use model::{Page, SettingsDraft};
use service::{Command, Message, Service};
use shared::*;
use std::sync::Arc;

const BG: u32 = 0x0e1214;
const PANEL: u32 = 0x141a1c;
const EDGE: u32 = 0x35413e;
const TEXT: u32 = 0xe1e9e3;
const MUTED: u32 = 0x90a199;
const LIME: u32 = 0xc3f26b;
const SELECT: u32 = 0x27372b;
const RED: u32 = 0xff8b7c;

#[derive(Clone)]
enum Act {
    Page(Page),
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
}

struct Desktop {
    root_focus: FocusHandle,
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
        let mut app = Self {
            root_focus: cx.focus_handle(),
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
            search: cx.new(|cx| TextInput::new("", "Search for a modpack", cx)),
            fields,
            new_fields,
            service: Service::new(tx.clone()),
            result_tx: tx,
            runtime,
            task: None,
        };
        if preview {
            app.profiles = model::sample_profiles();
            app.hits = model::sample_hits();
            app.status = "Preview only. Sample worlds are not installed.".into();
        } else {
            app.dispatch(Command::Refresh, cx);
        }
        app
    }
    fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Snapshot(profiles, settings, account) => {
                self.profiles = profiles;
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
                Act::Close | Act::Create | Act::ConfirmInstall | Act::ConfirmQuit
            )
        {
            return;
        }

        self.error = false;
        match action {
            Act::Page(page) => {
                self.page = page;
                self.selected = 0;
            }
            Act::Select(i) => self.selected = i,
            Act::Provider(i) => {
                self.provider = i;
                self.hits.clear();
                self.selected = 0;
            }
            Act::Search => self.dispatch(
                Command::Search(
                    ["modrinth", "curseforge"][self.provider].into(),
                    self.search.read(cx).content.to_string(),
                ),
                cx,
            ),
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
            Act::Refresh => self.dispatch(Command::Refresh, cx),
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
                    Ok(settings) => self.dispatch(Command::Settings(settings), cx),
                    Err(error) => {
                        self.error = true;
                        self.status = error;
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
            .h(px(44.))
            .px_5()
            .flex()
            .items_center()
            .justify_center()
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
    fn heading(title: &str, subtitle: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .mb_7()
            .child(
                div()
                    .text_size(px(30.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .child(div().text_color(rgb(MUTED)).child(subtitle.to_owned()))
    }
    fn panel(title: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(EDGE))
            .child(
                div()
                    .h(px(44.))
                    .px_5()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(title.to_owned()),
            )
    }
    fn world_list(&self, cx: &Context<Self>) -> Stateful<Div> {
        let mut list = div()
            .id("world-list")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_y_scroll();
        if self.profiles.is_empty() {
            list = list.child(
                div()
                    .p_6()
                    .text_color(rgb(MUTED))
                    .child("No worlds yet. Create one or find a modpack."),
            );
        }
        for (i, p) in self.profiles.iter().enumerate() {
            let selected = self.selected == i;
            list = list.child(
                div()
                    .id(("world", i))
                    .px_5()
                    .py_4()
                    .cursor_pointer()
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .border_l_2()
                    .border_color(rgb(if selected { LIME } else { PANEL }))
                    .bg(rgb(if selected { SELECT } else { PANEL }))
                    .hover(|d| d.bg(rgb(SELECT)))
                    .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                        app.act(Act::Select(i), window, cx);
                        if event.click_count() == 2 {
                            app.act(Act::Play, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if selected { LIME } else { TEXT }))
                                    .child(model::clean(&p.name)),
                            )
                            .when(self.is_running(&p.id), |d| {
                                d.child(
                                    div()
                                        .text_color(rgb(LIME))
                                        .text_size(px(12.))
                                        .child("Playing"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "Minecraft {}  /  {}  /  {} MB",
                                p.game_version,
                                model::loader(&p.loader),
                                p.memory_mb
                            )),
                    ),
            );
        }
        list
    }
    fn home(&self, cx: &Context<Self>) -> Div {
        let mut cards = div().flex().gap_4().mb_7();
        for (i, (title, label, action)) in [
            (
                "01  YOUR ACCOUNT",
                if self.account.is_some() {
                    "Account connected"
                } else {
                    "Sign in with Microsoft"
                },
                Act::Login,
            ),
            (
                "02  PICK A PACK",
                "Find modpacks",
                Act::Page(Page::Discover),
            ),
            (
                "03  MAKE IT YOURS",
                "Open your library",
                Act::Page(Page::Library),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            cards = cards.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_5()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(EDGE))
                    .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(title))
                    .child(self.button(
                        ("step", i),
                        label,
                        action,
                        i == 0 && self.account.is_none(),
                        !self.busy,
                        cx,
                    )),
            );
        }
        let p = self.profiles.get(self.selected);
        div().flex().flex_col().size_full()
            .child(Self::heading("Let's play.", "Sign in, find something good, and make it your world."))
            .child(cards)
            .child(div().flex().gap_5().flex_1().min_h_0()
                .child(Self::panel("YOUR WORLDS").flex_1().min_w_0().child(self.world_list(cx)))
                .child(div().w(px(300.)).flex().flex_col().justify_between().p_6().bg(rgb(PANEL)).border_1().border_color(rgb(EDGE))
                    .child(div().flex().flex_col().gap_4()
                        .child(div().text_size(px(11.)).text_color(rgb(LIME)).child("YOUR NEXT SESSION"))
                        .child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).child(p.map(|p| model::clean(&p.name)).unwrap_or("A world of your own".into())))
                        .child(div().text_color(rgb(MUTED)).child(p.map(|p|format!("Minecraft {}\n{}\n\nReady when you are.",p.game_version,model::loader(&p.loader))).unwrap_or("Start fresh or install a pack.\nYour next adventure starts here.".into()))))
                    .child(div().flex().flex_col().gap_3()
                        .child(self.button("home-play", if p.is_some() {"Play"} else {"Create a world"}, if p.is_some() {Act::Play} else {Act::New}, true, !self.busy, cx))
                        .child(self.button("home-new", "Create a world", Act::New, false, !self.busy, cx)))))
    }
    fn library(&self, cx: &Context<Self>) -> Div {
        let p = self.profiles.get(self.selected);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(Self::heading(
                "Your library",
                "Pick a world, then click Play. Double-click works too.",
            ))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .mb_6()
                    .child(self.button(
                        "play",
                        "Play",
                        Act::Play,
                        true,
                        p.is_some() && !self.busy,
                        cx,
                    ))
                    .child(self.button(
                        "prepare",
                        "Check files",
                        Act::Prepare,
                        false,
                        p.is_some() && !self.busy,
                        cx,
                    ))
                    .child(self.button("new", "Create world", Act::New, false, !self.busy, cx))
                    .child(self.button(
                        "stop",
                        "Stop game",
                        Act::Stop,
                        false,
                        p.is_some_and(|p| self.is_running(&p.id)),
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(self.button("refresh", "Refresh", Act::Refresh, false, !self.busy, cx)),
            )
            .child(
                div()
                    .flex()
                    .gap_5()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Self::panel("INSTALLED WORLDS")
                            .flex_1()
                            .min_w_0()
                            .child(self.world_list(cx)),
                    )
                    .child(
                        Self::panel("ABOUT THIS WORLD").w(px(300.)).child(
                            div()
                                .p_6()
                                .flex()
                                .flex_col()
                                .gap_5()
                                .child(
                                    div()
                                        .text_size(px(21.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(
                                            p.map(|p| model::clean(&p.name))
                                                .unwrap_or("Nothing installed yet".into()),
                                        ),
                                )
                                .child(
                                    div().text_color(rgb(MUTED)).child(
                                        p.map(|p| {
                                            format!(
                                                "Minecraft {}\n{}\n{} MB of memory",
                                                p.game_version,
                                                model::loader(&p.loader),
                                                p.memory_mb
                                            )
                                        })
                                        .unwrap_or(
                                            "Create regular Minecraft, or find a modpack.".into(),
                                        ),
                                    ),
                                )
                                .child(div().text_color(rgb(LIME)).child(
                                    if p.is_some_and(|p| self.is_running(&p.id)) {
                                        "Playing now"
                                    } else {
                                        "Not running"
                                    },
                                ))
                                .child(div().text_color(rgb(MUTED)).child(
                                    "Missing files are downloaded automatically when you play.",
                                )),
                        ),
                    ),
            )
    }
    fn discover(&self, cx: &Context<Self>) -> Div {
        let mut list = div()
            .id("packs-list")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_y_scroll();
        for (i, h) in self.hits.iter().enumerate() {
            list = list.child(
                div()
                    .id(("hit", i))
                    .px_5()
                    .py_4()
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .border_l_2()
                    .border_color(rgb(if i == self.selected { LIME } else { PANEL }))
                    .bg(rgb(if i == self.selected { SELECT } else { PANEL }))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(SELECT)))
                    .on_click(
                        cx.listener(move |app, _, window, cx| app.act(Act::Select(i), window, cx)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(model::clean(&h.title)),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_color(rgb(MUTED))
                            .text_size(px(12.))
                            .child(format!(
                                "By {}  /  {}",
                                model::clean(&h.author),
                                model::downloads(h.downloads)
                            )),
                    ),
            );
        }
        if self.hits.is_empty() {
            list = list.child(
                div()
                    .p_6()
                    .text_color(rgb(MUTED))
                    .child("What would you like to play?\nSearch for a pack above to begin."),
            );
        }
        let h = self.hits.get(self.selected);
        div().flex().flex_col().size_full()
            .child(Self::heading("Find your next world", "Search for a modpack, choose one, and click Install."))
            .child(div().flex().gap_3().mb_4()
                .child(div().flex_1().min_w_0().child(self.search.clone()))
                .child(self.button("search", "Search", Act::Search, true, !self.busy, cx)))
            .child(div().flex().gap_3().items_center().mb_5()
                .child(self.button("modrinth", "Modrinth", Act::Provider(0), self.provider == 0, !self.busy, cx))
                .child(self.button("curseforge", "CurseForge", Act::Provider(1), self.provider == 1, !self.busy, cx))
                .child(div().ml_2().text_color(rgb(MUTED)).text_size(px(12.)).child(format!("{} packs", self.hits.len()))))
            .child(div().flex().gap_5().flex_1().min_h_0()
                .child(Self::panel("MODPACKS").flex_1().min_w_0().child(list))
                .child(Self::panel("ABOUT THIS PACK").w(px(320.)).child(div().p_6().flex().flex_col().gap_5().flex_1()
                    .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(h.map(|h|model::clean(&h.title)).unwrap_or("Something for everyone.".into())))
                    .child(div().text_color(rgb(MUTED)).child(h.map(|h|model::clean(&h.description)).unwrap_or("Browse packs from Modrinth or CurseForge. Installing a pack adds a new world to your library.".into())))
                    .child(div().text_color(rgb(MUTED)).text_size(px(12.)).child(h.map(|h|format!("By {}\nMinecraft {}\n{}",model::clean(&h.author),h.game_versions.last().cloned().unwrap_or_default(),h.loaders.join(", "))).unwrap_or_default()))
                    .child(div().flex_1())
                    .child(self.button("install", "Install pack", Act::Install, true, h.is_some_and(|h|h.install_available) && !self.busy, cx)))))
    }
    fn settings_page(&self, cx: &Context<Self>) -> Div {
        let mut fields = div().flex().flex_col().gap_6().flex_1();
        for (i, (label, hint)) in [
            (
                "Offline player name",
                "Used only when you play without a Microsoft account.",
            ),
            (
                "Memory for new worlds (MB)",
                "4096 MB is a good starting point for most packs.",
            ),
            (
                "Java location (optional)",
                "Leave blank to find a compatible Java runtime automatically.",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            fields = fields.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                    .child(self.fields[i].clone())
                    .child(div().text_color(rgb(MUTED)).text_size(px(12.)).child(hint)),
            );
        }
        div().flex().flex_col().size_full()
            .child(Self::heading("Settings", "A few defaults. Most people can leave these alone."))
            .child(div().flex().gap_8().flex_1()
                .child(fields)
                .child(Self::panel("YOUR MICROSOFT ACCOUNT").w(px(300.)).h(px(262.)).child(div().p_6().flex().flex_col().gap_5()
                    .child(div().text_color(rgb(if self.account.is_some() {LIME} else {TEXT})).child(self.account.clone().unwrap_or("Not signed in".into())))
                    .child(div().text_color(rgb(MUTED)).child("Sign in to play with your Minecraft account. Your password stays in your browser."))
                    .child(self.button("settings-login", if self.auth_url.is_some() {"Open sign-in"} else {"Sign in with Microsoft"}, Act::Login, false, !self.busy || self.auth_url.is_some(), cx)))))
            .child(div().mt_6().flex().gap_3()
                .child(self.button("save", "Save changes", Act::Save, true, !self.busy, cx))
                .child(div().flex().items_center().text_color(rgb(MUTED)).text_size(px(12.)).child("Stored locally on this computer.")))
    }
    fn modal_view(&self, cx: &Context<Self>) -> Div {
        let modal = self.modal.unwrap();
        let (title, description, label, action) = match modal {
            Modal::New => ("Create a Minecraft world".to_owned(), "A fresh start. Leave the version blank for the latest release.", "Create world", Act::Create),
            Modal::Install => (format!("Install {}?", self.install_pending.as_ref().map(|h|model::clean(&h.title)).unwrap_or_default()), "We'll download the pack and everything it needs. Your existing worlds will not be changed. Packs contain code from other people. Only install packs you trust.", "Install pack", Act::ConfirmInstall),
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
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.startup_report && !self.first_frame_queued {
            self.first_frame_queued = true;
            let started = self.started;
            window.on_next_frame(move |_, _| {
                eprintln!(
                    "TBL_FIRST_FRAME_MS={:.3}",
                    started.elapsed().as_secs_f64() * 1000.
                )
            });
            window.request_animation_frame();
        }
        let mut nav = div().flex().flex_col().gap_2().flex_1();
        for (i, page) in Page::ALL.into_iter().enumerate() {
            nav = nav.child(
                div()
                    .id(("nav", i))
                    .tab_index(0)
                    .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            app.act(Act::Page(page), window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .h(px(48.))
                    .px_5()
                    .flex()
                    .gap_4()
                    .items_center()
                    .bg(rgb(if self.page == page { SELECT } else { PANEL }))
                    .border_l_2()
                    .border_color(rgb(if self.page == page { LIME } else { PANEL }))
                    .text_color(rgb(if self.page == page { LIME } else { MUTED }))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(SELECT)))
                    .on_click(
                        cx.listener(move |app, _, window, cx| app.act(Act::Page(page), window, cx)),
                    )
                    .child(div().text_size(px(11.)).child(format!("{:02}", i + 1)))
                    .child(page.label()),
            );
        }
        let content = match self.page {
            Page::Home => self.home(cx),
            Page::Library => self.library(cx),
            Page::Discover => self.discover(cx),
            Page::Settings => self.settings_page(cx),
        };
        div().relative().size_full().track_focus(&self.root_focus)
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "tab" => {
                        if app.modal == Some(Modal::New) {
                            let current = app.new_fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window)).unwrap_or(0);
                            let next = (current + if event.keystroke.modifiers.shift { 2 } else { 1 }) % 3;
                            window.focus(&app.new_fields[next].read(cx).focus_handle(cx));
                        } else if app.modal.is_none() {
                            if event.keystroke.modifiers.shift { window.focus_prev(); } else { window.focus_next(); }
                        }
                        cx.stop_propagation();
                    }
                    "escape" => { app.act(Act::Close, window, cx); }
                    "enter" if app.modal == Some(Modal::New) => app.act(Act::Create, window, cx),
                    "enter" if app.modal == Some(Modal::Install) => app.act(Act::ConfirmInstall, window, cx),
                    "enter" if app.modal == Some(Modal::Quit) => app.act(Act::ConfirmQuit, window, cx),
                    "enter" if app.page == Page::Discover && app.modal.is_none() => app.act(Act::Search, window, cx),
                    _ => {}
                }
            })).flex().flex_col().bg(rgb(BG)).text_color(rgb(TEXT)).text_size(px(14.)).font_family("DejaVu Sans")
            .child(div().h(px(68.)).px_6().flex().items_center().justify_between().border_b_1().border_color(rgb(EDGE))
                .child(div().flex().gap_2().font_weight(FontWeight::BOLD).text_size(px(15.))
                    .child(div().text_color(rgb(LIME)).child("THE BOYS")).child("LAUNCHER"))
                .child(div().text_color(rgb(MUTED)).text_size(px(12.)).child("Minecraft, made simple.")))
            .child(div().flex().flex_1().min_h_0()
                .child(div().w(px(212.)).flex_shrink_0().py_6().bg(rgb(PANEL)).border_r_1().border_color(rgb(EDGE)).flex().flex_col()
                    .child(nav)
                    .child(div().px_5().flex().flex_col().gap_3()
                        .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child("YOUR ACCOUNT"))
                        .child(self.account.clone().unwrap_or("Not signed in".into()))
                        .child(self.button("sidebar-login", if self.auth_url.is_some() {"Open sign-in"} else {"Sign in"}, Act::Login, false, !self.busy || self.auth_url.is_some(), cx))))
                .child(div().flex_1().min_w_0().p_7().child(content)))
            .child(div().min_h(px(52.)).px_6().py_3().flex().items_center().gap_4().border_t_1().border_color(rgb(EDGE))
                .child(div().size(px(6.)).bg(rgb(if self.error {RED} else if self.busy {LIME} else {MUTED})))
                .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(rgb(if self.error {RED} else {MUTED})).child(self.status.clone()))
                .when_some(self.progress, |d, percent|d.child(div().text_color(rgb(LIME)).child(format!("{percent}%"))))
                .child(div().id("quit").cursor_pointer().text_color(rgb(MUTED)).text_size(px(12.))
                    .on_click(cx.listener(|app, _, window, cx|app.act(Act::Quit,window,cx))).child("Close launcher")))
            .when(self.auth_url.is_some(), |d|d.child(div().absolute().bottom(px(64.)).left(px(240.)).right(px(28.)).p_4().bg(rgb(PANEL)).border_1().border_color(rgb(LIME)).flex().flex_col().gap_2()
                .child("Finish signing in in your browser. If it didn't open, copy this link on this computer.")
                .child(div().text_size(px(11.)).text_color(rgb(LIME)).child(self.auth_url.clone().unwrap_or_default()))
                .child(div().flex().gap_3().child(self.button("browser-retry","Open browser",Act::Browser,false,true,cx)).child(self.button("copy-auth","Copy sign-in link",Act::CopyAuth,false,true,cx)))))
            .when(self.modal.is_some(), |d|d.child(self.modal_view(cx)))
    }
}
fn main() {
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
