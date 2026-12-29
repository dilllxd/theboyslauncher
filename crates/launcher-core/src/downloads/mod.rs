//! Download, validate and cache individual files.
mod integrity;
mod plan;
mod progress;
use progress::Counter;
#[cfg(test)]
mod tests;

pub use integrity::download_item_matches;
pub(super) use integrity::validate_download_bytes;
pub use plan::{
    execute_download_plan, execute_download_plan_with_bytes,
    execute_download_plan_with_event_callback, execute_install_downloads, plan_download_artifacts,
};

use crate::{display_path, storage::stage};
use anyhow::{anyhow, ensure, Context, Result};
use integrity::{Checks, BUFFER_SIZE};
use sha1::{Digest, Sha1};
use shared::{DownloadItem, DownloadKind};
use std::{
    io::{BufReader, Write},
    path::Path,
    sync::OnceLock,
    time::Duration,
};
use tokio::io::{AsyncWriteExt, BufWriter};

const DOWNLOAD_MAX_ATTEMPTS: usize = 3;
const DOWNLOAD_RETRY_DELAY: Duration = Duration::from_millis(250);
static DOWNLOAD_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

pub(super) fn download_http_client() -> &'static reqwest::Client {
    DOWNLOAD_HTTP_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .build()
            .expect("download client configuration should be valid")
    })
}

// Version lists, version details and asset indexes are needed before there
// is a file plan. Give these small requests the same retry budget as files.
pub(super) async fn minecraft_json<T: serde::de::DeserializeOwned>(
    url: &str,
    stage: &'static str,
    log_dir: Option<&Path>,
) -> Result<T> {
    validate_http_download_url(url)?;
    let started = std::time::Instant::now();
    for attempt in 1..=DOWNLOAD_MAX_ATTEMPTS {
        let result = async {
            download_http_client()
                .get(url.trim())
                .timeout(Duration::from_secs(30))
                .send()
                .await?
                .error_for_status()?
                .json::<T>()
                .await
        }
        .await;
        let error = match result {
            Ok(value) => return Ok(value),
            Err(e) => e.without_url(),
        };
        let retry = attempt < DOWNLOAD_MAX_ATTEMPTS && should_retry_reqwest_error(&error);
        if let Some(mut log) = log_dir.and_then(|dir| progress::open_log(dir).ok()) {
            let issue = if let Some(status) = error.status() {
                format!("http-{}", status.as_u16())
            } else if error.is_timeout() {
                "timeout".into()
            } else if error.is_decode() {
                "response".into()
            } else {
                "connection".into()
            };
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let _ = writeln!(
                log,
                "{time} {stage} {} attempt={attempt} ms={} issue={issue}",
                if retry { "retry" } else { "failed" },
                started.elapsed().as_millis()
            );
        }
        if !retry {
            return Err(error.into());
        }
        tokio::time::sleep(DOWNLOAD_RETRY_DELAY).await;
    }
    unreachable!("last attempt returns its error")
}

pub async fn download_item(item: &DownloadItem) -> Result<DownloadOutcome> {
    download_owned(item.clone()).await
}

async fn download_owned(item: DownloadItem) -> Result<DownloadOutcome> {
    download_tracked(item, Counter::default()).await
}
async fn download_tracked(item: DownloadItem, counter: Counter) -> Result<DownloadOutcome> {
    validate_http_download_url(&item.url)?;
    // Hashing large cache entries and inspecting Java archives must not
    // block the async workers that drive other downloads.
    let (item, present) = tokio::task::spawn_blocking(move || {
        let present = already_present(&item);
        (item, present)
    })
    .await?;
    if present? {
        return Ok(DownloadOutcome::AlreadyPresent);
    }

    let mut partial = None;
    for attempt in 1..=DOWNLOAD_MAX_ATTEMPTS {
        counter.lock().unwrap().attempts = attempt as u8;
        let error = match download_attempt(&item, &mut partial, &counter).await {
            Ok(outcome) => return Ok(outcome),
            Err(error) => error,
        };
        // Retry network failures only. A full disk or a checksum error needs
        // attention, and another identical download would just waste time.
        let error = match error.downcast::<reqwest::Error>() {
            Ok(error) => error.without_url(),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::StorageFull) =>
            {
                counter.lock().unwrap().problem = Some("disk-full".into());
                return Err(anyhow!(
                    "There isn’t enough space for this download. Free up space and try again."
                ));
            }
            Err(error) => {
                counter.lock().unwrap().problem = Some(
                    if error.is::<std::io::Error>() {
                        "io"
                    } else {
                        "validation"
                    }
                    .into(),
                );
                return Err(error);
            }
        };
        counter.lock().unwrap().problem = Some(if let Some(status) = error.status() {
            format!("http-{}", status.as_u16())
        } else if error.is_timeout() {
            "timeout".into()
        } else {
            "connection".into()
        });
        if attempt < DOWNLOAD_MAX_ATTEMPTS && should_retry_reqwest_error(&error) {
            tokio::time::sleep(DOWNLOAD_RETRY_DELAY).await;
            continue;
        }
        if error.is_timeout() {
            return Err(anyhow!("The download stopped responding after {attempt} attempts. Check your connection and retry."));
        }
        if let Some(status) = error.status() {
            return Err(anyhow!(
                "download '{}' failed with HTTP status {} after {} attempt(s)",
                item.id,
                status.as_u16(),
                attempt
            ));
        }
        return Err(anyhow!(
            "download '{}' failed after {} attempt(s): {}",
            item.id,
            attempt,
            error
        ));
    }
    unreachable!("download retry loop always returns on final attempt")
}

// Keep the open file and incremental hashes across retries of this download only.
// Dropping the future (including cancellation) still removes the temporary file.
struct PartialDownload {
    writer: BufWriter<tokio::fs::File>,
    path: tempfile::TempPath,
    checks: Checks,
}

