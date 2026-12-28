use super::{
    download_tracked,
    progress::{Counter, Progress},
    write_download_item_bytes, DownloadOutcome,
};
use crate::operation_event;
use anyhow::{anyhow, Result};
use shared::{
    DownloadItem, DownloadKind, DownloadPlan, LauncherEvent, LauncherEventKind, LauncherOperation,
    OperationPlan,
};
use std::{
    collections::{BTreeSet, HashMap},
    env,
};
use uuid::Uuid;

const DOWNLOAD_CONCURRENCY_ENV: &str = "THEBOYS_DOWNLOAD_CONCURRENCY";
const DEFAULT_DOWNLOAD_CONCURRENCY: usize = 8;
const MAX_DOWNLOAD_CONCURRENCY: usize = 32;

pub async fn execute_download_plan(plan: &DownloadPlan) -> Result<OperationPlan> {
    execute_download_plan_with_writer_and_events(plan, None, download_tracked, |_event| Ok(()))
        .await
}

pub async fn execute_download_plan_with_event_callback<F>(
    plan: &DownloadPlan,
    on_event: F,
) -> Result<OperationPlan>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    execute_download_plan_with_writer_and_events(plan, None, download_tracked, on_event).await
}

/// Desktop installations keep a local, best-effort record of network transfers.
pub async fn execute_install_downloads(
    plan: &DownloadPlan,
    on_event: impl FnMut(LauncherEvent) -> Result<()>,
) -> Result<OperationPlan> {
    let dirs = crate::prepare_launcher_directories().ok();
    execute_download_plan_with_writer_and_events(
        plan,
        dirs.as_ref().map(|d| std::path::Path::new(&d.log_dir)),
        download_tracked,
        on_event,
    )
    .await
}

pub fn execute_download_plan_with_bytes(
    plan: &DownloadPlan,
    bytes_by_id: &HashMap<String, Vec<u8>>,
) -> Result<OperationPlan> {
    execute_download_plan_with_outcomes(plan, |item| {
        let bytes = bytes_by_id
            .get(&item.id)
            .ok_or_else(|| anyhow!("missing fixture bytes for download '{}'", item.id))?;
        write_download_item_bytes(item, bytes)
    })
}

pub fn plan_download_artifacts(plan: &DownloadPlan) -> OperationPlan {
    build_download_operation_plan(plan, &HashMap::new())
}

