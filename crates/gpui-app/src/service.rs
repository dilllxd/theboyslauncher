#[path = "preparation.rs"]
mod preparation;

use anyhow::{bail, ensure, Context, Result};
use launcher_core as core;
use shared::*;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::net::TcpListener;
mod callback;

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct PreparationRecipe {
    loader: Option<String>,
    files: Option<DownloadPlan>,
    store: Option<(
        crate::store::Pack,
        crate::ram::Policy,
        Vec<crate::mod_options::Mod>,
    )>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    discovery_origin: Option<(String, String)>,
    pending: bool,
}

#[derive(Default)]
struct RecipeSnapshot {
    origins: std::collections::HashMap<String, (String, String)>,
    pending: Vec<String>,
}

fn collect_recipes(
    profiles: &[ProfileSummary],
    mut read_recipe: impl FnMut(&str) -> Result<Option<PreparationRecipe>>,
) -> RecipeSnapshot {
    let mut snapshot = RecipeSnapshot::default();
    for profile in profiles {
        let id = &profile.id;
        match read_recipe(id) {
            Ok(Some(recipe)) => {
                if let Some(origin) = recipe.discovery_origin {
                    snapshot.origins.insert(id.clone(), origin);
                }
                if recipe.pending {
                    snapshot.pending.push(id.clone());
                }
            }
            Ok(None) => {}
            // A damaged recipe must not expose Play as ready.
            Err(_) => snapshot.pending.push(id.clone()),
        }
    }
    snapshot
}

#[derive(Clone)]
enum InstallSource {
    Store(crate::store::Pack, bool),
    Provider(DiscoverModpackSearchResult),
    Import(Arc<core::imports::FullImportPlan>),
    OptionalMod(ProfileSummary, String),
}

pub enum Command {
    StoreInstall(crate::store::Pack, bool),
    StoreCheckUpdates(crate::store::Pack),
    Edit(UpdateProfileRequest, crate::ram::Policy),
    Duplicate(ProfileSummary),
    Delete(ProfileSummary),
    ModToggle(String, String),
    ModRemove(String, String),
    ModAdd(String, PathBuf),
    Icon(String, PathBuf),
    Refresh,
    Search(String, String),
    Install(DiscoverModpackSearchResult),
    Prepare(ProfileSummary),
    Play(ProfileSummary),
    Login,
    AccountSwitch(String),
    AccountRemove(String),
    ImportScan,
    ImportCheck(Vec<launcher_core::imports::ImportSource>),
    ImportRun(Vec<launcher_core::imports::FullImportPlan>),
}
pub enum Message {
    PackDetails(std::collections::HashMap<String, crate::library::PackDetails>),
    Artwork(String, crate::library::PackDetails),
    ProfileEdited(ProfileSummary, crate::ram::Policy),
    ModsChanged(String),
    Mods(String, u64, Result<Vec<crate::library::ModFile>, String>),
    ImportFound(Vec<launcher_core::imports::ImportSource>),
    ImportPlans(crate::import_ui::Plans),
    UpdateTick,
    GameTick,
    LogShared(Result<String, String>),
    PreparationStarted(String),
    Preparation(String, String, Option<u8>, bool),
    PendingPreparations(Vec<String>),
    InstallQueued(ProfileSummary),
    InstallRegistered(String, ProfileSummary),
    CachedCatalog(Vec<crate::store::Pack>),
    Catalog(Option<Vec<crate::store::Pack>>),
    StoreChecked(crate::store::Pack, bool),
    StoreUpdateBlocked(crate::store::Pack),
    Progress(String, Option<u8>),
    AuthUrl(String),
    Snapshot(Vec<ProfileSummary>, LauncherSettings, Option<String>),
    DiscoveryOrigins(std::collections::HashMap<String, (String, String)>),
    Search(Vec<DiscoverModpackSearchResult>),
    Accounts(Vec<crate::account_switcher::AccountView>),
    AccountHeads(Vec<(String, Vec<u32>)>),
    Done(Result<String, String>),
}
// Fractions describe preparation phases, not bytes across unrelated manifests.
// Only the owned worker may publish 100, after all phases and persistence succeed.
struct PreparationProgress {
    start: u8,
    end: u8,
    percent: u8,
}
impl Default for PreparationProgress {
    fn default() -> Self {
        Self {
            start: 0,
            end: 10,
            percent: 0,
        }
    }
}
impl PreparationProgress {
    fn phase(&mut self, start: u8, end: u8) {
        self.start = start.min(99);
        self.end = end.clamp(self.start, 99);
        self.percent = self.percent.max(self.start);
    }
    fn report(&mut self, percent: Option<u8>) -> u8 {
        if let Some(percent) = percent {
            let scaled =
                self.start as u16 + (self.end - self.start) as u16 * percent.min(100) as u16 / 100;
            self.percent = self.percent.max(scaled as u8).min(99);
        }
        self.percent
    }
}

#[derive(Clone)]
pub struct Service {
    pub processes: Arc<core::ProcessRegistry>,
    tx: SyncSender<Message>,
    stopping: Arc<AtomicBool>,
    preparations: Arc<preparation::Jobs>,
    job_start: Arc<std::sync::Mutex<()>>,
    profile_messages: Arc<std::sync::Mutex<()>>,
    cancellation: Arc<std::sync::Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>>,
    preparation_io: Arc<tokio::sync::Mutex<()>>,
    launch_lock: Arc<tokio::sync::Mutex<()>>,
    account_lock: Arc<tokio::sync::Mutex<()>>,
    install_sources: Arc<std::sync::Mutex<std::collections::HashMap<String, InstallSource>>>,
    progress_profile: Option<String>,
    progress_state: Arc<std::sync::Mutex<PreparationProgress>>,
    cancelled: Arc<AtomicBool>,
}
fn operation_error(error: &anyhow::Error) -> String {
    use std::io::ErrorKind;
    if let Some(io) = error.downcast_ref::<std::io::Error>() {
        match io.kind() {
            ErrorKind::StorageFull => return "There isn’t enough space. Free up space and try again.".into(),
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => return "The launcher can’t access a file it needs. Check your folder permissions and try again.".into(),
            _ => {}
        }
    }
    // HTTP errors may include signed URLs. Keep them off the status bar.
    if let Some(http) = error.downcast_ref::<reqwest::Error>() {
        return if http.is_timeout() || http.is_connect() {
            "Couldn’t connect. Check your internet connection and try again.".into()
        } else if http.status() == Some(reqwest::StatusCode::NOT_FOUND) {
            "This file is no longer available. Refresh the pack and try again.".into()
        } else {
            "Couldn’t load the requested data. Try again in a few minutes.".into()
        };
    }
    error.to_string()
}

