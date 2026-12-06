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
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

pub enum Command {
    Catalog(crate::store::Preferences),
    StoreInstall(crate::store::Pack, bool),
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
    Create(CreateProfileRequest),
    Settings(LauncherSettings),
    Login,
    ImportScan,
    ImportCheck(Vec<launcher_core::imports::ImportSource>),
    ImportRun(Vec<launcher_core::imports::FullImportPlan>),
}
pub enum Message {
    ModsChanged(String),
    Mods(String, u64, Result<Vec<crate::library::ModFile>, String>),
    ImportFound(Vec<launcher_core::imports::ImportSource>),
    ImportPlans(crate::import_ui::Plans),
    UpdateTick,
    GameTick,
    Catalog(Vec<crate::store::Pack>, String),
    Progress(String, Option<u8>),
    AuthUrl(String),
    Snapshot(Vec<ProfileSummary>, LauncherSettings, Option<String>),
    Search(Vec<DiscoverModpackSearchResult>),
    Done(Result<String, String>),
}
#[derive(Clone)]
pub struct Service {
    pub processes: Arc<core::ProcessRegistry>,
    tx: SyncSender<Message>,
    pub wake: Arc<tokio::sync::Notify>,
    stopping: Arc<AtomicBool>,
}
impl Service {
    pub fn new(tx: SyncSender<Message>) -> Self {
        Self {
            tx,
            wake: Arc::new(tokio::sync::Notify::new()),
            processes: Arc::new(core::ProcessRegistry::new()),
            stopping: Arc::new(AtomicBool::new(false)),
        }
    }
    fn note(&self, text: impl Into<String>, percent: Option<u8>) {
        if self
            .tx
            .try_send(Message::Progress(text.into(), percent))
            .is_ok()
        {
            self.wake.notify_one();
        }
    }
    fn send(&self, message: Message) -> Result<()> {
        self.tx.send(message)?;
        self.wake.notify_one();
        Ok(())
    }
    pub async fn run(&self, command: Command) {
        // Error strings from OAuth/HTTP clients may include credentials or callback codes.
        let sensitive = matches!(command, Command::Login);
        let result = self.execute(command).await;
        let result = result.map_err(|e| {
            if sensitive {
                "Sign-in failed. Check your connection and sign in again.".to_owned()
            } else {
                format!("{e:#}")
            }
        });
        let _ = self.send(Message::Done(result));
    }
    async fn execute(&self, command: Command) -> Result<String> {
        match command {
            Command::Catalog(preferences) => {
                if let Some(packs) = crate::store::cached(&preferences) {
                    self.send(Message::Catalog(
                        packs,
                        "Saved catalog. Checking for updates.".into(),
                    ))?;
                }
                let (packs, source) = crate::store::fetch(&preferences).await?;
                self.send(Message::Catalog(packs, source))?;
                Ok("Store refreshed".into())
            }
            Command::StoreInstall(pack, update) => {
                let dirs = core::prepare_launcher_directories()?;
                let mut resolved = crate::packwiz::resolve(&pack, &dirs).await?;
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
                let root = PathBuf::from(&dirs.data_dir)
                    .join("profiles")
                    .join(&pack.entry.id);
                let mut reservation = None;
                if let Some(old) = existing {
                    self.ensure_stopped(&old)?;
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
                self.prepare(&resolved.profile, resolved.loader_version.as_deref())
                    .await?;
                let version = resolved
                    .profile
                    .installed_pack_version
                    .clone()
                    .unwrap_or_default();
                self.note("Updating pack files", None);
                let kept = crate::packwiz::apply(
                    &root,
                    &resolved.files,
                    &pack.entry.pack_url,
                    &version,
                    |text, percent| {
                        ensure!(!self.stopping.load(Ordering::SeqCst), "Launcher is closing");
                        self.note(text, percent);
                        Ok(())
                    },
                )
                .await?;
                resolved.policy = crate::ram::with_manifest(&root, resolved.policy);
                let choice = crate::ram::pick(crate::ram::Machine::detect(), resolved.policy);
                crate::ram::apply(&mut resolved.profile, &choice);
                core::persist_installed_pack_profile(resolved.profile)?;
                crate::ram::save(&pack.entry.id, resolved.policy)?;
                crate::store::atomic_json(
                    &crate::library::child(&root, std::path::Path::new(".store-pack.json"))?,
                    &pack,
                )?;
                crate::mod_options::save(&root, &resolved.mods)?;
                if let Some(r) = &mut reservation {
                    r.commit();
                }
                self.snapshot()?;
                Ok(format!(
                    "{} {}. {kept} personal files kept.",
                    pack.name(),
                    if update { "updated" } else { "installed" }
                ))
            }
            Command::Edit(request, policy) => {
                let p = core::load_profiles()?
                    .into_iter()
                    .find(|p| p.id == request.id)
                    .context("Pack not found")?;
                self.ensure_stopped(&p)?;
                let p = core::update_profile(request)?;
                crate::ram::save(&p.id, policy)?;
                self.snapshot()?;
                Ok("Pack settings saved".into())
            }
            Command::Duplicate(p) => {
                self.ensure_stopped(&p)?;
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
                self.ensure_stopped(&p)?;
                crate::library::profile_root(&p.id)?;
                core::delete_profile(DeleteProfileRequest { id: p.id })?;
                self.snapshot()?;
                Ok("Pack deleted".into())
            }
            Command::ModToggle(id, name) => {
                let p = core::load_profiles()?
                    .into_iter()
                    .find(|p| p.id == id)
                    .context("Pack not found")?;
                self.ensure_stopped(&p)?;
                let root = crate::library::profile_root(&id)?;
                if !crate::mod_options::toggle(&root, &name).await? {
                    crate::library::toggle(&id, &name)?;
                }
                self.send(Message::ModsChanged(id))?;
                Ok("Mods changed".into())
            }
            Command::ModAdd(id, path) => {
                let p = core::load_profiles()?
                    .into_iter()
                    .find(|p| p.id == id)
                    .context("Pack not found")?;
                self.ensure_stopped(&p)?;
                crate::library::add(&id, &path)?;
                self.send(Message::ModsChanged(id))?;
                Ok("Pack changed".into())
            }
            Command::ModRemove(id, name) => {
                let p = core::load_profiles()?
                    .into_iter()
                    .find(|p| p.id == id)
                    .context("Pack not found")?;
                self.ensure_stopped(&p)?;
                crate::library::remove(&id, &name)?;
                self.send(Message::ModsChanged(id))?;
                Ok("Mod moved to .removed-mods (recoverable)".into())
            }
            Command::Icon(id, path) => {
                let p = core::load_profiles()?
                    .into_iter()
                    .find(|p| p.id == id)
                    .context("Pack not found")?;
                self.ensure_stopped(&p)?;
                crate::library::set_icon(&id, &path)?;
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
                let dirs = core::prepare_launcher_directories()?;
                let n = plans.len();
                for (i, plan) in plans.into_iter().enumerate() {
                    let name = plan.profile.name.clone();
                    self.note(
                        format!("Copying {name} ({} of {n})", i + 1),
                        Some((i * 100 / n) as u8),
                    );
                    let report = launcher_core::imports::execute_import(&plan, &dirs)
                        .await
                        .map_err(|e| anyhow::anyhow!("{name} could not be imported: {e:#}"))?;
                    // The engine only copies files. Register the pack after the copy fully succeeded.
                    core::persist_installed_pack_profile(report.profile).map_err(|e| {
                        anyhow::anyhow!(
                            "{name} was copied but could not be added to the library: {e:#}"
                        )
                    })?;
                }
                self.snapshot()?;
                Ok(format!(
                    "Imported {n} pack{}. Your originals were not touched",
                    if n == 1 { "" } else { "s" }
                ))
            }
            Command::Refresh => {
                self.snapshot()?;
                Ok("Library refreshed".into())
            }
            Command::Search(provider, query) => {
                self.note(format!("Searching {provider}"), None);
                let hits = core::search_discover_modpacks(provider, query, 40).await?;
                let n = hits.len();
                self.send(Message::Search(hits))?;
                Ok(format!("{n} packs found"))
            }
            Command::Create(mut request) => {
                if request.game_version.trim().is_empty() {
                    self.note("Finding the latest Minecraft version", None);
                    request.game_version = core::fetch_minecraft_version_manifest()
                        .await?
                        .latest
                        .release;
                }
                let p = core::create_profile(request)?;
                self.snapshot()?;
                Ok(format!("Created {}. Play will prepare game files.", p.name))
            }
            Command::Settings(settings) => {
                core::save_settings(&settings)?;
                self.snapshot()?;
                Ok("Settings saved".into())
            }
            Command::Prepare(p) => {
                self.ensure_stopped(&p)?;
                self.prepare(&p, None).await?;
                Ok(format!("{} is ready", p.name))
            }
            Command::Play(p) => {
                self.ensure_stopped(&p)?;
                self.play(&p).await?;
                self.snapshot()?;
                Ok(format!("{} is running", p.name))
            }
            Command::Install(hit) => {
                ensure!(
                    hit.install_available,
                    "This provider does not offer an automatic download for this pack"
                );
                self.install(&hit).await?;
                self.snapshot()?;
                Ok(format!("{} installed", hit.title))
            }
            Command::Login => {
                self.login().await?;
                self.snapshot()?;
                Ok("Microsoft account connected".into())
            }
        }
    }
    fn snapshot(&self) -> Result<()> {
        // Never forward stored sessions or tokens to the UI.
        self.send(Message::Snapshot(
            core::load_profiles()?,
            core::load_settings()?,
            core::load_minecraft_session()?.map(|s| s.session.username),
        ))?;
        Ok(())
    }
    fn ensure_stopped(&self, p: &ProfileSummary) -> Result<()> {
        ensure!(
            !self.processes.list()?.iter().any(|x| x
                .command
                .env
                .iter()
                .any(|v| v.key == "THEBOYSLAUNCHER_PROFILE_ID" && v.value == p.id)
                && x.state == ManagedProcessState::Running),
            "This instance is already running"
        );
        Ok(())
    }
    async fn downloads(&self, plan: &DownloadPlan) -> Result<()> {
        let log = core::LauncherEventLog::new();
        core::execute_download_plan_with_event_callback(plan, |event| {
            ensure!(!self.stopping.load(Ordering::SeqCst), "Launcher is closing");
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
        if core::discover_java_runtimes()
            .iter()
            .any(|j| j.major_version == required || (required != 8 && j.major_version >= required))
        {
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
            .context("Install compatible Java or set its path in Settings")?;
        let request = core::java_runtime_request_from_manifest_entry(&entry);
        let plan = core::build_managed_java_runtime_download_plan(request, dirs)?;
        self.downloads(&plan).await?;
        core::execute_managed_java_runtime_install(&plan)?;
        Ok(())
    }
    async fn prepare(&self, p: &ProfileSummary, loader_version: Option<&str>) -> Result<()> {
        let dirs = core::prepare_launcher_directories()?;
        self.java(p, &dirs).await?;
        self.note("Preparing Minecraft", None);
        let vanilla = core::build_vanilla_download_plan(Some(&p.game_version), &dirs).await?;
        self.downloads(&vanilla).await?;
        core::extract_native_libraries_from_download_plan(&vanilla)?;
        if p.loader != ModLoader::Vanilla {
            self.note("Preparing mod loader", None);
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
                self.downloads(&deps).await?;
            }
            core::execute_modloader_installer_processors_for_profile_with_event_callback(
                p,
                &core::load_settings()?,
                &dirs,
                |e| {
                    self.note(e.message, e.progress_percent);
                    Ok(())
                },
            )?;
        }
        Ok(())
    }
    async fn play(&self, original: &ProfileSummary) -> Result<()> {
        let mut tuned = original.clone();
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
        let mut saved = core::load_minecraft_session()?;
        if let Some(session) = &saved {
            if session
                .expires_at_unix_seconds
                .is_none_or(|expires| expires <= now() + 60)
            {
                self.note("Refreshing Microsoft session", None);
                saved =
                    Some(core::refresh_saved_minecraft_session().await.map_err(|_| {
                        anyhow::anyhow!("Sign in again before launching this account")
                    })?);
            }
        }
        let plan = || -> Result<LaunchPlan> {
            match &saved {
                Some(s) => {
                    core::build_stored_authenticated_launch_plan(&p.id, &settings, &dirs, s, None)
                }
                None => core::build_offline_launch_plan(&p.id, &settings, &dirs),
            }
        };
        // Fully cached instances launch without network access.
        let spec = match plan().and_then(|p| core::build_process_command_spec(&p)) {
            Ok(spec) => spec,
            Err(_) => {
                self.prepare(p, None).await?;
                core::build_process_command_spec(&plan()?)?
            }
        };
        self.note("Starting game", None);
        ensure!(!self.stopping.load(Ordering::SeqCst), "Launcher is closing");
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
            "Game exited during startup. Check Java and instance configuration."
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
        self.downloads(&download).await?;
        self.install_archive(&archive, &hit.title).await?;
        let _ = std::fs::remove_file(archive);
        Ok(())
    }
    async fn install_archive(&self, archive: &std::path::Path, title: &str) -> Result<()> {
        let dirs = core::prepare_launcher_directories()?;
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
        self.downloads(&files).await?;
        self.prepare(&p, loader.as_deref()).await?;
        core::persist_installed_pack_profile(p)?;
        reservation.commit();
        Ok(())
    }
    fn reserve_profile(
        &self,
        p: &ProfileSummary,
        dirs: &LauncherDirectories,
    ) -> Result<PendingInstall> {
        ensure!(
            !core::load_profiles()?.iter().any(|x| x.id == p.id),
            "An instance with this name already exists"
        );
        let root = PathBuf::from(&dirs.data_dir).join("profiles");
        std::fs::create_dir_all(&root)?;
        let path = root.join(&p.id);
        std::fs::create_dir(&path)
            .context("An instance directory with this name already exists")?;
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
        let _ = open_url(&flow.auth_url);
        self.note("Waiting for Microsoft sign-in in your browser", None);
        tokio::time::timeout(Duration::from_secs(180), async {
            loop {
                async fn accept(l: &Option<TcpListener>) -> std::io::Result<(tokio::net::TcpStream, std::net::SocketAddr)> {
                    match l { Some(l) => l.accept().await, None => std::future::pending().await }
                }
                let (mut stream, _) = tokio::select! { r = accept(&v4) => r?, r = accept(&v6) => r? };
                let mut bytes = [0u8; 8192];
                let count = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut bytes)).await??;
                let line = String::from_utf8_lossy(&bytes[..count]);
                let target = line.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
                let callback = format!("http://localhost:53682{target}");
                let plan = core::plan_microsoft_token_exchange(MicrosoftAuthCallback {
                    callback_url: callback, expected_state: flow.state.clone(),
                    code_verifier: flow.code_verifier.clone(), client_id: flow.client_id.clone(),
                });
                let Ok(plan) = plan else {
                    let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    continue;
                };
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 48\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\nYou can return to TheBoysLauncher terminal now.\n").await;
                let tokens = core::exchange_microsoft_authorization_code(plan).await?;
                core::authenticate_and_save_minecraft_session(&tokens).await?;
                return Ok::<(), anyhow::Error>(());
            }
        }).await??;
        Ok(())
    }
    pub fn stop_all(&self) {
        self.stopping.store(true, Ordering::SeqCst);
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
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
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
    #[tokio::test]
    async fn real_core_create_settings_launch_stop_and_refresh_isolated() {
        let root = tempfile::tempdir().unwrap();
        let old = std::env::var_os("THEBOYS_LAUNCHER_ROOT_DIR");
        std::env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", root.path());
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        let s = Service::new(tx);
        s.run(Command::Create(CreateProfileRequest {
            name: "TUI isolated test".into(),
            game_version: "1.21.8".into(),
            loader: ModLoader::Vanilla,
            memory_mb: 4096,
        }))
        .await;
        let messages: Vec<_> = rx.try_iter().collect();
        assert!(messages.iter().any(|m| matches!(m, Message::Done(Ok(_)))));
        assert!(messages.iter().any(
            |m| matches!(m,Message::Snapshot(p,_,_) if p.iter().any(|p|p.name=="TUI isolated test"))
        ));
        let mut settings = core::load_settings().unwrap();
        settings.offline_username = "TerminalPlayer".into();
        s.run(Command::Settings(settings)).await;
        assert!(rx.try_iter().any(|m| matches!(m, Message::Done(Ok(_)))));
        s.run(Command::Refresh).await;
        assert!(rx
            .try_iter()
            .any(|m| matches!(m,Message::Snapshot(_,s,_) if s.offline_username=="TerminalPlayer")));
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
            s.play(&profile).await.unwrap();
            assert!(
                s.ensure_stopped(&profile).is_err(),
                "duplicate play must be rejected"
            );
            assert!(core::load_profiles()
                .unwrap()
                .iter()
                .find(|p| p.id == profile.id)
                .unwrap()
                .last_played
                .is_some());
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
        service.install_archive(&archive, title).await?;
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
                service.ensure_stopped(&p).is_err(),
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
