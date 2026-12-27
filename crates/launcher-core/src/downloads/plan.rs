use super::{download_item, write_download_item_bytes, DownloadOutcome};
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
    execute_download_plan_with_concurrent_writer_and_events(
        plan,
        |item| async move { download_item(&item).await },
        |_event| Ok(()),
    )
    .await
}

pub async fn execute_download_plan_with_event_callback<F>(
    plan: &DownloadPlan,
    on_event: F,
) -> Result<OperationPlan>
where
    F: FnMut(LauncherEvent) -> Result<()>,
{
    execute_download_plan_with_concurrent_writer_and_events(
        plan,
        |item| async move { download_item(&item).await },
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

#[cfg(test)]
async fn execute_download_plan_with_writer_and_events<F, Fut, E>(
    plan: &DownloadPlan,
    mut writer: F,
    mut on_event: E,
) -> Result<OperationPlan>
where
    F: FnMut(&DownloadItem) -> Fut,
    Fut: std::future::Future<Output = Result<DownloadOutcome>>,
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

    for (index, item) in plan.items.iter().enumerate() {
        let start_progress = 10 + ((index * 75) / total) as u8;
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Downloading,
                format!("Downloading file: {}", download_item_label(item)),
                Some(start_progress.min(84)),
            ),
        )?;

        let progress = 10 + (((index + 1) * 75) / total) as u8;
        let outcome = match writer(item).await {
            Ok(outcome) => outcome,
            Err(error) => {
                push_download_event(
                    &mut events,
                    &mut on_event,
                    download_operation_event(
                        operation_id,
                        plan,
                        LauncherEventKind::Failed,
                        format!("Failed file: {}", download_item_label(item)),
                        Some(progress.min(85)),
                    ),
                )?;
                return Err(download_artifact_error(item, error));
            }
        };
        let message = match outcome {
            DownloadOutcome::AlreadyPresent => {
                format!("File already present: {}", download_item_label(item))
            }
            DownloadOutcome::Downloaded => {
                format!("Downloaded file: {}", download_item_label(item))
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
                Some(progress.min(85)),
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

async fn execute_download_plan_with_concurrent_writer_and_events<F, Fut, E>(
    plan: &DownloadPlan,
    writer: F,
    mut on_event: E,
) -> Result<OperationPlan>
where
    F: Fn(DownloadItem) -> Fut + Clone + Send + Sync + 'static,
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
    let mut outcomes = HashMap::new();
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
            let item = plan.items[next_index].clone();
            let writer = writer.clone();
            join_set.spawn(async move {
                let outcome = writer(item.clone()).await;
                (item, outcome)
            });
            next_index += 1;
        }

        let joined = join_set
            .join_next()
            .await
            .ok_or_else(|| anyhow!("download worker set ended unexpectedly"))?;
        let (item, outcome) = joined.map_err(|error| anyhow!("download worker failed: {error}"))?;
        completed += 1;
        let progress = (20 + ((completed * 65) / total) as u8).min(85);
        let category = download_item_category(&item, &plan.version_id);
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
                            completed.saturating_sub(1),
                            plan.items.len(),
                            category
                        ),
                        Some(progress),
                    ),
                )?;
                return Err(download_artifact_error(&item, error));
            }
        };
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
        outcomes.insert(item.id.clone(), outcome);
        push_download_event(
            &mut events,
            &mut on_event,
            download_operation_event(
                operation_id,
                plan,
                LauncherEventKind::Downloading,
                message,
                Some(progress),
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
        .any(|item| !destinations.insert(item.destination.clone()))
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

fn download_item_category(item: &DownloadItem, subject_id: &str) -> &'static str {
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

fn format_download_size(bytes: u64) -> String {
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
    use crate::{display_path, sha1_hex};
    use std::{fs, path::Path, sync::atomic::Ordering, time::Duration};
    #[test]
    fn download_plan_executor_writes_items_and_reports_progress() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let client_bytes = b"client";
        let library_bytes = b"library";
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![
                DownloadItem {
                    id: "client-1.21.8".to_owned(),
                    kind: DownloadKind::ClientJar,
                    url: "https://example.invalid/client.jar".to_owned(),
                    sha1: Some(sha1_hex(client_bytes)),
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(client_bytes.len() as u64),
                    destination: display_path(&root.path().join("versions/1.21.8/client.jar")),
                },
                DownloadItem {
                    id: "library-example".to_owned(),
                    kind: DownloadKind::Library,
                    url: "https://example.invalid/library.jar".to_owned(),
                    sha1: Some(sha1_hex(library_bytes)),
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(library_bytes.len() as u64),
                    destination: display_path(&root.path().join("libraries/example.jar")),
                },
            ],
        };
        let bytes_by_id = HashMap::from([
            ("client-1.21.8".to_owned(), client_bytes.to_vec()),
            ("library-example".to_owned(), library_bytes.to_vec()),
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
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![
                DownloadItem {
                    id: "client-1.21.8".to_owned(),
                    kind: DownloadKind::ClientJar,
                    url: "https://example.invalid/client.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(6),
                    destination: display_path(&root.path().join("versions/1.21.8/client.jar")),
                },
                DownloadItem {
                    id: "library-example".to_owned(),
                    kind: DownloadKind::Library,
                    url: "https://example.invalid/library.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(7),
                    destination: display_path(&root.path().join("libraries/example.jar")),
                },
            ],
        };
        let mut streamed = Vec::new();

        let operation = execute_download_plan_with_writer_and_events(
            &plan,
            |item| {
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

        assert_eq!(streamed.len(), (plan.items.len() * 2) + 4);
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
        assert!(streamed
            .iter()
            .any(|event| event.message == "Downloaded file: client-1.21.8 (client jar, 6 B)"));
        assert!(streamed
            .iter()
            .any(|event| event.message == "File already present: library-example (library, 7 B)"));
        let client_start_index = streamed
            .iter()
            .position(|event| event.message == "Downloading file: client-1.21.8 (client jar, 6 B)")
            .expect("client start event should stream");
        let client_done_index = streamed
            .iter()
            .position(|event| event.message == "Downloaded file: client-1.21.8 (client jar, 6 B)")
            .expect("client done event should stream");
        assert!(client_start_index < client_done_index);
        assert!(streamed
            .windows(2)
            .all(|pair| pair[0].progress_percent.unwrap_or(0)
                <= pair[1].progress_percent.unwrap_or(0)));
        assert_eq!(
            streamed.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
    }

    #[tokio::test]
    async fn download_plan_executor_runs_independent_files_concurrently() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let plan = DownloadPlan {
            version_id: "fast-pack".to_owned(),
            items: (0..3)
                .map(|index| DownloadItem {
                    id: format!("file-{index}"),
                    kind: DownloadKind::PackFile,
                    url: format!("https://example.invalid/file-{index}.toml"),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(5),
                    destination: display_path(
                        &root.path().join(format!("config/file-{index}.toml")),
                    ),
                })
                .collect(),
        };
        let active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let max_active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let active_for_writer = std::sync::Arc::clone(&active);
        let max_for_writer = std::sync::Arc::clone(&max_active);

        let operation = execute_download_plan_with_concurrent_writer_and_events(
            &plan,
            move |_item| {
                let active = std::sync::Arc::clone(&active_for_writer);
                let max_active = std::sync::Arc::clone(&max_for_writer);
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    max_active.fetch_max(current, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(DownloadOutcome::Downloaded)
                }
            },
            |_event| Ok(()),
        )
        .await
        .expect("plan should execute");

        assert!(max_active.load(Ordering::SeqCst) > 1);
        assert_eq!(
            operation.events.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Completed)
        );
    }

    #[tokio::test]
    async fn download_plan_executor_serializes_duplicate_destinations() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let shared_destination = display_path(&root.path().join("config/shared.toml"));
        let plan = DownloadPlan {
            version_id: "duplicate-pack".to_owned(),
            items: (0..2)
                .map(|index| DownloadItem {
                    id: format!("file-{index}"),
                    kind: DownloadKind::PackFile,
                    url: format!("https://example.invalid/file-{index}.toml"),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(5),
                    destination: shared_destination.clone(),
                })
                .collect(),
        };
        let active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let max_active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let active_for_writer = std::sync::Arc::clone(&active);
        let max_for_writer = std::sync::Arc::clone(&max_active);

        execute_download_plan_with_concurrent_writer_and_events(
            &plan,
            move |_item| {
                let active = std::sync::Arc::clone(&active_for_writer);
                let max_active = std::sync::Arc::clone(&max_for_writer);
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    max_active.fetch_max(current, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(DownloadOutcome::Downloaded)
                }
            },
            |_event| Ok(()),
        )
        .await
        .expect("plan should execute");

        assert_eq!(max_active.load(Ordering::SeqCst), 1);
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
            |_item| std::future::ready(Err(anyhow!("writer should not be called"))),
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
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![DownloadItem {
                id: "client-1.21.8".to_owned(),
                kind: DownloadKind::ClientJar,
                url: "https://example.invalid/client.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(6),
                destination: display_path(&root.path().join("versions/1.21.8/client.jar")),
            }],
        };
        let mut streamed = Vec::new();

        let error = execute_download_plan_with_writer_and_events(
            &plan,
            |_item| std::future::ready(Err(anyhow!("network unavailable"))),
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
        assert!(streamed
            .iter()
            .any(|event| event.message == "Downloading file: client-1.21.8 (client jar, 6 B)"));
        assert_eq!(
            streamed.last().map(|event| &event.kind),
            Some(&LauncherEventKind::Failed)
        );
        let failed = streamed.last().expect("failed event should stream");
        assert_eq!(failed.operation, Some(LauncherOperation::DownloadArtifacts));
        assert_eq!(failed.subject_id.as_deref(), Some("1.21.8"));
        assert_eq!(
            failed.message,
            "Failed file: client-1.21.8 (client jar, 6 B)"
        );
    }

    #[test]
    fn download_plan_executor_reuses_existing_valid_items() {
        let root = tempfile::tempdir().expect("tempdir should be available");
        let bytes = b"client";
        let destination = root.path().join("client.jar");
        fs::write(&destination, bytes).expect("fixture should write");
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![DownloadItem {
                id: "client-1.21.8".to_owned(),
                kind: DownloadKind::ClientJar,
                url: "https://example.invalid/client.jar".to_owned(),
                sha1: Some(sha1_hex(bytes)),
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(bytes.len() as u64),
                destination: display_path(&destination),
            }],
        };
        let bytes_by_id = HashMap::from([("client-1.21.8".to_owned(), bytes.to_vec())]);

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
                url: "https://example.invalid/config/user-options.txt".to_owned(),
                sha1: Some(sha1_hex(remote_bytes)),
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: Some(remote_bytes.len() as u64),
                destination: display_path(&destination),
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
            url: "https://example.invalid/java.zip".to_owned(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: Some(5 * 1024 * 1024),
            destination: "C:/data/runtimes/java/downloads/java.zip".to_owned(),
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
        let plan = DownloadPlan {
            version_id: "mixed-pack".to_owned(),
            items: vec![
                DownloadItem {
                    id: "client".to_owned(),
                    kind: DownloadKind::ClientJar,
                    url: "https://example.invalid/client.jar".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: Some(6),
                    destination: "C:/cache/client.jar".to_owned(),
                },
                DownloadItem {
                    id: "metadata".to_owned(),
                    kind: DownloadKind::ModLoaderMetadata,
                    url: "https://example.invalid/metadata.json".to_owned(),
                    sha1: None,
                    sha256: None,
                    sha512: None,
                    md5: None,
                    murmur2: None,
                    size: None,
                    destination: "C:/cache/metadata.json".to_owned(),
                },
            ],
        };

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
        let plan = DownloadPlan {
            version_id: "1.21.8".to_owned(),
            items: vec![DownloadItem {
                id: "client-1.21.8".to_owned(),
                kind: DownloadKind::ClientJar,
                url: "https://example.invalid/client.jar".to_owned(),
                sha1: None,
                sha256: None,
                sha512: None,
                md5: None,
                murmur2: None,
                size: None,
                destination: display_path(&root.path().join("client.jar")),
            }],
        };

        assert!(execute_download_plan_with_bytes(&plan, &HashMap::new()).is_err());
    }
}
