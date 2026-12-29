use super::*;

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Filter {
    #[default]
    All,
    Favorites,
    Recent,
}

#[derive(Default)]
pub(crate) struct Grid {
    pub details: bool,
    pub filter: Filter,
    pub alphabetical: bool,
    scroll: ScrollHandle,
}

pub(super) const TOOLBAR_HEIGHT: f32 = 146.;
const GAP: f32 = 12.;
const HEIGHT: f32 = 162.;

fn columns(width: f32) -> usize {
    ((width + GAP) / (222. + GAP)).floor().max(1.) as usize
}

impl Grid {
    pub fn reset_scroll(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    // Profiles arrive most recently played first. Sort indices only, since
    // launch, edit and installation actions refer to the original collection.
    fn matches(
        &self,
        profiles: &[ProfileSummary],
        prefs: &store::Preferences,
        query: &str,
    ) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let mut indices: Vec<_> = profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| match self.filter {
                Filter::All => true,
                Filter::Favorites => prefs.favorites.contains(&p.id),
                Filter::Recent => p.last_played.is_some(),
            })
            .take(if self.filter == Filter::Recent {
                12
            } else {
                usize::MAX
            })
            .filter(|(_, p)| {
                if query.is_empty() {
                    return true;
                }
                let text = format!("{} {} {}", p.name, p.game_version, model::loader(&p.loader))
                    .to_lowercase();
                query.split_whitespace().all(|term| text.contains(term))
            })
            .map(|(i, _)| i)
            .collect();
        if self.alphabetical {
            indices.sort_by_cached_key(|&i| profiles[i].name.to_lowercase());
        }
        indices
    }
}

