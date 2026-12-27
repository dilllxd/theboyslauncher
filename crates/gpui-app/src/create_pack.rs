//! Create-a-pack dialog: Mojang versions, loader versions, smart memory and setup.
//! Metadata comes from the public Mojang, Fabric, Quilt, Forge and NeoForge services.
//! Results return over a private channel so shared service code is untouched.
use crate::input::TextInput;
use crate::service::Message;
use crate::theme::{BG, EDGE, MUTED, PANEL, TEXT};
use crate::{ram, Desktop, LIME, RED, SELECT};
use gpui::{prelude::*, *};
use shared::{CreateProfileRequest, ModLoader, ProfileSummary};
use std::{cell::Cell, rc::Rc};

pub const LOADERS: [(&str, ModLoader); 5] = [
    ("None", ModLoader::Vanilla),
    ("Fabric", ModLoader::Fabric),
    ("Forge", ModLoader::Forge),
    ("NeoForge", ModLoader::Neoforge),
    ("Quilt", ModLoader::Quilt),
];
fn slot(l: &ModLoader) -> usize {
    LOADERS.iter().position(|(_, x)| x == l).unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct McVersion {
    pub id: String,
    pub release: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}
#[derive(Clone, Debug)]
pub enum Op {
    ToggleMc,
    PickMc(String),
    Snapshots,
    Loader(ModLoader),
    ToggleLoaderVersion,
    PickLoaderVersion(String),
    Auto,
    Manual,
    SetMb(u32),
    Retry,
}
pub enum Event {
    Versions(Result<(String, Vec<McVersion>), String>),
    Loader(u64, ModLoader, Load<Vec<String>>),
    Created(Result<Box<(ProfileSummary, Message)>, String>),
}
pub struct Form {
    pub name: Entity<TextInput>,
    pub search: Entity<TextInput>,
    pub versions: Load<Vec<McVersion>>,
    pub latest: String,
    pub snapshots: bool,
    pub mc: Option<String>,
    pub mc_open: bool,
    pub loader: ModLoader,
    pub loaders: Vec<Load<Vec<String>>>,
    pub loader_version: Option<String>,
    pub loader_open: bool,
    pub auto: bool,
    pub manual_mb: u32,
    pub generation: u64,
    pub creating: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    tx: async_channel::Sender<Event>,
}

// ---- pure logic -------------------------------------------------------------

pub fn filter_versions<'a>(
    all: &'a [McVersion],
    snapshots: bool,
    query: &str,
) -> Vec<&'a McVersion> {
    let q = query.trim().to_lowercase();
    all.iter()
        .filter(|v| (snapshots || v.release) && (q.is_empty() || v.id.to_lowercase().contains(&q)))
        .collect()
}
pub fn maven_versions(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<version>") {
        let after = &rest[i + 9..];
        let Some(j) = after.find("</version>") else {
            break;
        };
        out.push(after[..j].trim().to_owned());
        rest = &after[j + 10..];
    }
    out
}
/// NeoForge versions embed the Minecraft version (docs.neoforged.net versioning):
/// 1.A.B uses A.B.<build>, 26.1 and later use year.release.patch.<build>, and calver
/// snapshots, pre-releases and release candidates carry a "+snapshot-N" style suffix.
/// Returns the version prefix and, for pre-release Minecraft builds, the required suffix.
/// Anything else (old weekly snapshots, unknown formats) has no NeoForge build.
pub fn neoforge_match(mc: &str) -> Option<(String, Option<String>)> {
    let nums = |s: &str| -> Option<Vec<u32>> { s.split('.').map(|p| p.parse().ok()).collect() };
    if let Some((base, tail)) = mc.split_once('-') {
        let n = nums(base)?;
        let (kind, num) = tail.rsplit_once('-')?;
        num.parse::<u32>().ok()?;
        if n.len() != 2 || n[0] < 26 || !matches!(kind, "snapshot" | "pre" | "rc") {
            return None;
        }
        return Some((
            format!("{}.{}.0.", n[0], n[1]),
            Some(format!("+{kind}-{num}")),
        ));
    }
    let n = nums(mc)?;
    match n.as_slice() {
        [1, a] => Some((format!("{a}.0."), None)),
        [1, a, b] => Some((format!("{a}.{b}."), None)),
        [y, r] if *y >= 26 => Some((format!("{y}.{r}.0."), None)),
        [y, r, p] if *y >= 26 => Some((format!("{y}.{r}.{p}."), None)),
        _ => None,
    }
}
fn prerelease(v: &str) -> bool {
    let v = v.to_lowercase();
    ["beta", "alpha", "snapshot", "pre", "rc"]
        .iter()
        .any(|t| v.contains(t))
}
/// Stable releases first, newest first within each group.
fn stable_first(newest_first: Vec<String>) -> Vec<String> {
    let (stable, other): (Vec<_>, Vec<_>) = newest_first.into_iter().partition(|v| !prerelease(v));
    stable.into_iter().chain(other).collect()
}
pub fn forge_list(xml: &str, promos: &serde_json::Value, mc: &str) -> Vec<String> {
    let prefix = format!("{mc}-");
    let mut all: Vec<String> = maven_versions(xml)
        .into_iter()
        .filter_map(|v| v.strip_prefix(&prefix).map(str::to_owned))
        .collect();
    all.reverse();
    let mut out = Vec::new();
    for key in ["recommended", "latest"] {
        if let Some(v) = promos
            .pointer(&format!("/promos/{mc}-{key}"))
            .and_then(|v| v.as_str())
        {
            if all.iter().any(|a| a == v) && !out.iter().any(|o| o == v) {
                out.push(v.to_owned());
            }
        }
    }
    for v in all {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}
pub fn neoforge_list(xml: &str, mc: &str) -> Vec<String> {
    let Some((prefix, suffix)) = neoforge_match(mc) else {
        return Vec::new();
    };
    let mut all: Vec<String> = maven_versions(xml)
        .into_iter()
        .filter(|v| v.starts_with(&prefix))
        .filter(|v| match &suffix {
            Some(s) => v.ends_with(s.as_str()),
            None => !v.contains('+'),
        })
        .collect();
    all.reverse();
    stable_first(all)
}
pub fn meta_list(json: &serde_json::Value, flag_stable: bool) -> Vec<String> {
    let items = json.as_array().map(Vec::as_slice).unwrap_or_default();
    let versions: Vec<(String, Option<bool>)> = items
        .iter()
        .filter_map(|i| {
            let l = i.get("loader")?;
            Some((
                l.get("version")?.as_str()?.to_owned(),
                l.get("stable").and_then(|s| s.as_bool()),
            ))
        })
        .collect();
    if flag_stable {
        let (a, b): (Vec<_>, Vec<_>) = versions.into_iter().partition(|(_, s)| *s == Some(true));
        a.into_iter().chain(b).map(|(v, _)| v).collect()
    } else {
        stable_first(versions.into_iter().map(|(v, _)| v).collect())
    }
}
// A failed refresh must never turn a modded pack into Vanilla or silently
// replace an explicit version with the first recommendation.
fn loader_pin<'a>(
    loader: &ModLoader,
    versions: &'a [String],
    picked: Option<&str>,
) -> Result<Option<&'a str>, &'static str> {
    if *loader == ModLoader::Vanilla {
        return Ok(None);
    }
    if versions.is_empty() {
        return Err("This loader is unavailable. Choose another loader or Minecraft version.");
    }
    match picked {
        None => Ok(Some(&versions[0])),
        Some(pin) => versions
            .iter()
            .find(|v| v.as_str() == pin)
            .map(|v| Some(v.as_str()))
            .ok_or("This loader version is no longer available. Choose another version."),
    }
}

