//! Early space checks are estimates. A provider may omit file sizes and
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
        "There isn’t enough space. Free up about {} and try again.",
        crate::import_ui::bytes(needed - free)
    );
    Ok(())
}

// Folder imports stage one copy. Archives also freeze the original and
// extract into a separate tree before copying verified files into staging.
// The index includes metadata but cannot account for later remote downloads.
fn import_bytes(source: u64, expanded: Option<u64>) -> u64 {
    source.saturating_add(expanded.unwrap_or_default().saturating_mul(2))
}

pub(super) fn importing(plan: &launcher_core::imports::FullImportPlan) -> Result<()> {
    let destination = Path::new(&plan.destination_path);
    let bytes = import_bytes(plan.total_bytes, plan.archive_contents.map(|a| a.bytes));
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
    fn estimate_peak_import_space() {
        assert_eq!(import_bytes(25, None), 25);
        assert_eq!(import_bytes(25, Some(100)), 225);
        assert_eq!(import_bytes(25, Some(u64::MAX)), u64::MAX);
    }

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
