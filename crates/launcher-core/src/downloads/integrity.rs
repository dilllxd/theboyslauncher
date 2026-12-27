//! The same checks cover HTTP chunks, cached files and in-memory manifests.
use crate::extract_modloader_installer_metadata;
use anyhow::{ensure, Context, Result};
use md5::Md5;
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha512};
use shared::{DownloadItem, DownloadKind};
use std::{
    fs::File,
    io::{BufReader, Cursor, Read, Seek},
    path::Path,
};

pub(super) const BUFFER_SIZE: usize = 64 * 1024;

pub(super) struct Checks {
    pub(super) size: u64,
    sha1: Option<Sha1>,
    sha256: Option<Sha256>,
    sha512: Option<Sha512>,
    md5: Option<Md5>,
    fingerprint_len: Option<u32>,
}

impl Checks {
    pub(super) fn new(item: &DownloadItem) -> Self {
        Self {
            size: 0,
            sha1: item.sha1.as_ref().map(|_| Sha1::new()),
            sha256: item.sha256.as_ref().map(|_| Sha256::new()),
            sha512: item.sha512.as_ref().map(|_| Sha512::new()),
            md5: item.md5.as_ref().map(|_| Md5::new()),
            fingerprint_len: item.murmur2.as_ref().map(|_| 0),
        }
    }

    pub(super) fn update(&mut self, item: &DownloadItem, chunk: &[u8]) -> Result<()> {
        self.size += chunk.len() as u64;
        ensure!(
            item.size.is_none_or(|expected| self.size <= expected),
            "download '{}' size mismatch",
            item.id
        );
        if let Some(hash) = &mut self.sha1 {
            hash.update(chunk);
        }
        if let Some(hash) = &mut self.sha256 {
            hash.update(chunk);
        }
        if let Some(hash) = &mut self.sha512 {
            hash.update(chunk);
        }
        if let Some(hash) = &mut self.md5 {
            hash.update(chunk);
        }
        if let Some(len) = &mut self.fingerprint_len {
            *len = len.wrapping_add(fingerprint_bytes(chunk).count() as u32);
        }
        Ok(())
    }

    pub(super) fn finish(self, item: &DownloadItem, mut reader: impl Read + Seek) -> Result<()> {
        ensure!(
            item.size.is_none_or(|expected| self.size == expected),
            "download '{}' size mismatch",
            item.id
        );
        if let Some(hash) = self.sha1 {
            ensure!(
                item.sha1.as_ref() == Some(&format!("{:x}", hash.finalize())),
                "download '{}' sha1 mismatch",
                item.id
            );
        }
        if let Some(hash) = self.sha256 {
            ensure!(
                item.sha256.as_ref() == Some(&format!("{:x}", hash.finalize())),
                "download '{}' sha256 mismatch",
                item.id
            );
        }
        if let Some(hash) = self.sha512 {
            ensure!(
                item.sha512.as_ref() == Some(&format!("{:x}", hash.finalize())),
                "download '{}' sha512 mismatch",
                item.id
            );
        }
        if let Some(hash) = self.md5 {
            ensure!(
                item.md5.as_ref() == Some(&format!("{:x}", hash.finalize())),
                "download '{}' md5 mismatch",
                item.id
            );
        }
        if let Some(len) = self.fingerprint_len {
            reader.rewind()?;
            let fingerprint = murmur2_fingerprint(&mut reader, len)?;
            ensure!(
                item.murmur2.as_ref() == Some(&fingerprint.to_string()),
                "download '{}' murmur2 mismatch",
                item.id
            );
        }
        // Forge and NeoForge installers may have no declared size or digest.
        if item.kind == DownloadKind::ModLoaderInstaller {
            reader.rewind()?;
            let mut archive = zip::ZipArchive::new(reader)
                .with_context(|| format!("Invalid installer for '{}'", item.id))?;
            extract_modloader_installer_metadata(&mut archive)
                .with_context(|| format!("Invalid installer for '{}'", item.id))?;
        }
        Ok(())
    }
}

pub(crate) fn validate_download_bytes(item: &DownloadItem, bytes: &[u8]) -> Result<()> {
    let mut checks = Checks::new(item);
    checks.update(item, bytes)?;
    checks.finish(item, Cursor::new(bytes))
}

pub fn download_item_matches(path: &Path, item: &DownloadItem) -> Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if item.size.is_some_and(|expected| size != expected) {
        return Ok(false);
    }
    let mut checks = Checks::new(item);
    if checks.sha1.is_some()
        || checks.sha256.is_some()
        || checks.sha512.is_some()
        || checks.md5.is_some()
        || checks.fingerprint_len.is_some()
    {
        let mut buffer = vec![0; BUFFER_SIZE];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            checks.update(item, &buffer[..n])?;
        }
    } else {
        checks.size = size;
    }
    if checks.finish(item, BufReader::new(&mut file)).is_err() {
        return Ok(false);
    }
    if item.kind == DownloadKind::JavaRuntimeArchive {
        file.rewind()?;
        return Ok(check_cached_java_archive(path, BufReader::new(file)).is_ok());
    }
    Ok(true)
}

fn fingerprint_bytes(bytes: &[u8]) -> impl Iterator<Item = u8> + '_ {
    bytes
        .iter()
        .copied()
        .filter(|byte| !matches!(byte, b'\t' | b'\n' | b'\r' | b' '))
}

// CurseForge seeds Murmur2 with the length after whitespace removal. Count
// during download and replay the staged file once, keeping a partial word
// across read boundaries instead of retaining a filtered copy of the file.
fn murmur2_fingerprint(reader: &mut impl Read, filtered_len: u32) -> Result<u32> {
    const M: u32 = 0x5bd1e995;
    let mut hash = 1 ^ filtered_len;
    let mut word = 0u32;
    let mut shift = 0;
    let mut buffer = vec![0; BUFFER_SIZE];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        for byte in fingerprint_bytes(&buffer[..n]) {
            word |= u32::from(byte) << shift;
            shift += 8;
            if shift == 32 {
                let k = word.wrapping_mul(M);
                hash = hash.wrapping_mul(M) ^ (k ^ (k >> 24)).wrapping_mul(M);
                word = 0;
                shift = 0;
            }
        }
    }
    if shift > 0 {
        hash = (hash ^ word).wrapping_mul(M);
    }
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(M);
    Ok(hash ^ (hash >> 15))
}

// Stock Java downloads have no manifest digest. On retry, read through
// archive checksums so a truncated cache cannot block every install.
fn check_cached_java_archive(path: &Path, reader: impl Read + Seek) -> Result<()> {
    let mut sink = std::io::sink();
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        let mut archive = zip::ZipArchive::new(reader)?;
        ensure!(!archive.is_empty(), "Empty Java archive");
        for i in 0..archive.len() {
            std::io::copy(&mut archive.by_index(i)?, &mut sink)?;
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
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