async fn execute_download_plan_with_writer_and_events<F, Fut, E>(
    plan: &DownloadPlan,
    log_dir: Option<&std::path::Path>,
    writer: F,
    mut on_event: E,
) -> Result<OperationPlan>
where
    F: Fn(DownloadItem, Counter) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<DownloadOutcome>> + Send + 'static,
    E: FnMut(LauncherEvent) -> Result<()>,
{
    let operation_id = Uuid::new_v4();
    let total = plan.items.len().max(1);
    let mut events = Vec::new();
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Queued,
            format!("File download queued for {}", plan.version_id),
            Some(0),
        ),
    )?;
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Planning,
            download_plan_summary_message(plan),
            Some(10),
        ),
    )?;

    if plan.items.is_empty() {
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Completed,
                format!("No files to download for {}.", plan.version_id),
                Some(100),
            ),
        )?;

        return Ok(OperationPlan {
            operation_id,
            operation: LauncherOperation::DownloadArtifacts,
            subject_id: plan.version_id.clone(),
            events,
        });
    }

    let concurrency = if download_plan_has_duplicate_destinations(plan) {
        1
    } else {
        download_concurrency_limit()
    };
    let mut progress = Progress::new(plan, log_dir);
    let period = std::time::Duration::from_millis(250);
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut join_set = tokio::task::JoinSet::new();
    let mut next_index = 0usize;
    let mut completed = 0usize;
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Downloading,
            format!(
                "Preparing files: 0 of {} ready. Downloads are starting.",
                plan.items.len()
            ),
            Some(10),
        ),
    )?;

    while next_index < plan.items.len() || !join_set.is_empty() {
        while next_index < plan.items.len() && join_set.len() < concurrency {
            let index = next_index;
            let item = plan.items[index].clone();
            let writer = writer.clone();
            let counter = progress.start(index);
            join_set.spawn(async move { (index, writer(item, counter).await) });
            next_index += 1;
        }

        let joined = tokio::select! {
            joined = join_set.join_next() => joined,
            _ = tick.tick() => {
                let (percent, message) = progress.snapshot();
                // Transient samples never accumulate in the returned operation history.
                on_event(download_operation_event(
                    operation_id,
                    plan,
                    LauncherEventKind::Downloading,
                    message.unwrap_or_else(|| format!("Checking files · {completed} of {total} ready")),
                    Some(percent),
                ))?;
                continue;
            }
        }
        .ok_or_else(|| anyhow!("download worker set ended unexpectedly"))?;
        let (index, outcome) =
            joined.map_err(|error| anyhow!("download worker failed: {error}"))?;
        let item = &plan.items[index];
        let category = download_item_category(item, &plan.version_id);
        let before = progress.percent();
        progress.finish(index, outcome.as_ref().ok().copied());
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                push_download_event(
                    &mut events,
                    &mut on_event,
                    download_operation_event(
                        operation_id,
                        plan,
                        LauncherEventKind::Failed,
                        format!(
                            "Preparing files failed after {} of {} files. Problem area: {}.",
                            completed,
                            plan.items.len(),
                            category
                        ),
                        Some(before),
                    ),
                )?;
                return Err(download_artifact_error(item, error));
            }
        };
        completed += 1;
        let message = match outcome {
            DownloadOutcome::AlreadyPresent => {
                format!(
                    "Preparing files: {} of {} ready. Already had {}.",
                    completed,
                    plan.items.len(),
                    category
                )
            }
            DownloadOutcome::Downloaded => {
                format!(
                    "Preparing files: {} of {} ready. Downloaded {}.",
                    completed,
                    plan.items.len(),
                    category
                )
            }
        };
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Downloading,
                message,
                Some(if completed == total {
                    85
                } else {
                    progress.percent()
                }),
            ),
        )?;
    }

    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Verifying,
            "Verified downloaded files.",
            Some(92),
        ),
    )?;
    push_download_event(
        &mut events,
        &mut on_event,
        download_operation_event(
            operation_id,
            plan,
            LauncherEventKind::Completed,
            format!(
                "File download completed: {}.",
                download_plan_size_label(plan)
            ),
            Some(100),
        ),
    )?;

    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: plan.version_id.clone(),
        events,
    })
}

fn download_artifact_error(item: &DownloadItem, error: anyhow::Error) -> anyhow::Error {
    anyhow!("failed to download file '{}': {error:#}", item.id)
}