pub fn manual_max(total_mb: u32) -> u32 {
    // The launcher core accepts at most 32 GiB for a new profile.
    (total_mb / 256 * 256).clamp(4096, launcher_core::MAX_MEMORY_MB)
}

// ---- network ----------------------------------------------------------------

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("TheBoysLauncher")
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| e.to_string())
}
async fn get_text(c: &reqwest::Client, url: &str) -> Result<String, String> {
    c.get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.without_url().to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())
}
async fn get_json(c: &reqwest::Client, url: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(&get_text(c, url).await?).map_err(|e| e.to_string())
}
pub async fn fetch_versions() -> Result<(String, Vec<McVersion>), String> {
    let m = launcher_core::fetch_minecraft_version_manifest()
        .await
        .map_err(|e| e.to_string())?;
    let list: Vec<McVersion> = m
        .versions
        .into_iter()
        .filter(|v| v.version_type == "release" || v.version_type == "snapshot")
        .map(|v| McVersion {
            release: v.version_type == "release",
            id: v.id,
        })
        .collect();
    Ok((m.latest.release, list))
}
pub async fn fetch_loader(loader: ModLoader, mc: String) -> Result<Vec<String>, String> {
    let c = client()?;
    match loader {
        ModLoader::Vanilla => Ok(Vec::new()),
        ModLoader::Fabric => Ok(meta_list(
            &get_json(
                &c,
                &format!("https://meta.fabricmc.net/v2/versions/loader/{mc}"),
            )
            .await?,
            true,
        )),
        ModLoader::Quilt => Ok(meta_list(
            &get_json(
                &c,
                &format!("https://meta.quiltmc.org/v3/versions/loader/{mc}"),
            )
            .await?,
            false,
        )),
        ModLoader::Forge => {
            let (xml, promos) = tokio::join!(
                get_text(&c, "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml"),
                get_json(&c, "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json")
            );
            Ok(forge_list(&xml?, &promos.unwrap_or_default(), &mc))
        }
        ModLoader::Neoforge => Ok(neoforge_list(
            &get_text(
                &c,
                "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml",
            )
            .await?,
            &mc,
        )),
    }
}
/// Creates the pack and pins the exact loader version so setup never substitutes another.
pub fn create_blocking(
    request: CreateProfileRequest,
    loader_version: Option<String>,
) -> Result<(ProfileSummary, Message), String> {
    let settings = launcher_core::load_settings().map_err(|e| e.to_string())?;
    let p = launcher_core::create_profile_with_loader_version(request, loader_version.as_deref())
        .map_err(|e| e.to_string())?;
    let snapshot = Message::Snapshot(
        launcher_core::load_profiles().map_err(|e| e.to_string())?,
        settings,
        launcher_core::load_minecraft_session()
            .ok()
            .flatten()
            .map(|s| s.session.username),
    );
    Ok((p, snapshot))
}

