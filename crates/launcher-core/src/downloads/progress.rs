//! Keep only active transfers in memory. The UI samples these counters independently
//! of chunk boundaries, so a slow connection still allows cancellation.
use super::{
    plan::{download_item_category, format_download_size},
    DownloadOutcome,
};
use shared::DownloadPlan;
use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Transfer {
    pub received: u64,
    pub total: Option<u64>,
    pub attempts: u8,
    pub problem: Option<String>,
}
pub(super) type Counter = Arc<Mutex<Transfer>>;

struct Active {
    counter: Counter,
    started: Instant,
    sample: (Instant, u64, u8),
    rate: f64,
}

pub(super) struct Progress<'a> {
    plan: &'a DownloadPlan,
    active: BTreeMap<usize, Active>,
    pending: u128,
    unknown: usize,
    done: u128,
    percent: u8,
    log: Option<std::fs::File>,
}

impl<'a> Progress<'a> {
    pub fn new(plan: &'a DownloadPlan, dir: Option<&Path>) -> Self {
        Self {
            plan,
            active: BTreeMap::new(),
            pending: plan
                .items
                .iter()
                .filter_map(|i| i.size)
                .map(u128::from)
                .sum(),
            unknown: plan.items.iter().filter(|i| i.size.is_none()).count(),
            done: 0,
            percent: 10,
            log: dir.and_then(|d| open_log(d).ok()),
        }
    }

    pub fn start(&mut self, index: usize) -> Counter {
        let counter = Counter::default();
        let started = Instant::now();
        self.active.insert(
            index,
            Active {
                counter: counter.clone(),
                started,
                sample: (started, 0, 0),
                rate: 0.,
            },
        );
        counter
    }

    pub fn finish(&mut self, index: usize, result: Option<DownloadOutcome>) {
        let active = self.active.remove(&index).unwrap();
        let t = active.counter.lock().unwrap();
        let item = &self.plan.items[index];
        if let Some(size) = item.size {
            self.pending -= u128::from(size)
        } else {
            self.unknown -= 1
        }
        self.done += u128::from(item.size.unwrap_or(t.received));
        if let Some(file) = &mut self.log {
            let status = match result {
                Some(DownloadOutcome::AlreadyPresent) => return,
                Some(DownloadOutcome::Downloaded) => "ok",
                None => "failed",
            };
            // No IDs, paths, URLs or raw errors from untrusted manifests.
            let timestamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let category = download_item_category(item, &self.plan.version_id);
            let _ = writeln!(
                file,
                "{timestamp} file={}/{} {category} {status} bytes={} ms={} retries={} issue={}",
                index + 1,
                self.plan.items.len(),
                t.received,
                active.started.elapsed().as_millis(),
                t.attempts.saturating_sub(1),
                t.problem.as_deref().unwrap_or(if result.is_none() {
                    "local-or-validation"
                } else {
                    "none"
                })
            );
        }
    }

    pub fn percent(&mut self) -> u8 {
        if self.unknown == 0 && self.done > 0 {
            self.percent = self
                .percent
                .max(10 + (75 * self.done / (self.done + self.pending)) as u8);
        }
        self.percent
    }

