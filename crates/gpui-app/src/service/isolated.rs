//! Service regressions that use launcher-core on a temporary filesystem.
//! Run the desktop suite with --test-threads=1. Directory overrides are process-wide.
use super::*;
use std::{
    ffi::OsString,
    path::Path,
    sync::mpsc::{sync_channel, Receiver},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DIRECTORY_KEYS: [&str; 5] = [
    "THEBOYS_LAUNCHER_ROOT_DIR",
    "THEBOYS_LAUNCHER_DATA_DIR",
    "THEBOYS_LAUNCHER_CONFIG_DIR",
    "THEBOYS_LAUNCHER_CACHE_DIR",
    "THEBOYS_LAUNCHER_LOG_DIR",
];

pub(super) struct Environment {
    previous: [Option<OsString>; DIRECTORY_KEYS.len()],
    _guard: tokio::sync::MutexGuard<'static, ()>,
}

impl Environment {
    pub(super) async fn at(root: &Path) -> Self {
        static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let guard = LOCK.lock().await;
        let env = Self {
            previous: DIRECTORY_KEYS.map(std::env::var_os),
            _guard: guard,
        };
        // A specific directory from the developer's shell overrides the test root.
        for key in &DIRECTORY_KEYS[1..] {
            std::env::remove_var(key);
        }
        std::env::set_var(DIRECTORY_KEYS[0], root);
        env
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        for (key, old) in DIRECTORY_KEYS.into_iter().zip(&self.previous) {
            match old {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

struct Fixture {
    service: Service,
    rx: Receiver<Message>,
    root: tempfile::TempDir,
    _env: Environment,
}

impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let env = Environment::at(root.path()).await;
        let (tx, rx) = sync_channel(128);
        Self {
            service: Service::new(tx),
            rx,
            root,
            _env: env,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.service.stop_all();
    }
}

fn create_profile() -> ProfileSummary {
    core::create_profile(CreateProfileRequest {
        name: "Desktop test".into(),
        game_version: "1.21.8".into(),
        loader: ModLoader::Vanilla,
        memory_mb: 4096,
    })
    .unwrap()
}

#[tokio::test]
async fn unreadable_library_can_be_retried_without_overwriting_profiles() {
    let app = Fixture::new().await;
    let profile = create_profile();
    let path = app.root.path().join("config/profiles.json");
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"{").unwrap();
    app.service.run(Command::Refresh).await;
    assert!(
        matches!(app.rx.try_recv(), Ok(Message::Done(Err(text))) if text.contains("saved launcher data"))
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"{");

    std::fs::write(path, original).unwrap();
    app.service.run(Command::Refresh).await;
    assert!(app
        .rx
        .try_iter()
        .any(|m| matches!(m, Message::Snapshot(profiles,_,_) if profiles.contains(&profile))));
}

#[tokio::test]
async fn snapshot_publishes_new_profiles_and_refresh_reloads_settings() {
    let app = Fixture::new().await;
    let profile = create_profile();
    app.service.snapshot().unwrap();
    assert!(app
        .rx
        .try_iter()
        .any(|m| matches!(m, Message::Snapshot(profiles,_,_) if profiles.contains(&profile))));
    let mut settings = core::load_settings().unwrap();
    settings.offline_username = "FixturePlayer".into();
    core::save_settings(&settings).unwrap();
    app.service.run(Command::Refresh).await;
    let refreshed = app
        .rx
        .try_iter()
        .filter_map(|msg| match msg {
            Message::Snapshot(_, settings, _) => Some(settings.offline_username),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(refreshed, ["FixturePlayer"]);
}

#[tokio::test]
async fn autosave_rolls_back_failed_edits_and_publishes_after_an_older_snapshot() {
    let app = Fixture::new().await;
    let p = create_profile();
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
    assert!(app.service.execute(command()).await.is_err());
    assert!(core::load_profiles().unwrap().contains(&p));
    std::fs::remove_dir(memory).unwrap();

    // Pause the old snapshot between sending RAM details and the profile.
    // An overlapping save must never publish ahead of that profile.
    let (tx, rx) = sync_channel(0);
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
async fn cancellation_before_first_poll_leaves_a_recoverable_recipe() {
    let app = Fixture::new().await;
    let s = &app.service;
    let brand_new = create_profile();
    let first_poll = s.start_preparation(&brand_new);
    // Default #[tokio::test] runtime is single-threaded: worker has not been polled.
    assert!(s.load_recipe(&brand_new.id).unwrap().unwrap().pending);
    s.cancel_preparation(&brand_new.id);
    assert!(first_poll.wait().await.unwrap_err().contains("cancelled"));
    assert!(
        !s.load_recipe(&brand_new.id)
            .unwrap()
            .unwrap()
            .resume_on_startup
    );
    let (fresh_tx, fresh_rx) = sync_channel(32);
    let restarted = Service::new(fresh_tx);
    restarted.snapshot().unwrap();
    assert!(fresh_rx
        .try_iter()
        .any(|m| matches!(m, Message::PendingPreparations(ids) if ids.contains(&brand_new.id))));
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
}

#[tokio::test]
async fn failed_update_restores_version_loader_settings_and_recipe() -> Result<()> {
    let app = Fixture::new().await;
    let s = &app.service;
    let mut profile = create_profile();
    profile.loader = ModLoader::Fabric;
    profile.installed_pack_version = Some("old".into());
    core::persist_installed_pack_profile(profile.clone())?;
    let dirs = core::prepare_launcher_directories()?;
    let loader = core::profile_loader_metadata_path(&profile, &dirs)?.unwrap();
    let root = crate::library::profile_root(&profile.id)?;
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(loader.parent().unwrap())?;
    std::fs::write(&loader, b"old loader")?;
    std::fs::write(root.join(".memory.json"), b"old settings")?;
    s.save_recipe(&profile.id, &PreparationRecipe::default())?;
    let checkpoint = rollback::Checkpoint::capture(s, &profile, &dirs)?;
    s.mark_pending(&profile.id)?;
    let mut updated = profile.clone();
    updated.installed_pack_version = Some("new".into());
    core::persist_installed_pack_profile(updated)?;
    std::fs::write(&loader, b"new loader")?;
    std::fs::write(root.join(".memory.json"), b"new settings")?;
    std::fs::write(root.join(".pack-mods.json"), b"new mods")?;
    checkpoint.restore()?;
    assert_eq!(std::fs::read(&loader)?, b"old loader");
    assert_eq!(std::fs::read(root.join(".memory.json"))?, b"old settings");
    assert!(!root.join(".pack-mods.json").exists());
    assert!(core::load_profiles()?.contains(&profile));
    assert!(s.can_restore_update(&profile.id));
    let checkpoint = rollback::Checkpoint::capture(s, &profile, &dirs)?;
    s.mark_pending(&profile.id)?;
    std::fs::write(
        Service::recipe_root()?.join(format!("{}.update.json", profile.id)),
        b"{}",
    )?;
    assert!(checkpoint.restore().is_err());
    assert!(!s.can_restore_update(&profile.id));
    assert!(s.load_recipe(&profile.id)?.unwrap().pending);
    Ok(())
}

#[tokio::test]
async fn startup_resumes_interrupted_preparation_once_without_replaying_cancelled_work(
) -> Result<()> {
    let app = Fixture::new().await;
    let profile = create_profile();
    let recipe = PreparationRecipe {
        loader: Some("pin".into()),
        pending: true,
        resume_on_startup: true,
        ..Default::default()
    };
    app.service.save_recipe(&profile.id, &recipe)?;
    // Hold the cache lock so there is no real Java or network work.
    let _cache = app.service.preparation_io.lock().await;
    app.service.execute(Command::Refresh).await?;
    assert!(app.service.preparations.active(&profile.id));
    let saved = app.service.load_recipe(&profile.id)?.unwrap();
    assert_eq!(saved.loader.as_deref(), Some("pin"));
    assert!(saved.pending && !saved.resume_on_startup && !saved.game_only);
    app.service.stop_all();

    let restarted = Service::new(app.service.tx.clone());
    restarted.execute(Command::Refresh).await?;
    assert!(restarted.preparations.existing(&profile.id).is_none());
    Ok(())
}

#[tokio::test]
async fn failed_provider_install_cannot_resume_outside_the_pack_or_loop_at_startup() -> Result<()> {
    let app = Fixture::new().await;
    let profile = create_profile();
    let other = app.root.path().join("other-pack.jar");
    std::fs::write(&other, b"personal")?;
    let plan = DownloadPlan {
        version_id: "fixture".into(),
        items: vec![DownloadItem {
            id: "fixture".into(),
            kind: DownloadKind::PackFile,
            url: "invalid".into(),
            destination: other.to_string_lossy().into_owned(),
            size: Some(1),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
        }],
    };
    let mut recipe = PreparationRecipe {
        files: Some(plan),
        pending: true,
        resume_on_startup: true,
        ..Default::default()
    };
    let s = &app.service;
    s.save_recipe(&profile.id, &recipe)?;
    let error = s.prepare_recipe(&profile).await.unwrap_err();
    assert!(error.to_string().contains("folder has changed"));
    assert!(!s.load_recipe(&profile.id)?.unwrap().resume_on_startup);
    assert_eq!(std::fs::read(&other)?, b"personal");
    // A repair of a previously installed pack must skip the saved pack file
    // plan entirely, even after cancellation or a restart.
    recipe.pending = false;
    recipe.resume_on_startup = false;
    s.save_recipe(&profile.id, &recipe)?;
    let repair = s.mark_pending(&profile.id)?;
    assert!(repair.game_only && repair.pending && repair.resume_on_startup);
    s.pause_resume(&profile.id)?;
    assert!(s.mark_pending(&profile.id)?.game_only);
    Ok(())
}

#[tokio::test]
async fn dismissing_an_unregistered_install_never_deletes_an_existing_pack() -> Result<()> {
    let app = Fixture::new().await;
    let profile = create_profile();
    let s = &app.service;
    let before = core::load_profiles()?;
    s.install_sources.lock().unwrap().insert(
        profile.id.clone(),
        InstallSource::OptionalMod(profile.clone(), "fixture".into()),
    );
    s.execute(Command::DismissInstall(profile.id.clone()))
        .await?;
    assert_eq!(core::load_profiles()?, before);
    assert!(s.install_sources.lock().unwrap().is_empty());
    assert!(app
        .rx
        .try_iter()
        .any(|m| matches!(m, Message::InstallRemoved(id) if id == profile.id)));
    assert!(s
        .execute(Command::DismissInstall(profile.id))
        .await
        .is_err());
    Ok(())
}

#[tokio::test]
async fn cancelled_store_update_keeps_play_available_and_clears_update_source() {
    let app = Fixture::new().await;
    let s = &app.service;
    let profile = create_profile();
    let mut pack = crate::store::parse(crate::store::BUNDLED.as_bytes())
        .unwrap()
        .remove(0);
    let before = core::load_profiles().unwrap();
    pack.entry.id = profile.id.clone();
    s.queue_install(profile.clone(), InstallSource::Store(pack, true))
        .unwrap();
    let first = s.preparations.existing(&profile.id).unwrap();
    s.cancel_preparation(&profile.id);
    first.wait().await.unwrap();
    assert!(s.load_recipe(&profile.id).unwrap().is_none());
    assert_eq!(core::load_profiles().unwrap(), before);
    assert!(!s.updating(&profile.id));
    assert!(app
        .rx
        .try_iter()
        .any(|m| matches!(m, Message::UpdateRestored(id, _) if id == profile.id)));
    let recipe = PreparationRecipe {
        loader: Some("fixture-loader-pin".into()),
        pending: true,
        ..Default::default()
    };
    s.save_recipe(&profile.id, &recipe).unwrap();
    assert_eq!(
        s.load_recipe(&profile.id)
            .unwrap()
            .unwrap()
            .loader
            .as_deref(),
        Some("fixture-loader-pin")
    );
    let dirs = core::prepare_launcher_directories().unwrap();
    assert!(!s
        .recipe_path(&profile.id)
        .unwrap()
        .starts_with(PathBuf::from(dirs.data_dir).join("profiles")));
    // This Service retains the cancelled store-update job for the same ID.
    // Its terminal message already represents the pack, so snapshot must not
    // overwrite that state with generic restart recovery. A fresh Service must.
    assert!(s.preparations.existing(&profile.id).is_some());
    s.snapshot().unwrap();
    let pending: Vec<_> = app
        .rx
        .try_iter()
        .filter_map(|message| match message {
            Message::PendingPreparations(ids) => Some(ids),
            _ => None,
        })
        .collect();
    assert_eq!(pending.len(), 1);
    assert!(!pending[0].contains(&profile.id));

    let (fresh_tx, fresh_rx) = sync_channel(32);
    let restarted = Service::new(fresh_tx);
    restarted.snapshot().unwrap();
    assert!(fresh_rx
        .try_iter()
        .any(|m| matches!(m, Message::PendingPreparations(ids) if ids.contains(&profile.id))));
}

#[tokio::test]
async fn duplicate_preparations_share_one_job_until_cancellation() {
    let app = Fixture::new().await;
    let s = &app.service;
    let profile = create_profile();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let first = s.start_job(&profile, move |service| async move {
        service.note("Fixture files", Some(42));
        started_tx.send(()).unwrap();
        std::future::pending::<Result<()>>().await
    });
    let joined = s.start_job(&profile, |_| async { panic!("duplicate preparation") });
    assert!(Arc::ptr_eq(&first, &joined));
    assert!(s.ensure_mutable(&profile.id).is_err());

    started_rx.await.unwrap();
    s.cancel_preparation(&profile.id);
    assert!(first.wait().await.unwrap_err().contains("cancelled"));
    let retried = s.start_job(&profile, |_| async { Ok(()) });
    retried.wait().await.unwrap();
    let reports = app.rx.try_iter().filter(|m| matches!(m,
        Message::Preparation(id, message, Some(4), true) if id == &profile.id && message == "Fixture files"
    )).count();
    assert_eq!(reports, 1);
}

fn assert_stale_progress_is_ignored(rx: &Receiver<Message>, stale: Service) {
    rx.try_iter().for_each(drop);
    stale.note("stale event", Some(99));
    assert!(!rx
        .try_iter()
        .any(|m| matches!(m, Message::Preparation(_, _, _, true))));
}

#[tokio::test]
async fn source_cancellation_cleans_staging_before_retry_and_keeps_originals() {
    let app = Fixture::new().await;
    let s = &app.service;
    let before = core::load_profiles().unwrap();
    for stage in [
        "Reading pack information",
        "Downloading pack archive",
        "Downloading pack files",
    ] {
        let pending = Service::pending_profile(
            format!("source-{}", uuid::Uuid::new_v4()),
            "Source fixture".into(),
        );
        let staged = app.root.path().join(&pending.id);
        std::fs::create_dir(&staged).unwrap();
        std::fs::write(staged.join("partial"), b"partial").unwrap();
        let untouched = app.root.path().join("original-source");
        std::fs::write(&untouched, b"original").unwrap();
        let path = staged.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let job = s.start_job(&pending, move |service| async move {
            let _owned = PendingInstall {
                path,
                committed: false,
            };
            service.note(stage, Some(12));
            let _ = started_tx.send(service);
            std::future::pending::<Result<()>>().await
        });
        let stale = started_rx.await.unwrap();
        s.cancel_preparation(&pending.id);
        assert!(job.wait().await.is_err());

        assert_stale_progress_is_ignored(&app.rx, stale);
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
        assert_eq!(core::load_profiles().unwrap(), before);
    }
}

async fn accept_download(listener: &TcpListener, length: usize) -> tokio::net::TcpStream {
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(socket.read_u8().await.unwrap());
    }
    let header =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
    socket.write_all(header.as_bytes()).await.unwrap();
    socket
}

fn download_body(kind: &DownloadKind) -> Vec<u8> {
    if *kind != DownloadKind::ModLoaderInstaller {
        return b"packdone".to_vec();
    }
    use std::io::Write;
    let mut jar = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    jar.start_file("version.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    jar.write_all(br#"{"mainClass":"fixture.Main"}"#).unwrap();
    jar.finish().unwrap().into_inner()
}

#[tokio::test]
async fn interrupted_http_downloads_publish_only_the_complete_retry() {
    let app = Fixture::new().await;
    let s = &app.service;
    let before = core::load_profiles().unwrap();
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

        let body = download_body(&download_kind);
        let response = body.clone();
        let server = tokio::spawn(async move {
            let mut socket = accept_download(&listener, response.len()).await;
            socket
                .write_all(&response[..response.len() / 2])
                .await
                .unwrap();
            let _ = body_tx.send(());
            let _ = release_rx.await;
            drop(socket);

            let mut socket = accept_download(&listener, response.len()).await;
            socket.write_all(&response).await.unwrap();
        });
        let destination = app.root.path().join(format!("download-{kind}"));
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
            service.downloads(&first_plan, kind).await
        });
        tokio::time::timeout(Duration::from_secs(5), body_rx)
            .await
            .unwrap()
            .unwrap();
        assert!(app.rx.try_iter().any(|message| matches!(message,
            Message::Preparation(id, text, Some(_), true)
                if id == pending.id && text.starts_with(kind) && text.contains("0 of 1") && !text.contains("http://")
        )));
        s.cancel_preparation(&pending.id);
        assert!(first.wait().await.is_err());
        let _ = release_tx.send(());
        assert!(!destination.exists());
        s.start_job(&pending, move |service| async move {
            service.downloads(&plan, kind).await
        })
        .wait()
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(destination).unwrap(), body);
        assert_eq!(core::load_profiles().unwrap(), before);
    }
}

#[tokio::test]
async fn registration_hands_the_active_job_to_the_installed_profile() {
    let app = Fixture::new().await;
    let s = &app.service;
    let profile = create_profile();
    let before = core::load_profiles().unwrap();
    let pending = Service::pending_profile("source-handoff".into(), profile.name.clone());
    let real = profile.clone();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let handoff = s.start_job(&pending, move |service| async move {
        service.register_install(&real)?;
        service.note("Downloading remaining files", Some(50));
        let _ = started_tx.send(service);
        std::future::pending::<Result<()>>().await
    });
    let stale = started_rx.await.unwrap();
    let joined = s.start_job(&profile, |_| async {
        panic!("handoff restarted downloads");
    });
    assert!(Arc::ptr_eq(&handoff, &joined));
    assert_eq!(core::load_profiles().unwrap(), before);
    s.cancel_preparation(&profile.id);
    assert!(handoff.wait().await.unwrap_err().contains("cancelled"));

    assert_stale_progress_is_ignored(&app.rx, stale);
    s.start_job(&profile, |_| async { Ok(()) })
        .wait()
        .await
        .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn play_requires_sign_in_and_stop_terminates_a_fixture_process() {
    use std::os::unix::fs::PermissionsExt;
    let app = Fixture::new().await;
    let s = &app.service;
    let profile = create_profile();
    let java = app.root.path().join("fixture-java");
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
        "assetIndex":{"id":"desktop-smoke","sha1":"0000000000000000000000000000000000000000","size":2,"url":"https://example.invalid/assets.json"},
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
    std::fs::write(cache.join("assets/indexes/desktop-smoke.json"), b"{}").unwrap();
    std::fs::create_dir_all(
        PathBuf::from(&dirs.data_dir)
            .join("profiles")
            .join(&profile.id),
    )
    .unwrap();
    let plan = core::build_offline_launch_plan(&profile.id, &settings, &dirs).unwrap();
    let spec = core::build_process_command_spec(&plan).unwrap();
    // Fixture intentionally has no account. Service must reject before spawn/network.
    assert!(s
        .play(&profile, None, None)
        .await
        .unwrap_err()
        .to_string()
        .contains("Microsoft"));
    let child = s.processes.spawn(spec).unwrap();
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

#[tokio::test]
async fn account_picker_and_refresh_follow_the_same_active_account() {
    let app = Fixture::new().await;
    let dirs = core::prepare_launcher_directories().unwrap();
    let heads = crate::account_switcher::head_dir(Path::new(&dirs.cache_dir));
    std::fs::create_dir_all(&heads).unwrap();
    for (id, username, expiry) in [(1, "Ready", 3600), (2, "Expiring", 30)] {
        let uuid = uuid::Uuid::from_u128(id);
        // Fresh cache entries keep this test offline.
        std::fs::write(heads.join(format!("{}.png", uuid.simple())), []).unwrap();
        let stored = now();
        core::save_minecraft_session(StoredMinecraftSession {
            session: MinecraftSession {
                username: username.into(),
                uuid,
                access_token: "fixture".into(),
            },
            account_id: Some(username.into()),
            expires_at_unix_seconds: Some(stored + expiry),
            microsoft_refresh_token: None,
            microsoft_client_id: None,
            microsoft_user_id: None,
            microsoft_scopes: None,
            stored_at_unix_seconds: stored,
        })
        .unwrap();
    }
    for (username, refresh) in [("Expiring", true), ("Ready", false)] {
        core::select_minecraft_account(username).unwrap();
        assert_eq!(app.service.snapshot().unwrap(), refresh);
        let mut messages = app.rx.try_iter();
        assert!(messages
            .any(|msg| matches!(msg, Message::Snapshot(_, _, Some(ref user)) if user == username)));
        assert!(
            messages.any(|msg| matches!(msg, Message::Accounts(ref accounts)
            if accounts.iter().find(|a| a.active).unwrap().name == username))
        );
    }
}

#[tokio::test]
async fn interrupted_store_recipe_recovers_versions_without_resetting_player_options() {
    let app = Fixture::new().await;
    let mut profile = create_profile();
    let mut next = profile.clone();
    next.loader = ModLoader::Fabric;
    next.game_version = "1.21.1".into();
    next.installed_pack_version = Some("v2".into());
    let recipe = PreparationRecipe {
        pending: true,
        store_target: Some(StoreTarget::from_profile(&next)),
        ..Default::default()
    };
    app.service.save_recipe(&profile.id, &recipe).unwrap();
    // Simulate the older profile still being on disk, with a later personal edit.
    profile.memory_mb = 6144;
    let retry = app.service.mark_pending(&profile.id).unwrap();
    let recovered = retry.store_target.unwrap().apply(profile);
    next.memory_mb = 6144;
    assert_eq!(recovered, next);
}

#[tokio::test]
async fn removing_a_pack_keeps_it_recoverable_after_restart() -> Result<()> {
    let app = Fixture::new().await;
    let profile = create_profile();
    let live = crate::library::profile_root(&profile.id)?;
    app.service.save_recipe(
        &profile.id,
        &PreparationRecipe {
            pending: true,
            loader: Some("preserved".into()),
            ..Default::default()
        },
    )?;
    std::fs::create_dir_all(live.join("saves/Island"))?;
    std::fs::write(live.join("saves/Island/level.dat"), b"keep")?;
    app.service
        .execute(Command::Delete(profile.clone()))
        .await?;
    assert!(!live.exists());
    let restarted = Service::new(app.service.tx.clone());
    restarted.execute(Command::Recovery).await?;
    let removed = app
        .rx
        .try_iter()
        .find_map(|m| match m {
            Message::Recovery(mut items) => items.pop(),
            _ => None,
        })
        .context("removed pack should appear in Recovery")?;
    assert_eq!(removed.kind, core::recovery::Kind::Pack);
    restarted.execute(Command::Restore(removed)).await?;
    assert_eq!(std::fs::read(live.join("saves/Island/level.dat"))?, b"keep");
    assert!(core::load_profiles()?.contains(&profile));
    let restored = restarted.load_recipe(&profile.id)?.unwrap();
    assert!(restored.pending && !restored.resume_on_startup);
    assert_eq!(restored.loader.as_deref(), Some("preserved"));
    assert!(core::recovery::entries()?.is_empty());
    Ok(())
}