fn download_concurrency_limit() -> usize {
    env::var(DOWNLOAD_CONCURRENCY_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .map(|value| value.min(MAX_DOWNLOAD_CONCURRENCY))
        .unwrap_or(DEFAULT_DOWNLOAD_CONCURRENCY)
}

fn download_plan_has_duplicate_destinations(plan: &DownloadPlan) -> bool {
    let mut destinations = BTreeSet::new();
    plan.items
        .iter()
        .any(|item| !destinations.insert(&item.destination))
}

fn execute_download_plan_with_outcomes<F>(
    plan: &DownloadPlan,
    mut writer: F,
) -> Result<OperationPlan>
where
    F: FnMut(&DownloadItem) -> Result<DownloadOutcome>,
{
    let mut outcomes = HashMap::new();
    for item in &plan.items {
        outcomes.insert(item.id.clone(), writer(item)?);
    }
    Ok(build_download_operation_plan(plan, &outcomes))
}

fn build_download_operation_plan(
    plan: &DownloadPlan,
    outcomes: &HashMap<String, DownloadOutcome>,
) -> OperationPlan {
    let operation_id = Uuid::new_v4();
    let total = plan.items.len().max(1);
    let mut events = vec![
        operation_event(
            operation_id,
            LauncherEventKind::Queued,
            format!("File download queued for {}", plan.version_id),
            Some(0),
        ),
        operation_event(
            operation_id,
            LauncherEventKind::Planning,
            download_plan_summary_message(plan),
            Some(10),
        ),
    ];

    if plan.items.is_empty() {
        events.push(operation_event(
            operation_id,
            LauncherEventKind::Completed,
            format!("No files to download for {}.", plan.version_id),
            Some(100),
        ));

        return OperationPlan {
            operation_id,
            operation: LauncherOperation::DownloadArtifacts,
            subject_id: plan.version_id.clone(),
            events,
        };
    }

    for (index, item) in plan.items.iter().enumerate() {
        let progress = 10 + (((index + 1) * 75) / total) as u8;
        let message = match outcomes.get(&item.id) {
            Some(DownloadOutcome::AlreadyPresent) => {
                format!("File already present: {}", download_item_label(item))
            }
            Some(DownloadOutcome::Downloaded) => {
                format!("Downloaded file: {}", download_item_label(item))
            }
            None => format!("Artifact pending: {}", download_item_label(item)),
        };
        events.push(operation_event(
            operation_id,
            LauncherEventKind::Downloading,
            message,
            Some(progress.min(85)),
        ));
    }

    events.push(operation_event(
        operation_id,
        LauncherEventKind::Verifying,
        "Verified downloaded files.",
        Some(92),
    ));
    events.push(operation_event(
        operation_id,
        LauncherEventKind::Completed,
        format!(
            "File download completed: {}.",
            download_plan_size_label(plan)
        ),
        Some(100),
    ));

    OperationPlan {
        operation_id,
        operation: LauncherOperation::DownloadArtifacts,
        subject_id: plan.version_id.clone(),
        events,
    }
}

fn push_download_event<F>(
    events: &mut Vec<LauncherEvent>,
    on_event: &mut F,
    event: LauncherEvent,
) -> Result<()>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    on_event(event.clone())?;
    events.push(event);
    Ok(())
}

fn download_operation_event(
    operation_id: Uuid,
    plan: &DownloadPlan,
    kind: LauncherEventKind,
    message: impl Into<String>,
    progress_percent: Option<u8>,
) -> LauncherEvent {
    let mut event = operation_event(operation_id, kind, message, progress_percent);
    event.operation = Some(LauncherOperation::DownloadArtifacts);
    event.subject_id = Some(plan.version_id.clone());
    event
}

fn download_plan_summary_message(plan: &DownloadPlan) -> String {
    if plan.items.is_empty() {
        return format!("Resolved no files for {}.", plan.version_id);
    }
    format!(
        "Resolved {} file(s), {}.",
        plan.items.len(),
        download_plan_size_label(plan)
    )
}

fn download_plan_size_label(plan: &DownloadPlan) -> String {
    let known_size = plan.items.iter().filter_map(|item| item.size).sum::<u64>();
    let unknown_count = plan.items.iter().filter(|item| item.size.is_none()).count();
    match (known_size, unknown_count) {
        (0, 0) => "0 B".to_owned(),
        (_, 0) => format_download_size(known_size),
        (0, 1) => "1 file with unknown size".to_owned(),
        (0, count) => format!("{count} files with unknown sizes"),
        (_, 1) => format!(
            "{} known plus 1 unknown-size file",
            format_download_size(known_size)
        ),
        (_, count) => format!(
            "{} known plus {count} unknown-size files",
            format_download_size(known_size)
        ),
    }
}

