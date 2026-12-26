use crate::current_unix_seconds;
use anyhow::{anyhow, Result};
use shared::{LauncherEvent, LauncherOperation, OperationPlan};
use std::sync::{
    mpsc::{self, Receiver, Sender},
    Mutex,
};

pub struct LauncherEventLog {
    events: Mutex<Vec<LauncherEvent>>,
    subscribers: Mutex<Vec<Sender<LauncherEvent>>>,
    capacity: usize,
}

impl LauncherEventLog {
    pub fn new() -> Self {
        Self::with_capacity(500)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            events: Mutex::new(Vec::new()),
            subscribers: Mutex::new(Vec::new()),
            capacity,
        }
    }

    pub fn record_plan(&self, plan: &OperationPlan) -> Result<Vec<LauncherEvent>> {
        let occurred_at_unix_seconds = current_unix_seconds();
        let new_events = plan
            .events
            .iter()
            .cloned()
            .map(|mut event| {
                event.operation = Some(plan.operation.clone());
                event.subject_id = Some(plan.subject_id.clone());
                event.occurred_at_unix_seconds = occurred_at_unix_seconds;
                player_facing_launcher_event(event)
            })
            .collect::<Vec<_>>();
        let snapshot = {
            let mut events = self
                .events
                .lock()
                .map_err(|_| anyhow!("launcher event log lock is poisoned"))?;
            events.extend(new_events.iter().cloned());
            trim_event_log(&mut events, self.capacity);
            events.clone()
        };
        self.broadcast(&new_events)?;
        Ok(snapshot)
    }

    pub fn record_event(&self, mut event: LauncherEvent) -> Result<Vec<LauncherEvent>> {
        if event.occurred_at_unix_seconds == 0 {
            event.occurred_at_unix_seconds = current_unix_seconds();
        }
        let event = player_facing_launcher_event(event);
        let snapshot = {
            let mut events = self
                .events
                .lock()
                .map_err(|_| anyhow!("launcher event log lock is poisoned"))?;
            events.push(event.clone());
            trim_event_log(&mut events, self.capacity);
            events.clone()
        };
        self.broadcast(std::slice::from_ref(&event))?;
        Ok(snapshot)
    }

    pub fn list(&self, limit: Option<usize>) -> Result<Vec<LauncherEvent>> {
        let events = self
            .events
            .lock()
            .map_err(|_| anyhow!("launcher event log lock is poisoned"))?;
        let limit = limit.unwrap_or(events.len());
        let skip = events.len().saturating_sub(limit);
        Ok(events.iter().skip(skip).cloned().collect())
    }

    pub fn subscribe(&self) -> Result<Receiver<LauncherEvent>> {
        let (tx, rx) = mpsc::channel();
        self.subscribers
            .lock()
            .map_err(|_| anyhow!("launcher event subscriber list is poisoned"))?
            .push(tx);
        Ok(rx)
    }

    fn broadcast(&self, events: &[LauncherEvent]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let mut subscribers = self
            .subscribers
            .lock()
            .map_err(|_| anyhow!("launcher event subscriber list is poisoned"))?;
        subscribers.retain(|subscriber| {
            events
                .iter()
                .all(|event| subscriber.send(event.clone()).is_ok())
        });
        Ok(())
    }
}

impl Default for LauncherEventLog {
    fn default() -> Self {
        Self::new()
    }
}

fn player_facing_launcher_event(mut event: LauncherEvent) -> LauncherEvent {
    if event.operation == Some(LauncherOperation::DownloadArtifacts) {
        event.message = player_facing_download_event_message(
            &event.message,
            event.subject_id.as_deref().unwrap_or_default(),
        );
    }
    event
}

fn player_facing_download_event_message(message: &str, subject_id: &str) -> String {
    let trimmed = message.trim();
    if trimmed.eq_ignore_ascii_case("Verified downloaded files.") {
        return "Checking downloaded files.".to_owned();
    }
    if trimmed
        .to_ascii_lowercase()
        .starts_with("file download completed")
    {
        return "Files are ready.".to_owned();
    }

    let Some((state, label)) = download_event_state_and_label(trimmed) else {
        return trimmed.to_owned();
    };
    let (label, count_suffix) = download_event_label_and_count(label);
    let category = download_event_category(label, subject_id);
    match state {
        DownloadEventState::Pending => format!("Waiting to download {category}{count_suffix}"),
        DownloadEventState::Started => format!("Downloading {category}{count_suffix}"),
        DownloadEventState::Finished => format!("{category} ready{count_suffix}"),
        DownloadEventState::Failed => format!("{category} failed{count_suffix}"),
    }
}

#[derive(Clone, Copy)]
enum DownloadEventState {
    Pending,
    Started,
    Finished,
    Failed,
}

fn download_event_state_and_label(message: &str) -> Option<(DownloadEventState, &str)> {
    for (prefix, state) in [
        ("Artifact pending: ", DownloadEventState::Pending),
        ("File pending: ", DownloadEventState::Pending),
        ("Downloading artifact: ", DownloadEventState::Started),
        ("Downloading file: ", DownloadEventState::Started),
        ("Downloaded artifact: ", DownloadEventState::Finished),
        ("Downloaded file: ", DownloadEventState::Finished),
        ("Artifact already present: ", DownloadEventState::Finished),
        ("File already present: ", DownloadEventState::Finished),
        ("Failed artifact: ", DownloadEventState::Failed),
        ("Failed file: ", DownloadEventState::Failed),
    ] {
        if message.len() >= prefix.len() && message[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return Some((state, message[prefix.len()..].trim()));
        }
    }
    None
}

fn download_event_label_and_count(label: &str) -> (&str, String) {
    let trimmed = label.trim();
    let Some((label, count)) = trimmed.rsplit_once(" [") else {
        return (trimmed, String::new());
    };
    let Some(count) = count.strip_suffix(']') else {
        return (trimmed, String::new());
    };
    if count
        .split(" of ")
        .all(|value| value.parse::<usize>().is_ok_and(|number| number > 0))
    {
        (label.trim(), format!(" ({count})"))
    } else {
        (trimmed, String::new())
    }
}

fn download_event_category(label: &str, subject_id: &str) -> &'static str {
    let lower = label.to_ascii_lowercase();
    let subject = subject_id.to_ascii_lowercase();
    if lower.starts_with("asset-object-minecraft/") || lower.contains("(asset object") {
        "Minecraft assets"
    } else if lower.contains("(client jar") {
        "Minecraft client"
    } else if lower.contains("(native") {
        "Minecraft native files"
    } else if subject.contains("modloader")
        || lower.contains("modloader")
        || lower.contains("forge")
        || lower.contains("neoforge")
        || lower.contains("fabric")
        || lower.contains("quilt")
        || lower.contains("bootstrap")
    {
        "mod loader files"
    } else if lower.contains("(library") {
        "Minecraft libraries"
    } else if lower.contains("(pack file")
        || lower.contains("(preserved pack file")
        || lower.contains("(mod")
    {
        "pack files"
    } else if lower.contains("(java runtime archive") {
        "Java files"
    } else {
        "game files"
    }
}

fn trim_event_log(events: &mut Vec<LauncherEvent>, capacity: usize) {
    if capacity == 0 {
        events.clear();
    } else if events.len() > capacity {
        let overflow = events.len() - capacity;
        events.drain(0..overflow);
    }
}

#[cfg(test)]
mod tests;
