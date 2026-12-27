//! Foreground by default, with a background escape hatch and profile-owned cancellation.
use crate::theme::{BG, EDGE, MUTED, PANEL};
use crate::{model::Page, Act, Desktop};
use gpui::{prelude::*, *};
use shared::ProfileSummary;

impl Desktop {
    pub fn begin_install(&mut self, profile: &ProfileSummary, cx: &mut Context<Self>) {
        self.install_foreground = Some(profile.id.clone());
        self.page = Page::Library;
        if !self
            .preparations
            .get(&profile.id)
            .is_some_and(|(_, _, active)| *active)
        {
            self.preparations.insert(
                profile.id.clone(),
                ("Preparing installation".into(), Some(0), true),
            );
        }
        let service = self.service.clone();
        let profile = profile.clone();
        self.runtime.spawn(async move {
            if let Err(error) = service.retry_install(&profile.id) {
                let _ = service.report_install_error(&profile.id, error);
            }
        });
        cx.notify();
    }
    pub fn install_layer(&self, cx: &Context<Self>) -> Div {
        let mut layer = div().absolute().inset_0();
        if let Some(id) = &self.install_foreground {
            let (text, percent, active) = self.preparations.get(id).cloned().unwrap_or((
                "Preparing installation".into(),
                Some(0),
                true,
            ));
            let ready = !active && text == "Ready to play";
            let name = self
                .profiles
                .iter()
                .find(|p| &p.id == id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "Your pack".into());
            let accent = self.pack_accent(id);
            let cancel_id = id.clone();
            let retry_id = id.clone();
            let mut buttons = div().flex().gap_3().child(
                div()
                    .id("install-background")
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .bg(rgb(accent))
                    .text_color(rgb(BG))
                    .font_weight(FontWeight::BOLD)
                    .cursor_pointer()
                    .child(if active {
                        "Keep using launcher"
                    } else {
                        "Back to library"
                    })
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.install_foreground = None;
                        cx.notify();
                    })),
            );
            if ready && self.account.is_some() && !self.busy {
                let play_id = id.clone();
                buttons = buttons.child(
                    div()
                        .id("install-play")
                        .px_4()
                        .py_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .cursor_pointer()
                        .child("Play")
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if let Some(i) = completed_target(&app.profiles, &play_id) {
                                app.install_foreground = None;
                                if app.editor_dirty(cx) {
                                    app.flush_editor(cx);
                                    return;
                                }
                                app.editing = None;
                                app.selected = i;
                                app.act(Act::Play, window, cx);
                            }
                        })),
                );
            }
            if active {
                buttons = buttons.child(
                    div()
                        .id("install-cancel")
                        .px_4()
                        .py_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .cursor_pointer()
                        .child("Cancel download")
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let service = app.service.clone();
                            let id = cancel_id.clone();
                            app.runtime.spawn(async move {
                                service.cancel_preparation(&id);
                            });
                            cx.notify();
                        })),
                );
            } else if !ready {
                buttons = buttons.child(
                    div()
                        .id("install-retry")
                        .px_4()
                        .py_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .cursor_pointer()
                        .child("Retry download")
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(p) = app.profiles.iter().find(|p| p.id == retry_id).cloned()
                            {
                                app.begin_install(&p, cx);
                            }
                        })),
                );
            }
            layer = layer.bg(rgba(0x000000bb)).occlude().flex().items_center().justify_center().child(
                div().w(px(560.)).p_7().rounded_xl().bg(rgb(PANEL)).border_1().border_color(rgb(EDGE))
                    .flex().flex_col().gap_5()
                    .child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD)
                        .child(if active { format!("Preparing {name}") } else if ready { format!("{name} is ready") } else { "Installation paused".into() }))
                    .when(!ready, |d| d.child(div().text_color(rgb(MUTED)).child(text.clone())))
                    .child(div().text_size(px(28.)).font_weight(FontWeight::BOLD).child(format!("{}%", percent.unwrap_or(0))))
                    .child(div().h(px(6.)).w_full().rounded_full().bg(rgb(EDGE))
                        .child(div().h_full().rounded_full().bg(rgb(accent)).w(relative(percent.unwrap_or(0) as f32 / 100.))))
                    .child(div().text_sm().text_color(rgb(MUTED)).child(if active {
                        "Minecraft, Java, the mod loader and pack files are being prepared. You can keep using the launcher while this finishes."
                    } else if ready { install_ready_hint(self.account.is_some()) }
                    else { "Retry to finish setting up this pack. You can play once the installation completes." }))
                    .child(buttons)
            );
        }
        layer
    }
}

fn completed_target(profiles: &[ProfileSummary], id: &str) -> Option<usize> {
    profiles.iter().position(|p| p.id == id)
}

fn install_ready_hint(signed_in: bool) -> &'static str {
    if signed_in {
        ""
    } else {
        "Sign in with Microsoft to play."
    }
}

#[cfg(test)]
mod tests {
    use super::{completed_target, install_ready_hint};
    #[test]
    fn play_targets_completed_profile_not_selection() {
        let mut a = crate::model::sample_profiles();
        assert!(a.len() >= 2);
        a[1].id = "done".into();
        assert_eq!(completed_target(&a, "done"), Some(1));
        assert_eq!(completed_target(&a, "missing"), None);
    }

    #[test]
    fn ready_hint_only_when_signed_out() {
        assert_eq!(install_ready_hint(false), "Sign in with Microsoft to play.");
        assert_eq!(install_ready_hint(true), "");
    }
}