fn download_item_label(item: &DownloadItem) -> String {
    match item.size {
        Some(size) => format!(
            "{} ({}, {})",
            item.id,
            download_kind_label(&item.kind),
            format_download_size(size)
        ),
        None => format!("{} ({})", item.id, download_kind_label(&item.kind)),
    }
}

pub(super) fn download_item_category(item: &DownloadItem, subject_id: &str) -> &'static str {
    let path = std::path::Path::new(&item.destination);
    if path
        .parent()
        .is_some_and(|p| p.ends_with("voicevanish-model"))
        && path.extension().is_some_and(|ext| ext == "onnx")
    {
        return "speech recognition model";
    }
    let subject = subject_id.to_ascii_lowercase();
    let category = match item.kind {
        DownloadKind::VersionJson => "Minecraft version metadata",
        DownloadKind::ClientJar => "Minecraft client",
        DownloadKind::AssetIndex | DownloadKind::AssetObject => "Minecraft assets",
        DownloadKind::Library => "Minecraft libraries",
        DownloadKind::NativeLibrary => "Minecraft native files",
        DownloadKind::PackFile | DownloadKind::PreservedPackFile => "pack files",
        DownloadKind::ModLoaderMetadata | DownloadKind::ModLoaderInstaller => "mod loader files",
        DownloadKind::JavaRuntimeArchive => "Java files",
    };
    if matches!(category, "pack files" | "Minecraft libraries")
        && (subject.contains("modloader")
            || subject.contains("forge")
            || subject.contains("neoforge")
            || subject.contains("fabric")
            || subject.contains("quilt"))
    {
        "mod loader files"
    } else {
        category
    }
}

fn download_kind_label(kind: &DownloadKind) -> &'static str {
    match kind {
        DownloadKind::VersionJson => "version metadata",
        DownloadKind::ClientJar => "client jar",
        DownloadKind::AssetIndex => "asset index",
        DownloadKind::AssetObject => "asset object",
        DownloadKind::Library => "library",
        DownloadKind::NativeLibrary => "native library",
        DownloadKind::PackFile => "pack file",
        DownloadKind::PreservedPackFile => "preserved pack file",
        DownloadKind::ModLoaderMetadata => "modloader metadata",
        DownloadKind::ModLoaderInstaller => "modloader installer",
        DownloadKind::JavaRuntimeArchive => "Java runtime archive",
    }
}