// ---- state + actions ----------------------------------------------------------

impl Form {
    pub fn new(cx: &mut Context<Desktop>) -> Self {
        let (tx, rx) = async_channel::unbounded();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this
                    .update(cx, |app, cx| app.pack_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            name: cx.new(|cx| TextInput::new("My pack".to_owned(), "Pack name", cx)),
            search: cx.new(|cx| TextInput::new(String::new(), "Search versions", cx)),
            versions: Load::Loading,
            latest: String::new(),
            snapshots: false,
            mc: None,
            mc_open: false,
            loader: ModLoader::Vanilla,
            loaders: Vec::new(),
            loader_version: None,
            loader_open: false,
            auto: true,
            manual_mb: 4096,
            generation: 0,
            creating: false,
            bounds: Rc::new(Cell::new(Bounds::default())),
            tx,
        }
    }
    pub fn supported(&self, l: &ModLoader) -> bool {
        *l == ModLoader::Vanilla
            || matches!(self.loaders.get(slot(l)), Some(Load::Ready(v)) if !v.is_empty())
    }
    pub fn loader_versions(&self) -> &[String] {
        match self.loaders.get(slot(&self.loader)) {
            Some(Load::Ready(v)) => v,
            _ => &[],
        }
    }
    fn pin(&self) -> Result<Option<&str>, &'static str> {
        loader_pin(
            &self.loader,
            self.loader_versions(),
            self.loader_version.as_deref(),
        )
    }

    pub fn ready(&self) -> bool {
        !self.creating && self.mc.is_some() && self.pin().is_ok()
    }
}

