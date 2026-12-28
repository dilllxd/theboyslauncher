//! First launch is decided only after the initial library and account read.
use crate::*;
use launcher_core::imports::{self, ImportSource};

pub(super) enum Flow {
    Off,
    Checking,
    Welcome(Option<Vec<ImportSource>>),
    Importing,
}

impl Flow {
    pub(super) fn initial(config: Option<&std::path::Path>, prefs: &store::Preferences) -> Self {
        if config.is_some_and(|dir| {
            prefs.onboarding_pending
                || (!prefs.importer_checked
                    && ["desktop.json", "profiles.json"]
                        .iter()
                        .all(|file| matches!(dir.join(file).try_exists(), Ok(false))))
        }) {
            Self::Checking
        } else {
            Self::Off
        }
    }
    pub(super) fn welcoming(&self) -> bool {
        matches!(self, Self::Welcome(_) | Self::Checking)
    }
    pub(super) fn importing(&self) -> bool {
        matches!(self, Self::Importing)
    }
}

fn eligible(loaded: bool, has_packs: bool, has_accounts: bool, pending: bool) -> bool {
    loaded && !has_packs && (!has_accounts || pending)
}

fn discovery_text(found: &[ImportSource]) -> String {
    let names: std::collections::BTreeSet<_> = found
        .iter()
        .map(|s| import_ui::launcher_name(&s.format))
        .collect();
    let names = names.into_iter().collect::<Vec<_>>();
    let source = match names.as_slice() {
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
        [] => return String::new(),
    };
    let count = found.len();
    format!(
        "We found {count} pack{} in {source}.",
        if count == 1 { "" } else { "s" }
    )
}

impl Desktop {
    pub(super) fn after_first_read(&mut self) {
        if !matches!(self.onboarding, Flow::Checking) {
            return;
        }
        if self.error
            || !eligible(
                self.library_loaded,
                self.profiles
                    .iter()
                    .any(|p| p.id != "latest-release" || p.last_played.is_some()),
                self.account.is_some() || !self.switcher.accounts.is_empty(),
                self.preferences.onboarding_pending,
            )
        {
            self.onboarding = Flow::Off;
            return;
        }
        self.change_preferences(|p| p.onboarding_pending = true);
        self.start_welcome();
    }

    pub(super) fn start_welcome(&mut self) {
        if self.preview {
            self.preview_sources("welcome-found");
            return;
        }
        self.onboarding = Flow::Welcome(None);
        self.welcome_scan += 1;
        let scan = self.welcome_scan;
        // Discovery must never occupy the foreground command slot used by sign-in.
        let tx = self.result_tx.clone();
        self.runtime.spawn(async move {
            let found = tokio::task::spawn_blocking(|| {
                imports::scan_sources_in_roots(imports::default_source_roots())
            })
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
            let _ = tx.send(Message::WelcomeSources(scan, found));
        });
    }

    pub(super) fn finish_welcome(&mut self) {
        self.onboarding = Flow::Off;
        if std::mem::take(&mut self.replaying_welcome) {
            return;
        }
        self.change_preferences(|p| {
            p.onboarding_pending = false;
            p.importer_checked = true;
        });
    }

    pub(super) fn preview_welcome(&mut self, requested: &str) {
        self.profiles.clear();
        self.account = (requested != "welcome").then(|| "Alex".into());
        self.preview_sources(requested);
    }

    fn preview_sources(&mut self, requested: &str) {
        self.import = Some(import_ui::State::new());
        self.import_fixture("library-import");
        let found = self
            .import
            .take()
            .map(|s| s.rows.into_iter().map(|r| r.src).collect());
        self.onboarding = Flow::Welcome(if requested == "welcome-empty" {
            Some(vec![])
        } else {
            found
        });
    }

