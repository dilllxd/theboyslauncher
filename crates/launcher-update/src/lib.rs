//! Quiet, per-user Velopack updates. Recovery runs outside the replaced installation.
mod recovery;
mod uninstall;
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
pub use recovery::{early_start, mark_healthy, take_notice};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
pub use uninstall::uninstall;
use velopack::{sources::HttpSource, UpdateCheck, UpdateManager, UpdateOptions, VelopackAsset};

pub const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Dev,
}
impl Channel {
    pub fn feed(self) -> String {
        let os = if cfg!(target_os = "windows") {
            "win"
        } else if cfg!(target_os = "macos") {
            "osx"
        } else {
            "linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        format!("{}-{os}-{arch}", self.name())
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Dev => "dev",
        }
    }
    // A fresh install follows the package the user chose. Only recognize our
    // exact platform feed so an unknown package can never opt into dev builds.
    fn from_manifest(feed: &str) -> Self {
        if feed == Self::Dev.feed() {
            Self::Dev
        } else {
            Self::Stable
        }
    }

    fn with_saved_choice(self, config: &Path) -> Self {
        match fs::read(config.join("update-channel.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self,
            Err(_) => Self::Stable,
        }
    }

    pub fn options(self) -> UpdateOptions {
        UpdateOptions {
            ExplicitChannel: Some(self.feed()),
            AllowVersionDowngrade: true,
            MaximumDeltasBeforeFallback: 3,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub version: String,
    pub download_percent: Option<u8>,
    pub channel: Channel,
    pub ready: bool,
    pub working: bool,
    pub text: String,
}
impl Default for State {
    fn default() -> Self {
        let (version, channel) = installed_identity();
        Self {
            version,
            download_percent: None,
            channel,
            ready: false,
            working: false,
            text: "Updates check quietly in the background.".into(),
        }
    }
}
/// Prefer the installed package identity, not the shared Rust crate version.
pub fn installed_version() -> String {
    installed_identity().0
}

fn installed_identity() -> (String, Channel) {
    use velopack::locator::{auto_locate_app_manifest, LocationContext};
    match auto_locate_app_manifest(LocationContext::FromCurrentExe) {
        Ok(locator) => (
            locator.get_manifest_version_full_string(),
            Channel::from_manifest(&locator.get_manifest_channel()),
        ),
        Err(_) => (
            option_env!("TBL_RELEASE_VERSION")
                .unwrap_or("Development build")
                .to_owned(),
            Channel::Stable,
        ),
    }
}

fn available_release(
    check: UpdateCheck,
) -> Result<Option<Box<velopack::UpdateInfo>>, &'static str> {
    match check {
        UpdateCheck::RemoteIsEmpty => {
            Err("No releases are available on this channel yet. We'll check again later.")
        }
        UpdateCheck::NoUpdateAvailable => Ok(None),
        UpdateCheck::UpdateAvailable(info) => Ok(Some(info)),
    }
}

fn record_download_progress(state: &Arc<Mutex<State>>, percent: i16) {
    if let Ok(mut state) = state.lock() {
        let percent = percent.clamp(0, 100) as u8;
        let percent = state.download_percent.unwrap_or(0).max(percent);
        state.download_percent = Some(percent);
        state.text = format!("Downloading launcher update {percent}%");
    }
}

#[derive(Clone)]
pub struct Updater {
    pub state: Arc<Mutex<State>>,
    config: PathBuf,
    recovery: PathBuf,
    // One lock serializes channel changes, downloads and apply. No stale-channel apply.
    operation: Arc<Mutex<()>>,
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    // Stage beside the destination so the old file stays readable until replacement.
    let dir = path
        .parent()
        .context("Missing updater settings directory")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, value)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
impl Updater {
    pub fn new(config: PathBuf) -> Result<Self> {
        fs::create_dir_all(&config)?;
        let recovery = config.parent().unwrap_or(&config).join("launcher-recovery");
        ensure!(
            !recovery.starts_with(&config),
            "Recovery must be outside launcher config"
        );
        fs::create_dir_all(&recovery)?;
        recovery::private_dir(&recovery)?;
        let mut state = State::default();
        state.channel = state.channel.with_saved_choice(&config);
        Ok(Self {
            state: Arc::new(Mutex::new(state)),
            config,
            recovery,
            operation: Arc::new(Mutex::new(())),
        })
    }
    fn manager(&self, channel: Channel) -> Result<UpdateManager> {
        let url = format!(
            "https://github.com/dilllxd/theboyslauncher/releases/download/launcher-{}",
            channel.name()
        );
        Ok(UpdateManager::new(
            HttpSource::new(&url),
            Some(channel.options()),
            None,
        )?)
    }
    pub fn snapshot(&self) -> State {
        self.state.lock().unwrap().clone()
    }
    pub fn start(&self) {
        let this = self.clone();
        std::thread::spawn(move || loop {
            background_priority();
            this.check();
            std::thread::sleep(INTERVAL);
        });
    }
    pub fn switch(&self, channel: Channel) -> Result<()> {
        let _op = self
            .operation
            .try_lock()
            .map_err(|_| anyhow::anyhow!("An update is busy. Try again in a moment."))?;
        self.select_channel(channel)?;
        drop(_op);
        let this = self.clone();
        std::thread::spawn(move || {
            background_priority();
            this.check()
        });
        Ok(())
    }
    fn select_channel(&self, channel: Channel) -> Result<()> {
        if !self.config.join("previous-channel.json").exists() {
            write_json(
                &self.config.join("previous-channel.json"),
                &self.snapshot().channel,
            )?;
        }
        write_json(&self.config.join("update-channel.json"), &channel)?;
        let _ = fs::remove_file(self.config.join("update-paused"));
        let mut state = self.state.lock().unwrap();
        state.channel = channel;
        state.ready = false;
        state.download_percent = None;
        state.text = "Checking your chosen update channel…".into();
        Ok(())
    }
    pub fn check(&self) {
        if self.config.join("update-paused").exists() {
            self.state.lock().unwrap().text =
                "Automatic updates paused after recovery. Choose a channel to retry.".into();
            return;
        }
        let Ok(_op) = self.operation.try_lock() else {
            return;
        };
        let lock = match fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.recovery.join("download.lock"))
        {
            Ok(f) => f,
            Err(_) => {
                self.state.lock().unwrap().text =
                    "Can't write to the launcher update folder. Check its permissions.".into();
                return;
            }
        };
        if lock.try_lock_exclusive().is_err() {
            self.state.lock().unwrap().text =
                "Another launcher may be updating. We'll check again later.".into();
            return;
        }
        let channel = self.snapshot().channel;
        {
            let mut s = self.state.lock().unwrap();
            s.working = true;
            s.download_percent = None;
            s.text = "Checking for launcher updates…".into();
        }
        let result = (|| -> Result<bool, &'static str> {
            let manager = self.manager(channel).map_err(|_| {
                if cfg!(target_os = "linux") {
                    "Can't find the launcher installation. Open TheBoysLauncher from its AppImage to get updates."
                } else {
                    "Can't find the launcher installation. Open the installed launcher to get updates."
                }
            })?;
            let check = manager
                .check_for_updates()
                .map_err(|_| "Couldn't check right now. We'll try again later.")?;
            if let Some(info) = available_release(check)? {
                record_download_progress(&self.state, 0);
                let (sender, receiver) = std::sync::mpsc::channel();
                let progress_state = Arc::clone(&self.state);
                // The SDK drops its sender when downloading/fallback finishes. Join
                // before clearing progress, so late messages cannot revive the bar.
                let reader = std::thread::spawn(move || {
                    for percent in receiver {
                        record_download_progress(&progress_state, percent);
                    }
                });
                let downloaded = manager.download_updates(&info, Some(sender));
                let _ = reader.join();
                downloaded
                    .map_err(|_| "Couldn't download the launcher update. We'll try again later.")?;
                // Do not use get_update_pending_restart: Velopack only returns NEWER
                // packages there, which silently breaks dev-to-stable downgrades.
                write_json(
                    &self.config.join("staged-update.json"),
                    &(channel, info.TargetFullRelease),
                ).map_err(|_| "Couldn't save the launcher update. Check your free space and folder permissions.")?;
                Ok(true)
            } else {
                Ok(false)
            }
        })();
        let mut s = self.state.lock().unwrap();
        s.working = false;
        s.download_percent = None;
        match result {
            Ok(ready) => {
                s.ready = ready;
                s.text = if ready {
                    "Ready when you are. Your game can keep running."
                } else {
                    "You're up to date."
                }
                .into();
            }
            Err(message) => s.text = message.into(),
        }
    }
    /// Called only while idle, either at startup or from the restart pill.
    pub fn apply(&self, game_running_or_busy: bool) -> Result<()> {
        ensure!(
            !game_running_or_busy,
            "Finish playing before restarting the launcher."
        );
        let _op = self
            .operation
            .try_lock()
            .map_err(|_| anyhow::anyhow!("An update is busy. Try again in a moment."))?;
        let state = self.snapshot();
        ensure!(!state.working, "An update is still downloading.");
        let manager = self.manager(state.channel)?;
        // A channel switch must never apply a cached release from the other channel.
        ensure!(
            state.ready,
            "Check this channel before applying its update."
        );
        let receipt: (Channel, VelopackAsset) =
            serde_json::from_slice(&fs::read(self.config.join("staged-update.json"))?)?;
        let asset = validate_receipt(state.channel, receipt)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.recovery.join("download.lock"))?;
        lock.try_lock_exclusive()
            .context("Another launcher is updating")?;
        let tx = recovery::prepare(&self.config, &self.recovery, &asset.Version)?;
        recovery::start_guardian(&tx)?;
        if let Err(error) = manager.apply_updates_and_restart_with_args(
            &asset,
            [
                "--launcher-update-health".to_owned(),
                tx.display().to_string(),
            ],
        ) {
            // Current process is still intact. Restore config and disarm watchdog.
            recovery::cancel(&tx)?;
            if let Ok(bytes) = fs::read(self.config.join("update-channel.json")) {
                if let Ok(channel) = serde_json::from_slice(&bytes) {
                    let mut state = self.state.lock().unwrap();
                    state.channel = channel;
                    state.ready = false;
                }
            }
            return Err(error.into());
        }
        Ok(())
    }
    /// Scan processes only if this launch could actually apply an update.
    pub fn startup_apply(&self, game_running: impl FnOnce() -> bool) -> Result<()> {
        if self.config.join("update-paused").exists() {
            return Ok(());
        }
        let channel = self.snapshot().channel;
        let receipt: Option<(Channel, VelopackAsset)> =
            fs::read(self.config.join("staged-update.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
        if receipt.is_some_and(|r| validate_receipt(channel, r).is_ok()) && !game_running() {
            self.state.lock().unwrap().ready = true;
            if let Err(error) = self.apply(false) {
                // The desktop keeps using this updater if startup apply fails.
                self.state.lock().unwrap().ready = false;
                return Err(error);
            }
        }
        Ok(())
    }
}

fn validate_receipt(channel: Channel, receipt: (Channel, VelopackAsset)) -> Result<VelopackAsset> {
    ensure!(
        receipt.0 == channel,
        "Cached update belongs to another channel"
    );
    let asset = receipt.1;
    ensure!(
        !asset.FileName.is_empty()
            && !asset.FileName.contains(['/', '\\'])
            && asset.Type.eq_ignore_ascii_case("Full"),
        "Invalid cached update package"
    );
    Ok(asset)
}

pub fn initialize() {
    velopack::VelopackApp::build()
        .set_auto_apply_on_startup(false)
        .run();
}

// Best effort, thread-local priority only. Never lower GPUI or game priority.
fn background_priority() {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::setpriority(
            libc::PRIO_PROCESS,
            libc::syscall(libc::SYS_gettid) as libc::id_t,
            19,
        );
    }
    #[cfg(target_os = "macos")]
    unsafe {
        libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, 19);
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentThread() -> *mut std::ffi::c_void;
            fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
        }
        unsafe {
            SetThreadPriority(GetCurrentThread(), 0x00010000);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_feed_is_not_an_up_to_date_result() {
        assert!(available_release(UpdateCheck::RemoteIsEmpty).is_err());
        assert!(available_release(UpdateCheck::NoUpdateAvailable)
            .unwrap()
            .is_none());
    }

    #[test]
    fn blocked_update_folder_does_not_leave_channel_check_in_progress() {
        let d = tempfile::tempdir().unwrap();
        let u = Updater::new(d.path().join("config")).unwrap();
        u.select_channel(Channel::Dev).unwrap();
        fs::create_dir(u.recovery.join("download.lock")).unwrap();
        u.check();
        let state = u.snapshot();
        assert!(!state.working);
        assert!(state.text.contains("folder"));
    }

    #[test]
    fn channels_are_explicit_and_allow_downgrade() {
        for c in [Channel::Stable, Channel::Dev] {
            let o = c.options();
            assert!(o.AllowVersionDowngrade);
            assert_eq!(o.ExplicitChannel, Some(c.feed()));
            assert_eq!(o.MaximumDeltasBeforeFallback, 3);
        }
        assert_ne!(Channel::Stable.feed(), Channel::Dev.feed());
    }
    #[test]
    fn fresh_install_uses_package_feed_until_the_user_switches() {
        let config = tempfile::tempdir().unwrap();
        for package in [Channel::Stable, Channel::Dev] {
            let channel = Channel::from_manifest(&package.feed());
            assert_eq!(channel.with_saved_choice(config.path()), package);
        }
        assert_eq!(Channel::from_manifest("dev-unknown"), Channel::Stable);
        let preference = config.path().join("update-channel.json");
        assert!(!preference.exists());
        fs::write(&preference, b"invalid").unwrap();
        assert_eq!(
            Channel::Dev.with_saved_choice(config.path()),
            Channel::Stable
        );
        fs::write(&preference, br#""stable""#).unwrap();
        assert_eq!(
            Channel::Dev.with_saved_choice(config.path()),
            Channel::Stable
        );
        fs::write(&preference, br#""dev""#).unwrap();
        assert_eq!(
            Channel::Stable.with_saved_choice(config.path()),
            Channel::Dev
        );
    }

    #[test]
    fn startup_scans_processes_only_for_a_valid_unpaused_receipt() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let updater = Updater::new(dir.path().join("config"))?;
        let receipt = updater.config.join("staged-update.json");
        let paused = updater.config.join("update-paused");
        let no_scan = || panic!("no applicable update");
        updater.startup_apply(no_scan)?;
        fs::write(&receipt, "{")?;
        updater.startup_apply(no_scan)?;
        let asset = VelopackAsset {
            FileName: "update-full.nupkg".into(),
            Type: "Full".into(),
            ..Default::default()
        };
        let channel = updater.snapshot().channel;
        let other = if channel == Channel::Dev {
            Channel::Stable
        } else {
            Channel::Dev
        };
        write_json(&receipt, &(other, &asset))?;
        updater.startup_apply(no_scan)?;
        write_json(&receipt, &(channel, &asset))?;
        fs::write(&paused, "")?;
        updater.startup_apply(no_scan)?;
        fs::remove_file(paused)?;
        let mut scanned = false;
        updater.startup_apply(|| {
            scanned = true;
            true
        })?;
        assert!(scanned && receipt.is_file());
        assert!(!updater.snapshot().ready);

        // A busy updater must not carry a false "restart now" into the desktop.
        let _busy = updater.operation.lock().unwrap();
        assert!(updater.startup_apply(|| false).is_err());
        assert!(!updater.snapshot().ready);
        Ok(())
    }

    #[test]
    fn downgrade_receipt_does_not_require_a_newer_version() {
        let asset = VelopackAsset {
            Version: "0.1.0".into(),
            FileName: "TheBoysLauncher-0.1.0-full.nupkg".into(),
            Type: "Full".into(),
            ..Default::default()
        };
        assert!(validate_receipt(Channel::Stable, (Channel::Stable, asset.clone())).is_ok());
        assert!(validate_receipt(Channel::Stable, (Channel::Dev, asset)).is_err());
    }
    #[test]
    fn failed_channel_replace_preserves_state_and_cleans_up() {
        let d = tempfile::tempdir().unwrap();
        let u = Updater::new(d.path().join("config")).unwrap();
        u.select_channel(Channel::Stable).unwrap();
        u.state.lock().unwrap().ready = true;
        // A directory blocks replacement even when tests run with elevated permissions.
        let path = u.config.join("update-channel.json");
        fs::rename(&path, u.config.join("saved-channel.json")).unwrap();
        fs::create_dir(&path).unwrap();
        let before = fs::read_dir(&u.config).unwrap().count();
        assert!(u.select_channel(Channel::Dev).is_err());
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(&u.config).unwrap().count(), before);
        assert_eq!(u.snapshot().channel, Channel::Stable);
        assert!(u.snapshot().ready);
    }

    #[test]
    fn saving_channel_does_not_overwrite_a_neighboring_file() {
        let d = tempfile::tempdir().unwrap();
        let u = Updater::new(d.path().join("config")).unwrap();
        u.select_channel(Channel::Stable).unwrap();
        let neighbor = u.config.join("update-channel.new");
        fs::write(&neighbor, b"unrelated").unwrap();
        u.select_channel(Channel::Dev).unwrap();
        assert_eq!(fs::read(neighbor).unwrap(), b"unrelated");
        assert_eq!(Channel::Stable.with_saved_choice(&u.config), Channel::Dev);
    }

    #[test]
    fn switch_persists_and_invalidates_old_download() {
        let d = tempfile::tempdir().unwrap();
        let u = Updater::new(d.path().join("config")).unwrap();
        u.state.lock().unwrap().ready = true;
        u.select_channel(Channel::Dev).unwrap();
        assert!(!u.snapshot().ready);
        u.state.lock().unwrap().ready = true;
        u.select_channel(Channel::Stable).unwrap();
        assert!(!u.snapshot().ready);
        assert_eq!(u.snapshot().channel, Channel::Stable);
        u.select_channel(Channel::Dev).unwrap();
        let restored = Updater::new(u.config.clone()).unwrap();
        assert_eq!(restored.snapshot().channel, Channel::Dev);
        assert!(!restored.snapshot().ready);
        assert!(restored.apply(true).is_err());
    }
}

// Keep command-line probes and recovery workers invisible in the GUI build.
pub(crate) fn windowless(command: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

#[cfg(test)]
mod download_progress_tests {
    use super::*;
    #[test]
    fn launcher_download_progress_is_bounded_and_never_moves_backwards() {
        let state = Arc::new(Mutex::new(State::default()));
        record_download_progress(&state, -5);
        assert_eq!(state.lock().unwrap().download_percent, Some(0));
        record_download_progress(&state, 70);
        record_download_progress(&state, 15); // delta fallback to a full download
        assert_eq!(state.lock().unwrap().download_percent, Some(70));
        record_download_progress(&state, 120);
        assert_eq!(state.lock().unwrap().download_percent, Some(100));
    }
    #[test]
    fn launcher_identity_is_never_the_shared_crate_version() {
        let version = installed_version();
        assert!(!version.trim().is_empty());
        assert_ne!(version, "0.1.0");
    }
}
