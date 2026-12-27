use crate::downloads::validate_http_download_url;
use crate::storage::write_file_atomic;
use crate::{display_path, operation_event, profile_id_from_name};
use anyhow::{anyhow, bail, ensure, Context, Result};
use shared::{
    DownloadItem, DownloadKind, DownloadPlan, JavaRuntimeDownloadRequest, LauncherDirectories,
    LauncherEventKind, LauncherOperation, OperationPlan,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

pub fn build_managed_java_runtime_download_plan(
    request: JavaRuntimeDownloadRequest,
    directories: &LauncherDirectories,
) -> Result<DownloadPlan> {
    let runtime_id = profile_id_from_name(&request.runtime_id);
    ensure!(!runtime_id.is_empty(), "runtime_id is required");
    validate_http_download_url(&request.url)?;

    let archive_file_name = request
        .archive_file_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("runtime.zip");
    ensure!(
        Path::new(archive_file_name)
            .file_name()
            .and_then(|name| name.to_str())
            == Some(archive_file_name),
        "runtime archive file name must not contain path separators"
    );

    let runtime_root = PathBuf::from(&directories.data_dir)
        .join("runtimes")
        .join(&runtime_id);
    let destination = runtime_root.join("downloads").join(archive_file_name);
    ensure!(
        destination.starts_with(&runtime_root),
        "runtime archive destination is outside the runtime directory"
    );

    Ok(DownloadPlan {
        version_id: runtime_id.clone(),
        items: vec![DownloadItem {
            id: format!("java-runtime-archive-{runtime_id}"),
            kind: DownloadKind::JavaRuntimeArchive,
            url: request.url.trim().to_owned(),
            sha1: request.sha1,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
            size: request.size,
            destination: display_path(&destination),
        }],
    })
}

pub fn plan_managed_java_runtime_install(plan: &DownloadPlan) -> Result<OperationPlan> {
    ensure!(
        !plan.version_id.trim().is_empty(),
        "runtime version_id is required"
    );
    ensure!(
        !plan.items.is_empty(),
        "runtime install requires at least one downloaded archive"
    );
    ensure!(
        plan.items
            .iter()
            .all(|item| item.kind == DownloadKind::JavaRuntimeArchive),
        "runtime install plan only accepts Java runtime archive items"
    );

    let runtime_root = managed_runtime_root_from_archive_plan(plan)?;
    let archive_count = plan.items.len();
    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::InstallJavaRuntime,
        subject_id: plan.version_id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Queued,
                format!("Java runtime install queued for {}", plan.version_id),
                Some(0),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Verifying,
                format!("Verified {archive_count} Java runtime archive(s)."),
                Some(35),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!(
                    "Prepared managed runtime directory {}.",
                    display_path(&runtime_root)
                ),
                Some(70),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                format!(
                    "Java runtime {} is ready for archive extraction.",
                    plan.version_id
                ),
                Some(100),
            ),
        ],
    })
}

pub fn execute_managed_java_runtime_install(plan: &DownloadPlan) -> Result<OperationPlan> {
    ensure!(
        !plan.version_id.trim().is_empty(),
        "runtime version_id is required"
    );
    ensure!(
        !plan.items.is_empty(),
        "runtime install requires at least one downloaded archive"
    );
    ensure!(
        plan.items
            .iter()
            .all(|item| item.kind == DownloadKind::JavaRuntimeArchive),
        "runtime install only accepts Java runtime archive items"
    );

    let runtime_root = managed_runtime_root_from_archive_plan(plan)?;
    fs::create_dir_all(&runtime_root)?;
    let mut extracted_files = 0usize;
    for item in &plan.items {
        extracted_files += extract_managed_java_runtime_archive(item, &runtime_root)?;
    }

    let archive_count = plan.items.len();
    let operation_id = Uuid::new_v4();
    Ok(OperationPlan {
        operation_id,
        operation: LauncherOperation::InstallJavaRuntime,
        subject_id: plan.version_id.clone(),
        events: vec![
            operation_event(
                operation_id,
                LauncherEventKind::Queued,
                format!("Java runtime install queued for {}", plan.version_id),
                Some(0),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Verifying,
                format!("Verified {archive_count} Java runtime archive(s)."),
                Some(30),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Planning,
                format!(
                    "Extracted {extracted_files} Java runtime file(s) into {}.",
                    display_path(&runtime_root)
                ),
                Some(85),
            ),
            operation_event(
                operation_id,
                LauncherEventKind::Completed,
                format!("Java runtime {} is installed.", plan.version_id),
                Some(100),
            ),
        ],
    })
}

fn extract_managed_java_runtime_archive(item: &DownloadItem, runtime_root: &Path) -> Result<usize> {
    let archive_path = Path::new(&item.destination);
    let archive_name = archive_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if archive_name.ends_with(".zip") {
        extract_managed_java_runtime_zip(item, runtime_root)
    } else if archive_name.ends_with(".tar.gz") || archive_name.ends_with(".tgz") {
        extract_managed_java_runtime_tar_gz(item, runtime_root)
    } else {
        Err(anyhow!(
            "unsupported Java runtime archive format: {}",
            item.destination
        ))
    }
}

