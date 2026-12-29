//! Session summary for the last multi-pack import. Jobs own progress and retries.

#[derive(Default)]
pub struct Batch {
    ids: Vec<String>,
}

impl Batch {
    pub fn start(&mut self, ids: impl Iterator<Item = String>) {
        self.ids = ids.collect();
    }

    pub fn removed(&mut self, id: &str) {
        self.ids.retain(|item| item != id);
    }

    pub fn registered(&mut self, old: &str, new: &str) {
        if let Some(id) = self.ids.iter_mut().find(|id| *id == old) {
            new.clone_into(id);
        }
    }

    pub fn summary(
        &self,
        jobs: &std::collections::HashMap<String, (String, Option<u8>, bool)>,
    ) -> Option<(String, Option<String>)> {
        if self.ids.len() < 2 {
            return None;
        }
        let mut ready = 0;
        let mut attention = 0;
        let mut review = None;
        for id in &self.ids {
            if let Some((line, _, false)) = jobs.get(id) {
                if line == "Ready to play" {
                    ready += 1;
                } else {
                    attention += 1;
                    review.get_or_insert_with(|| id.clone());
                }
            }
        }
        let mut label = format!("Imports · {ready} of {} ready", self.ids.len());
        if attention > 0 {
            label.push_str(&format!(" · {attention} to review"));
        }
        Some((label, review))
    }
}

pub fn playtime(seconds: Option<u64>) -> Option<String> {
    let seconds = seconds.filter(|s| *s > 0)?;
    Some(match seconds {
        1..=59 => "Under a minute".to_owned(),
        60..=3599 => format!("{} min", seconds / 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_batch_follows_registered_ids_and_retries() {
        let mut batch = Batch {
            ids: vec!["one".into(), "two".into(), "three".into()],
        };
        batch.registered("two", "new");
        let ready = ("Ready to play".into(), Some(100), false);
        let mut jobs = std::collections::HashMap::from([
            ("one".to_owned(), ready.clone()),
            ("new".into(), ("Cancelled".into(), None, false)),
            ("three".into(), ("Downloading".into(), Some(20), true)),
            ("other".into(), ("Failed".into(), None, false)),
        ]);
        assert_eq!(
            batch.summary(&jobs),
            Some((
                "Imports · 1 of 3 ready · 1 to review".into(),
                Some("new".into())
            ))
        );
        jobs.get_mut("new").unwrap().2 = true;
        assert_eq!(batch.summary(&jobs).unwrap().1, None);
        jobs.insert("new".into(), ready.clone());
        jobs.insert("three".into(), ready);
        assert_eq!(
            batch.summary(&jobs),
            Some(("Imports · 3 of 3 ready".into(), None))
        );
    }
    #[test]
    fn unknown_history_stays_hidden() {
        assert_eq!(playtime(None), None);
        assert_eq!(playtime(Some(0)), None);
        assert_eq!(playtime(Some(3660)).as_deref(), Some("1h 1m"));
    }
}