pub(super) fn format_download_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else if bytes < GB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{downloads::sha1_hex, downloads::tests::fixture};
    use std::{
        fs,
        path::Path,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Duration,
    };

    fn client_plan(root: &Path) -> DownloadPlan {
        DownloadPlan {
            version_id: "1.21.8".into(),
            items: vec![
                DownloadItem {
                    id: "client-1.21.8".into(),
                    sha1: Some(sha1_hex(b"client")),
                    size: Some(6),
                    ..fixture(&root.join("versions/1.21.8/client.jar"))
                },
                DownloadItem {
                    id: "library-example".into(),
                    kind: DownloadKind::Library,
                    sha1: Some(sha1_hex(b"library")),
                    size: Some(7),
                    ..fixture(&root.join("libraries/example.jar"))
                },
            ],
        }
    }

    #[test]
    fn download_plan_executor_writes_items_and_reports_progress() {
        let root = tempfile::tempdir().unwrap();
        let plan = client_plan(root.path());
        let bytes_by_id = HashMap::from([
            ("client-1.21.8".to_owned(), b"client".to_vec()),
            ("library-example".to_owned(), b"library".to_vec()),
        ]);

        let operation =
            execute_download_plan_with_bytes(&plan, &bytes_by_id).expect("plan should execute");

        assert_eq!(operation.operation, LauncherOperation::DownloadArtifacts);
        assert_eq!(operation.subject_id, "1.21.8");
        assert!(Path::new(&plan.items[0].destination).is_file());
        assert!(Path::new(&plan.items[1].destination).is_file());
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Downloaded file: client-1.21.8 (client jar, 6 B)"));
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Downloaded file: library-example (library, 7 B)"));
        assert_eq!(
            operation.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
    }

    #[tokio::test]
    async fn download_plan_executor_streams_live_progress_events() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let plan = client_plan(root.path());
        let mut streamed = Vec::new();

        let operation = execute_download_plan_with_writer_and_events(
            &plan,
            None,
            |item, _| {
                let outcome = if item.id == "client-1.21.8" {
                    DownloadOutcome::Downloaded
                } else {
                    DownloadOutcome::AlreadyPresent
                };
                std::future::ready(Ok(outcome))
            },
            |event| {
                streamed.push(event);
                Ok(())
            },
        )
        .await
        .expect("plan should execute");

        assert_eq!(streamed.len(), plan.items.len() + 5);
        assert_eq!(operation.events, streamed);
        assert!(streamed
            .iter()
            .all(|event| event.operation == Some(LauncherOperation::DownloadArtifacts)));
        assert!(streamed
            .iter()
            .all(|event| event.subject_id.as_deref() == Some("1.21.8")));
        assert_eq!(
            streamed.first().map(|event| &event.kind),
            Some(&LauncherEventKind::Queued)
        );
        assert_eq!(
            streamed[2].message,
            "Preparing files: 0 of 2 ready. Downloads are starting."
        );
        assert!(streamed
            .iter()
            .any(|event| event.message.ends_with("Downloaded Minecraft client.")));
        assert!(streamed
            .iter()
            .any(|event| event.message.ends_with("Already had Minecraft libraries.")));
        assert!(streamed
            .windows(2)
            .all(|pair| pair[0].progress_percent.unwrap_or(0)
                <= pair[1].progress_percent.unwrap_or(0)));
        assert_eq!(
            streamed.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
    }

    async fn peak_workers(plan: &DownloadPlan) -> usize {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let recorded = peak.clone();
        let operation = execute_download_plan_with_writer_and_events(
            plan,
            None,
            move |_item, _| {
                let active = active.clone();
                let peak = recorded.clone();
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(current, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(DownloadOutcome::Downloaded)
                }
            },
            |_event| Ok(()),
        )
        .await
        .expect("plan should execute");

        assert_eq!(
            operation.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
        peak.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn download_plan_executor_runs_independent_files_concurrently() {
        let root = tempfile::tempdir().unwrap();
        let plan = client_plan(root.path());
        assert_eq!(
            peak_workers(&plan).await,
            download_concurrency_limit().min(plan.items.len())
        );
    }

    #[tokio::test]
    async fn download_plan_executor_serializes_duplicate_destinations() {
        let root = tempfile::tempdir().unwrap();
        let mut plan = client_plan(root.path());
        plan.items[1].destination = plan.items[0].destination.clone();
        assert_eq!(peak_workers(&plan).await, 1);
    }

    #[test]
    fn download_plan_empty_plan_completes_without_verification_step() {
        let plan = DownloadPlan {
            version_id: "empty-pack".to_owned(),
            items: Vec::new(),
        };

        let operation = plan_download_artifacts(&plan);

        assert_eq!(operation.events.len(), 3);
        assert_eq!(
            operation
                .events
                .iter()
                .map(|event| &event.kind)
                .collect::<Vec<_>>(),
            vec![
                &LauncherEventKind::Queued,
                &LauncherEventKind::Planning,
                &LauncherEventKind::Completed,
            ]
        );
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "Resolved no files for empty-pack."));
        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "No files to download for empty-pack."));
    }

    #[tokio::test]
    async fn download_plan_empty_stream_completes_without_calling_writer() {
        let plan = DownloadPlan {
            version_id: "empty-pack".to_owned(),
            items: Vec::new(),
        };
        let mut streamed = Vec::new();

        let operation = execute_download_plan_with_writer_and_events(
            &plan,
            None,
            |_item, _| std::future::ready(Err(anyhow!("writer should not be called"))),
            |event| {
                streamed.push(event);
                Ok(())
            },
        )
        .await
        .expect("empty plan should complete");

        assert_eq!(streamed.len(), 3);
        assert_eq!(operation.events, streamed);
        assert_eq!(
            streamed.last().map(|event| event.message.as_str()),
            Some("No files to download for empty-pack.")
        );
    }

    #[tokio::test]
    async fn download_plan_executor_streams_failed_event_before_error() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let mut plan = client_plan(root.path());
        plan.items.truncate(1);
        let mut streamed = Vec::new();

        let error = execute_download_plan_with_writer_and_events(
            &plan,
            None,
            |_item, _| std::future::ready(Err(anyhow!("network unavailable"))),
            |event| {
                streamed.push(event);
                Ok(())
            },
        )
        .await
        .expect_err("failed download should return error");

        assert!(error
            .to_string()
            .contains("failed to download file 'client-1.21.8'"));
        assert!(error.to_string().contains("network unavailable"));
        assert!(
            streamed
                .iter()
                .any(|event| event.message
                    == "Preparing files: 0 of 1 ready. Downloads are starting.")
        );
        assert_eq!(
            streamed.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Failed)
        );
        let failed = streamed.last().expect("failed event should stream");
        assert_eq!(failed.progress_percent, Some(10));
        assert_eq!(failed.operation, Some(LauncherOperation::DownloadArtifacts));
        assert_eq!(failed.subject_id.as_deref(), Some("1.21.8"));
        assert_eq!(
            failed.message,
            "Preparing files failed after 0 of 1 files. Problem area: Minecraft client."
        );
    }

    #[test]
    fn download_plan_executor_reuses_existing_valid_items() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let mut plan = client_plan(root.path());
        plan.items.truncate(1);
        let destination = root.path().join("client.jar");
        fs::write(&destination, b"client").unwrap();
        plan.items[0].destination = crate::display_path(&destination);
        let bytes_by_id = HashMap::from([("client-1.21.8".to_owned(), b"client".to_vec())]);

        let operation =
            execute_download_plan_with_bytes(&plan, &bytes_by_id).expect("plan should execute");

        assert!(operation
            .events
            .iter()
            .any(|event| event.message == "File already present: client-1.21.8 (client jar, 6 B)"));
    }

    #[test]
    fn preserved_pack_file_executor_keeps_existing_destination() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let destination = root
            .path()
            .join("profiles/winterpack/config/user-options.txt");
        fs::create_dir_all(destination.parent().expect("destination has parent"))
            .expect("fixture directory should write");
        fs::write(&destination, b"user edits").expect("fixture should write");
        let remote_bytes = b"remote defaults";
        let plan = DownloadPlan {
            version_id: "winterpack".to_owned(),
            items: vec![DownloadItem {
                id: "winterpack-preserved-config-user-options".to_owned(),
                kind: DownloadKind::PreservedPackFile,
                sha1: Some(sha1_hex(remote_bytes)),
                size: Some(remote_bytes.len() as u64),
                ..fixture(&destination)
            }],
        };
        let bytes_by_id = HashMap::from([(
            "winterpack-preserved-config-user-options".to_owned(),
            remote_bytes.to_vec(),
        )]);

        let operation =
            execute_download_plan_with_bytes(&plan, &bytes_by_id).expect("plan should execute");

        assert_eq!(
            fs::read(&destination).expect("preserved file should remain readable"),
            b"user edits"
        );
        assert!(operation.events.iter().any(|event| event.message
            == "File already present: winterpack-preserved-config-user-options (preserved pack file, 15 B)"));
    }

    #[test]
    fn download_item_label_includes_kind_and_human_size() {
        let item = DownloadItem {
            id: "java-runtime".to_owned(),
            kind: DownloadKind::JavaRuntimeArchive,
            size: Some(5 * 1024 * 1024),
            ..fixture(Path::new("java.zip"))
        };

        assert_eq!(
            download_item_label(&item),
            "java-runtime (Java runtime archive, 5.0 MB)"
        );
        assert_eq!(format_download_size(1536), "1.5 KB");
        assert_eq!(format_download_size(2 * 1024 * 1024 * 1024), "2.0 GB");
    }

    #[test]
    fn download_plan_summary_includes_known_and_unknown_sizes() {
        let mut plan = client_plan(Path::new("cache"));
        plan.items[1].size = None;

        assert_eq!(
            download_plan_summary_message(&plan),
            "Resolved 2 file(s), 6 B known plus 1 unknown-size file."
        );
        assert_eq!(
            download_plan_size_label(&plan),
            "6 B known plus 1 unknown-size file"
        );
    }

    #[test]
    fn download_plan_executor_rejects_missing_fixture_bytes() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let plan = client_plan(root.path());
        assert!(execute_download_plan_with_bytes(&plan, &HashMap::new()).is_err());
    }
}