fn install_error_text(prefix: &str, error: &str) -> String {
    if error == crate::packwiz::CHANGED_WHILE_DOWNLOADING {
        error.to_owned()
    } else {
        format!("{prefix}. {error}")
    }
}
impl Service {
    pub fn new(tx: SyncSender<Message>) -> Self {
        Self {
            tx,
            processes: Arc::new(core::ProcessRegistry::new()),
            stopping: Arc::new(AtomicBool::new(false)),
            preparations: Arc::new(preparation::Jobs::default()),
            job_start: Default::default(),
            profile_messages: Default::default(),
            cancellation: Default::default(),
            preparation_io: Arc::new(tokio::sync::Mutex::new(())),
            launch_lock: Arc::new(tokio::sync::Mutex::new(())),
            account_lock: Arc::new(tokio::sync::Mutex::new(())),
            install_sources: Default::default(),
            progress_profile: None,
            progress_state: Default::default(),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }
    fn note(&self, text: impl Into<String>, percent: Option<u8>) {
        if self.cancelled.load(Ordering::SeqCst) {
            return;
        }
        let text = text.into();
        if let Some(id) = &self.progress_profile {
            let _order = self.job_start.lock().unwrap_or_else(|e| e.into_inner());
            if self.cancelled.load(Ordering::SeqCst) {
                return;
            }
            let percent = Some(
                self.progress_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .report(percent),
            );
            let _ = self
                .tx
                .try_send(Message::Preparation(id.clone(), text, percent, true));
            return;
        }
        let _ = self.tx.try_send(Message::Progress(text, percent));
    }
    fn phase(&self, start: u8, end: u8, text: &str) {
        self.progress_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .phase(start, end);
        self.note(text, None);
    }
    fn send(&self, message: Message) -> Result<()> {
        self.tx.send(message)?;
        Ok(())
    }
    pub async fn run(&self, command: Command) {
        // Error strings from OAuth/HTTP clients may include credentials or callback codes.
        let sensitive = matches!(command, Command::Login);
        let result = self.execute(command).await;
        let result = result.map_err(|e| {
            if e.is::<core::MicrosoftSignInCancelled>() {
                "Microsoft sign-in was cancelled.".to_owned()
            } else if sensitive {
                "Sign-in failed. Check your connection and sign in again.".to_owned()
            } else {
                operation_error(&e)
            }
        });
        let _ = self.send(Message::Done(result));
    }
    async fn execute(&self, command: Command) -> Result<String> {
        match command {
            Command::StoreCheckUpdates(pack) => {
                let installed = core::load_profiles()?
                    .into_iter()
                    .find(|p| p.id == pack.entry.id)
                    .context("This pack is not installed")?;
                let available = crate::store_update::check(&pack, &installed).await?;
                let text = if available {
                    format!("An update is available for {}", installed.name)
                } else {
                    format!("{} is up to date", installed.name)
                };
                self.send(Message::StoreChecked(pack, available))?;
                Ok(text)
            }
            Command::StoreInstall(pack, update) => {
                let existing = core::load_profiles()?
                    .into_iter()
                    .find(|p| p.id == pack.entry.id);
                ensure!(
                    existing.is_some() == update,
                    "This pack's installed state changed. Refresh and try again"
                );
                if let Some(old) = &existing {
                    if let Some(message) = crate::store_update::apply_blocked(
                        &self.processes.list()?,
                        &old.id,
                        &old.name,
                    ) {
                        self.send(Message::StoreUpdateBlocked(pack.clone()))?;
                        bail!("{message}");
                    }
                    self.ensure_mutable(&old.id)?;
                }
                let profile = existing
                    .unwrap_or_else(|| Self::pending_profile(pack.entry.id.clone(), pack.name()));
                let name = profile.name.clone();
                self.queue_install(profile, InstallSource::Store(pack, update))?;
                Ok(format!("Installing {name}"))
            }
            Command::Edit(request, policy) => {
                self.ensure_mutable(&request.id)?;
                // Catch an unwritable memory file before changing the profile.
                let memory = crate::ram::policy_path(&request.id)?;
                ensure!(
                    !memory.is_dir(),
                    "Couldn’t save this pack’s memory setting. Check the pack folder."
                );
                let staged = crate::store::stage_json(&memory, &policy)?;
                // Keep the commit and notification ordered with full library
                // snapshots from background installs, including their RAM data.
                let publish = self
                    .profile_messages
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let p = core::update_profile(request)?;
                if staged.persist(&memory).is_err() {
                    drop(publish);
                    // The profile was already committed. Re-read the actual disk state.
                    self.snapshot()?;
                    bail!("Pack updated, but the memory setting couldn’t be saved. Try again.");
                }
                self.send(Message::ProfileEdited(p, policy))?;
                Ok("Pack settings saved".into())
            }
            Command::Duplicate(p) => {
                self.ensure_mutable(&p.id)?;
                let copy = core::duplicate_profile(DuplicateProfileRequest {
                    id: p.id,
                    name: Some(format!("{} copy", p.name)),
                })?;
                // A duplicate is personal, not a second first-party catalog target.
                let root = crate::library::profile_root(&copy.id)?;
                for name in [
                    ".packwiz-ledger.json",
                    ".store-pack.json",
                    ".pack-mods.json",
                ] {
                    let path = crate::library::child(&root, std::path::Path::new(name))?;
                    if path.is_file() {
                        std::fs::remove_file(path)?;
                    }
                }
                self.snapshot()?;
                Ok("Pack duplicated".into())
            }
            Command::Delete(p) => {
                self.ensure_mutable(&p.id)?;
                crate::library::profile_root(&p.id)?;
                core::delete_profile(DeleteProfileRequest { id: p.id.clone() })?;
                let _ = std::fs::remove_file(self.recipe_path(&p.id)?);
                self.snapshot()?;
                Ok("Pack deleted".into())
            }
            Command::ModToggle(id, name) => {
                let p = core::load_profiles()?
                    .into_iter()
                    .find(|p| p.id == id)
                    .context("Pack not found")?;
                self.ensure_mutable(&p.id)?;
                ensure!(
                    !self.load_recipe(&id)?.is_some_and(|recipe| recipe.pending),
                    "Finish preparing this pack before changing its mods"
                );
                self.queue_install(p.clone(), InstallSource::OptionalMod(p, name))?;
                Ok("Preparing mod change".into())
            }
            Command::ModAdd(id, path) => {
                self.ensure_mutable(&id)?;
                crate::library::add(&id, &path)?;
                self.send(Message::ModsChanged(id))?;
                Ok("Pack changed".into())
            }
            Command::ModRemove(id, name) => {
                self.ensure_mutable(&id)?;
                crate::library::remove(&id, &name)?;
                self.send(Message::ModsChanged(id))?;
                Ok("Mod moved to .removed-mods (recoverable)".into())
            }
            Command::Icon(id, path) => {
                self.ensure_mutable(&id)?;
                crate::library::set_icon(&id, &path)?;
                let root =
                    PathBuf::from(core::prepare_launcher_directories()?.data_dir).join("profiles");
                if let Some(details) = crate::library::details_at(&root, &id) {
                    self.send(Message::Artwork(id, details))?;
                }
                Ok("Pack artwork saved".into())
            }
            Command::ImportScan => {
                let roots = crate::import_ui::default_roots();
                let found = tokio::task::spawn_blocking(move || {
                    launcher_core::imports::scan_sources_in_roots(roots)
                })
                .await??;
                self.send(Message::ImportFound(found))?;
                Ok("Looked for other launchers".into())
            }
            Command::ImportCheck(list) => {
                let dirs = core::prepare_launcher_directories()?;
                let plans = tokio::task::spawn_blocking(move || {
                    let mut used_ids: std::collections::HashSet<String> = core::load_profiles()
                        .map(|p| p.into_iter().map(|p| p.id).collect())
                        .unwrap_or_default();
                    let mut used_dirs: std::collections::HashSet<String> = Default::default();
                    let mut out = Vec::new();
                    for source in list {
                        let base = source.name.clone();
                        let mut n = 1u32;
                        let r = loop {
                            let name = crate::import_ui::numbered_name(&base, n);
                            let r = launcher_core::imports::plan_import(
                                launcher_core::imports::FullImportRequest {
                                    source: source.clone(),
                                    name: name.clone(),
                                    mode: launcher_core::imports::ImportMode::Copy,
                                },
                                &dirs,
                            )
                            .map_err(|e| format!("{e:#}"));
                            match &r {
                                Ok(p)
                                    if (used_ids.contains(&p.profile.id)
                                        || used_dirs.contains(&p.destination_path))
                                        && n < 50 =>
                                {
                                    n += 1
                                }
                                Ok(p) => {
                                    used_ids.insert(p.profile.id.clone());
                                    used_dirs.insert(p.destination_path.clone());
                                    break (name, r);
                                }
                                Err(_) => break (name, r),
                            }
                        };
                        out.push(r);
                    }
                    out
                })
                .await?;
                self.send(Message::ImportPlans(plans))?;
                Ok("Checked. Nothing was copied yet".into())
            }
            Command::ImportRun(plans) => {
                let n = plans.len();
                for plan in plans {
                    self.queue_install(
                        plan.profile.clone(),
                        InstallSource::Import(Arc::new(plan)),
                    )?;
                }
                Ok(format!(
                    "Installing {n} imported packs. Your originals are untouched"
                ))
            }
            Command::Refresh => {
                // Publish local data first. Startup refresh must not block the
                // first frame or turn a temporary outage into a signed-out UI.
                self.snapshot()?;
                let _account = self.account_lock.lock().await;
                let saved = core::load_minecraft_session()?;
                if let Ok(Some(_)) = self.refresh_if_needed(saved.as_ref()).await {
                    self.snapshot()?;
                }
                Ok("Library refreshed".into())
            }
            Command::Search(provider, query) => {
                self.note(format!("Searching {provider}"), None);
                let hits = core::search_discover_modpacks(provider, query, 40).await?;
                let n = hits.len();
                self.send(Message::Search(hits))?;
                Ok(format!("{n} packs found"))
            }
            Command::Prepare(p) => {
                self.ensure_stopped(&p.id)?;
                self.start_preparation(&p)
                    .wait()
                    .await
                    .map_err(anyhow::Error::msg)?;
                Ok(format!("{} is ready", p.name))
            }
            Command::Play(p) => {
                self.play(&p).await?;
                self.snapshot()?;
                Ok(format!("{} is running", p.name))
            }
            Command::Install(hit) => {
                ensure!(
                    hit.install_available,
                    "This provider does not offer an automatic download for this pack"
                );
                let profile =
                    Self::pending_profile(Self::provider_install_id(&hit), hit.title.clone());
                self.queue_install(profile, InstallSource::Provider(hit))?;
                Ok("Installing pack".into())
            }
            Command::Login => {
                let _account = self.account_lock.lock().await;
                self.login().await?;
                self.snapshot()?;
                Ok("Microsoft account connected".into())
            }
            Command::AccountSwitch(id) => {
                let _account = self.account_lock.lock().await;
                let session = core::select_minecraft_account(&id)?;
                let _ = self.current_minecraft_session().await;
                self.snapshot()?;
                Ok(format!("Switched to {}", session.session.username))
            }
            Command::AccountRemove(id) => {
                let _account = self.account_lock.lock().await;
                core::remove_minecraft_account(&id)?;
                self.snapshot()?;
                Ok("Account removed".into())
            }
        }
    }
    fn provider_install_id(hit: &DiscoverModpackSearchResult) -> String {
        use sha2::{Digest, Sha256};
        let key = serde_json::to_vec(&(&hit.provider, &hit.project_id, &hit.latest_version_id))
            .expect("string tuple");
        format!("install-{:x}", Sha256::digest(key))
    }
    fn pending_profile(id: String, name: String) -> ProfileSummary {
        ProfileSummary {
            id,
            name,
            loader: ModLoader::Vanilla,
            game_version: "Preparing".into(),
            installed_pack_version: None,
            last_played: None,
            memory_mb: 4096,
            jvm_args: vec![],
            resolution: None,
            default_server: None,
            java_runtime_override_path: None,
        }
    }
    fn queue_install(&self, profile: ProfileSummary, source: InstallSource) -> Result<()> {
        let queued = profile.clone();
        let retry_source = source.clone();
        self.start_job_initialized(
            &profile,
            || {
                self.install_sources
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(queued.id.clone(), retry_source);
                self.send(Message::InstallQueued(queued))
            },
            move |service| async move {
                match source {
                    InstallSource::Store(pack, update) => {
                        service.install_store(pack, update).await?;
                    }
                    InstallSource::Provider(hit) => {
                        service.install(&hit).await?;
                    }
                    InstallSource::Import(plan) => {
                        service.import_one(&plan).await?;
                    }
                    InstallSource::OptionalMod(profile, name) => {
                        service.phase(0, 99, "Preparing mod change");
                        let root = crate::library::profile_root(&profile.id)?;
                        if !crate::mod_options::toggle_with_progress(
                            &root,
                            &name,
                            |text, percent| {
                                ensure!(
                                    !service.cancelled.load(Ordering::SeqCst)
                                        && !service.stopping.load(Ordering::SeqCst),
                                    "Download cancelled"
                                );
                                service.note(text, percent);
                                Ok(())
                            },
                        )
                        .await?
                        {
                            crate::library::toggle(&profile.id, &name)?;
                        }
                        service.send(Message::ModsChanged(profile.id.clone()))?;
                        service.register_install(&profile)?;
                    }
                }
                Ok(())
            },
        );
        Ok(())
    }
    fn register_install(&self, profile: &ProfileSummary) -> Result<()> {
        if let Some(old) = &self.progress_profile {
            let _order = self.job_start.lock().unwrap_or_else(|e| e.into_inner());
            self.preparations.alias(old, &profile.id);
            self.cancellation
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(profile.id.clone(), self.cancelled.clone());
            self.install_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(old);
            self.send(Message::InstallRegistered(old.clone(), profile.clone()))?;
        }
        self.snapshot()
    }
    pub fn report_install_error(&self, id: &str, error: anyhow::Error) -> Result<()> {
        self.send(Message::Preparation(
            id.into(),
            install_error_text("Installation failed", &operation_error(&error)),
            None,
            false,
        ))
    }
    pub fn retry_install(&self, id: &str) -> Result<()> {
        let source = self
            .install_sources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned();
        if source.is_none() {
            if let Some(profile) = core::load_profiles()?.into_iter().find(|p| p.id == id) {
                self.start_preparation(&profile);
                return Ok(());
            }
        }
        let source = source.context("Refresh the source and start this installation again")?;
        let profile = match &source {
            InstallSource::Store(pack, _) => Self::pending_profile(id.into(), pack.name()),
            InstallSource::Provider(hit) => Self::pending_profile(id.into(), hit.title.clone()),
            InstallSource::Import(plan) => plan.profile.clone(),
            InstallSource::OptionalMod(profile, _) => profile.clone(),
        };
        self.queue_install(profile, source)
    }
    async fn import_one(&self, plan: &core::imports::FullImportPlan) -> Result<()> {
        let dirs = core::prepare_launcher_directories()?;
        self.phase(0, 20, "Copying pack files");
        let mut reported: Option<(String, u8, std::time::Instant)> = None;
        let report = core::imports::execute_import_with_progress(plan, &dirs, |step, percent| {
            ensure!(
                !self.cancelled.load(Ordering::SeqCst) && !self.stopping.load(Ordering::SeqCst),
                "Installation cancelled"
            );
            if reported
                .as_ref()
                .is_none_or(|(old_step, old_percent, time)| {
                    old_step != step
                        || *old_percent != percent
                        || time.elapsed() >= Duration::from_millis(150)
                })
            {
                self.note(step, Some(percent));
                reported = Some((step.into(), percent, std::time::Instant::now()));
            }
            Ok(())
        })
        .await?;
        let root = PathBuf::from(&report.destination_path);
        let mut owned = PendingInstall {
            path: root,
            committed: false,
        };
        ensure!(
            !self.cancelled.load(Ordering::SeqCst),
            "Installation cancelled"
        );
        self.save_recipe(
            &report.profile.id,
            &PreparationRecipe {
                loader: plan.source.loader_version.clone(),
                files: None,
                store: None,
                discovery_origin: None,
                pending: true,
            },
        )?;
        core::persist_installed_pack_profile(report.profile.clone())?;
        owned.commit();
        self.register_install(&report.profile)?;
        self.prepare_recipe(&report.profile).await
    }
    async fn install_store(&self, pack: crate::store::Pack, update: bool) -> Result<String> {
        self.phase(0, 10, "Reading pack information");
        let dirs = core::prepare_launcher_directories()?;
        let mut resolved = crate::packwiz::resolve(&pack, &dirs).await?;
        ensure!(
            !self.cancelled.load(Ordering::SeqCst),
            "Installation cancelled"
        );
        let existing = core::load_profiles()?
            .into_iter()
            .find(|p| p.id == pack.entry.id);
        ensure!(
            existing.is_some() == update,
            if update {
                "This pack is not installed"
            } else {
                "This pack is already installed"
            }
        );
        let mut reservation = None;
        if let Some(old) = existing {
            if let Some(message) =
                crate::store_update::apply_blocked(&self.processes.list()?, &old.id, &old.name)
            {
                self.send(Message::StoreUpdateBlocked(pack.clone()))?;
                bail!("{message}");
            }
            self.ensure_stopped(&old.id)?;
            // Keep personal options while updating source-controlled metadata.
            let game_version = resolved.profile.game_version.clone();
            let loader = resolved.profile.loader.clone();
            let version = resolved.profile.installed_pack_version.clone();
            resolved.profile = old;
            resolved.profile.game_version = game_version;
            resolved.profile.loader = loader;
            resolved.profile.installed_pack_version = version;
            let saved = crate::ram::load(&pack.entry.id);
            resolved.policy.manual_mb = saved.manual_mb;
        } else {
            reservation = Some(self.reserve_profile(&resolved.profile, &dirs)?);
        }
        // Publish the card before starting its owned preparation job. Failed preparation
        // keeps the instance and partial downloads for an explicit retry.
        ensure!(
            !self.cancelled.load(Ordering::SeqCst),
            "Installation cancelled"
        );
        let pack_name = pack.name();
        self.save_recipe(
            &resolved.profile.id,
            &PreparationRecipe {
                loader: resolved.loader_version,
                files: Some(resolved.files),
                store: Some((pack, resolved.policy, resolved.mods)),
                discovery_origin: None,
                pending: true,
            },
        )?;
        core::persist_installed_pack_profile(resolved.profile.clone())?;
        if let Some(r) = &mut reservation {
            r.commit();
        }
        self.register_install(&resolved.profile)?;
        self.prepare_recipe(&resolved.profile).await?;
        self.snapshot()?;
        Ok(format!("{pack_name} is ready"))
    }
    #[cfg(test)]
    fn start_job<F, Fut>(&self, p: &ProfileSummary, work: F) -> Arc<preparation::Job>
    where
        F: FnOnce(Service) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        self.start_job_initialized(p, || Ok(()), work)
    }
    fn start_job_initialized<S, F, Fut>(
        &self,
        p: &ProfileSummary,
        setup: S,
        work: F,
    ) -> Arc<preparation::Job>
    where
        S: FnOnce() -> Result<()>,
        F: FnOnce(Service) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        let _start = self.job_start.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = self.preparations.existing(&p.id).filter(|j| j.active()) {
            return job;
        }
        let initialized =
            setup().and_then(|()| self.send(Message::PreparationStarted(p.id.clone())));
        let mut service = self.clone();
        service.cancelled = Arc::new(AtomicBool::new(false));
        self.cancellation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(p.id.clone(), service.cancelled.clone());
        service.progress_profile = Some(p.id.clone());
        service.progress_state = Default::default();
        let id = p.id.clone();
        self.preparations.start(&p.id, move || async move {
            use futures_util::FutureExt;
            service.note("Preparing pack", None);
            let result = match initialized {
                Ok(()) => {
                    std::panic::AssertUnwindSafe(work(service.clone()))
                        .catch_unwind()
                        .await
                }
                Err(error) => Ok(Err(error)),
            };
            let result = match result {
                Ok(r) => r.map_err(|e| operation_error(&e)),
                Err(_) => Err("Preparation ended unexpectedly. Try Prepare again.".into()),
            };
            let _order = service.job_start.lock().unwrap_or_else(|e| e.into_inner());
            if service.cancelled.load(Ordering::SeqCst) {
                return Err("Installation cancelled. Retry when ready.".into());
            }
            let text = match &result {
                Ok(()) => "Ready to play".to_owned(),
                Err(e) => install_error_text("Preparation failed", e),
            };
            let percent = result.as_ref().ok().map(|_| 100);
            let _ = service.send(Message::Preparation(id, text, percent, false));
            result
        })
    }
    pub fn cancel_preparation(&self, id: &str) {
        let _start = self.job_start.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = self.preparations.existing(id).filter(|j| j.active()) {
            if let Some(flag) = self
                .cancellation
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(id)
            {
                flag.store(true, Ordering::SeqCst);
            }
            job.cancel();
            let _ = self.send(Message::Preparation(
                id.into(),
                "Installation cancelled. Retry when ready.".into(),
                None,
                false,
            ));
        }
    }
    /// Starts account-independent setup without holding the foreground task slot.
    /// Call from the launcher's Tokio runtime after profile and loader pin persistence.
    fn start_preparation(&self, p: &ProfileSummary) -> Arc<preparation::Job> {
        let profile = p.clone();
        self.start_job_initialized(
            p,
            || self.mark_pending(&p.id).map(|_| ()),
            |service| async move { service.prepare_recipe(&profile).await },
        )
    }
    fn mark_pending(&self, id: &str) -> Result<PreparationRecipe> {
        let mut recipe = self.load_recipe(id)?.unwrap_or_default();
        if !recipe.pending {
            recipe.pending = true;
            self.save_recipe(id, &recipe)?;
        }
        Ok(recipe)
    }
    fn recipe_root() -> Result<PathBuf> {
        let dirs = core::prepare_launcher_directories()?;
        let root = PathBuf::from(dirs.data_dir).join("preparations");
        std::fs::create_dir_all(&root)?;
        Ok(root)
    }
    fn recipe_path(&self, id: &str) -> Result<PathBuf> {
        Self::recipe_path_in(&Self::recipe_root()?, id)
    }
    fn recipe_path_in(root: &std::path::Path, id: &str) -> Result<PathBuf> {
        ensure!(crate::store::safe_id(id), "Unsafe pack id");
        // Not under the instance root, where imported archive overrides are untrusted.
        crate::library::child(root, std::path::Path::new(&format!("{id}.json")))
    }
    fn save_recipe(&self, id: &str, recipe: &PreparationRecipe) -> Result<()> {
        crate::store::atomic_json(&self.recipe_path(id)?, recipe)
    }
    fn load_recipe(&self, id: &str) -> Result<Option<PreparationRecipe>> {
        Self::load_recipe_in(&Self::recipe_root()?, id)
    }
    fn load_recipe_in(root: &std::path::Path, id: &str) -> Result<Option<PreparationRecipe>> {
        let path = Self::recipe_path_in(root, id)?;
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(
                serde_json::from_slice(&bytes).context("Pack preparation record is damaged")?,
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    async fn prepare_recipe(&self, p: &ProfileSummary) -> Result<()> {
        let mut recipe = self.mark_pending(&p.id)?;
        self.phase(20, 40, "Preparing pack files");
        if recipe.store.is_none() {
            if let Some(files) = &recipe.files {
                self.downloads(files).await?;
            }
        }
        self.prepare_inner(p, recipe.loader.as_deref()).await?;
        ensure!(
            !self.cancelled.load(Ordering::SeqCst),
            "Installation cancelled"
        );
        if let Some((pack, policy, mods)) = &mut recipe.store {
            let root = crate::library::profile_root(&p.id)?;
            self.phase(90, 99, "Updating pack files");
            let kept = crate::packwiz::apply(
                &root,
                recipe
                    .files
                    .as_ref()
                    .context("Missing pack download plan")?,
                &pack.entry.pack_url,
                p.installed_pack_version.as_deref().unwrap_or_default(),
                |text, percent| {
                    ensure!(
                        !self.stopping.load(Ordering::SeqCst)
                            && !self.cancelled.load(Ordering::SeqCst),
                        "Launcher is closing"
                    );
                    self.note(text, percent);
                    Ok(())
                },
            )
            .await?;
            *policy = crate::ram::with_manifest(&root, *policy);
            let choice = crate::ram::pick(crate::ram::Machine::detect(), *policy);
            let mut tuned = p.clone();
            crate::ram::apply(&mut tuned, &choice);
            core::persist_installed_pack_profile(tuned)?;
            crate::ram::save(&p.id, *policy)?;
            crate::store::atomic_json(
                &crate::library::child(&root, std::path::Path::new(".store-pack.json"))?,
                pack,
            )?;
            crate::mod_options::save(&root, mods)?;
            self.note(
                format!("Pack files ready. {kept} personal files kept."),
                Some(100),
            );
        }
        ensure!(
            !self.cancelled.load(Ordering::SeqCst),
            "Installation cancelled"
        );
        recipe.pending = false;
        self.save_recipe(&p.id, &recipe)?;
        self.snapshot()?;
        Ok(())
    }
    // Caller holds account_lock across load, refresh and save, including account
    // switching/removal. Never refresh a snapshot over a newly selected account.
    async fn current_minecraft_session(&self) -> Result<Option<StoredMinecraftSession>> {
        let saved = core::load_minecraft_session()?;
        Ok(self.refresh_if_needed(saved.as_ref()).await?.or(saved))
    }

    // Return only a replacement session. Startup already published the saved one.
    async fn refresh_if_needed(
        &self,
        saved: Option<&StoredMinecraftSession>,
    ) -> Result<Option<StoredMinecraftSession>> {
        let Some(session) = saved else {
            return Ok(None);
        };
        if !session_needs_refresh(session.expires_at_unix_seconds, now()) {
            return Ok(None);
        }
        match core::refresh_saved_minecraft_session().await {
            Ok(session) => Ok(Some(session)),
            Err(error) => {
                self.log_session_refresh_error(&error, session);
                bail!("{}", session_refresh_error_text(&error));
            }
        }
    }

    fn log_session_refresh_error(&self, error: &anyhow::Error, prior: &StoredMinecraftSession) {
        // Keep the actual failing stage and error, but never credentials. The
        // latest saved copy can contain a rotated token after a downstream error.
        let current = core::load_minecraft_session().ok().flatten();
        let detail = session_refresh_log_detail(error, prior, current.as_ref());
        if let Ok(dirs) = core::prepare_launcher_directories() {
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            if let Ok(mut log) =
                options.open(std::path::Path::new(&dirs.log_dir).join("launcher-auth.log"))
            {
                let _ = writeln!(
                    log,
                    "{} Microsoft session refresh failed: {}",
                    now(),
                    detail
                );
            }
        }
    }

    fn snapshot(&self) -> Result<()> {
        let _publish = self
            .profile_messages
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Rebuild the complete identity map, including an empty map, to clear deleted packs.
        let profiles = core::load_profiles()?;
        let root = Self::recipe_root().ok();
        let RecipeSnapshot {
            origins,
            mut pending,
        } = collect_recipes(&profiles, |id| {
            Self::load_recipe_in(root.as_deref().context("Pack records unavailable")?, id)
        });
        let profiles_root =
            PathBuf::from(core::prepare_launcher_directories()?.data_dir).join("profiles");
        let details = profiles
            .iter()
            .filter_map(|p| {
                crate::library::details_at(&profiles_root, &p.id)
                    .map(|details| (p.id.clone(), details))
            })
            .collect();
        self.send(Message::PackDetails(details))?;
        // Never forward stored sessions or tokens to the UI.
        self.send(Message::Snapshot(
            profiles,
            core::load_settings()?,
            core::load_minecraft_session()?.map(|s| s.session.username),
        ))?;
        self.send(Message::DiscoveryOrigins(origins))?;
        pending.retain(|id| self.preparations.existing(id).is_none());
        self.send(Message::PendingPreparations(pending))?;
        self.send_accounts()?;
        Ok(())
    }
    fn send_accounts(&self) -> Result<()> {
        let list = core::list_minecraft_accounts()?;
        let cache = std::path::PathBuf::from(core::prepare_launcher_directories()?.cache_dir);
        self.send(Message::Accounts(crate::account_switcher::views(
            &cache, &list,
        )))?;
        if tokio::runtime::Handle::try_current().is_ok() {
            let this = self.clone();
            tokio::spawn(async move {
                let heads = crate::account_switcher::fetch_heads(&cache, &list).await;
                if !heads.is_empty() {
                    let _ = this.send(Message::AccountHeads(heads));
                }
            });
        }
        Ok(())
    }
    fn ensure_mutable(&self, id: &str) -> Result<()> {
        ensure!(
            !self.preparations.active(id),
            "This pack is still preparing"
        );
        self.ensure_stopped(id)
    }
    fn ensure_stopped(&self, id: &str) -> Result<()> {
        ensure!(
            !self
                .processes
                .list()?
                .iter()
                .any(|x| crate::store_update::owns_running_process(x, id)),
            "Close Minecraft before changing this pack"
        );
        Ok(())
    }
    async fn downloads(&self, plan: &DownloadPlan) -> Result<()> {
        let log = core::LauncherEventLog::new();
        core::execute_download_plan_with_event_callback(plan, |event| {
            ensure!(
                !self.stopping.load(Ordering::SeqCst) && !self.cancelled.load(Ordering::SeqCst),
                "Launcher is closing"
            );
            let percent = event.progress_percent;
            // Core normalizes raw artifact events into player-facing categories.
            let rows = log.record_event(event)?;
            if let Some(row) = rows.last() {
                self.note(row.message.clone(), percent);
            }
            Ok(())
        })
        .await?;
        Ok(())
    }
    async fn java(&self, p: &ProfileSummary, dirs: &LauncherDirectories) -> Result<()> {
        let settings = core::load_settings()?;
        if p.java_runtime_override_path.is_some() || settings.java_runtime_override_path.is_some() {
            return Ok(());
        }
        let required = core::required_java_major_for_minecraft(&p.game_version);
        let ready =
            || core::select_java_runtime(&core::discover_java_runtimes(), required).is_some();
        if ready() {
            return Ok(());
        }
        self.note("Preparing a compatible Java runtime", None);
        let entry = core::fetch_recommended_java_runtime_manifest()
            .await?
            .into_iter()
            .filter(|j| compatible_platform(&j.platform))
            .filter(|j| {
                j.major_version == required || (required != 8 && j.major_version >= required)
            })
            .min_by_key(|j| j.major_version)
            .with_context(||format!("Install Java {required} and retry, or open Edit pack → Advanced → Java location."))?;
        let request = core::java_runtime_request_from_manifest_entry(&entry);
        let plan = core::build_managed_java_runtime_download_plan(request, dirs)?;
        self.downloads(&plan).await?;
        core::execute_managed_java_runtime_install(&plan)?;
        ensure!(
            ready(),
            "Java didn't start after installation. Retry the download."
        );
        Ok(())
    }
    async fn prepare_inner(&self, p: &ProfileSummary, loader_version: Option<&str>) -> Result<()> {
        // Core caches and Java installs are shared across profiles. Serialize cache mutation
        // instead of racing atomic metadata/native extraction between different pack jobs.
        let _cache = self.preparation_io.lock().await;
        ensure!(
            !self.stopping.load(Ordering::SeqCst) && !self.cancelled.load(Ordering::SeqCst),
            "Launcher is closing"
        );
        let dirs = core::prepare_launcher_directories()?;
        self.phase(40, 55, "Checking Java runtime");
        self.java(p, &dirs).await?;
        self.phase(55, 75, "Preparing Minecraft");
        let vanilla = core::build_vanilla_download_plan(Some(&p.game_version), &dirs).await?;
        self.downloads(&vanilla).await?;
        core::extract_native_libraries_from_download_plan(&vanilla)?;
        if p.loader != ModLoader::Vanilla {
            self.phase(75, 82, "Preparing mod loader");
            let loader = core::build_modloader_download_plan_for_profile_with_loader_version(
                p,
                loader_version,
                &dirs,
            )?;
            self.downloads(&loader).await?;
            core::extract_modloader_installer_metadata_for_profile(p, &loader, &dirs)?;
            if let Some(deps) =
                core::build_modloader_dependency_download_plan_for_profile(p, &dirs)?
            {
                self.phase(82, 87, "Downloading mod loader files");
                self.downloads(&deps).await?;
            }
            self.phase(87, 90, "Finishing mod loader setup");
            core::execute_modloader_installer_processors_for_profile_with_event_callback(
                p,
                &core::load_settings()?,
                &dirs,
                |e| {
                    ensure!(
                        !self.cancelled.load(Ordering::SeqCst),
                        "Installation cancelled"
                    );
                    self.note(e.message, e.progress_percent);
                    Ok(())
                },
            )?;
        }
        Ok(())
    }
    async fn play(&self, original: &ProfileSummary) -> Result<()> {
        let _launch = self.launch_lock.lock().await;
        self.ensure_stopped(&original.id)?;
        ensure!(
            core::load_minecraft_session()?.is_some(),
            "Sign in with Microsoft at the bottom left to play"
        );
        if self.preparations.existing(&original.id).is_none()
            && self.load_recipe(&original.id)?.is_some_and(|r| r.pending)
        {
            self.start_preparation(original);
        }
        if let Some(job) = self.preparations.existing(&original.id) {
            self.note("Waiting for pack preparation", None);
            job.wait().await.map_err(anyhow::Error::msg)?;
        }
        let mut tuned = core::load_profiles()?
            .into_iter()
            .find(|p| p.id == original.id)
            .context("Pack not found")?;
        let choice = crate::ram::pick(
            crate::ram::Machine::detect(),
            crate::ram::load(&original.id),
        );
        if let Some(warning) = &choice.warning {
            self.note(warning, None);
        }
        crate::ram::apply(&mut tuned, &choice);
        core::persist_installed_pack_profile(tuned.clone())?;
        let p = &tuned;
        let mut settings = core::load_settings()?;
        settings.min_memory_mb = choice.initial;
        settings.max_memory_mb = choice.heap;
        let dirs = core::prepare_launcher_directories()?;
        let _account = self.account_lock.lock().await;
        let saved = self.current_minecraft_session().await?;
        let plan = || -> Result<LaunchPlan> {
            match &saved {
                Some(s) => {
                    core::build_stored_authenticated_launch_plan(&p.id, &settings, &dirs, s, None)
                }
                None => bail!("Sign in with Microsoft at the bottom left to play"),
            }
        };
        // Fully cached instances launch without network access.
        let spec = match plan().and_then(|p| core::build_process_command_spec(&p)) {
            Ok(spec) => spec,
            Err(_) => {
                self.start_preparation(p)
                    .wait()
                    .await
                    .map_err(anyhow::Error::msg)?;
                core::build_process_command_spec(&plan()?)?
            }
        };
        self.note("Starting game", None);
        ensure!(
            !self.stopping.load(Ordering::SeqCst) && !self.cancelled.load(Ordering::SeqCst),
            "Launcher is closing"
        );
        let child = self.processes.spawn(spec)?;
        if self.stopping.load(Ordering::SeqCst) {
            let _ = self.processes.stop(child.id);
            bail!("Launcher is closing");
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let running = self
            .processes
            .list()?
            .iter()
            .any(|x| x.id == child.id && x.state == ManagedProcessState::Running);
        ensure!(
            running,
            "Minecraft closed during startup. Check Java and pack settings."
        );
        core::mark_profile_launched(&p.id)?;
        Ok(())
    }
    async fn install(&self, hit: &DiscoverModpackSearchResult) -> Result<()> {
        let dirs = core::prepare_launcher_directories()?;
        self.note("Resolving pack archive", None);
        let (archive, download) = if hit.provider == "modrinth" {
            let resolved = match &hit.latest_version_id {
                Some(version) => {
                    core::resolve_modrinth_modpack_archive_version(&hit.project_id, version).await?
                }
                None => core::resolve_modrinth_modpack_archive(&hit.project_id).await?,
            };
            // Do not trust a provider-supplied filename as a filesystem path.
            let path = PathBuf::from(&dirs.cache_dir)
                .join("tui-downloads")
                .join(format!("{}.mrpack", uuid::Uuid::new_v4()));
            let item = DownloadItem {
                id: "tui-pack-archive".into(),
                kind: DownloadKind::PackFile,
                url: resolved.url,
                size: resolved.size,
                destination: path.to_string_lossy().into_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
            };
            (
                path,
                DownloadPlan {
                    version_id: resolved.version_id,
                    items: vec![item],
                },
            )
        } else if hit.provider == "curseforge" {
            let plan = core::fetch_curseforge_modpack_download_plan(
                &InstallDiscoveredModpackRequest {
                    provider: hit.provider.clone(),
                    project_id: hit.project_id.clone(),
                    version_id: hit.latest_version_id.clone(),
                    name: Some(hit.title.clone()),
                },
                &dirs,
            )
            .await?;
            (plan.archive_path, plan.archive_download_plan)
        } else {
            bail!("Only Modrinth and CurseForge installs are supported in the TUI");
        };
        let _archive_guard = PendingArchive(archive.clone());
        self.phase(0, 10, "Downloading pack archive");
        self.downloads(&download).await?;
        self.install_archive(
            &archive,
            &hit.title,
            Some((hit.provider.clone(), hit.project_id.clone())),
        )
        .await?;
        Ok(())
    }
    async fn install_archive(
        &self,
        archive: &std::path::Path,
        title: &str,
        discovery_origin: Option<(String, String)>,
    ) -> Result<()> {
        let dirs = core::prepare_launcher_directories()?;
        self.phase(10, 20, "Extracting pack files");
        // Validate the planned ID before extracting anything. Never overwrite an existing instance.
        let mut reservation;
        let (p, loader, files) = if core::modpack_archive_contains_modrinth_index(archive)? {
            let plan =
                core::build_modrinth_modpack_archive_install_plan(archive, Some(title), &dirs)?;
            reservation = self.reserve_profile(&plan.profile, &dirs)?;
            core::extract_modrinth_modpack_archive(archive, &plan, &dirs)?;
            (plan.profile, plan.loader_version, plan.file_download_plan)
        } else {
            let plan =
                core::build_curseforge_modpack_archive_install_plan(archive, Some(title), &dirs)?;
            reservation = self.reserve_profile(&plan.profile, &dirs)?;
            let files =
                core::resolve_curseforge_modpack_mod_download_plan(archive, &plan, &dirs).await?;
            core::extract_curseforge_modpack_archive(archive, &plan, &dirs)?;
            (plan.profile, plan.loader_version, files)
        };
        ensure!(
            !self.cancelled.load(Ordering::SeqCst),
            "Installation cancelled"
        );
        self.save_recipe(
            &p.id,
            &PreparationRecipe {
                loader,
                files: Some(files),
                store: None,
                discovery_origin,
                pending: true,
            },
        )?;
        core::persist_installed_pack_profile(p.clone())?;
        reservation.commit();
        if self.progress_profile.is_some() {
            self.register_install(&p)?;
            self.prepare_recipe(&p).await?;
        } else {
            self.start_preparation(&p);
            self.snapshot()?;
        }
        Ok(())
    }
    fn reserve_profile(
        &self,
        p: &ProfileSummary,
        dirs: &LauncherDirectories,
    ) -> Result<PendingInstall> {
        ensure!(
            !core::load_profiles()?.iter().any(|x| x.id == p.id),
            "A pack with this name already exists"
        );
        let root = PathBuf::from(&dirs.data_dir).join("profiles");
        std::fs::create_dir_all(&root)?;
        let path = root.join(&p.id);
        std::fs::create_dir(&path).context("A pack folder with this name already exists")?;
        Ok(PendingInstall {
            path,
            committed: false,
        })
    }
    async fn login(&self) -> Result<()> {
        let v4 = TcpListener::bind("127.0.0.1:53682").await.ok();
        let v6 = TcpListener::bind("[::1]:53682").await.ok();
        ensure!(
            v4.is_some() || v6.is_some(),
            "Microsoft callback port is busy"
        );
        let id = std::env::var("THEBOYS_MICROSOFT_CLIENT_ID")
            .unwrap_or_else(|_| "d10dfc60-1a42-44a8-b3af-edf4f5ee2c1f".into());
        let flow = core::start_microsoft_auth_flow(&id)?;
        self.send(Message::AuthUrl(flow.auth_url.clone()))?;
        let status = if open_url(&flow.auth_url).is_ok() {
            "Finish signing in with Microsoft in your browser."
        } else {
            "Couldn’t open your browser. Copy the link and open it on this computer."
        };
        self.note(status, None);
        tokio::time::timeout(Duration::from_secs(180), async {
            let plan = callback::receive(v4.as_ref(), v6.as_ref(), &flow).await?;
            let tokens = core::exchange_microsoft_authorization_code(plan).await?;
            core::authenticate_and_save_minecraft_session(&tokens).await?;
            Ok::<(), anyhow::Error>(())
        })
        .await??;
        Ok(())
    }
    pub fn stop_all(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        for flag in self
            .cancellation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            flag.store(true, Ordering::SeqCst);
        }
        self.preparations.cancel_all();
        if let Ok(rows) = self.processes.list() {
            for row in rows {
                if row.state == ManagedProcessState::Running {
                    let _ = self.processes.stop(row.id);
                }
            }
        }
    }
}
pub fn open_url(url: &str) -> Result<()> {
    ensure!(
        url.starts_with("https://login.live.com/"),
        "Only Microsoft sign-in URLs can be opened"
    );
    #[cfg(target_os = "linux")]
    let mut cmd = std::process::Command::new("xdg-open");
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    cmd.arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(())
}
fn session_refresh_log_detail(
    error: &anyhow::Error,
    prior: &StoredMinecraftSession,
    current: Option<&StoredMinecraftSession>,
) -> String {
    // Separate causes without "authorization: ..." or "session: ...", which
    // the generic privacy filter correctly treats as credential-bearing fields.
    let mut detail = error
        .chain()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" | ");
    let mut secrets: Vec<_> = std::iter::once(prior)
        .chain(current)
        .flat_map(|session| {
            [
                Some(session.session.access_token.as_str()),
                session.microsoft_refresh_token.as_deref(),
            ]
        })
        .flatten()
        .filter(|secret| !secret.is_empty())
        .collect();
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in secrets {
        detail = detail.replace(secret, "[redacted]");
    }
    tbl_log_redact::redact(&detail)
}

