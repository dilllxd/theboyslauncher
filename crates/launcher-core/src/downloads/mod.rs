//! Download, validate and cache individual files.
mod plan;
#[cfg(test)]
mod tests;

pub use plan::{
    execute_download_plan, execute_download_plan_with_bytes,
    execute_download_plan_with_event_callback, plan_download_artifacts,
};

use crate::{display_path, extract_modloader_installer_metadata, write_file_atomic};
use anyhow::{anyhow, ensure, Context, Result};
use md5::Md5;
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha512};
use shared::{DownloadItem, DownloadKind};
use std::{
    fs,
    io::Cursor,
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

pub fn download_item_matches(path: &Path, item: &DownloadItem) -> Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }

    let bytes = fs::read(path)?;
    if validate_download_bytes(item, &bytes).is_err() {
        return Ok(false);
    }
    // Stock Java downloads have no manifest digest. On retry, read through
    // the archive checksums so a truncated cache cannot block every install.
    // Fresh downloads are already decompressed by the installer.
    if item.kind == DownloadKind::JavaRuntimeArchive {
        return Ok(check_cached_java_archive(path, &bytes).is_ok());
    }
    Ok(true)
}

fn check_cached_java_archive(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut sink = std::io::sink();
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
        ensure!(!archive.is_empty(), "Empty Java archive");
        for i in 0..archive.len() {
            std::io::copy(&mut archive.by_index(i)?, &mut sink)?;
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
        let mut entries = archive.entries()?;
        ensure!(entries.next().transpose()?.is_some(), "Empty Java archive");
        for entry in entries {
            entry?;
        }
        // Tar can end before the gzip footer. Check that footer too.
        std::io::copy(&mut archive.into_inner(), &mut sink)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadOutcome {
    Downloaded,
    AlreadyPresent,
}

pub(super) fn validate_download_bytes(item: &DownloadItem, bytes: &[u8]) -> Result<()> {
    if let Some(expected_size) = item.size {
        ensure!(
            bytes.len() as u64 == expected_size,
            "download '{}' size mismatch",
            item.id
        );
    }
    if let Some(expected_sha1) = item.sha1.as_deref() {
        ensure!(
            sha1_hex(bytes) == expected_sha1,
            "download '{}' sha1 mismatch",
            item.id
        );
    }
    if let Some(expected_sha256) = item.sha256.as_deref() {
        ensure!(
            sha256_hex(bytes) == expected_sha256,
            "download '{}' sha256 mismatch",
            item.id
        );
    }
    if let Some(expected_sha512) = item.sha512.as_deref() {
        ensure!(
            sha512_hex(bytes) == expected_sha512,
            "download '{}' sha512 mismatch",
            item.id
        );
    }
    if let Some(expected_md5) = item.md5.as_deref() {
        ensure!(
            md5_hex(bytes) == expected_md5,
            "download '{}' md5 mismatch",
            item.id
        );
    }
    if let Some(expected_murmur2) = item.murmur2.as_deref() {
        ensure!(
            murmur2_fingerprint(bytes).to_string() == expected_murmur2,
            "download '{}' murmur2 mismatch",
            item.id
        );
    }
    // Forge and NeoForge installer URLs have no expected size or digest.
    // Check the same metadata that launch preparation needs before caching.
    if item.kind == DownloadKind::ModLoaderInstaller {
        extract_modloader_installer_metadata(&mut zip::ZipArchive::new(Cursor::new(bytes))?)
            .with_context(|| format!("Invalid installer for '{}'", item.id))?;
    }
    Ok(())
}

pub(super) fn sha1_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha1::digest(bytes))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sha512_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha512::digest(bytes))
}

fn md5_hex(bytes: &[u8]) -> String {
    format!("{:x}", Md5::digest(bytes))
}

fn murmur2_fingerprint(bytes: &[u8]) -> u32 {
    let filtered = bytes
        .iter()
        .copied()
        .filter(|byte| !matches!(byte, b'\t' | b'\n' | b'\r' | b' '))
        .collect::<Vec<_>>();
    murmur2_32(&filtered, 1)
}

fn murmur2_32(bytes: &[u8], seed: u32) -> u32 {
    const M: u32 = 0x5bd1e995;
    const R: u32 = 24;

    let mut hash = seed ^ bytes.len() as u32;
    let mut chunks = bytes.chunks_exact(4);
    for chunk in &mut chunks {
        let mut value = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        value = value.wrapping_mul(M);
        value ^= value >> R;
        value = value.wrapping_mul(M);

        hash = hash.wrapping_mul(M);
        hash ^= value;
    }

    let remaining = chunks.remainder();
    match remaining.len() {
        3 => {
            hash ^= (remaining[2] as u32) << 16;
            hash ^= (remaining[1] as u32) << 8;
            hash ^= remaining[0] as u32;
            hash = hash.wrapping_mul(M);
        }
        2 => {
            hash ^= (remaining[1] as u32) << 8;
            hash ^= remaining[0] as u32;
            hash = hash.wrapping_mul(M);
        }
        1 => {
            hash ^= remaining[0] as u32;
            hash = hash.wrapping_mul(M);
        }
        _ => {}
    }

    hash ^= hash >> 13;
    hash = hash.wrapping_mul(M);
    hash ^= hash >> 15;
    hash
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