impl Desktop {
    pub fn pack_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pack.mc_open = false;
        self.pack.loader_open = false;
        self.pack.creating = false;
        self.pack.name.update(cx, |v, cx| {
            v.set("My pack");
            cx.notify();
        });
        self.pack.search.update(cx, |v, cx| {
            v.set("");
            cx.notify();
        });
        if self.pack.mc.is_none() {
            self.pack_fetch_versions();
        }
        window.focus(&self.pack.name.read(cx).focus_handle(cx));
    }
    fn pack_fetch_versions(&mut self) {
        self.pack.versions = Load::Loading;
        let tx = self.pack.tx.clone();
        self.runtime.spawn(async move {
            let _ = tx.send(Event::Versions(fetch_versions().await)).await;
        });
    }
    fn pack_fetch_loaders(&mut self, mc: &str) {
        self.pack.generation += 1;
        let generation = self.pack.generation;
        self.pack.loaders = LOADERS.iter().map(|_| Load::Loading).collect();
        self.pack.loaders[0] = Load::Ready(Vec::new());
        self.pack.loader_open = false;
        // A slow metadata service must not delay the other loader choices.
        for (_, loader) in LOADERS.into_iter().skip(1) {
            let tx = self.pack.tx.clone();
            let mc = mc.to_owned();
            self.runtime.spawn(async move {
                let result = match fetch_loader(loader.clone(), mc).await {
                    Ok(versions) => Load::Ready(versions),
                    Err(e) => Load::Failed(e),
                };
                let _ = tx.send(Event::Loader(generation, loader, result)).await;
            });
        }
    }
    pub fn pack_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Versions(Ok((latest, list))) => {
                self.pack.latest = latest.clone();
                self.pack.versions = Load::Ready(list);
                if self.pack.mc.is_none() {
                    self.pack.mc = Some(latest.clone());
                    self.pack_fetch_loaders(&latest);
                }
            }
            Event::Versions(Err(e)) => self.pack.versions = Load::Failed(e),
            Event::Loader(generation, loader, result) => {
                if generation != self.pack.generation {
                    return;
                }
                self.pack.loaders[slot(&loader)] = result;
            }
            Event::Created(Ok(created)) => {
                let (profile, snapshot) = *created;
                self.pack.creating = false;
                self.modal = None;
                self.receive(snapshot, cx);
                self.begin_install(&profile, cx);
            }
            Event::Created(Err(e)) => {
                self.pack.creating = false;
                self.error = true;
                self.status = crate::model::clean(&e);
            }
        }
        cx.notify();
    }
    pub fn pack_op(&mut self, op: Op, window: &mut Window, cx: &mut Context<Self>) {
        let p = &mut self.pack;
        match op {
            Op::ToggleMc => {
                p.mc_open = !p.mc_open;
                p.loader_open = false;
                if p.mc_open {
                    window.focus(&p.search.read(cx).focus_handle(cx));
                }
            }
            Op::PickMc(id) => {
                p.mc_open = false;
                if p.mc.as_ref() != Some(&id) {
                    p.mc = Some(id.clone());
                    p.loader_version = None;
                    self.pack_fetch_loaders(&id);
                }
            }
            Op::Snapshots => {
                p.snapshots = !p.snapshots;
                if !p.snapshots {
                    let selected_is_snapshot = match (&p.versions, &p.mc) {
                        (Load::Ready(all), Some(id)) => {
                            all.iter().any(|v| &v.id == id && !v.release)
                        }
                        _ => false,
                    };
                    if selected_is_snapshot {
                        let latest = p.latest.clone();
                        p.mc = Some(latest.clone());
                        p.loader_version = None;
                        self.pack_fetch_loaders(&latest);
                    }
                }
            }
            Op::Loader(l) => {
                if p.supported(&l) {
                    if p.loader != l {
                        p.loader = l;
                        p.loader_version = None;
                    }
                    p.loader_open = false;
                    p.mc_open = false;
                }
            }
            Op::ToggleLoaderVersion => {
                p.loader_open = !p.loader_open;
                p.mc_open = false;
            }
            Op::PickLoaderVersion(v) => {
                p.loader_version = Some(v);
                p.loader_open = false;
            }
            Op::Auto => p.auto = true,
            Op::Manual => {
                p.auto = false;
                p.manual_mb = ram::pick(self.machine, ram::Policy::default()).heap;
            }
            Op::SetMb(mb) => {
                p.auto = false;
                p.manual_mb = mb.clamp(512, manual_max(self.machine.total));
            }
            Op::Retry => {
                if matches!(p.versions, Load::Failed(_)) {
                    self.pack_fetch_versions();
                } else if let Some(mc) = p.mc.clone() {
                    self.pack_fetch_loaders(&mc);
                }
            }
        }
        cx.notify();
    }
    pub fn pack_submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.pack.creating {
            return;
        }
        let Some(name) = pack_name(&self.pack.name.read(cx).content) else {
            self.error = true;
            self.status = "Enter a pack name of 1 to 128 characters.".into();
            return;
        };
        let Some(mc) = self.pack.mc.clone() else {
            self.error = true;
            self.status = "Minecraft versions are still loading.".into();
            return;
        };
        let pin = match self.pack.pin() {
            Ok(pin) => pin.map(str::to_owned),
            Err(message) => {
                self.error = true;
                self.status = message.into();
                return;
            }
        };
        if self.preview {
            self.status = "Preview only. Open without --preview to use your real library.".into();
            return;
        }
        let memory_mb = if self.pack.auto {
            ram::pick(self.machine, ram::Policy::default()).heap
        } else {
            self.pack.manual_mb
        };
        let request = CreateProfileRequest {
            name,
            loader: self.pack.loader.clone(),
            game_version: mc,
            memory_mb,
        };
        self.pack.creating = true;
        self.error = false;
        self.status = "Creating your pack...".into();
        let tx = self.pack.tx.clone();
        self.runtime.spawn(async move {
            let result = tokio::task::spawn_blocking(move || create_blocking(request, pin))
                .await
                .unwrap_or_else(|_| Err("Creating the pack ended unexpectedly. Try again.".into()));
            let _ = tx.send(Event::Created(result.map(Box::new))).await;
        });
        cx.notify();
    }

    // ---- view ---------------------------------------------------------------

    fn pack_chip(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        selected: bool,
        enabled: bool,
        op: Op,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .tab_index(0)
            .tab_stop(enabled)
            .h(px(36.))
            .px_4()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .border_1()
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .border_color(rgb(if selected { LIME } else { EDGE }))
            .bg(rgb(if selected { LIME } else { PANEL }))
            .text_color(rgb(if selected {
                BG
            } else if enabled {
                TEXT
            } else {
                MUTED
            }))
            .focus(|d| d.border_color(rgb(LIME)))
            .when(!enabled, |d| d.opacity(0.55))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .when(!selected, |d| d.hover(|d| d.bg(rgb(SELECT))))
            })
            .on_key_down(cx.listener({
                let op = op.clone();
                move |app, e: &KeyDownEvent, w, cx| {
                    if enabled && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                        app.pack_op(op.clone(), w, cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .on_click(cx.listener(move |app, _, w, cx| {
                if enabled {
                    app.pack_op(op.clone(), w, cx);
                }
            }))
            .child(label.into())
    }
    fn pack_section(&self, label: &str) -> Div {
        div().flex().flex_col().gap_2().child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.to_owned()),
        )
    }
    fn pack_note(&self, text: impl Into<SharedString>, color: u32) -> Div {
        div()
            .text_sm()
            .line_height(relative(1.6))
            .text_color(rgb(color))
            .child(text.into())
    }
    fn pack_picker_row(
        &self,
        id: impl Into<ElementId>,
        text: String,
        hint: Option<&str>,
        open: bool,
        op: Op,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let key = op.clone();
        div()
            .id(id)
            .tab_index(0)
            .h(px(44.))
            .px_4()
            .flex()
            .items_center()
            .justify_between()
            .rounded_lg()
            .border_1()
            .border_color(rgb(if open { LIME } else { EDGE }))
            .bg(rgb(PANEL))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(SELECT)))
            .focus(|d| d.border_color(rgb(LIME)))
            .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    app.pack_op(key.clone(), w, cx);
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(move |app, _, w, cx| app.pack_op(op.clone(), w, cx)))
            .child(div().child(text))
            .child(div().text_sm().text_color(rgb(MUTED)).child(format!(
                "{}{}",
                hint.map(|h| format!("{h}  ")).unwrap_or_default(),
                if open { "Close" } else { "Change" }
            )))
    }
    pub fn pack_form(&self, cx: &mut Context<Self>) -> Div {
        let p = &self.pack;
        let mut form = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.pack_section("Pack name").child(p.name.clone()));

        // Minecraft version
        let mut mc = self.pack_section("Minecraft version");
        match &p.versions {
            Load::Loading => mc = mc.child(self.pack_note("Loading Minecraft versions...", MUTED)),
            Load::Failed(e) => {
                mc = mc
                    .child(self.pack_note(
                        format!("Could not load Minecraft versions. Check your connection. {e}"),
                        RED,
                    ))
                    .child(div().flex().child(self.pack_chip(
                        "pack-retry",
                        "Try again",
                        false,
                        true,
                        Op::Retry,
                        cx,
                    )))
            }
            Load::Ready(all) => {
                let id = p.mc.clone().unwrap_or_default();
                let hint = (id == p.latest).then_some("Latest release");
                mc = mc.child(self.pack_picker_row(
                    "pack-mc",
                    id,
                    hint,
                    p.mc_open,
                    Op::ToggleMc,
                    cx,
                ));
                if p.mc_open {
                    let query = p.search.read(cx).content.to_string();
                    let shown = filter_versions(all, p.snapshots, &query);
                    let total = shown.len();
                    let rows: Vec<_> = shown
                        .into_iter()
                        .take(80)
                        .map(|v| {
                            let selected = p.mc.as_deref() == Some(v.id.as_str());
                            let hint = if v.id == p.latest {
                                " · latest release"
                            } else if !v.release {
                                " · snapshot"
                            } else {
                                ""
                            };
                            div()
                                .id(SharedString::from(format!("mc-{}", v.id)))
                                .h(px(36.))
                                .px_3()
                                .flex()
                                .items_center()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .rounded_md()
                                .text_color(rgb(if selected { LIME } else { TEXT }))
                                .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .hover(|d| d.bg(rgb(SELECT)))
                                .on_click({
                                    let id = v.id.clone();
                                    cx.listener(move |app, _, w, cx| {
                                        app.pack_op(Op::PickMc(id.clone()), w, cx)
                                    })
                                })
                                .child(format!("{}{}", v.id, hint))
                        })
                        .collect();
                    mc = mc
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .items_center()
                                .child(div().flex_1().child(p.search.clone()))
                                .child(self.pack_chip(
                                    "pack-snap",
                                    if p.snapshots {
                                        "Snapshots on"
                                    } else {
                                        "Snapshots off"
                                    },
                                    p.snapshots,
                                    true,
                                    Op::Snapshots,
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .id("pack-mc-list")
                                .max_h(px(220.))
                                .overflow_y_scroll()
                                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                                .flex()
                                .flex_col()
                                .rounded_lg()
                                .border_1()
                                .border_color(rgb(EDGE))
                                .p_1()
                                .children(rows)
                                .when(total == 0, |d| {
                                    d.child(
                                        div()
                                            .p_3()
                                            .text_color(rgb(MUTED))
                                            .child("No matching versions"),
                                    )
                                }),
                        );
                    if total > 80 {
                        mc =
                            mc.child(self.pack_note(
                                "Showing the newest 80. Type to narrow the list.",
                                MUTED,
                            ));
                    }
                }
            }
        }
        form = form.child(mc);

        // Loader
        let mut loader = self.pack_section("Mod loader");
        let chips: Vec<_> = LOADERS
            .iter()
            .map(|(label, l)| {
                let enabled = p.supported(l);
                self.pack_chip(
                    SharedString::from(format!("loader-{label}")),
                    *label,
                    p.loader == *l,
                    enabled,
                    Op::Loader(l.clone()),
                    cx,
                )
            })
            .collect();
        loader = loader.child(div().flex().flex_wrap().gap_2().children(chips));
        if p.mc.is_some() {
            let waiting = p.loaders.iter().any(|l| matches!(l, Load::Loading));
            let failed = p.loaders.iter().any(|l| matches!(l, Load::Failed(_)));
            if waiting {
                loader = loader
                    .child(self.pack_note("Checking which loaders support this version...", MUTED));
            } else if failed {
                loader = loader
                    .child(self.pack_note("Some loaders could not be checked and are unavailable. Check your connection.", RED))
                    .child(div().flex().child(self.pack_chip("pack-retry-loaders", "Try again", false, true, Op::Retry, cx)));
            } else {
                let off: Vec<&str> = LOADERS
                    .iter()
                    .filter(|(_, l)| !p.supported(l))
                    .map(|(n, _)| *n)
                    .collect();
                if !off.is_empty() {
                    loader = loader.child(self.pack_note(
                        format!(
                            "Not available for this Minecraft version: {}",
                            off.join(", ")
                        ),
                        MUTED,
                    ));
                }
            }
        }
        if p.loader != ModLoader::Vanilla
            && !matches!(p.loaders.get(slot(&p.loader)), Some(Load::Loading))
        {
            if let Err(message) = p.pin() {
                loader = loader.child(self.pack_note(message, RED));
            }
        }
        if p.loader != ModLoader::Vanilla && p.supported(&p.loader) {
            let versions = p.loader_versions();
            let current = p.loader_version.as_ref().unwrap_or(&versions[0]);
            let hint = (versions.first() == Some(current)).then_some("Recommended");
            loader = loader.child(self.pack_picker_row(
                "pack-lv",
                format!("{} {}", crate::model::loader(&p.loader), current),
                hint,
                p.loader_open,
                Op::ToggleLoaderVersion,
                cx,
            ));
            if p.loader_open {
                let rows: Vec<_> = versions
                    .iter()
                    .take(60)
                    .enumerate()
                    .map(|(i, v)| {
                        let selected = current == v;
                        div()
                            .id(SharedString::from(format!("lv-{v}")))
                            .h(px(36.))
                            .px_3()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .rounded_md()
                            .text_color(rgb(if selected { LIME } else { TEXT }))
                            .hover(|d| d.bg(rgb(SELECT)))
                            .on_click({
                                let v = v.clone();
                                cx.listener(move |app, _, w, cx| {
                                    app.pack_op(Op::PickLoaderVersion(v.clone()), w, cx)
                                })
                            })
                            .child(if i == 0 {
                                format!("{v} · recommended")
                            } else {
                                v.clone()
                            })
                    })
                    .collect();
                loader = loader.child(
                    div()
                        .id("pack-lv-list")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_1()
                        .children(rows),
                );
            }
        }
        form = form.child(loader);

        // Memory
        let auto = ram::pick(self.machine, ram::Policy::default());
        let mut memory = self.pack_section("Memory").child(
            div()
                .flex()
                .gap_2()
                .child(self.pack_chip("ram-auto", "Automatic", p.auto, true, Op::Auto, cx))
                .child(self.pack_chip("ram-manual", "Manual", !p.auto, true, Op::Manual, cx)),
        );
        if p.auto {
            memory = memory.child(self.pack_note(
                format!(
                    "Automatic ({} GB recommended for your PC)",
                    ram::gb(auto.heap)
                ),
                MUTED,
            ));
            if let Some(w) = auto.warning {
                memory = memory.child(self.pack_note(w, RED));
            }
        } else {
            let max = manual_max(self.machine.total);
            let value = p.manual_mb.clamp(512, max);
            let proportion = ((value - 512) as f32 / (max - 512) as f32).clamp(0., 1.);
            let record = p.bounds.clone();
            let click = p.bounds.clone();
            let drag = p.bounds.clone();
            let at = move |x: Pixels, b: Bounds<Pixels>| -> Option<u32> {
                (b.size.width > px(0.)).then(|| {
                    let f = ((x - b.origin.x) / b.size.width).clamp(0., 1.);
                    (512. + f * (max - 512) as f32) as u32 / 256 * 256
                })
            };
            memory = memory
                .child(
                    div()
                        .on_children_prepainted(move |b, _, _| {
                            if let Some(b) = b.first() {
                                record.set(*b);
                            }
                        })
                        .id("pack-ram-slider")
                        .tab_index(0)
                        .h(px(32.))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |app, e: &MouseDownEvent, w, cx| {
                                if let Some(mb) = at(e.position.x, click.get()) {
                                    app.pack_op(Op::SetMb(mb), w, cx);
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(move |app, e: &MouseMoveEvent, w, cx| {
                            if e.pressed_button == Some(MouseButton::Left) {
                                if let Some(mb) = at(e.position.x, drag.get()) {
                                    app.pack_op(Op::SetMb(mb), w, cx);
                                }
                            }
                        }))
                        .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                            let cur = app.pack.manual_mb;
                            match e.keystroke.key.as_str() {
                                "left" => app.pack_op(Op::SetMb(cur.saturating_sub(256)), w, cx),
                                "right" => app.pack_op(Op::SetMb(cur + 256), w, cx),
                                _ => {}
                            }
                        }))
                        .child(
                            div()
                                .relative()
                                .h(px(6.))
                                .w_full()
                                .rounded_full()
                                .bg(rgb(EDGE))
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(proportion))
                                        .rounded_full()
                                        .bg(rgb(LIME)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left(relative(proportion))
                                        .top(px(-5.))
                                        .size(px(16.))
                                        .rounded_full()
                                        .bg(rgb(LIME)),
                                ),
                        ),
                )
                .child(self.pack_note(
                    format!(
                        "{} GB. Drag the slider or use the arrow keys.",
                        ram::gb(value)
                    ),
                    MUTED,
                ));
            if value > auto.heap.max(4096)
                && self.machine.total > 0
                && value > self.machine.total.saturating_sub(3072)
            {
                memory = memory.child(self.pack_note(
                    "This leaves little memory for Windows and your other apps.",
                    RED,
                ));
            }
        }
        form.child(memory)
    }
}

