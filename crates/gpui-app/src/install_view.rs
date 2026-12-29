//! Foreground by default, with a background escape hatch and profile-owned cancellation.
use crate::theme::{BG, DIVIDER, MUTED, PANEL, RAISED, TEXT};
use crate::{model::Page, Act, Command, Desktop};
use gpui::{prelude::*, *};
use shared::ProfileSummary;

pub fn failure_summary(text: &str) -> &'static str {
    let lower = text.to_ascii_lowercase();
    if lower.contains("cancelled") {
        "Installation cancelled. Retry when you’re ready."
    } else if lower.contains("space") && lower.contains("free") {
        "Free up some disk space and try again."
    } else if lower.contains("connect") || lower.contains("timed out") {
        "Check your internet connection and try again."
    } else if lower.contains("404") || lower.contains("no longer available") {
        "A file this pack needs is no longer available."
    } else if lower.contains("java") {
        "Java couldn’t be set up for this pack."
    } else {
        "Installation stopped. Retry to finish setting up this pack."
    }
}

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
        if self.preview {
            self.preparations.insert(
                profile.id.clone(),
                ("Ready to play".into(), Some(100), false),
            );
            cx.notify();
            return;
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
            let index = completed_target(&self.profiles, id);
            let name = index
                .map(|i| self.profiles[i].name.clone())
                .unwrap_or_else(|| "Your pack".into());
            let accent = self.pack_accent(id);
            let play = ready && self.account.is_some() && !self.busy && index.is_some();
            let mut buttons = div().flex().flex_wrap().gap_2().justify_end().child(action(
                "install-background",
                if active {
                    "Hide progress"
                } else if self.page == Page::Home {
                    "Back to home"
                } else if self.page == Page::Settings {
                    "Back to settings"
                } else {
                    "Back to library"
                },
                (active || (ready && !play)).then_some(accent),
                cx,
                |app, _, cx| {
                    app.install_foreground = None;
                    cx.notify();
                },
            ));
            if play {
                let play_id = id.clone();
                buttons = buttons.child(action(
                    "install-play",
                    "Play",
                    Some(accent),
                    cx,
                    move |app, window, cx| {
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
                    },
                ));
            } else if active {
                let cancel_id = id.clone();
                buttons = buttons.child(action(
                    "install-cancel",
                    "Cancel installation",
                    None,
                    cx,
                    move |app, _, cx| {
                        let service = app.service.clone();
                        let id = cancel_id.clone();
                        app.runtime.spawn(async move {
                            service.cancel_preparation(&id);
                        });
                        cx.notify();
                    },
                ));
            } else if !ready && !self.busy && !self.is_running(id) && index.is_some() {
                let remove_id = id.clone();
                let temporary = self.pending_installs.contains_key(id);
                buttons = buttons.child(action(
                    "install-remove",
                    if temporary {
                        "Dismiss"
                    } else {
                        "Remove pack…"
                    },
                    None,
                    cx,
                    move |app, window, cx| {
                        if app.busy || app.is_running(&remove_id) || app.editor_dirty(cx) {
                            return;
                        }
                        let Some(i) = completed_target(&app.profiles, &remove_id) else {
                            return;
                        };
                        if temporary != app.pending_installs.contains_key(&remove_id) {
                            return;
                        }
                        app.install_foreground = None;
                        if temporary {
                            app.dispatch(Command::DismissInstall(remove_id.clone()), cx);
                        } else {
                            app.selected = i;
                            app.act(Act::Delete, window, cx);
                        }
                    },
                ));
                let retry_id = id.clone();
                buttons = buttons.child(action(
                    "install-retry",
                    "Retry installation",
                    Some(accent),
                    cx,
                    move |app, window, cx| {
                        app.act(Act::RetryInstallation(retry_id.clone()), window, cx);
                    },
                ));
            }
            let subtitle = if active {
                "Installing pack"
            } else if ready {
                "Ready to play"
            } else {
                "Installation incomplete"
            };
            let mut content = div().p_6().flex().flex_col().gap_4();
            if !ready {
                let details = (!active).then(|| tbl_log_redact::redact(&text));
                let text = if !active {
                    failure_summary(&text).to_owned()
                } else if text.starts_with("Downloading ") {
                    text.replacen(" · ", "\n", 1)
                } else {
                    text
                };
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(rgb(if active { TEXT } else { crate::RED }))
                                .child(text),
                        )
                        .when_some(percent.filter(|_| active), |d, value| {
                            d.child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(accent))
                                    .child(format!("{}%", value.min(100))),
                            )
                        }),
                );
                if let Some(details) = details {
                    let expanded = self.install_error_details.as_ref() == Some(id);
                    let key = id.clone();
                    content = content.child(
                        div().flex().child(
                            action(
                                "install-show-details",
                                if expanded {
                                    "Hide details"
                                } else {
                                    "Show details"
                                },
                                None,
                                cx,
                                move |app, _, cx| {
                                    app.install_error_details = (!expanded).then(|| key.clone());
                                    cx.notify();
                                },
                            )
                            .h(px(32.))
                            .px_2()
                            .text_sm(),
                        ),
                    );
                    if expanded {
                        content = content.child(
                            div()
                                .id("install-error-details")
                                .max_h(px(100.))
                                .overflow_y_scroll()
                                .text_sm()
                                .text_color(rgb(MUTED))
                                .child(details),
                        );
                    }
                }
            }
            if let Some(value) = percent.filter(|_| active) {
                content = content.child(crate::views::progress_bar(value, accent).h(px(8.)));
            }
            if ready {
                let hint = install_ready_hint(self.account.is_some());
                if !hint.is_empty() {
                    content = content.child(div().text_sm().text_color(rgb(MUTED)).child(hint));
                }
            }
            let card = div()
                .w(px(540.))
                .rounded_xl()
                .overflow_hidden()
                .shadow_lg()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(DIVIDER))
                .child(self.pack_banner(index.unwrap_or(0), id, name, subtitle.into(), 164., false))
                .child(content.child(buttons));
            layer = layer
                .bg(rgba(0x000000bb))
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::views::reveal(
                    card,
                    format!("install-card-{id}").into(),
                    self.preferences.reduce_motion,
                ));
        }
        layer
    }
}

fn action(
    id: &'static str,
    label: &'static str,
    accent: Option<u32>,
    cx: &Context<Desktop>,
    run: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + Clone + 'static,
) -> Stateful<Div> {
    let keyboard = run.clone();
    div()
        .id(id)
        .tab_index(0)
        .focus(|s| s.border_color(rgb(TEXT)))
        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                keyboard(app, window, cx);
                cx.stop_propagation();
            }
        }))
        .on_click(cx.listener(move |app, _, window, cx| run(app, window, cx)))
        .px_4()
        .h(px(44.))
        .min_w(px(108.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_lg()
        .border_1()
        .border_color(rgb(accent.unwrap_or(DIVIDER)))
        .bg(rgb(accent.unwrap_or(RAISED)))
        .text_color(rgb(if accent.is_some() { BG } else { TEXT }))
        .hover(move |d| {
            d.bg(rgb(
                accent.map_or(crate::SELECT, |c| crate::theme::mix(c, TEXT, 0.18))
            ))
        })
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .when(id == "install-play", |d| {
            d.gap_2().child(crate::views::play_mark())
        })
        .child(label)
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
