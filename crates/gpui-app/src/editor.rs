//! One debounced auto-save model. Invalid drafts never overwrite the last valid profile.
use crate::*;
fn target_matches(profiles: &[ProfileSummary], selected: usize, id: &str) -> bool {
    profiles.get(selected).is_some_and(|p| p.id == id)
}

impl Desktop {
    pub(super) fn editor_fingerprint(&self, cx: &Context<Self>) -> String {
        serde_json::to_string(&(
            self.editing.as_deref(),
            self.edit_fields
                .each_ref()
                .map(|f| f.read(cx).content.to_string()),
            self.memory_policy,
        ))
        .unwrap_or_default()
    }
    pub(super) fn editor_dirty(&self, cx: &Context<Self>) -> bool {
        // A user can undo an edit before its write finishes. Stay in the
        // editor until we can compare the draft with the newly saved value.
        self.editing.is_some()
            && (self.editor_saving.is_some() || self.editor_saved != self.editor_fingerprint(cx))
    }
    pub(super) fn queue_autosave(&mut self, cx: &mut Context<Self>) {
        self.editor_save_error = None;
        if !self.editor_dirty(cx) || self.editor_saving.is_some() {
            self.editor_save_task = None;
            return;
        }
        self.editor_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(650))
                .await;
            let _ = this.update(cx, |app, cx| app.flush_editor(cx));
        }));
        cx.notify();
    }
    pub(super) fn check_editor_target(&mut self, cx: &mut Context<Self>) {
        if self
            .editing
            .as_deref()
            .is_some_and(|id| !target_matches(&self.profiles, self.selected, id))
        {
            self.editing = None;
            self.editor_save_task = None;
            self.editor_wants_done = false;
            self.show_toast(
                "This pack is no longer selected. Unsaved changes were discarded.".into(),
                true,
                cx,
            );
        }
    }
    pub(super) fn flush_editor(&mut self, cx: &mut Context<Self>) {
        self.check_editor_target(cx);
        if !self.editor_dirty(cx) || self.busy || self.editor_saving.is_some() {
            return;
        }
        let Some(p) = self.profiles.get(self.selected).cloned() else {
            return;
        };
        let values = self
            .edit_fields
            .each_ref()
            .map(|f| f.read(cx).content.to_string());
        match library::edit_request(&p, values) {
            Ok(request) => {
                self.editor_save_error = None;
                let fingerprint = self.editor_fingerprint(cx);
                if self.preview {
                    if request.clear_default_server || request.default_server.is_some() {
                        self.profiles[self.selected].default_server = request.default_server;
                    }
                    if let Some(name) = request.name {
                        self.profiles[self.selected].name = name;
                    }
                    if let Some(memory) = request.memory_mb {
                        self.profiles[self.selected].memory_mb = memory;
                    }
                    self.editor_saved = fingerprint;
                    if self.editor_wants_done {
                        self.editing = None;
                        self.editor_wants_done = false;
                    }
                } else {
                    self.editor_saving = Some(fingerprint);
                    self.dispatch(Command::Edit(request, self.memory_policy), cx);
                }
            }
            Err(error) => {
                self.editor_save_error = Some(error.to_string());
                self.editor_wants_done = false;
            }
        }
        cx.notify();
    }
    pub(super) fn editor_done(&mut self, cx: &mut Context<Self>) {
        self.editor_wants_done = true;
        if self.editor_dirty(cx) {
            self.flush_editor(cx);
        } else {
            self.editing = None;
            self.editor_wants_done = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::target_matches;
    #[test]
    fn draft_cannot_follow_the_selection_when_a_profile_disappears() {
        let mut packs = crate::model::sample_profiles();
        let id = packs[1].id.clone();
        assert!(target_matches(&packs, 1, &id));
        packs.remove(1);
        assert!(!target_matches(&packs, 1, &id));
        assert!(!target_matches(&[], 0, &id));
    }
}