fn session_needs_refresh(expires: Option<u64>, now: u64) -> bool {
    expires.is_none_or(|expires| expires <= now.saturating_add(60))
}

fn session_refresh_error_text(error: &anyhow::Error) -> &'static str {
    if core::microsoft_refresh_requires_sign_in(error) {
        "Select your account at the bottom left, then choose Add Microsoft account to sign in again."
    } else {
        "Couldn't refresh your Microsoft session. Your account is still saved. Try again shortly. Details are in launcher-auth.log."
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

struct PendingArchive(PathBuf);
impl Drop for PendingArchive {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
struct PendingInstall {
    path: PathBuf,
    committed: bool,
}
impl PendingInstall {
    fn commit(&mut self) {
        self.committed = true;
    }
}
impl Drop for PendingInstall {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn compatible_platform(platform: &str) -> bool {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    platform == format!("{}-{arch}", std::env::consts::OS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn microsoft_session_refresh_logs_cause_without_old_or_rotated_credentials() {
        let session: StoredMinecraftSession = serde_json::from_value(serde_json::json!({
            "session": {
                "username": "Builder",
                "uuid": "12345678-1234-5678-9234-567812345678",
                "accessToken": "old-mc-secret"
            },
            "accountId": "stable-account",
            "expiresAtUnixSeconds": 2000,
            "microsoftRefreshToken": "old-refresh-secret",
            "microsoftClientId": "client-123",
            "storedAtUnixSeconds": 1000
        }))
        .unwrap();
        let mut current = session.clone();
        current.session.access_token = "new-mc-secret".into();
        current.microsoft_refresh_token = Some("rotated-refresh-secret".into());
        let error = anyhow::anyhow!(
            "HTTP 503 old-mc-secret old-refresh-secret new-mc-secret rotated-refresh-secret"
        )
        .context("Xbox XSTS authorization");
        let detail = session_refresh_log_detail(&error, &session, Some(&current));
        assert!(detail.contains("Xbox XSTS authorization"));
        assert!(detail.contains("HTTP 503"));
        for secret in [
            "old-mc-secret",
            "old-refresh-secret",
            "new-mc-secret",
            "rotated-refresh-secret",
        ] {
            assert!(!detail.contains(secret));
        }
    }

    #[test]
    fn microsoft_session_refresh_policy_handles_startup_and_launch_boundaries() {
        assert!(!session_needs_refresh(Some(1_061), 1_000));
        assert!(session_needs_refresh(Some(1_060), 1_000));
        assert!(session_needs_refresh(Some(999), 1_000));
        assert!(session_needs_refresh(None, 1_000));
        assert!(session_needs_refresh(Some(u64::MAX), u64::MAX));
    }

    #[test]
    fn microsoft_session_transient_failure_does_not_ask_for_sign_in() {
        for detail in [
            "HTTP 503",
            "XSTS failed",
            "connection timeout",
            "invalid_scope",
        ] {
            let error = anyhow::anyhow!(detail.to_owned());
            let message = session_refresh_error_text(&error);
            assert!(message.contains("still saved"));
            assert!(!message.contains("Sign in again"));
        }
    }

    #[test]
    fn wrapped_disk_errors_give_recovery_steps_without_internal_paths() {
        for (kind, expected) in [
            (std::io::ErrorKind::StorageFull, "Free up space"),
            (std::io::ErrorKind::PermissionDenied, "permissions"),
        ] {
            let error =
                anyhow::Error::new(std::io::Error::from(kind)).context("internal file path");
            let text = operation_error(&error);
            assert!(text.contains(expected));
            assert!(!text.contains("internal file path"));
        }
    }

    #[test]
    fn pack_conflicts_keep_plain_actionable_copy() {
        for prefix in ["Preparation failed", "Installation failed"] {
            assert_eq!(
                install_error_text(prefix, crate::packwiz::CHANGED_WHILE_DOWNLOADING),
                "Something changed while downloading, try again"
            );
        }
        assert_eq!(
            install_error_text("Preparation failed", "network unavailable"),
            "Preparation failed. network unavailable"
        );
    }

    fn origin_recipe(origin: Option<(&str, &str)>) -> PreparationRecipe {
        PreparationRecipe {
            loader: None,
            files: None,
            store: None,
            pending: false,
            discovery_origin: origin.map(|(provider, project)| (provider.into(), project.into())),
        }
    }
    #[test]
    fn legacy_preparation_receipts_have_no_discovery_origin() {
        let legacy =
            serde_json::json!({"loader": null, "files": null, "store": null, "pending": false});
        let receipt: PreparationRecipe = serde_json::from_value(legacy.clone()).unwrap();
        assert!(receipt.discovery_origin.is_none());
        assert_eq!(serde_json::to_value(receipt).unwrap(), legacy);
    }
    #[test]
    fn discovery_identity_uses_provider_and_project_not_titles_or_versions() {
        let profiles = vec![
            Service::pending_profile("first".into(), "Same title".into()),
            Service::pending_profile("second".into(), "Same title".into()),
            Service::pending_profile("third".into(), "Same title".into()),
        ];
        let RecipeSnapshot { origins, .. } = collect_recipes(&profiles, |id| {
            Ok(Some(origin_recipe(Some(if id == "first" {
                ("modrinth", "123")
            } else if id == "second" {
                ("curseforge", "123")
            } else {
                ("modrinth", "456")
            }))))
        });
        assert_eq!(origins["first"], ("modrinth".into(), "123".into()));
        assert_ne!(origins["first"], origins["second"]);
        assert_ne!(origins["first"], origins["third"]);
        let bytes = serde_json::to_vec(&origin_recipe(Some(("modrinth", "123")))).unwrap();
        let receipt: PreparationRecipe = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(receipt.discovery_origin.as_ref(), Some(&origins["first"]));
    }
    #[test]
    fn discovery_origin_survives_rename_and_omits_missing_or_damaged_receipts() {
        let mut profiles = vec![
            Service::pending_profile("stable-id".into(), "Old title".into()),
            Service::pending_profile("legacy".into(), "Old title".into()),
            Service::pending_profile("missing".into(), "Old title".into()),
            Service::pending_profile("damaged".into(), "Old title".into()),
        ];
        let lookup = |id: &str| -> Result<Option<PreparationRecipe>> {
            match id {
                "stable-id" => Ok(Some(origin_recipe(Some(("modrinth", "exact-project"))))),
                "legacy" => Ok(Some(origin_recipe(None))),
                "missing" => Ok(None),
                _ => anyhow::bail!("fixture unreadable receipt"),
            }
        };
        let mut reads = Vec::new();
        let snapshot = collect_recipes(&profiles, |id| {
            reads.push(id.to_owned());
            let mut recipe = lookup(id)?;
            if let Some(recipe) = &mut recipe {
                recipe.pending = id == "stable-id";
            }
            Ok(recipe)
        });
        assert_eq!(reads, ["stable-id", "legacy", "missing", "damaged"]);
        assert_eq!(snapshot.pending, ["stable-id", "damaged"]);
        let original = snapshot.origins;
        profiles[0].name = "Renamed locally".into();
        assert_eq!(collect_recipes(&profiles, lookup).origins, original);
        assert_eq!(original.len(), 1);
        profiles.remove(0);
        assert!(collect_recipes(&profiles, lookup).origins.is_empty());
        assert!(collect_recipes(&[], |_| panic!("no orphan receipt reads"))
            .origins
            .is_empty());
    }
    #[test]
    fn phase_percentages_are_monotonic_and_never_ready_early() {
        let mut progress = PreparationProgress::default();
        assert_eq!(progress.report(None), 0);
        for (start, end) in [
            (0, 10),
            (10, 20),
            (20, 40),
            (40, 55),
            (55, 75),
            (75, 82),
            (82, 87),
            (87, 90),
            (90, 99),
        ] {
            let before = progress.percent;
            progress.phase(start, end);
            let mut previous = before;
            for raw in [
                Some(0),
                Some(50),
                None,
                Some(15),
                Some(100),
                Some(255),
                None,
            ] {
                let current = progress.report(raw);
                assert!(current >= previous && current < 100);
                previous = current;
            }
            assert_eq!(previous, end);
        }
    }
    #[tokio::test]
    async fn every_preparation_path_uses_one_foreground_owned_progress_stream() {
        for path in [
            "new-pack",
            "pack-update",
            "import",
            "java-runtime",
            "loader",
            "launch-repair",
            "optional-mod",
        ] {
            let (tx, rx) = std::sync::mpsc::sync_channel(128);
            let service = Service::new(tx);
            let profile = Service::pending_profile(path.into(), path.into());
            let (gate_tx, gate_rx) = tokio::sync::oneshot::channel();
            let first = service.start_job(&profile, move |worker| async move {
                worker.phase(0, 20, "Reading source");
                worker.note("Source complete", Some(100));
                worker.phase(20, 40, "Copying or downloading pack files");
                worker.note("Files", Some(50));
                worker.note("Next artifact", Some(0));
                worker.phase(40, 55, "Java runtime");
                worker.note("Runtime", Some(100));
                worker.phase(55, 75, "Minecraft");
                worker.note("Minecraft", Some(100));
                worker.phase(75, 90, "Loader");
                worker.note("Loader", Some(100));
                worker.phase(90, 99, "Finalizing pack");
                worker.note("Pack files", Some(100));
                let _ = gate_rx.await;
                Ok(())
            });
            let joined = service.start_job(&profile, |_| async {
                panic!("duplicate download");
            });
            assert!(Arc::ptr_eq(&first, &joined));
            assert!(
                matches!(rx.try_recv().unwrap(), Message::PreparationStarted(id) if id == path)
            );
            tokio::task::yield_now().await;
            let mut previous = 0;
            let mut count = 0;
            for message in rx.try_iter() {
                if let Message::Preparation(id, _, Some(percent), active) = message {
                    assert_eq!(id, path);
                    assert!(active && percent < 100 && percent >= previous);
                    previous = percent;
                    count += 1;
                }
            }
            assert!(count > 0);
            assert_eq!(previous, 99);
            assert!(first.active());
            gate_tx.send(()).unwrap();
            first.wait().await.unwrap();
            assert!(rx.try_iter().any(|message| matches!(message,
                Message::Preparation(id, text, Some(100), false) if id == path && text == "Ready to play")));
            let retry = service.start_job(&profile, |worker| async move {
                worker.note("Retry starts from zero", Some(0));
                anyhow::bail!("fixture failure")
            });
            retry.wait().await.unwrap_err();
            let messages = rx.try_iter().collect::<Vec<_>>();
            assert!(matches!(&messages[0], Message::PreparationStarted(id) if id == path));
            assert!(messages
                .iter()
                .any(|message| matches!(message, Message::Preparation(_, _, Some(0), true))));
            assert!(!messages
                .iter()
                .any(|message| matches!(message, Message::Preparation(_, _, Some(100), _))));
        }
    }
    #[test]
    fn platform_filter_never_downloads_windows_java_on_unix() {
        assert!(!compatible_platform("not-real-x64"));
        if cfg!(not(windows)) {
            assert!(!compatible_platform("windows-x64"));
        }
    }
    #[test]
    fn install_guard_cleans_only_its_owned_uncommitted_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("pack");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("partial"), b"partial").unwrap();
        {
            let _guard = PendingInstall {
                path: path.clone(),
                committed: false,
            };
        }
        assert!(!path.exists());
        std::fs::create_dir(&path).unwrap();
        {
            let mut guard = PendingInstall {
                path: path.clone(),
                committed: false,
            };
            guard.commit();
        }
        assert!(path.is_dir());
    }
    #[test]
    fn rejects_untrusted_browser_urls_without_starting_a_browser() {
        for url in [
            "file:///etc/passwd",
            "https://login.live.com.evil.com/",
            "javascript:alert(1)",
            "https://example.org/",
        ] {
            assert!(open_url(url).is_err());
        }
    }
    async fn check_pack_autosave(service: &Service) {
        let p = core::create_profile(CreateProfileRequest {
            name: "Autosave fixture".into(),
            game_version: "1.21.8".into(),
            loader: ModLoader::Vanilla,
            memory_mb: 4096,
        })
        .unwrap();
        let command = || {
            Command::Edit(
                crate::library::edit_request(
                    &p,
                    ["Renamed", "", "", "6144", "", "", ""].map(str::to_owned),
                )
                .unwrap(),
                crate::ram::Policy {
                    manual_mb: Some(6144),
                    ..Default::default()
                },
            )
        };
        // An unavailable memory destination must not commit the rename.
        let memory = crate::ram::policy_path(&p.id).unwrap();
        std::fs::create_dir(&memory).unwrap();
        assert!(service.execute(command()).await.is_err());
        assert!(core::load_profiles().unwrap().contains(&p));
        std::fs::remove_dir(memory).unwrap();

        // Pause the old snapshot between sending RAM details and the profile.
        // An overlapping save must never publish ahead of that profile.
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        let s = Service::new(tx);
        let reader = s.clone();
        let snapshot = std::thread::spawn(move || reader.snapshot().unwrap());
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(next(), Message::PackDetails(_)));
        assert!(s.profile_messages.try_lock().is_err());
        let edit = command();
        let writer = tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(s.execute(edit))
                .unwrap();
        });
        assert!(matches!(next(), Message::Snapshot(profiles, _, _) if profiles.contains(&p)));
        loop {
            match next() {
                Message::ProfileEdited(edited, policy) => {
                    assert_eq!(edited.id, p.id);
                    assert_eq!(edited.name, "Renamed");
                    assert_eq!(policy.manual_mb, Some(6144));
                    break;
                }
                Message::Snapshot(..) | Message::PackDetails(_) => {
                    panic!("edit reloaded the library")
                }
                _ => {}
            }
        }
        snapshot.join().unwrap();
        writer.await.unwrap();
        assert_eq!(crate::ram::load(&p.id).manual_mb, Some(6144));
        core::delete_profile(DeleteProfileRequest { id: p.id }).unwrap();
    }

    #[tokio::test]
    async fn real_core_create_settings_launch_stop_and_refresh_isolated() {
        let root = tempfile::tempdir().unwrap();
        let old = std::env::var_os("THEBOYS_LAUNCHER_ROOT_DIR");
        std::env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        let s = Service::new(tx);
        core::create_profile(CreateProfileRequest {
            name: "TUI isolated test".into(),
            game_version: "1.21.8".into(),
            loader: ModLoader::Vanilla,
            memory_mb: 4096,
        })
        .unwrap();
        s.snapshot().unwrap();
        let messages: Vec<_> = rx.try_iter().collect();
        assert!(messages.iter().any(
            |m| matches!(m,Message::Snapshot(p,_,_) if p.iter().any(|p|p.name=="TUI isolated test"))
        ));
        let mut settings = core::load_settings().unwrap();
        settings.offline_username = "TerminalPlayer".into();
        core::save_settings(&settings).unwrap();
        s.run(Command::Refresh).await;
        let refreshed = rx
            .try_iter()
            .filter_map(|msg| match msg {
                Message::Snapshot(_, settings, _) => Some(settings.offline_username),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(refreshed, ["TerminalPlayer"]);
        check_pack_autosave(&s).await;
        let brand_new = core::create_profile(CreateProfileRequest {
            name: "Immediate cancellation fixture".into(),
            game_version: "1.21.8".into(),
            loader: ModLoader::Vanilla,
            memory_mb: 4096,
        })
        .unwrap();
        let first_poll = s.start_preparation(&brand_new);
        // Default #[tokio::test] runtime is single-threaded: worker has not been polled.
        assert!(s.load_recipe(&brand_new.id).unwrap().unwrap().pending);
        s.cancel_preparation(&brand_new.id);
        assert!(first_poll.wait().await.unwrap_err().contains("cancelled"));
        let (fresh_tx, fresh_rx) = std::sync::mpsc::sync_channel(32);
        let restarted = Service::new(fresh_tx);
        restarted.snapshot().unwrap();
        assert!(fresh_rx.try_iter().any(
            |m| matches!(m, Message::PendingPreparations(ids) if ids.contains(&brand_new.id))
        ));
        // A retry must preserve a pinned loader and never replace unreadable state.
        let mut saved = restarted.load_recipe(&brand_new.id).unwrap().unwrap();
        saved.loader = Some("0.16.10".into());
        saved.pending = false;
        restarted.save_recipe(&brand_new.id, &saved).unwrap();
        restarted.mark_pending(&brand_new.id).unwrap();
        let retry = restarted.load_recipe(&brand_new.id).unwrap().unwrap();
        assert!(retry.pending);
        assert_eq!(retry.loader, saved.loader);
        let record = restarted.recipe_path(&brand_new.id).unwrap();
        std::fs::write(&record, b"truncated").unwrap();
        assert!(restarted.mark_pending(&brand_new.id).is_err());
        assert_eq!(std::fs::read(&record).unwrap(), b"truncated");
        core::delete_profile(DeleteProfileRequest {
            id: brand_new.id.clone(),
        })
        .unwrap();
        std::fs::remove_file(s.recipe_path(&brand_new.id).unwrap()).unwrap();
        let mut pack = crate::store::parse(crate::store::BUNDLED.as_bytes())
            .unwrap()
            .remove(0);
        let profiles_before_update = core::load_profiles().unwrap();
        let installed_before_update = profiles_before_update[0].clone();
        pack.entry.id = installed_before_update.id.clone();
        // Queue store update, cancel before network work, and verify the retained
        // source is still the original Pack and update flag despite an installed profile.
        s.queue_install(
            installed_before_update.clone(),
            InstallSource::Store(pack.clone(), true),
        )
        .unwrap();
        let first = s
            .preparations
            .existing(&installed_before_update.id)
            .unwrap();
        s.cancel_preparation(&installed_before_update.id);
        assert!(first.wait().await.unwrap_err().contains("cancelled"));
        assert!(s
            .load_recipe(&installed_before_update.id)
            .unwrap()
            .is_none());
        assert_eq!(core::load_profiles().unwrap(), profiles_before_update);
        s.retry_install(&installed_before_update.id).unwrap();
        let retry = s
            .preparations
            .existing(&installed_before_update.id)
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &retry));
        assert!(
            matches!(s.install_sources.lock().unwrap().get(&installed_before_update.id),
            Some(InstallSource::Store(saved, true)) if saved.entry.pack_url == pack.entry.pack_url)
        );
        s.cancel_preparation(&installed_before_update.id);
        assert!(retry.wait().await.unwrap_err().contains("cancelled"));
        s.install_sources
            .lock()
            .unwrap()
            .remove(&installed_before_update.id);
        let _ = rx.try_iter().count();
        // Service-level wiring uses fixture work only, with no network or game launch.
        let fixture = core::load_profiles().unwrap().remove(0);
        let recipe = PreparationRecipe {
            loader: Some("fixture-loader-pin".into()),
            files: None,
            store: None,
            discovery_origin: None,
            pending: true,
        };
        s.save_recipe(&fixture.id, &recipe).unwrap();
        assert_eq!(
            s.load_recipe(&fixture.id)
                .unwrap()
                .unwrap()
                .loader
                .as_deref(),
            Some("fixture-loader-pin")
        );
        let dirs = core::prepare_launcher_directories().unwrap();
        assert!(!s
            .recipe_path(&fixture.id)
            .unwrap()
            .starts_with(PathBuf::from(dirs.data_dir).join("profiles")));
        // This Service retains the cancelled store-update job for the same ID.
        // Its terminal message already represents the pack, so snapshot must not
        // overwrite that state with generic restart recovery. A fresh Service must.
        assert!(s.preparations.existing(&fixture.id).is_some());
        s.snapshot().unwrap();
        let messages: Vec<_> = rx.try_iter().collect();
        assert!(messages
            .iter()
            .any(|m| matches!(m, Message::PendingPreparations(_))));
        assert!(!messages
            .iter()
            .any(|m| matches!(m, Message::PendingPreparations(ids) if ids.contains(&fixture.id))));
        restarted.snapshot().unwrap();
        assert!(fresh_rx
            .try_iter()
            .any(|m| matches!(m, Message::PendingPreparations(ids) if ids.contains(&fixture.id))));
        let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let g = gate.clone();
        let c = counter.clone();
        let first = s.start_job(&fixture, move |service| async move {
            c.fetch_add(1, Ordering::SeqCst);
            service.note("Fixture files", Some(42));
            g.notified().await;
            Ok(())
        });
        let joined = s.start_job(&fixture, |_| async { panic!("duplicate preparation") });
        assert!(Arc::ptr_eq(&first, &joined));
        assert!(s.ensure_mutable(&fixture.id).is_err());
        tokio::task::yield_now().await;
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        s.cancel_preparation(&fixture.id);
        assert!(first.wait().await.unwrap_err().contains("cancelled"));
        let retried = s.start_job(&fixture, |_| async { Ok(()) });
        retried.wait().await.unwrap();
        assert!(rx
            .try_iter()
            .any(|m| matches!(m, Message::Preparation(_, _, Some(4), true))));
        // Exercise the SAME source job through metadata/archive/download gates. The
        // staged directory is owned, originals stay untouched, and retry joins cleanup.
        for stage in [
            "Reading pack information",
            "Downloading pack archive",
            "Downloading pack files",
        ] {
            let pending = Service::pending_profile(
                format!("source-{}", uuid::Uuid::new_v4()),
                "Source fixture".into(),
            );
            let staged = root.path().join(&pending.id);
            std::fs::create_dir(&staged).unwrap();
            std::fs::write(staged.join("partial"), b"partial").unwrap();
            let untouched = root.path().join("original-source");
            std::fs::write(&untouched, b"original").unwrap();
            let path = staged.clone();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let job = s.start_job(&pending, move |service| async move {
                let _owned = PendingInstall {
                    path,
                    committed: false,
                };
                service.note(stage, Some(12));
                let _ = started_tx.send(service.clone());
                std::future::pending::<Result<()>>().await
            });
            let stale = started_rx.await.unwrap();
            s.cancel_preparation(&pending.id);
            assert!(job.wait().await.is_err());
            let _ = rx.try_iter().collect::<Vec<_>>();
            stale.note("stale download event", Some(99));
            assert!(!rx
                .try_iter()
                .any(|m| matches!(m, Message::Preparation(_, _, _, true))));
            let path = staged.clone();
            s.start_job(&pending, move |_| async move {
                ensure!(!path.exists(), "retry preceded source cleanup");
                Ok(())
            })
            .wait()
            .await
            .unwrap();
            assert!(!staged.exists());
            assert_eq!(std::fs::read(&untouched).unwrap(), b"original");
            assert_eq!(core::load_profiles().unwrap(), profiles_before_update);
        }
        // Real loopback HTTP bodies stall halfway through, then cancel and retry.
        // No external services, real modpacks, account data or game processes are used.
        for (kind, download_kind) in [
            ("archive", DownloadKind::PackFile),
            ("pack-files", DownloadKind::PackFile),
            ("java-runtime", DownloadKind::JavaRuntimeArchive),
            ("minecraft", DownloadKind::ClientJar),
            ("loader", DownloadKind::ModLoaderInstaller),
            ("loader-dependency", DownloadKind::Library),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (body_tx, body_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            let body = if download_kind == DownloadKind::ModLoaderInstaller {
                use std::io::Write;
                let mut jar = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
                jar.start_file("version.json", zip::write::SimpleFileOptions::default())
                    .unwrap();
                jar.write_all(br#"{"mainClass":"fixture.Main"}"#).unwrap();
                jar.finish().unwrap().into_inner()
            } else {
                b"packdone".to_vec()
            };
            let response = body.clone();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut headers = Vec::new();
                let mut byte = [0u8; 1];
                while !headers.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).await.unwrap();
                    headers.push(byte[0]);
                }
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    response.len()
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                socket
                    .write_all(&response[..response.len() / 2])
                    .await
                    .unwrap();
                let _ = body_tx.send(());
                let _ = release_rx.await;
                drop(socket);
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).await.unwrap();
                    headers.push(byte[0]);
                }
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(&response).await.unwrap();
            });
            let destination = root.path().join(format!("download-{kind}"));
            let plan = DownloadPlan {
                version_id: "fixture".into(),
                items: vec![DownloadItem {
                    id: "fixture".into(),
                    kind: download_kind,
                    url: format!("http://{address}/fixture"),
                    destination: destination.to_string_lossy().into_owned(),
                    size: Some(body.len() as u64),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                }],
            };
            let pending = Service::pending_profile(format!("http-{kind}"), "HTTP fixture".into());
            let first_plan = plan.clone();
            let first = s.start_job(&pending, move |service| async move {
                service.downloads(&first_plan).await
            });
            tokio::time::timeout(Duration::from_secs(5), body_rx)
                .await
                .unwrap()
                .unwrap();
            s.cancel_preparation(&pending.id);
            assert!(first.wait().await.is_err());
            let _ = release_tx.send(());
            assert!(!destination.exists());
            s.start_job(&pending, move |service| async move {
                service.downloads(&plan).await
            })
            .wait()
            .await
            .unwrap();
            tokio::time::timeout(Duration::from_secs(5), server)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(std::fs::read(destination).unwrap(), body);
            assert_eq!(core::load_profiles().unwrap(), profiles_before_update);
        }
        let pending = Service::pending_profile("source-handoff".into(), fixture.name.clone());
        let real = fixture.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let handoff = s.start_job(&pending, move |service| async move {
            service.register_install(&real)?;
            service.note("Downloading remaining files", Some(50));
            let _ = started_tx.send(service.clone());
            std::future::pending::<Result<()>>().await
        });
        let stale = started_rx.await.unwrap();
        let joined = s.start_job(&fixture, |_| async {
            panic!("handoff restarted downloads");
        });
        assert!(Arc::ptr_eq(&handoff, &joined));
        assert_eq!(core::load_profiles().unwrap(), profiles_before_update);
        s.cancel_preparation(&fixture.id);
        assert!(handoff.wait().await.unwrap_err().contains("cancelled"));
        let _ = rx.try_iter().collect::<Vec<_>>();
        stale.note("stale old ID event", Some(99));
        assert!(!rx
            .try_iter()
            .any(|m| matches!(m, Message::Preparation(_, _, _, true))));
        s.start_job(&fixture, |_| async { Ok(()) })
            .wait()
            .await
            .unwrap();
        std::fs::remove_file(s.recipe_path(&fixture.id).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let java = root.path().join("fixture-java");
            std::fs::write(&java, "#!/bin/sh\nif [ \"$1\" = \"-version\" ]; then echo 'openjdk version \"21.0.1\"' >&2; exit 0; fi\nexec sleep 60\n").unwrap();
            std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o700)).unwrap();
            let mut settings = core::load_settings().unwrap();
            settings.java_runtime_override_path = Some(java.to_string_lossy().into_owned());
            core::save_settings(&settings).unwrap();
            let dirs = core::prepare_launcher_directories().unwrap();
            let cache = PathBuf::from(&dirs.cache_dir);
            for dir in ["versions/1.21.8", "assets/indexes", "natives/1.21.8"] {
                std::fs::create_dir_all(cache.join(dir)).unwrap();
            }
            let metadata = serde_json::json!({
                "id":"1.21.8","type":"release","mainClass":"net.minecraft.client.main.Main",
                "assetIndex":{"id":"tui-smoke","sha1":"0000000000000000000000000000000000000000","size":2,"url":"https://example.invalid/assets.json"},
                "downloads":{"client":{"url":"https://example.invalid/client.jar","sha1":"0000000000000000000000000000000000000000","size":1}},
                "libraries":[],
                "arguments":{"game":["--username","${auth_player_name}","--assetsDir","${assets_root}","--assetIndex","${assets_index_name}"],
                "jvm":["-cp","${classpath}","-Djava.library.path=${natives_directory}"]}
            });
            std::fs::write(
                cache.join("versions/1.21.8/1.21.8.json"),
                serde_json::to_vec(&metadata).unwrap(),
            )
            .unwrap();
            std::fs::write(cache.join("versions/1.21.8/client.jar"), b"fixture").unwrap();
            std::fs::write(cache.join("assets/indexes/tui-smoke.json"), b"{}").unwrap();
            let profile = core::load_profiles()
                .unwrap()
                .into_iter()
                .find(|p| p.name == "TUI isolated test")
                .unwrap();
            std::fs::create_dir_all(
                PathBuf::from(&dirs.data_dir)
                    .join("profiles")
                    .join(&profile.id),
            )
            .unwrap();
            let plan = core::build_offline_launch_plan(&profile.id, &settings, &dirs).unwrap();
            core::build_process_command_spec(&plan).unwrap();
            // Fixture intentionally has no account. Service must reject before spawn/network.
            assert!(s
                .play(&profile)
                .await
                .unwrap_err()
                .to_string()
                .contains("Microsoft"));
            let child = s
                .processes
                .spawn(core::build_process_command_spec(&plan).unwrap())
                .unwrap();
            assert!(s.processes.list().unwrap().iter().any(|p| p.id == child.id));
            assert!(
                s.ensure_stopped(&profile.id).is_err(),
                "duplicate play must be rejected"
            );

            s.stop_all();
            assert!(s
                .processes
                .list()
                .unwrap()
                .iter()
                .all(|p| p.state != ManagedProcessState::Running));
        }
        match old {
            Some(v) => std::env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", v),
            None => std::env::remove_var("THEBOYS_LAUNCHER_ROOT_DIR"),
        }
    }
    #[tokio::test]
    #[ignore = "Downloads Minecraft from Mojang and opens a real game; requires DISPLAY and a disposable root"]
    async fn live_linux_archive_install_and_real_game_start() -> Result<()> {
        use std::io::Write;
        ensure!(cfg!(target_os = "linux"), "Linux acceptance test");
        let root = std::env::var("THEBOYS_TUI_LIVE_TEST_ROOT")
            .context("Set a disposable THEBOYS_TUI_LIVE_TEST_ROOT")?;
        ensure!(
            root.starts_with("/dev/shm/tbl-live-"),
            "Use an isolated tmpfs test root"
        );
        std::env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", &root);
        let dirs = core::prepare_launcher_directories()?;
        let plan = core::build_vanilla_download_plan(Some("1.20.1"), &dirs).await?;
        let bytes: u64 = plan.items.iter().filter_map(|i| i.size).sum();
        println!(
            "Live plan has {} files and {} bytes",
            plan.items.len(),
            bytes
        );
        ensure!(
            bytes < 750 * 1024 * 1024,
            "Download exceeds acceptance test budget"
        );
        let fabric = std::env::var_os("THEBOYS_TUI_LIVE_FABRIC").is_some();
        let title = if fabric {
            "Linux Fabric acceptance"
        } else {
            "Linux acceptance"
        };
        let mut dependencies = serde_json::json!({"minecraft": "1.20.1"});
        if fabric {
            dependencies["fabric-loader"] = "0.16.14".into();
        }
        let archive = PathBuf::from(&root).join("acceptance.mrpack");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive)?);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("modrinth.index.json", options)?;
        zip.write_all(&serde_json::to_vec(&serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "acceptance",
            "name": title, "files": [], "dependencies": dependencies
        }))?)?;
        zip.start_file("overrides/options.txt", options)?;
        zip.write_all(b"narrator:0\n")?;
        zip.finish()?;
        let (tx, _rx) = std::sync::mpsc::sync_channel(128);
        let service = Service::new(tx);
        service.install_archive(&archive, title, None).await?;
        let mut p = core::load_profiles()?
            .into_iter()
            .find(|p| p.name == title)
            .context("Installed profile missing")?;
        ensure!(
            PathBuf::from(&dirs.data_dir)
                .join("profiles")
                .join(&p.id)
                .join("options.txt")
                .is_file(),
            "Archive overrides missing"
        );
        ensure!(
            service.reserve_profile(&p, &dirs).is_err(),
            "Existing instance must not be overwritten"
        );
        p.memory_mb = 1536;
        core::persist_installed_pack_profile(p.clone())?;
        let result = async {
            service.play(&p).await?;
            tokio::time::sleep(Duration::from_secs(15)).await;
            ensure!(
                service.ensure_stopped(&p.id).is_err(),
                "Real game exited after startup"
            );
            ensure!(
                core::load_profiles()?
                    .iter()
                    .any(|x| x.id == p.id && x.last_played.is_some()),
                "Last-played timestamp missing"
            );
            Ok::<_, anyhow::Error>(())
        }
        .await;
        service.stop_all();
        result?;
        println!("Real archive extraction, Mojang downloads, native extraction and Java game process survived startup");
        Ok(())
    }
}
