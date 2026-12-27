//! Early space checks are lower bounds. A provider may omit file sizes and
//! another process can consume space between this check and the final write.
use anyhow::{ensure, Result};
use shared::DownloadItem;
use std::path::Path;

fn available(destination: &Path) -> Option<u64> {
    let folder = destination.ancestors().find(|p| p.is_dir())?;
    fs2::available_space(folder).ok()
}

fn check(needed: u64, free: u64) -> Result<()> {
    ensure!(
        needed <= free,
        "There isn’t enough space. Free up at least {} and try again.",
        crate::import_ui::bytes(needed - free)
    );
    Ok(())
}

pub(super) fn copying(destination: &Path, bytes: u64) -> Result<()> {
    if let Some(free) = available(destination) {
        check(bytes, free)?;
    }
    Ok(())
}

pub(crate) fn downloads(items: &[DownloadItem]) -> Result<()> {
    let Some(first) = items.iter().find(|i| i.size.is_some()) else {
        return Ok(());
    };
    if let Some(free) = available(Path::new(&first.destination)) {
        check_downloads(items, free)?;
    }
    Ok(())
}

fn check_downloads(items: &[DownloadItem], free: u64) -> Result<()> {
    // Avoid thousands of extra metadata reads for cached Minecraft assets
    // unless the entire plan is larger than the space available.
    let total = items
        .iter()
        .filter_map(|i| i.size)
        .fold(0u64, u64::saturating_add);
    if total <= free {
        return Ok(());
    }
    let missing = items
        .iter()
        .filter(|i| !Path::new(&i.destination).is_file())
        .filter_map(|i| i.size)
        .fold(0u64, u64::saturating_add);
    check(missing, free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_only_missing_bytes_on_a_nearly_full_drive() {
        let dir = tempfile::tempdir().unwrap();
        let item = |name: &str, size| DownloadItem {
            id: name.into(),
            kind: shared::DownloadKind::Library,
            destination: dir.path().join(name).to_string_lossy().into_owned(),
            size,
            url: String::new(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: None,
        };
        std::fs::write(dir.path().join("cached"), b"cached").unwrap();
        let items = [
            item("cached", Some(6)),
            item("missing", Some(12)),
            item("unknown", None),
        ];
        check_downloads(&items, 12).unwrap();
        let error = check_downloads(&items, 2).unwrap_err().to_string();
        assert!(error.contains("10 B"), "{error}");
        assert!(!error.contains("missing"));
    }
}