impl Desktop {
    pub(super) fn show_grid(&self) -> bool {
        self.page == Page::Library
            && self.library_loaded
            && !self.profiles.is_empty()
            && self.editing.is_none()
            && self.recovery.is_none()
            && !self.grid.details
    }
    pub(super) fn visible_scroll(&self) -> &ScrollHandle {
        if self.show_grid() {
            &self.grid.scroll
        } else {
            &self.page_scroll
        }
    }
    pub(super) fn library_toolbar(&self, cx: &Context<Self>) -> Div {
        let heading = div()
            .flex()
            .items_center()
            .gap_3()
            .child(title("Library"))
            .child(pill(self.profiles.len().to_string()))
            .child(div().flex_1())
            .child(self.button("recovery", "Recovery", Act::Recovery, false, !self.busy, cx))
            .child(self.button(
                "library-new",
                "Create a pack",
                Act::New,
                true,
                !self.busy,
                cx,
            ));
        let mut tools = div().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .min_w_0()
                .max_w(px(345.))
                .child(self.library_search.clone()),
        );
        for (i, (label, filter)) in [
            ("All packs", Filter::All),
            ("Favorites", Filter::Favorites),
            ("Recent", Filter::Recent),
        ]
        .into_iter()
        .enumerate()
        {
            let current = self.grid.filter == filter;
            tools = tools.child(
                self.button(
                    ("library-filter", i),
                    label,
                    Act::LibraryFilter(filter),
                    false,
                    true,
                    cx,
                )
                .px_3()
                .h(px(36.))
                .bg(rgb(if current { SELECT } else { BG }))
                .border_color(rgb(BG))
                .text_color(rgb(if current { TEXT } else { MUTED })),
            );
        }
        tools = tools.child(div().flex_1().min_w_0()).child(
            self.button(
                "library-sort",
                if self.grid.alphabetical {
                    "Name A–Z"
                } else {
                    "Last played ↓"
                },
                Act::SortLibrary,
                false,
                true,
                cx,
            )
            .px_2()
            .h(px(36.))
            .bg(rgb(BG))
            .border_color(rgb(BG))
            .text_color(rgb(MUTED)),
        );
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .pt_6()
            .pb_4()
            .gap_4()
            .child(heading)
            .child(tools)
    }
    pub(super) fn favorite_button(&self, id: &str, cx: &Context<Self>) -> Stateful<Div> {
        let saved = self.preferences.favorites.contains(id);
        self.button(
            SharedString::from(format!("favorite-{id}")),
            "",
            Act::Favorite(id.to_owned()),
            false,
            true,
            cx,
        )
        .px_0()
        .size(px(32.))
        .tooltip(move |_, cx| {
            cx.new(|_| {
                Tooltip(
                    if saved {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    }
                    .into(),
                )
            })
            .into()
        })
        .rounded_full()
        .bg(rgba(0x101010c0))
        .border_color(rgba(0xffffff22))
        .child(
            svg()
                .path(if saved { "starred" } else { "star" })
                .size(px(17.))
                .text_color(rgb(if saved { 0xffd78e } else { TEXT })),
        )
    }
    pub(super) fn library_cards(
        &self,
        viewport: Size<Pixels>,
        gutter: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = &self.library_search.read(cx).content;
        let indices = self.grid.matches(&self.profiles, &self.preferences, query);
        if indices.is_empty() {
            return panel().p_6().child(muted(if !query.trim().is_empty() {
                "No matching packs."
            } else if self.grid.filter == Filter::Favorites {
                "Star a pack to keep it here."
            } else {
                "Packs you play will appear here."
            }));
        }
        let count = columns(f32::from(viewport.width) - SIDEBAR_WIDTH - gutter * 2.);
        let scroll = -f32::from(self.grid.scroll.offset().y);
        let mut cards = div().flex().flex_col().gap(px(GAP));
        for (n, chunk) in indices.chunks(count).enumerate() {
            let y = n as f32 * (HEIGHT + GAP);
            let visible =
                y + HEIGHT >= scroll - 400. && y <= scroll + f32::from(viewport.height) + 400.;
            let mut row = div().flex().flex_shrink_0().h(px(HEIGHT)).gap(px(GAP));
            for &index in chunk {
                row = row.child(self.library_card(index, visible, cx));
            }
            for _ in chunk.len()..count {
                row = row.child(div().flex_1());
            }
            cards = cards.child(row);
        }
        cards
    }
    fn library_card(&self, index: usize, visible: bool, cx: &mut Context<Self>) -> Div {
        let p = &self.profiles[index];
        let open = div()
            .id(("library-card", index))
            .tab_index(0)
            .size_full()
            .rounded_lg()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(theme::DIVIDER))
            .bg(rgb(PANEL))
            .cursor_pointer()
            .hover(|d| d.border_color(rgb(EDGE)))
            .focus(|d| d.border_color(rgb(TEXT)))
            .on_click(cx.listener(move |app, _, w, cx| app.act(Act::OpenProfile(index), w, cx)))
            .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    app.act(Act::OpenProfile(index), w, cx);
                    cx.stop_propagation();
                }
            }));
        let card = div().relative().flex_1().min_w_0().h_full();
        if !visible {
            return card.child(open);
        }
        let install = self
            .preparations
            .get(&p.id)
            .filter(|(text, _, active)| *active || text != "Ready to play");

        let label = match install {
            Some((_, percent, true)) => model::install_label(*percent),
            Some(_) => "Incomplete".into(),
            None => format!("{}  ·  {}", p.game_version, model::loader(&p.loader)),
        };
        let description = match install.and_then(model::install_line) {
            Some(line) => format!("{} · {}", p.name, line),
            None => p.name.clone(),
        };
        let open = open
            .tooltip(move |_, cx| cx.new(|_| Tooltip(description.clone())).into())
            .child(
                div()
                    .h(px(96.))
                    .w_full()
                    .child(self.pack_image(Some(&p.id), false)),
            )
            .child(
                div()
                    .px_3()
                    .pt(px(11.))
                    .when(install.is_none(), |d| d.pr(px(58.)))
                    .when(install.is_some_and(|s| !s.2), |d| d.pr(px(88.)))
                    .child(
                        div()
                            .text_sm()
                            .line_height(px(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(p.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(px(19.))
                            .text_color(rgb(if install.is_some_and(|s| !s.2) {
                                RED
                            } else {
                                MUTED
                            }))
                            .truncate()
                            .child(label),
                    ),
            );
        let mut card = card.child(open).child(
            div()
                .absolute()
                .block_mouse_except_scroll()
                .top_2()
                .right_2()
                .child(self.favorite_button(&p.id, cx)),
        );
        if let Some((_, Some(percent), true)) = install {
            card = card.child(
                div()
                    .absolute()
                    .top(px(94.))
                    .left_0()
                    .right_0()
                    .child(progress_bar(*percent, self.pack_accent(&p.id)).h(px(3.))),
            );
        }
        if install.is_some_and(|s| !s.2) {
            card = card.child(
                div()
                    .absolute()
                    .block_mouse_except_scroll()
                    .right_3()
                    .bottom(px(14.))
                    .child(
                        self.button(
                            SharedString::from(format!("grid-details-{}", p.id)),
                            "Details",
                            Act::InstallationDetails(p.id.clone()),
                            false,
                            true,
                            cx,
                        )
                        .h(px(36.))
                        .px_3(),
                    ),
            );
        }
        if install.is_none() {
            card = card.child(
                div()
                    .absolute()
                    .block_mouse_except_scroll()
                    .right_3()
                    .bottom(px(14.))
                    .child(self.play_control(
                        format!("grid-play-{}", p.id).into(),
                        index,
                        true,
                        cx,
                    )),
            );
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn grid_scales_with_content_width() {
        assert_eq!(columns(0.), 1);
        assert_eq!(columns(1080. - SIDEBAR_WIDTH - 64.), 3);
        assert_eq!(columns(1280. - SIDEBAR_WIDTH - 64.), 4);
    }

    #[::core::prelude::v1::test]
    fn search_and_sort_preserve_profile_indices() {
        let packs = model::sample_profiles();
        let mut prefs = store::Preferences::default();
        prefs.favorites.insert(packs[1].id.clone());
        let mut grid = Grid {
            alphabetical: true,
            ..Default::default()
        };
        assert_eq!(grid.matches(&packs, &prefs, ""), [2, 3, 1, 0]);
        assert_eq!(grid.matches(&packs, &prefs, " FABRIC  1.21 "), [1]);
        assert_eq!(grid.matches(&packs, &prefs, "vanilla creative"), [3]);
        grid.filter = Filter::Favorites;
        assert_eq!(grid.matches(&packs, &prefs, ""), [1]);
        assert!(grid.matches(&packs, &prefs, "winter").is_empty());
        grid.filter = Filter::Recent;
        assert_eq!(grid.matches(&packs, &prefs, ""), [1, 0]);
        assert!(serde_json::from_str::<store::Preferences>("{}")
            .unwrap()
            .favorites
            .is_empty());
        let stored = serde_json::to_string(&prefs).unwrap();
        assert_eq!(
            serde_json::from_str::<store::Preferences>(&stored)
                .unwrap()
                .favorites,
            prefs.favorites
        );
    }
}