async fn download_attempt(
    item: &DownloadItem,
    partial: &mut Option<PartialDownload>,
    counter: &Counter,
) -> Result<DownloadOutcome> {
    use reqwest::{header, StatusCode};
    let mut request = download_http_client().get(&item.url);
    let has_digest = item.sha1.is_some() || item.sha256.is_some() || item.sha512.is_some();
    let mut offset = 0;
    if let (Some(state), Some(total)) = (partial.as_ref(), item.size) {
        let written = state.checks.size;
        if written > 0 && written < total && has_digest {
            offset = written;
            request = request.header(header::RANGE, format!("bytes={offset}-"));
        }
    }
    let mut response = request.send().await?;
    // Some mirrors reject range requests. Restart once without Range.
    if offset > 0
        && matches!(
            response.status(),
            StatusCode::RANGE_NOT_SATISFIABLE
                | StatusCode::BAD_REQUEST
                | StatusCode::NOT_IMPLEMENTED
        )
    {
        *partial = None;
        response = download_http_client().get(&item.url).send().await?;
        offset = 0;
    }
    let mut response = response.error_for_status()?;
    match response.status() {
        StatusCode::OK => {
            // A server may ignore Range and return the entire file.
            offset = 0;
        }
        // A mirror may label a complete response as a range starting at zero.
        // Require both the exact requested span and a digest of the entire file.
        StatusCode::PARTIAL_CONTENT if has_digest && item.size.is_some_and(|size| size > 0) => {
            let total = item.size.context("missing download size")?;
            let expected = format!("bytes {offset}-{}/{total}", total - 1);
            ensure!(
                response
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .is_some_and(|value| value == expected.as_str()),
                "download '{}' returned an unexpected file range (HTTP status 206)",
                item.id
            );
        }
        status => {
            return Err(anyhow!(
                "download '{}' received unexpected HTTP status {}",
                item.id,
                status.as_u16()
            ))
        }
    }
    if let (Some(expected), Some(length)) = (item.size, response.content_length()) {
        ensure!(
            expected - offset == length,
            "download '{}' size mismatch",
            item.id
        );
    }

    if offset == 0 {
        let (file, path) = stage(Path::new(&item.destination))?.into_parts();
        *partial = Some(PartialDownload {
            writer: BufWriter::with_capacity(BUFFER_SIZE, tokio::fs::File::from_std(file)),
            path,
            checks: Checks::new(item),
        });
    }
    let state = partial.as_mut().context("missing download staging file")?;
    {
        let mut t = counter.lock().unwrap();
        t.total = item
            .size
            .or_else(|| response.content_length()?.checked_add(offset));
        t.received = offset;
    }
    while let Some(chunk) = response.chunk().await? {
        state.checks.update(item, &chunk)?;
        state.writer.write_all(&chunk).await?;
        counter.lock().unwrap().received = state.checks.size;
    }
    let PartialDownload {
        mut writer,
        path,
        checks,
    } = partial.take().context("missing download staging file")?;
    writer.flush().await?;
    let file = writer.into_inner().into_std().await;
    // Keep the temporary path alive until the last integrity check finishes.
    // Cancelling the future can discard this file, but cannot promote it.
    let verification = item.clone();
    let path = tokio::task::spawn_blocking(move || {
        checks.finish(&verification, BufReader::new(file))?;
        Ok::<_, anyhow::Error>(path)
    })
    .await??;
    persist(path, item)
}

fn should_retry_reqwest_error(error: &reqwest::Error) -> bool {
    error.status().is_some_and(is_retryable_download_status)
        || error.is_timeout()
        || error.is_connect()
        || error.is_body()
        || error.is_decode()
}

fn is_retryable_download_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::REQUEST_TIMEOUT
        || status == reqwest::StatusCode::TOO_EARLY
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

fn already_present(item: &DownloadItem) -> Result<bool> {
    let path = Path::new(&item.destination);
    if item.kind == DownloadKind::PreservedPackFile {
        return Ok(path.is_file());
    }
    download_item_matches(path, item)
}

fn persist(path: tempfile::TempPath, item: &DownloadItem) -> Result<DownloadOutcome> {
    let destination = Path::new(&item.destination);
    let result = if item.kind == DownloadKind::PreservedPackFile {
        // The user may have saved their own options while this request ran.
        match path.persist_noclobber(destination) {
            Err(error)
                if error.error.kind() == std::io::ErrorKind::AlreadyExists
                    && destination.is_file() =>
            {
                return Ok(DownloadOutcome::AlreadyPresent)
            }
            other => other,
        }
    } else {
        path.persist(destination)
    };
    result
        .map_err(|e| e.error)
        .with_context(|| format!("failed to save download to {}", display_path(destination)))?;
    Ok(DownloadOutcome::Downloaded)
}

pub fn write_download_item_bytes(item: &DownloadItem, bytes: &[u8]) -> Result<DownloadOutcome> {
    if already_present(item)? {
        return Ok(DownloadOutcome::AlreadyPresent);
    }
    validate_download_bytes(item, bytes)?;
    let mut file = stage(Path::new(&item.destination))?;
    file.write_all(bytes)?;
    persist(file.into_temp_path(), item)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadOutcome {
    Downloaded,
    AlreadyPresent,
}

pub(super) fn sha1_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha1::digest(bytes))
}

pub(super) fn validate_http_download_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    ensure!(!trimmed.is_empty(), "download url is required");
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|error| anyhow!("download url is invalid: {error}"))?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https"),
        "download url must use http or https"
    );
    ensure!(
        parsed.host_str().is_some(),
        "download url must include a host"
    );
    Ok(())
}