    pub(super) fn welcome_view(&self, height: Pixels, cx: &Context<Self>) -> Div {
        let mut column = div()
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .max_w(px(560.))
            .gap_3()
            .text_center();
        let title = |text: &'static str| {
            div()
                .text_size(px(34.))
                .font_weight(FontWeight::BOLD)
                .child(text)
        };
        let note = |text: &str| {
            div()
                .text_color(rgb(MUTED))
                .text_size(px(16.))
                .child(text.to_owned())
        };
        if self.preview {
            column = column.child(note("Design preview · Sample data only"));
        }
        if let Flow::Welcome(found) = &self.onboarding {
            if let Some(name) = &self.account {
                column = column.child(note(&format!("Signed in as {name}")));
                let packs = found.as_deref().unwrap_or_default();
                if !packs.is_empty() {
                    column = column
                        .child(title("Bring your packs over"))
                        .child(note(&discovery_text(packs)))
                        .child(note("Your originals stay where they are."))
                        .child(
                            self.button(
                                "welcome-import",
                                "",
                                Act::OpenImport,
                                true,
                                !self.busy,
                                cx,
                            )
                            .mt_3()
                            .w_full()
                            .h(px(64.))
                            .gap_3()
                            .text_size(px(20.))
                            .focus(|d| d.border_2().border_color(rgb(SELECT)))
                            .child(svg().path("import").size(px(24.)).text_color(rgb(BG)))
                            .child("Choose packs to import"),
                        );
                } else {
                    column = column.child(title("What would you like to play?"));
                    if found.is_none() {
                        column = column.child(note("Looking for packs on this computer…"));
                    }
                }
                column = column
                    .child(note(
                        "You can always import later from Settings → Import packs.",
                    ))
                    .child(
                        div()
                            .mt_4()
                            .pt_4()
                            .border_t_1()
                            .border_color(rgb(theme::DIVIDER))
                            .w_full()
                            .flex()
                            .justify_center()
                            .gap_3()
                            .child(self.button(
                                "welcome-store",
                                "Browse TheBoysStore",
                                Act::Page(Page::Discover),
                                packs.is_empty(),
                                !self.busy,
                                cx,
                            ))
                            .child(self.button(
                                "welcome-create",
                                "Create a pack",
                                Act::New,
                                false,
                                !self.busy,
                                cx,
                            )),
                    );
            } else if self.auth_url.is_some() {
                column = column
                    .child(title("Continue in your browser"))
                    .child(note(&self.status))
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .child(self.button(
                                "welcome-open",
                                "Open browser",
                                Act::Login,
                                true,
                                true,
                                cx,
                            ))
                            .child(self.button(
                                "welcome-copy",
                                "Copy link",
                                Act::CopySignInLink,
                                false,
                                true,
                                cx,
                            ))
                            .child(self.button(
                                "welcome-cancel",
                                "Cancel",
                                Act::CancelLogin,
                                false,
                                true,
                                cx,
                            )),
                    );
            } else {
                column = column
                    .child(
                        img(Arc::new(Image::from_bytes(
                            ImageFormat::Png,
                            include_bytes!("../assets/logo/tbl-128.png").to_vec(),
                        )))
                        .size(px(112.)),
                    )
                    .child(title("Welcome to TheBoysLauncher"))
                    .child(note(
                        "Choose the Microsoft account you play Minecraft with.",
                    ))
                    .child(
                        self.button(
                            "welcome-login",
                            if self.busy {
                                "Signing in…"
                            } else {
                                "Sign in with Microsoft"
                            },
                            Act::Login,
                            true,
                            !self.busy,
                            cx,
                        )
                        .mt_3()
                        .h(px(52.))
                        .text_size(px(17.))
                        .focus(|d| d.border_2().border_color(rgb(SELECT))),
                    );
            }
        } else {
            column = column.child(note("Opening your library…"));
        }
        if self.replaying_welcome {
            column = column.child(self.button(
                "exit-welcome",
                "Back to Settings",
                Act::ExitWelcome,
                false,
                !self.busy,
                cx,
            ));
        }
        div().relative().flex_1().min_h_0().bg(rgb(BG)).child(
            div()
                .size_full()
                .id("welcome-scroll")
                .overflow_y_scroll()
                .child(
                    div()
                        .min_h(height - px(titlebar::HEIGHT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_6()
                        .child(column),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{eligible, store, Flow};
    #[test]
    fn only_fresh_or_interrupted_sessions_enter_setup() {
        assert!(eligible(true, false, false, false));
        assert!(eligible(true, false, true, true));
        assert!(!eligible(true, false, true, false));
        assert!(!eligible(true, true, false, true));
        assert!(!eligible(false, false, false, true));
    }
    #[test]
    fn counts_packs_separately_from_launchers() {
        let source = |format: &str| {
            serde_json::from_value(serde_json::json!({
                "id":"example","path":"sample","gameDir":"game","format":format,
                "name":"Example","jvmArgs":[],"warnings":[]
            }))
            .unwrap()
        };
        assert_eq!(
            super::discovery_text(&[source("prism")]),
            "We found 1 pack in Prism Launcher."
        );
        assert_eq!(
            super::discovery_text(&[source("prism"), source("prism"), source("modrinth")]),
            "We found 3 packs in Modrinth and Prism Launcher."
        );
    }
    #[test]
    fn previous_desktop_and_pending_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = store::Preferences::default();
        let initial = |p: &_| Flow::initial(Some(dir.path()), p).welcoming();
        assert!(initial(&p));
        std::fs::write(dir.path().join("profiles.json"), "[]").unwrap();
        assert!(!initial(&p));
        std::fs::remove_file(dir.path().join("profiles.json")).unwrap();
        std::fs::write(dir.path().join("desktop.json"), "{}").unwrap();
        assert!(!initial(&p));
        p.onboarding_pending = true;
        assert!(initial(&p));
    }
}
