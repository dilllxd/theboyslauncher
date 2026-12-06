//! Foreground by default, with a background escape hatch and profile-owned cancellation.
use crate::theme::{BG, EDGE, MUTED, PANEL, TEXT};
use crate::{model::Page, Desktop};
use gpui::{prelude::*, *};
use shared::ProfileSummary;

impl Desktop {
    pub fn begin_install(&mut self, profile: &ProfileSummary, cx: &mut Context<Self>) {
        self.install_foreground = Some(profile.id.clone());
        self.page = Page::Library;
        if !self.preparations.get(&profile.id).is_some_and(|(_, _, active)| *active) {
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
                    .child(div().text_color(rgb(MUTED)).child(text))
                    .child(div().text_size(px(28.)).font_weight(FontWeight::BOLD).child(format!("{}%", percent.unwrap_or(0))))
                    .child(div().h(px(6.)).w_full().rounded_full().bg(rgb(EDGE))
                        .child(div().h_full().rounded_full().bg(rgb(accent)).w(relative(percent.unwrap_or(0) as f32 / 100.))))
                    .child(div().text_sm().text_color(rgb(MUTED)).child(if active {
                        "Minecraft, Java, the mod loader and pack files are being prepared. You can keep using the launcher while this finishes."
                    } else if ready { "Everything is downloaded. Sign in with Microsoft to play." }
                    else { "Your pack and downloaded files are kept. Retry to finish safely. Play stays unavailable until installation completes." }))
                    .child(buttons)
            );
        } else if let Some(text) = &self.install_toast {
            layer = layer.child(
                div()
                    .absolute()
                    .right_5()
                    .bottom_5()
                    .max_w(px(420.))
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(EDGE))
                    .text_color(rgb(TEXT))
                    .id("install-toast")
                    .cursor_pointer()
                    .child(text.clone())
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.install_toast = None;
                        cx.notify();
                    })),
            );
        }
        layer
    }
}