fn pack_name(input: &str) -> Option<String> {
    let name = input.trim();
    (!name.is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_name_limits_characters_instead_of_utf8_bytes() {
        assert_eq!(pack_name("  Cozy 世界  ").as_deref(), Some("Cozy 世界"));
        assert!(pack_name(&"界".repeat(128)).is_some());
        assert!(pack_name(&"a".repeat(129)).is_none());
        assert!(pack_name("   ").is_none());
        assert!(pack_name("a\nb").is_none());
    }
    use core::prelude::v1::test;
    #[test]
    fn maven_parsing_and_forge_lists() {
        let xml = "<versions><version>1.20.1-47.4.9</version><version>1.20.1-47.4.10</version><version>1.21-51.0.1</version></versions>";
        assert_eq!(maven_versions(xml).len(), 3);
        let promos = serde_json::json!({"promos": {"1.20.1-recommended": "47.4.9", "1.20.1-latest": "47.4.10"}});
        assert_eq!(
            forge_list(xml, &promos, "1.20.1"),
            vec!["47.4.9", "47.4.10"]
        );
        assert!(forge_list(xml, &promos, "1.19").is_empty());
    }
    #[test]
    fn neoforge_mapping_follows_documented_scheme() {
        let m = |s| neoforge_match(s);
        assert_eq!(m("1.21.1"), Some(("21.1.".into(), None)));
        assert_eq!(m("1.21"), Some(("21.0.".into(), None)));
        assert_eq!(m("1.21.11"), Some(("21.11.".into(), None)));
        assert_eq!(m("26.1"), Some(("26.1.0.".into(), None)));
        assert_eq!(m("26.1.2"), Some(("26.1.2.".into(), None)));
        assert_eq!(m("26.3"), Some(("26.3.0.".into(), None)));
        assert_eq!(
            m("26.1-snapshot-3"),
            Some(("26.1.0.".into(), Some("+snapshot-3".into())))
        );
        assert_eq!(
            m("26.1-pre-3"),
            Some(("26.1.0.".into(), Some("+pre-3".into())))
        );
        assert_eq!(m("24w14a"), None);
        assert_eq!(m("garbage"), None);
    }
    #[test]
    fn neoforge_lists_use_real_version_shapes() {
        let xml = "<v><version>21.1.1</version><version>21.1.2</version><version>21.1.3-beta</version><version>21.0.5</version><version>26.1.0.0-alpha.3+snapshot-1</version><version>26.1.0.1-beta</version><version>26.1.0.8-beta</version><version>26.1.2.4</version><version>26.3.0.119</version></v>";
        assert_eq!(
            neoforge_list(xml, "1.21.1"),
            vec!["21.1.2", "21.1.1", "21.1.3-beta"]
        );
        assert_eq!(
            neoforge_list(xml, "26.1"),
            vec!["26.1.0.8-beta", "26.1.0.1-beta"]
        );
        assert_eq!(neoforge_list(xml, "26.1.2"), vec!["26.1.2.4"]);
        assert_eq!(neoforge_list(xml, "26.3"), vec!["26.3.0.119"]);
        assert_eq!(
            neoforge_list(xml, "26.1-snapshot-1"),
            vec!["26.1.0.0-alpha.3+snapshot-1"]
        );
        assert!(neoforge_list(xml, "26.1-snapshot-2").is_empty());
        assert!(neoforge_list(xml, "1.19").is_empty());
        assert!(neoforge_list(xml, "24w14a").is_empty());
    }
    /// Real network check, bounded to one metadata request. Run with --ignored.
    #[test]
    #[ignore]
    fn live_neoforge_metadata_matches_documented_scheme() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let xml = rt.block_on(async {
            let c = client().unwrap();
            get_text(
                &c,
                "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml",
            )
            .await
            .unwrap()
        });
        assert!(!neoforge_list(&xml, "1.21.1").is_empty());
        assert!(!neoforge_list(&xml, "26.3").is_empty());
        assert!(neoforge_list(&xml, "1.19.4").is_empty());
    }
    #[test]
    fn meta_lists_put_stable_first() {
        let j = serde_json::json!([{"loader":{"version":"0.20.0-beta","stable":false}},{"loader":{"version":"0.19.2","stable":true}}]);
        assert_eq!(meta_list(&j, true), vec!["0.19.2", "0.20.0-beta"]);
        assert_eq!(meta_list(&j, false), vec!["0.19.2", "0.20.0-beta"]);
        assert!(meta_list(&serde_json::json!([]), true).is_empty());
    }
    #[test]
    fn version_filter_hides_snapshots_and_searches() {
        let all = vec![
            McVersion {
                id: "26w01a".into(),
                release: false,
            },
            McVersion {
                id: "1.21.1".into(),
                release: true,
            },
        ];
        assert_eq!(filter_versions(&all, false, "").len(), 1);
        assert_eq!(filter_versions(&all, true, "26w").len(), 1);
        assert!(filter_versions(&all, true, "zzz").is_empty());
    }
    #[test]
    fn loader_retries_preserve_explicit_pins_and_block_unavailable_versions() {
        let loader = ModLoader::Fabric;
        let versions = vec!["0.18.1".into(), "0.16.10".into()];
        let picked = Some("0.16.10");
        assert_eq!(loader_pin(&loader, &versions, None), Ok(Some("0.18.1")));
        assert!(loader_pin(&loader, &[], picked).is_err());
        assert_eq!(loader_pin(&loader, &versions, picked), Ok(picked));
        assert!(loader_pin(&loader, &versions[..1], picked).is_err());
        assert_eq!(loader_pin(&ModLoader::Vanilla, &[], None), Ok(None));
    }
    #[test]
    fn slider_range_tracks_machine() {
        assert_eq!(manual_max(0), 4096);
        assert_eq!(manual_max(32768), 32768);
        assert_eq!(manual_max(65536), 32768);
    }
}
