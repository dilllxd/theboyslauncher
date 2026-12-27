//! Download, validate and cache individual files.
mod integrity;
mod plan;
#[cfg(test)]
mod tests;

pub use integrity::download_item_matches;
pub(super) use integrity::validate_download_bytes;
pub use plan::{
    execute_download_plan, execute_download_plan_with_bytes,
    execute_download_plan_with_event_callback, plan_download_artifacts,
};

use crate::{display_path, write_file_atomic};
use anyhow::{anyhow, ensure, Context, Result};
use sha1::{Digest, Sha1};
use shared::{DownloadItem, DownloadKind};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

const DOWNLOAD_MAX_ATTEMPTS: usize = 3;
const DOWNLOAD_RETRY_DELAY: Duration = Duration::from_millis(250);
static DOWNLOAD_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

pub(super) fn download_http_client() -> &'static reqwest::Client {
    DOWNLOAD_HTTP_CLIENT.get_or_init(reqwest::Client::new)
}

pub async fn download_item(item: &DownloadItem) -> Result<DownloadOutcome> {
    validate_http_download_url(&item.url)?;
    let destination = PathBuf::from(&item.destination);
    if destination.is_file()
        && (is_preserved_download_item(item) || download_item_matches(&destination, item)?)
    {
        return Ok(DownloadOutcome::AlreadyPresent);
    }
    for attempt in 1..=DOWNLOAD_MAX_ATTEMPTS {
        let response = match download_http_client().get(&item.url).send().await {
            Ok(response) => response,
            Err(error) if should_retry_reqwest_error(&error, attempt) => {
                tokio::time::sleep(DOWNLOAD_RETRY_DELAY).await;
                continue;
            }
            Err(error) => {
                return Err(anyhow!(
                    "download '{}' failed after {} attempt(s): {}",
                    item.id,
                    attempt,
                    error
                ));
            }
        };
        let status = response.status();
        if is_retryable_download_status(status) && attempt < DOWNLOAD_MAX_ATTEMPTS {
            tokio::time::sleep(DOWNLOAD_RETRY_DELAY).await;
            continue;
        }
        ensure!(
            status.is_success(),
            "download '{}' failed with HTTP status {} after {} attempt(s)",
            item.id,
            status.as_u16(),
            attempt
        );
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) if should_retry_reqwest_error(&error, attempt) => {
                tokio::time::sleep(DOWNLOAD_RETRY_DELAY).await;
                continue;
            }
            Err(error) => {
                return Err(anyhow!(
                    "download '{}' failed after {} attempt(s): {}",
                    item.id,
                    attempt,
                    error
                ));
            }
        };
        return write_download_item_bytes(item, &bytes);
    }
    unreachable!("download retry loop always returns on final attempt")
}

fn should_retry_reqwest_error(error: &reqwest::Error, attempt: usize) -> bool {
    // Response::bytes reports a truncated transfer as a decode error.
    attempt < DOWNLOAD_MAX_ATTEMPTS
        && (error.is_timeout() || error.is_connect() || error.is_body() || error.is_decode())
}

fn is_retryable_download_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::REQUEST_TIMEOUT
        || status == reqwest::StatusCode::TOO_EARLY
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

fn is_preserved_download_item(item: &DownloadItem) -> bool {
    item.kind == DownloadKind::PreservedPackFile
}

pub fn write_download_item_bytes(item: &DownloadItem, bytes: &[u8]) -> Result<DownloadOutcome> {
    let destination = PathBuf::from(&item.destination);

    if destination.is_file()
        && (is_preserved_download_item(item) || download_item_matches(&destination, item)?)
    {
        return Ok(DownloadOutcome::AlreadyPresent);
    }

    validate_download_bytes(item, bytes)?;

    write_file_atomic(&destination, bytes)
        .with_context(|| format!("failed to save download to {}", display_path(&destination)))?;
    Ok(DownloadOutcome::Downloaded)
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
        .map_err(|error| anyhow!("download url '{trimmed}' is invalid: {error}"))?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https"),
        "download url '{}' must use http or https",
        trimmed
    );
    ensure!(
        parsed.host_str().is_some(),
        "download url '{}' must include a host",
        trimmed
    );
    Ok(())
}
