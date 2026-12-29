//! One explicit check at a time. Never contact a server when rendering a page.
use super::*;
use launcher_core::multiplayer::{address, online_players};

#[derive(Clone, PartialEq)]
pub(super) struct Destination {
    id: String,
    server: ServerLaunchTarget,
}

impl Destination {
    pub(super) fn address(&self) -> String {
        address(&self.server)
    }

    pub(super) fn saved(p: &ProfileSummary) -> Option<Self> {
        Some(Self {
            id: p.id.clone(),
            server: p.default_server.clone()?,
        })
    }
}

pub(super) struct JoinMenu {
    pub(super) target: Destination,
    pub(super) trigger: Option<FocusHandle>,
}

pub(super) struct Check {
    target: Destination,
    result: Option<String>,
}

// Profiles are already sorted by last play time. Keep the most recent game
// first and reserve the second shortcut for a recently played server pack.
pub(super) fn shortcuts(profiles: &[ProfileSummary]) -> Vec<(usize, &ProfileSummary)> {
    let mut played = profiles
        .iter()
        .enumerate()
        .filter(|(_, p)| p.last_played.is_some());
    let Some(first) = played.next() else {
        return vec![];
    };
    let second = played
        .clone()
        .find(|(_, p)| p.default_server.is_some())
        .or_else(|| played.next());
    std::iter::once(first).chain(second).collect()
}

impl Desktop {
    pub(super) fn dismiss_join_menu(&mut self, window: &mut Window) {
        if let Some(menu) = self.join_menu.take() {
            if self.join_focus.is_focused(window) {
                window.focus(menu.trigger.as_ref().unwrap_or(&self.root_focus));
            }
        }
    }

    pub(super) fn home_destination(&self, index: usize) -> Option<Destination> {
        let profile = self.profiles.get(index)?;
        (self.page == Page::Home && self.join_enabled(profile))
            .then(|| Destination::saved(profile))?
    }

    pub(super) fn join_enabled(&self, p: &ProfileSummary) -> bool {
        self.account.is_some()
            && !self.busy
            && !self.is_running(&p.id)
            && !self.pending_installs.contains_key(&p.id)
            && self
                .preparations
                .get(&p.id)
                .is_none_or(|(text, _, active)| !*active && text == "Ready to play")
    }

    pub(super) fn server_controls(&self, p: &ProfileSummary, cx: &Context<Self>) -> Div {
        let Some(target) = Destination::saved(p) else {
            return div();
        };
        let checking = self
            .server_check
            .as_ref()
            .is_some_and(|c| c.result.is_none());
        let mut details = div()
            .flex_1()
            .min_w(px(120.))
            .child(div().text_sm().truncate().child(target.address()));
        if let Some(check) = self.server_check.as_ref().filter(|c| c.target == target) {
            details = details.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(check.result.clone().unwrap_or_else(|| "Checking…".into())),
            );
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(rgb(theme::DIVIDER))
            .child(details)
            .child(self.button(
                SharedString::from(format!("check-{}", p.id)),
                "Check server",
                Act::CheckServer(target.clone()),
                false,
                !checking,
                cx,
            ))
            .child(self.button(
                SharedString::from(format!("join-{}", p.id)),
                "Quick Join",
                Act::Join(target),
                false,
                self.join_enabled(p),
                cx,
            ))
    }

    pub(super) fn quick_join(&mut self, target: Destination, cx: &mut Context<Self>) {
        if let Some(index) = self.profiles.iter().position(|p| {
            p.id == target.id
                && p.default_server.as_ref() == Some(&target.server)
                && self.join_enabled(p)
        }) {
            self.selected = index;
            self.dispatch(
                Command::Play(self.profiles[index].clone(), Some(target.server)),
                cx,
            );
        }
    }

    pub(super) fn check_server(&mut self, target: Destination) {
        if self
            .server_check
            .as_ref()
            .is_some_and(|c| c.result.is_none())
            || !self
                .profiles
                .iter()
                .any(|p| p.id == target.id && p.default_server.as_ref() == Some(&target.server))
        {
            return;
        }
        self.server_check = Some(Check {
            target: target.clone(),
            result: self.preview.then(|| "Preview · 3 online".into()),
        });
        if self.preview {
            return;
        }
        let tx = self.result_tx.clone();
        self.runtime.spawn(async move {
            let text = match online_players(&target.server).await {
                Ok(Some(n)) => format!("Last check · {n} online"),
                Ok(None) => "Last check · Online".to_owned(),
                Err(error) => error.to_string(),
            };
            let _ = tx.send(Message::ServerChecked(target, text));
        });
    }
    pub(super) fn server_checked(&mut self, target: Destination, text: String) {
        if let Some(check) = self.server_check.as_mut().filter(|c| c.target == target) {
            check.result = Some(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{shortcuts, ProfileSummary};
    #[test]
    fn keep_latest_then_favor_a_played_server() {
        let p = crate::model::sample_profiles().remove(0);
        let mut packs = vec![p; 4];
        for p in &mut packs {
            p.last_played = Some("Yesterday".into());
        }
        packs[2].default_server = Some(launcher_core::multiplayer::parse("localhost").unwrap());
        let indices = |packs: &[ProfileSummary]| {
            shortcuts(packs)
                .into_iter()
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        };
        assert_eq!(indices(&packs), [0, 2]);
        packs[2].last_played = None;
        assert_eq!(indices(&packs), [0, 1]);
        assert!(indices(&[]).is_empty());
    }
}