fn extract_managed_java_runtime_zip(item: &DownloadItem, runtime_root: &Path) -> Result<usize> {
    let archive_file = fs::File::open(&item.destination).map_err(|error| {
        anyhow!(
            "failed to open Java runtime archive {}: {error}",
            item.destination
        )
    })?;
    let mut archive = zip::ZipArchive::new(archive_file).map_err(|error| {
        anyhow!(
            "failed to read Java runtime archive {}: {error}",
            item.destination
        )
    })?;
    let mut extracted_files = 0usize;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            anyhow!("failed to read Java runtime archive entry {index}: {error}")
        })?;
        let enclosed_name = entry.enclosed_name().ok_or_else(|| {
            anyhow!(
                "Java runtime archive contains an unsafe path: {}",
                entry.name()
            )
        })?;
        ensure_safe_archive_path(&enclosed_name)?;
        let destination = runtime_root.join(enclosed_name);
        ensure!(
            destination.starts_with(runtime_root),
            "Java runtime archive entry escapes the runtime directory"
        );

        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
            continue;
        }

        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination).map_err(|error| {
            anyhow!(
                "failed to create extracted runtime file {}: {error}",
                display_path(&destination)
            )
        })?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            anyhow!(
                "failed to extract Java runtime archive entry {}: {error}",
                entry.name()
            )
        })?;
        extracted_files += 1;
    }

    Ok(extracted_files)
}

pub(super) fn extract_managed_java_runtime_tar_gz(
    item: &DownloadItem,
    runtime_root: &Path,
) -> Result<usize> {
    let archive_file = fs::File::open(&item.destination).map_err(|error| {
        anyhow!(
            "failed to open Java runtime archive {}: {error}",
            item.destination
        )
    })?;
    let decoder = flate2::read::GzDecoder::new(archive_file);
    let mut archive = tar::Archive::new(decoder);
    let mut regular_files = BTreeSet::new();
    let mut aliases = Vec::new();
    let mut extracted_files = 0usize;

    for entry in archive.entries().map_err(|error| {
        anyhow!(
            "failed to read Java runtime archive {}: {error}",
            item.destination
        )
    })? {
        let mut entry =
            entry.map_err(|error| anyhow!("failed to read Java runtime archive entry: {error}"))?;
        let entry_path = entry
            .path()
            .map_err(|error| anyhow!("failed to read Java runtime archive entry path: {error}"))?
            .to_path_buf();
        ensure_safe_archive_path(&entry_path)?;
        let destination = runtime_root.join(&entry_path);
        ensure!(
            destination.starts_with(runtime_root),
            "Java runtime archive entry escapes the runtime directory"
        );

        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&destination)?;
            continue;
        }

        if entry.header().entry_type().is_symlink() {
            // Temurin shares license files across modules and libjsig across JVMs.
            // Never create links or follow archive paths on disk.
            let target = entry
                .link_name()?
                .context("Missing Java archive link target")?;
            if entry_path.ends_with("man/ja") && target.as_ref() == Path::new("ja_JP.UTF-8") {
                continue; // Java 8 alias for the Japanese manual directory.
            }
            let mut source = entry_path
                .parent()
                .context("Missing archive parent")?
                .to_owned();
            for part in target.components() {
                match part {
                    Component::Normal(name) => source.push(name),
                    Component::CurDir => (),
                    Component::ParentDir if source.pop() => (),
                    _ => bail!("Invalid Java archive link target"),
                }
            }
            aliases.push((source, entry_path));
            continue;
        }
        regular_files.insert(entry_path.clone());
        ensure!(
            entry.header().entry_type().is_file(),
            "Java runtime archive contains an unsupported entry type: {}",
            display_path(&entry_path)
        );
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination).map_err(|error| {
            anyhow!(
                "failed to create extracted runtime file {}: {error}",
                display_path(&destination)
            )
        })?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            anyhow!(
                "failed to extract Java runtime archive entry {}: {error}",
                display_path(&entry_path)
            )
        })?;
        #[cfg(unix)]
        if entry.header().mode()? & 0o100 != 0 {
            use std::os::unix::fs::PermissionsExt;
            // Restore owner execute without importing special or write bits.
            let mode = output.metadata()?.permissions().mode();
            output.set_permissions(fs::Permissions::from_mode(mode | 0o100))?;
        }
        extracted_files += 1;
    }

    for (source, alias) in aliases {
        ensure!(
            regular_files.contains(&source) && !regular_files.contains(&alias),
            "Java archive link must reference a regular file in this archive"
        );
        let destination = runtime_root.join(alias);
        fs::create_dir_all(destination.parent().context("Missing alias directory")?)?;
        write_file_atomic(&destination, &fs::read(runtime_root.join(source))?)?;
        extracted_files += 1;
    }
    Ok(extracted_files)
}

pub(super) fn ensure_safe_archive_path(path: &Path) -> Result<()> {
    let safe = !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    ensure!(
        safe,
        "archive contains an unsafe path: {}",
        display_path(path)
    );
    Ok(())
}

fn managed_runtime_root_from_archive_plan(plan: &DownloadPlan) -> Result<PathBuf> {
    let first = plan
        .items
        .first()
        .ok_or_else(|| anyhow!("runtime install requires at least one downloaded archive"))?;
    let destination = PathBuf::from(&first.destination);
    let downloads_dir = destination
        .parent()
        .ok_or_else(|| anyhow!("runtime archive destination must have a parent directory"))?;
    ensure!(
        downloads_dir.file_name().and_then(|name| name.to_str()) == Some("downloads"),
        "runtime archive must be staged in a downloads directory"
    );
    let runtime_root = downloads_dir
        .parent()
        .ok_or_else(|| anyhow!("runtime archive downloads directory must have a runtime parent"))?;
    ensure!(
        runtime_root.file_name().and_then(|name| name.to_str()) == Some(plan.version_id.as_str()),
        "runtime archive directory must match the runtime version_id"
    );

    for item in &plan.items {
        let item_destination = PathBuf::from(&item.destination);
        ensure!(
            item_destination.starts_with(runtime_root),
            "runtime archive destination is outside the managed runtime directory"
        );
        ensure!(
            item_destination.is_file(),
            "runtime archive has not been downloaded: {}",
            item.destination
        );
    }

    Ok(runtime_root.to_path_buf())
}