    pub fn snapshot(&mut self) -> (u8, Option<String>) {
        let mut total = self.done + self.pending;
        let mut received = self.done;
        let mut unknown = self.unknown;
        let mut largest = None;
        for (&index, active) in &mut self.active {
            let t = active.counter.lock().unwrap();
            let item = &self.plan.items[index];
            if let (None, Some(size)) = (item.size, t.total) {
                total += u128::from(size);
                unknown -= 1;
            }
            received += u128::from(t.received);
            if t.attempts == 0 {
                continue;
            }
            let (at, bytes, attempt) = active.sample;
            let elapsed = at.elapsed();
            if attempt != 0 && attempt != t.attempts {
                active.rate = 0.;
                active.sample = (Instant::now(), t.received, t.attempts);
            } else if elapsed >= Duration::from_millis(500) {
                active.rate = t.received.saturating_sub(bytes) as f64 / elapsed.as_secs_f64();
                active.sample = (Instant::now(), t.received, t.attempts);
            }
            let size = t.total.unwrap_or(t.received);
            if largest.as_ref().is_none_or(|&(s, _)| size > s) {
                largest = Some((size, (index, t.received, t.total, active.rate)));
            }
        }
        // Don't count an unknown-size file as a tiny fraction of the work.
        if unknown == 0 && total > 0 {
            self.percent = self
                .percent
                .max(10 + (75 * received.min(total) / total) as u8);
        }
        let message = largest.map(|(_, (index, bytes, size, rate))| {
            let label = download_item_category(&self.plan.items[index], &self.plan.version_id);
            describe(label, bytes, size, rate)
        });
        (self.percent, message)
    }
}

fn describe(label: &str, bytes: u64, total: Option<u64>, rate: f64) -> String {
    let mut text = format!("Downloading {label} · {}", format_download_size(bytes));
    if let Some(size) = total {
        if bytes >= size {
            return format!("Checking {label}");
        }
        text.push_str(&format!(" of {}", format_download_size(size)));
    }
    if rate > 0. {
        text.push_str(&format!(
            " · {}/s",
            format_download_size(rate.ceil() as u64)
        ));
        if let Some(size) = total {
            let seconds = ((size - bytes) as f64 / rate).ceil() as u64;
            let eta = if seconds < 60 {
                format!("{seconds}s")
            } else {
                format!("{}m {}s", seconds / 60, seconds % 60)
            };
            text.push_str(&format!(" · ~{eta} left"));
        }
    }
    text
}

pub(super) fn open_log(dir: &Path) -> std::io::Result<std::fs::File> {
    let path = dir.join("installation.log");
    if let Ok(meta) = path.symlink_metadata() {
        if !meta.is_file() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        if meta.len() >= 2 * 1024 * 1024 {
            std::fs::rename(&path, dir.join("installation.previous.log"))?;
        }
    }
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.create(true).append(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloads::tests::fixture;

    #[test]
    fn rotate_large_logs_and_keep_only_one_previous_copy() {
        let root = tempfile::tempdir().unwrap();
        let previous = root.path().join("installation.previous.log");
        std::fs::write(&previous, b"old").unwrap();
        std::fs::File::create(root.path().join("installation.log"))
            .unwrap()
            .set_len(2 * 1024 * 1024)
            .unwrap();
        assert_eq!(open_log(root.path()).unwrap().metadata().unwrap().len(), 0);
        assert_eq!(previous.metadata().unwrap().len(), 2 * 1024 * 1024);
    }

    #[test]
    fn unknown_lengths_and_restarts_do_not_invent_an_eta_or_regress_progress() {
        let plan = DownloadPlan {
            version_id: "pack".into(),
            items: vec![fixture(Path::new("small")), fixture(Path::new("large"))],
        };
        let mut p = Progress::new(&plan, None);
        p.start(0).lock().unwrap().received = 10;
        p.finish(0, Some(DownloadOutcome::Downloaded));
        let large = p.start(1);
        *large.lock().unwrap() = Transfer {
            received: 40,
            attempts: 1,
            ..Default::default()
        };
        assert_eq!(p.snapshot().0, 10);
        assert_eq!(
            describe("pack files", 40, None, 10.),
            "Downloading pack files · 40 B · 10 B/s"
        );
        large.lock().unwrap().total = Some(90);
        assert_eq!(p.snapshot().0, 47);
        large.lock().unwrap().received = 0;
        assert_eq!(p.snapshot().0, 47);
        assert_eq!(
            describe("pack files", 40, Some(90), 10.),
            "Downloading pack files · 40 B of 90 B · 10 B/s · ~5s left"
        );
    }
}