#[cfg(test)]
mod transfer_tests {
    use super::*;
    use crate::downloads::tests::fixture;
    use std::{fs, time::Duration};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn model_progress_arrives_before_completion_and_logs_only_safe_fields() {
        let root = tempfile::tempdir().unwrap();
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/private-source", server.local_addr().unwrap());
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let mut buf = [0; 1024];
            let (mut socket, _) = server.accept().await.unwrap();
            let mut used = 0;
            while !buf[..used].ends_with(b"\r\n\r\n") {
                let n = socket.read(&mut buf[used..]).await.unwrap();
                assert!(n > 0, "incomplete HTTP request");
                used += n;
            }
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhello",
                )
                .await
                .unwrap();
            rx.await.unwrap();
            socket.write_all(b"world").await.unwrap();
        });
        let plan = DownloadPlan {
            version_id: "private-pack".into(),
            items: vec![DownloadItem {
                url,
                id: "private-id".into(),
                kind: DownloadKind::PackFile,
                ..fixture(&root.path().join("voicevanish-model/encoder.onnx"))
            }],
        };
        let mut release = Some(tx);
        let op = tokio::time::timeout(
            Duration::from_secs(5),
            execute_download_plan_with_writer_and_events(
                &plan,
                Some(root.path()),
                download_tracked,
                |event| {
                    if event
                        .message
                        .starts_with("Downloading speech recognition model · 5 B of 10 B")
                    {
                        assert_eq!(event.progress_percent, Some(47));
                        if let Some(tx) = release.take() {
                            tx.send(()).unwrap();
                        }
                    }
                    Ok(())
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
        task.await.unwrap();
        assert_eq!(op.events.len(), 6);
        let log = fs::read_to_string(root.path().join("installation.log")).unwrap();
        assert!(log.contains("speech recognition model ok bytes=10 ms="));
        assert!(!log.contains("private") && !log.contains("encoder") && !log.contains("127.0.0.1"));
    }

    #[tokio::test]
    async fn failed_transfer_logs_retry_count_and_status() {
        use crate::tests::{http_response, serve_http_responses};
        let root = tempfile::tempdir().unwrap();
        let (url, _) = serve_http_responses(vec![
            http_response("503 Service Unavailable", ""),
            http_response("404 Not Found", ""),
        ]);
        let plan = DownloadPlan {
            version_id: "pack".into(),
            items: vec![DownloadItem {
                url,
                ..fixture(&root.path().join("client.jar"))
            }],
        };
        execute_download_plan_with_writer_and_events(
            &plan,
            Some(root.path()),
            download_tracked,
            |_| Ok(()),
        )
        .await
        .unwrap_err();
        let log = fs::read_to_string(root.path().join("installation.log")).unwrap();
        assert!(log.contains("failed bytes=0") && log.contains("retries=1 issue=http-404"));
    }
}
