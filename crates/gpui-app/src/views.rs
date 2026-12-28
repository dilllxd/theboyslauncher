use super::*;

fn nav_icon(page: Page, color: u32) -> impl IntoElement {
    svg()
        .path(match page {
            Page::Home => "home",
            Page::Library => "library",
            Page::Discover => "discover",
            Page::Settings => "settings",
        })
        .text_color(rgb(color))
        .size(px(20.))
        .flex_shrink_0()
}

pub(super) fn play_mark() -> impl IntoElement {
    svg().path("play").text_color(rgb(BG)).size(px(14.))
}

// Keep the first frame legible and settle without a repeating animation.
pub(super) fn reveal(element: Div, key: SharedString, reduced: bool) -> AnyElement {
    if reduced {
        return element.into_any_element();
    }
    element
        .with_animation(
            key,
            Animation::new(std::time::Duration::from_millis(160)),
            |d, t| d.opacity(1. - 0.32 * (1. - t).powi(3)),
        )
        .into_any_element()
}

fn settings_cards_row() -> Div {
    let mut row = div().mt_8().flex().flex_wrap().gap_8();
    // Let the taller card size the row, including the dev-to-stable notice.
    row.style().align_items = Some(AlignItems::Stretch);
    row
}

fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .line_height(relative(1.6))
        .text_color(rgb(MUTED))
        .child(text.into())
}
fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(32.))
        .line_height(relative(1.15))
        .font_weight(FontWeight::BOLD)
        .child(text.into())
}
fn panel() -> Div {
    div()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(theme::DIVIDER))
        .rounded_xl()
        .flex_shrink_0()
        .overflow_hidden()
}
fn unclipped_panel() -> Div {
    let mut d = panel();
    d.style().overflow.x = Some(Overflow::Visible);
    d.style().overflow.y = Some(Overflow::Visible);
    d
}
pub(super) fn progress_bar(percent: u8, accent: u32) -> Div {
    let percent = percent.min(100);
    div()
        .w_full()
        .h(px(6.))
        .rounded_full()
        .bg(rgb(theme::DIVIDER))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(percent as f32 / 100.))
                .rounded_full()
                .bg(rgb(accent)),
        )
}

fn pill(text: impl Into<SharedString>) -> Div {
    div()
        .px_3()
        .py_1()
        .rounded_full()
        .bg(rgb(SELECT))
        .text_xs()
        .text_color(rgb(theme::ACCENT))
        .child(text.into())
}
fn field(label: &str, input: &Entity<TextInput>) -> Div {
    div()
        .w_full()
        .flex_shrink_0()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(muted(label.to_owned()))
        .child(input.clone())
}

impl Desktop {
    pub(super) fn pack_banner(
        &self,
        index: usize,
        id: &str,
        name: String,
        subtitle: String,
        height: f32,
        animated: bool,
    ) -> AnyElement {
        let hero = div()
            .relative()
            .w_full()
            .h(px(height))
            .flex_shrink_0()
            .overflow_hidden()
            .child(self.art(index, Some(id)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .w_full()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(0x00000000), 0.14),
                        linear_color_stop(rgba(0x080808ff), 1.),
                    ))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .p_5()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(if height >= 240. { 31. } else { 24. }))
                            .line_height(relative(1.2))
                            .font_weight(FontWeight::BOLD)
                            .w_full()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(name),
                    )
                    .child(
                        div()
                            .w_full()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_sm()
                            .text_color(rgb(theme::ACCENT))
                            .child(subtitle),
                    ),
            );
        if animated {
            reveal(
                hero,
                format!("pack-cover-{id}").into(),
                self.preferences.reduce_motion,
            )
        } else {
            hero.into_any_element()
        }
    }
    fn art(&self, _index: usize, id: Option<&str>) -> AnyElement {
        self.pack_image(id, false)
    }
    fn pack_image(&self, id: Option<&str>, small: bool) -> AnyElement {
        let image = if let Some(path) = id.and_then(|id| self.pack_details.get(id)?.artwork(small))
        {
            Some(img(path.clone()))
        } else {
            // Copy embedded JPEG data only when the corresponding pack is shown.
            static WINTER: std::sync::OnceLock<Arc<Image>> = std::sync::OnceLock::new();
            static DYLAN: std::sync::OnceLock<Arc<Image>> = std::sync::OnceLock::new();
            let builtin = match id {
                Some("winterpack") => {
                    Some((&WINTER, include_bytes!("../assets/winter.jpg").as_slice()))
                }
                Some("dylans-modpack") => {
                    Some((&DYLAN, include_bytes!("../assets/dylan.jpg").as_slice()))
                }
                _ => None,
            };
            builtin.map(|(cache, bytes)| {
                img(cache
                    .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes.to_vec())))
                    .clone())
            })
        };
        let container = div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .relative()
            .overflow_hidden();
        if let Some(image) = image {
            container
                .child(
                    image
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(rgba((self.pack_accent(id.unwrap_or("")) << 8) | 18)),
                )
                .into_any_element()
        } else {
            container
                .bg(rgb(match id {
                    Some(id) => theme::tile_bg(self.pack_accent(id)),
                    None => theme::RAISED,
                }))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(28.))
                        .line_height(px(32.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(id.map_or(0xe7e5e4, |id| self.pack_accent(id))))
                        .child(model::initial(
                            id.and_then(|id| self.pack_title(id)).as_deref(),
                        )),
                )
                .into_any_element()
        }
    }
    fn pack_title(&self, id: &str) -> Option<String> {
        let name = self
            .profiles
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.clone())
            .or_else(|| {
                self.packs.iter().find(|p| p.entry.id == id).map(|p| {
                    p.entry
                        .display_name
                        .clone()
                        .unwrap_or_else(|| p.entry.instance_name.clone())
                })
            })
            .or_else(|| {
                let Load::Ready(hits) = &self.hits else {
                    return None;
                };
                hits.iter()
                    .find(|h| h.slug == id || h.project_id == id)
                    .map(|h| h.title.clone())
            })?;
        Some(name)
    }
    fn page_heading(&self, heading: &str) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .mb_5()
            .flex()
            .flex_col()
            .gap_2()
            .child(title(heading.to_owned()))
    }
    pub(super) fn metric(&self, label: &str, value: impl Into<SharedString>) -> Div {
        div()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .text_xs()
                    .whitespace_nowrap()
                    .text_color(rgb(MUTED))
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .mt_1()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(value.into()),
            )
    }
    pub(crate) fn pack_accent(&self, id: &str) -> u32 {
        self.packs
            .iter()
            .find(|p| p.entry.id == id)
            .and_then(|p| p.accent.as_deref())
            .and_then(theme::parse_hex)
            .map(theme::accessible_accent)
            .or_else(|| self.pack_details.get(id).and_then(|d| d.accent))
            .unwrap_or_else(|| match id {
                "winterpack" => theme::accessible_accent(0xa6a6bb),
                "dylans-modpack" => theme::accessible_accent(0xa6a6b0),
                "" => LIME,
                _ => theme::fallback_accent(id),
            })
    }
    fn pack_effect(&self, id: &str) -> theme::Effect {
        self.packs
            .iter()
            .find(|p| p.entry.id == id)
            .and_then(|p| p.effect)
            .unwrap_or(if id == "winterpack" {
                theme::Effect::Snow
            } else {
                theme::Effect::None
            })
    }
    fn start_burst(&mut self, key: &str) {
        self.effect_nonce = self.effect_nonce.wrapping_add(1);
        self.burst_play = Some((key.into(), std::time::Instant::now(), self.effect_nonce));
    }
    fn play_button(
        &self,
        id: impl Into<SharedString>,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.into();
        let hover_id = id.to_string();
        let click_id = hover_id.clone();
        let keyboard_id = hover_id.clone();
        let pack_id = self
            .profiles
            .get(index)
            .map(|p| p.id.as_str())
            .unwrap_or("");
        let accent = self.pack_accent(pack_id);
        let effect = self.pack_effect(pack_id);
        let running = self.is_running(pack_id);
        let signed_in = self.account.is_some();
        let hover_accent = if running { 0xc96a6a } else { accent };
        let accent = if running { theme::PANEL } else { accent };
        let installation = self.preparations.get(pack_id);
        let installing = installation.is_some_and(|(_, _, active)| *active);
        let unfinished =
            installation.is_some_and(|(text, _, active)| *active || text != "Ready to play");
        let enabled = running || (!self.busy && !unfinished);
        let motion = !running && !self.preferences.reduce_motion && effect != theme::Effect::None;
        let burst = self
            .burst_play
            .as_ref()
            .filter(|(key, time, _)| key == &hover_id && time.elapsed().as_millis() < 650);
        let particles =
            motion && (self.hovered_play.as_ref() == Some(&hover_id) && enabled || burst.is_some());
        let mut button = div()
            .id(id)
            .relative()
            .tab_index(0)
            .tab_stop(enabled)
            .px_5()
            .min_w(px(96.))
            .h(px(44.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .bg(rgb(if enabled { accent } else { PANEL }))
            .text_color(rgb(if !enabled {
                MUTED
            } else if running {
                TEXT
            } else {
                BG
            }))
            .border_1()
            .border_color(rgb(if running || !enabled { EDGE } else { accent }))
            .font_weight(FontWeight::BOLD)
            .focus(|s| s.border_color(rgb(TEXT)))
            .when(enabled, |d| {
                d.cursor_pointer().hover(move |s| {
                    if running {
                        s.bg(rgb(hover_accent))
                            .text_color(rgb(BG))
                            .border_color(rgb(hover_accent))
                    } else {
                        s.bg(rgb(theme::mix(accent, TEXT, 0.2)))
                    }
                })
            })
            .on_hover(cx.listener(move |app, hovered, _, cx| {
                app.hovered_play = if *hovered {
                    Some(hover_id.clone())
                } else {
                    None
                };
                cx.notify();
            }))
            .on_click(cx.listener(move |app, _, window, cx| {
                if enabled {
                    app.selected = index;
                    if running {
                        app.act(Act::Stop, window, cx);
                    } else {
                        if signed_in {
                            app.start_burst(&click_id);
                            app.act(Act::Play, window, cx);
                        } else {
                            app.act(Act::Login, window, cx);
                        }
                    }
                }
            }))
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                if enabled && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    app.selected = index;
                    if running {
                        app.act(Act::Stop, window, cx);
                    } else {
                        if signed_in {
                            app.start_burst(&keyboard_id);
                            app.act(Act::Play, window, cx);
                        } else {
                            app.act(Act::Login, window, cx);
                        }
                    }
                    cx.stop_propagation();
                }
            }))
            .when(enabled && signed_in && !running, |d| {
                d.gap_2().child(play_mark())
            })
            .child(if running {
                "Stop".to_owned()
            } else if installing {
                model::install_label(installation.and_then(|(_, p, _)| *p))
            } else if unfinished {
                "Installation incomplete".into()
            } else if signed_in {
                "Play".into()
            } else {
                "Sign in to play".into()
            });
        if particles {
            let key = if let Some((_, _, nonce)) = burst {
                format!("burst-{nonce}")
            } else {
                format!("hover-{}", self.effect_nonce)
            };
            button = button.child(
                div()
                    .absolute()
                    .left(px(-24.))
                    .right(px(-24.))
                    .top(px(-22.))
                    .bottom(px(-22.))
                    .child(effects::layer(key, effect, accent, burst.is_some(), false)),
            );
        }
        let mut control = div().flex().flex_col().gap_2().child(button);
        if let Some((text, percent, active)) = self
            .preparations
            .get(pack_id)
            .filter(|(text, _, active)| *active || text != "Ready to play")
        {
            let label = match percent.filter(|_| *active) {
                Some(percent) => format!("{text} ({percent}%)"),
                None => text.clone(),
            };
            control = control.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .max_w(px(340.))
                    .child(label),
            );
            if let Some(percent) = percent.filter(|_| *active) {
                control = control.child(progress_bar(percent, accent).h(px(3.)));
            }
        }
        if unfinished && !installing {
            let retry_id = pack_id.to_owned();
            control = control.child(
                div()
                    .id(SharedString::from(format!("retry-{pack_id}")))
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .cursor_pointer()
                    .child("Retry installation")
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(p) = app.profiles.iter().find(|p| p.id == retry_id).cloned() {
                            app.begin_install(&p, cx);
                        }
                    })),
            );
        }
        control.into_any_element()
    }
    fn library_placeholder(&self, heading: &'static str, cx: &Context<Self>) -> Div {
        let card = panel().p_8().flex().items_center().gap_4();
        let card = if self.busy {
            card.child(muted("Loading your packs…"))
        } else {
            card.child(muted("Couldn’t load your packs."))
                .child(self.button(
                    "library-retry",
                    "Try again",
                    Act::RetryLibrary,
                    true,
                    true,
                    cx,
                ))
        };
        div().child(self.page_heading(heading)).child(card)
    }

    fn home_v2(&self, cx: &mut Context<Self>) -> Div {
        if !self.library_loaded {
            return self.library_placeholder("Home", cx);
        }

        let played = multiplayer::shortcuts(&self.profiles);
        let unplayed: Vec<_> = self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| p.last_played.is_none())
            .take(4)
            .collect();
        let mut page = div().flex_shrink_0().flex().flex_col().child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(self.page_heading("Home"))
                .child(self.button(
                    "quick-store",
                    "Browse the store",
                    Act::Page(Page::Discover),
                    false,
                    true,
                    cx,
                ))
                .child(self.button("home-new", "Create a pack", Act::New, false, !self.busy, cx)),
        );
        let mut recent = div().flex().gap_6();
        for (i, p) in &played {
            recent = recent.child(
                panel()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(self.pack_banner(
                        *i,
                        &p.id,
                        p.name.clone(),
                        format!(
                            "Minecraft {} · {}",
                            p.game_version,
                            model::loader(&p.loader)
                        ),
                        216.,
                        false,
                    ))
                    .child(
                        div().px_5().py_4().child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(96.))
                                        .text_sm()
                                        .text_color(rgb(MUTED))
                                        .child(model::last_played(p.last_played.as_deref())),
                                )
                                .child(self.button(
                                    SharedString::from(format!("home-open-{i}")),
                                    "Manage",
                                    Act::OpenProfile(*i),
                                    false,
                                    true,
                                    cx,
                                ))
                                .child(self.play_button(
                                    SharedString::from(format!("home-play-{i}")),
                                    *i,
                                    cx,
                                )),
                        ),
                    )
                    .when(p.default_server.is_some(), |d| {
                        d.child(self.server_controls(p, cx))
                    }),
            );
        }
        page = page.child(
            div()
                .mb_3()
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Recently played"),
        );
        if played.is_empty() {
            page = page.child(
                panel()
                    .p_8()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_lg().child("Your next adventure starts here."))
                    .child(muted(
                        "Play a pack from your library and it will appear here next time.",
                    ))
                    .child(self.button(
                        "first-library",
                        "Open library",
                        Act::Page(Page::Library),
                        true,
                        true,
                        cx,
                    )),
            );
        } else {
            page = page.child(recent);
        }
        if !unplayed.is_empty() {
            let mut list = div().flex().flex_col();
            for (i, p) in unplayed {
                list = list.child(
                    div()
                        .py_4()
                        .border_b_1()
                        .border_color(rgb(theme::DIVIDER))
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .size(px(48.))
                                .rounded_md()
                                .overflow_hidden()
                                .child(self.pack_image(Some(&p.id), true)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(p.name.clone()),
                                )
                                .child(muted(format!(
                                    "{} · Not played yet",
                                    model::loader(&p.loader)
                                ))),
                        )
                        .child(self.play_button(
                            SharedString::from(format!("home-unplayed-{i}")),
                            i,
                            cx,
                        )),
                );
            }
            page = page
                .child(
                    div()
                        .mt_7()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(17.))
                                .child("Other packs"),
                        )
                        .child(self.button(
                            "all-packs",
                            "View library",
                            Act::Page(Page::Library),
                            false,
                            true,
                            cx,
                        )),
                )
                .child(list);
        }
        page
    }

    fn recovery_page(&self, items: &[recovery::Entry], cx: &Context<Self>) -> Div {
        let header = div()
            .flex()
            .justify_between()
            .items_center()
            .child(self.page_heading("Recovery"))
            .child(self.button(
                "recovery-back",
                "Back to library",
                Act::Page(Page::Library),
                false,
                true,
                cx,
            ));
        let mut page = div().flex().flex_col().gap_4().child(header)
            .child(muted("Removed packs, mods and world backups are deleted after 30 days. Restoring worlds adds copies and keeps your current progress."));
        if items.is_empty() {
            return page.child(panel().p_5().child(muted(if self.busy {
                "Checking saved files…"
            } else if self.error {
                "Couldn’t read your saved files. Open Recovery again to retry."
            } else {
                "Nothing to restore yet."
            })));
        }
        for (i, item) in items.iter().enumerate() {
            let (name, detail, label) = match &item.kind {
                recovery::Kind::Pack => (
                    item.name.clone(),
                    format!("Removed pack · Minecraft {}", item.game_version),
                    "Restore",
                ),
                recovery::Kind::Mod(file) => (
                    file.clone(),
                    format!("Removed mod · {}", item.name),
                    "Restore",
                ),
                recovery::Kind::Worlds => (
                    item.name.clone(),
                    format!("World backup · Minecraft {}", item.game_version),
                    "Restore copies",
                ),
            };
            let detail = chrono::DateTime::from_timestamp(item.expires_at() as i64, 0)
                .map(|t| {
                    format!(
                        "{detail} · Deletes {}",
                        t.with_timezone(&chrono::Local).format("%b %-d, %Y · %H:%M")
                    )
                })
                .unwrap_or(detail);
            page = page.child(
                panel()
                    .p_4()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .child(muted(detail)),
                    )
                    .child(self.button(
                        SharedString::from(format!("restore-{i}")),
                        label,
                        Act::Restore(item.key),
                        false,
                        !self.busy,
                        cx,
                    )),
            );
        }
        page
    }

    fn library_v2(&self, viewport: Pixels, cx: &mut Context<Self>) -> Div {
        if self.editing.is_some() {
            return self.editor_v2(cx);
        }
        if !self.library_loaded {
            return self.library_placeholder("Library", cx);
        }
        if let Some(items) = &self.recovery {
            return self.recovery_page(items, cx);
        }
        let query = self.library_search.read(cx).content.to_lowercase();
        let mut list = div().flex().flex_col().gap(px(4.));
        // Retain the focusable row and the single page scrollbar. Skip expensive
        // image, text and progress elements well outside the visible area.
        let scroll = -f32::from(self.page_scroll.offset().y);
        let mut top = 0.0;
        let mut matched = 0;
        for (i, p) in self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| query.is_empty() || p.name.to_lowercase().contains(&query))
        {
            matched += 1;
            let progress = self
                .preparations
                .get(&p.id)
                .and_then(|s| model::install_line(s).map(|l| (l, s)));
            let height = if progress.is_some() { 88. } else { 68. };
            let visible =
                top + height >= scroll - 640. && top <= scroll + f32::from(viewport) + 320.;
            top += height + 4.;
            list = list.child(
                div()
                    .id(("library-row", i))
                    .tab_index(0)
                    .h(px(height))
                    .flex_shrink_0()
                    .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            app.act(Act::Select(i), w, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .focus(|d| d.border_color(rgb(LIME)))
                    .when(visible, |row| {
                        row.px_2()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .when(i == self.selected, |row| {
                                row.border_color(rgb(theme::DIVIDER)).bg(rgb(SELECT))
                            })
                            .hover(|d| d.bg(rgb(SELECT)))
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |app, _, w, cx| app.act(Act::Select(i), w, cx)),
                            )
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(48.))
                                    .flex_shrink_0()
                                    .rounded_md()
                                    .overflow_hidden()
                                    .child(self.pack_image(Some(&p.id), true)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_sm()
                                            .line_height(px(20.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(p.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .line_height(px(16.))
                                            .text_color(rgb(MUTED))
                                            .child(format!(
                                                "{} · {}",
                                                p.game_version,
                                                model::loader(&p.loader)
                                            )),
                                    )
                                    .when_some(progress, |d, (line, (_, percent, active))| {
                                        let d = d.child(
                                            div()
                                                .text_xs()
                                                .line_height(px(16.))
                                                .text_color(rgb(MUTED))
                                                .truncate()
                                                .child(line),
                                        );
                                        d.when_some(percent.filter(|_| *active), |row, value| {
                                            row.child(
                                                progress_bar(value, self.pack_accent(&p.id))
                                                    .mt_1()
                                                    .h(px(3.)),
                                            )
                                        })
                                    }),
                            )
                    }),
            );
        }
        if matched == 0 {
            list = list.child(div().p_4().child(muted("No matching packs.")));
        }
        let mut page = div().flex_shrink_0().flex().flex_col().child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .child(self.page_heading("Library"))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(self.button(
                            "recovery",
                            "Recovery",
                            Act::Recovery,
                            false,
                            !self.busy,
                            cx,
                        ))
                        .child(self.button(
                            "library-new",
                            "Create a pack",
                            Act::New,
                            true,
                            !self.busy,
                            cx,
                        )),
                ),
        );
        // A div border draws four masked copies of the whole list. A single
        // quad paints the fill and border together, including on long lists.
        let pack_list = div()
            .relative()
            .overflow_hidden()
            .w(px(280.))
            .flex_shrink_0()
            .p(px(17.))
            .child(
                canvas(
                    |_, _, _| {},
                    |bounds, _, window, _| {
                        window.paint_quad(quad(
                            bounds,
                            px(12.),
                            rgb(PANEL),
                            px(1.),
                            rgb(theme::DIVIDER),
                            Default::default(),
                        ));
                    },
                )
                .absolute()
                .inset_0(),
            )
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("All packs ({})", self.profiles.len())),
            )
            .child(self.library_search.clone())
            .child(
                // No inner scroller: the page is the only scroll surface here.
                div().id("library-list").child(list),
            );
        let Some(p) = self.profiles.get(self.selected) else {
            return page.child(
                panel()
                    .p_8()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(title("No packs installed"))
                    .child(muted(
                        "Install a pack from TheBoysStore, or create your own.",
                    ))
                    .child(self.button(
                        "library-empty-store",
                        "Browse the store",
                        Act::Page(Page::Discover),
                        true,
                        true,
                        cx,
                    )),
            );
        };
        let policy = if self.preview {
            ram::Policy {
                min_mb: Some(4096),
                recommended_mb: Some(6144),
                manual_mb: None,
            }
        } else {
            self.pack_details
                .get(&p.id)
                .map(|d| d.memory)
                .unwrap_or_default()
        };
        let choice = ram::pick(self.machine, policy);
        let mode = if policy.manual_mb.is_some() {
            "Manual"
        } else {
            "Auto"
        };
        let store_pack = self.packs.iter().any(|s| s.entry.id == p.id);
        let pending = self.pending_installs.contains_key(&p.id);
        let installation = self.preparations.get(&p.id);
        let installing = installation.is_some_and(|(_, _, active)| *active);
        let unfinished =
            installation.is_some_and(|(text, _, active)| *active || text != "Ready to play");
        let mut detail = unclipped_panel()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.pack_banner(
                self.selected,
                &p.id,
                p.name.clone(),
                model::last_played(p.last_played.as_deref()),
                240.,
                true,
            ))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .pb_4()
                            .border_b_1()
                            .border_color(rgb(theme::DIVIDER))
                            .flex()
                            .items_center()
                            .gap_5()
                            .when(unfinished, |d| {
                                d.child(
                                    pill(if installing {
                                        "Installing"
                                    } else {
                                        "Incomplete"
                                    })
                                    .flex_shrink_0(),
                                )
                            })
                            .child(self.metric("Minecraft", p.game_version.clone()).flex_1())
                            .child(self.metric("Mod loader", model::loader(&p.loader)).flex_1())
                            .child(
                                self.metric(
                                    "Memory",
                                    format!("{} GB · {mode}", ram::gb(choice.heap)),
                                )
                                .flex_1(),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .flex_wrap()
                            .gap_2()
                            .relative()
                            .child(self.play_button("library-play", self.selected, cx))
                            .child(self.button(
                                "library-edit",
                                "Edit pack",
                                Act::EditProfile,
                                false,
                                !self.busy && !unfinished,
                                cx,
                            ))
                            .child(self.button(
                                "library-folder",
                                "Open folder",
                                Act::OpenFolder,
                                false,
                                !self.busy && !pending,
                                cx,
                            ))
                            .child(self.library_more(pending, cx)),
                    ),
            );
        if (self.preview || cfg!(feature = "hub-staging")) && hub::matches_release(p) && !pending {
            detail = detail.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_5()
                    .py_3()
                    .child(div().flex_1().child("VoiceVanish · Hub test"))
                    .child(self.button(
                        "join-hub",
                        "Join Hub",
                        Act::Hub,
                        false,
                        self.hub_account().is_some(),
                        cx,
                    )),
            );
        }
        if p.default_server.is_some() && !pending {
            detail = detail.child(self.server_controls(p, cx));
        }
        if store_pack {
            detail = detail.child(
                div()
                    .px_5()
                    .py_4()
                    .border_t_1()
                    .border_color(rgb(theme::DIVIDER))
                    .flex()
                    .items_center()
                    .gap_5()
                    .child(
                        muted("TheBoysStore updates keep your worlds and settings.")
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(self.button(
                        "library-update",
                        "Check for updates",
                        Act::UpdatePack,
                        false,
                        !self.busy && !unfinished,
                        cx,
                    )),
            );
        }
        // Show the chosen pack next to the selection, without repositioning
        // the whole panel on every wheel event or extending the list.
        let anchor = self
            .library_detail_y
            .min((top - f32::from(viewport)).max(0.));
        page = page.child(
            div()
                .flex()
                .items_start()
                .gap_6()
                .child(pack_list)
                .child(detail.mt(px(anchor))),
        );
        page
    }
    fn library_more(&self, pending: bool, cx: &Context<Self>) -> Div {
        let trigger = self.button(
            "library-more",
            "More",
            Act::MoreActions,
            false,
            !self.busy && !pending,
            cx,
        );
        div()
            .relative()
            .child(trigger)
            .when(self.more_actions, |d| {
                let menu = panel()
                    .w(px(240.))
                    .p_2()
                    .shadow_lg()
                    .occlude()
                    .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                        app.more_actions = false;
                        cx.notify();
                    }))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        self.button(
                            "more-duplicate",
                            "Duplicate pack",
                            Act::Duplicate,
                            false,
                            !self.busy,
                            cx,
                        )
                        .justify_start(),
                    )
                    .child(
                        self.button(
                            "more-delete",
                            "Remove pack…",
                            Act::Delete,
                            false,
                            !self.busy,
                            cx,
                        )
                        .justify_start()
                        .text_color(rgb(RED)),
                    );
                d.child(
                    deferred(
                        anchored()
                            .anchor(Corner::TopLeft)
                            .offset(point(px(0.), px(52.)))
                            .snap_to_window_with_margin(px(12.))
                            .child(menu),
                    )
                    .with_priority(10),
                )
            })
    }

    fn slider(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.memory_choice().heap;
        let max = 16384u32
            .max(value)
            .max(self.memory_policy.recommended_mb.unwrap_or(0));
        let proportion = ((value.saturating_sub(512)) as f32 / (max - 512) as f32).clamp(0., 1.);
        let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let record = bounds.clone();
        let click = bounds.clone();
        let drag = bounds.clone();
        div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .on_children_prepainted(move |b, _, _| {
                        if let Some(b) = b.first() {
                            record.set(*b);
                        }
                    })
                    .id("memory-slider")
                    .track_focus(&self.memory_focus)
                    .tab_index(0)
                    .h(px(32.))
                    .min_h(px(32.))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, e: &MouseDownEvent, w, cx| {
                            w.focus(&app.memory_focus);
                            let b = click.get();
                            if b.size.width > px(0.) {
                                let f = ((e.position.x - b.origin.x) / b.size.width).clamp(0., 1.);
                                let mb = (512. + f * (max - 512) as f32) as u32 / 256 * 256;
                                app.memory_policy.manual_mb = Some(mb);
                                app.edit_fields[3].update(cx, |v, cx| {
                                    v.set(mb.to_string());
                                    cx.notify();
                                });
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |app, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(MouseButton::Left) {
                            let b = drag.get();
                            if b.size.width > px(0.) {
                                let f = ((e.position.x - b.origin.x) / b.size.width).clamp(0., 1.);
                                let mb = (512. + f * (max - 512) as f32) as u32 / 256 * 256;
                                app.memory_policy.manual_mb = Some(mb);
                                app.edit_fields[3].update(cx, |v, cx| {
                                    v.set(mb.to_string());
                                    cx.notify();
                                });
                                cx.notify();
                            }
                        }
                    }))
                    .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                        let current = app.memory_choice().heap;
                        match e.keystroke.key.as_str() {
                            "left" => {
                                app.act(Act::SetMemory(current.saturating_sub(256).max(512)), w, cx)
                            }
                            "right" => app.act(Act::SetMemory((current + 256).min(max)), w, cx),
                            _ => {}
                        }
                    }))
                    .child(
                        div()
                            .relative()
                            .h(px(6.))
                            .w_full()
                            .rounded_full()
                            .bg(rgb(EDGE))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(proportion))
                                    .rounded_full()
                                    .bg(rgb(LIME)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(relative(proportion))
                                    .top(px(-5.))
                                    .size(px(16.))
                                    .rounded_full()
                                    .bg(rgb(LIME)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(muted("0.5 GB"))
                    .child(muted(format!("{} GB", ram::gb(max)))),
            )
    }
    fn editor_v2(&self, cx: &mut Context<Self>) -> Div {
        let Some(p) = self.profiles.get(self.selected) else {
            return div().child("Choose a pack first");
        };
        let choice = self.memory_choice();
        let save_label = if self.editor_save_error.is_some() {
            "Changes need attention"
        } else if self.editor_dirty(cx) {
            "Saving changes…"
        } else if self.preview {
            "Preview · saved for this session"
        } else {
            "All changes saved"
        };
        let heading = div()
            .mb_5()
            .flex()
            .items_center()
            .gap_5()
            .child(
                div()
                    .flex_1()
                    .child(title("Pack settings"))
                    .child(muted(p.name.clone())),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(if self.editor_save_error.is_some() {
                        RED
                    } else {
                        MUTED
                    }))
                    .child(save_label),
            )
            .child(self.button("edit-done", "Done", Act::EditorDone, true, true, cx));
        let mut basics = panel()
            .p_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(field("Pack name", &self.edit_fields[0])),
                    )
                    .child(self.button(
                        "edit-art",
                        "Change art",
                        Act::PickIcon,
                        false,
                        !self.busy,
                        cx,
                    )),
            )
            .child(field("Quick Join server (optional)", &self.edit_fields[6]))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(pill(format!("Minecraft {}", p.game_version)))
                    .child(pill(model::loader(&p.loader)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Locked to this pack"),
                    ),
            )
            .child(
                div()
                    .pt_5()
                    .border_t_1()
                    .border_color(rgb(theme::DIVIDER))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Memory"),
                            )
                            .child(self.button(
                                "ram-auto",
                                if self.memory_policy.manual_mb.is_none() {
                                    "Auto · on"
                                } else {
                                    "Auto · off"
                                },
                                Act::ToggleAuto,
                                self.memory_policy.manual_mb.is_none(),
                                !self.busy,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{} GB", ram::gb(choice.heap))),
                    )
                    .child(muted(choice.explanation))
                    .child(self.slider(cx))
                    .child(muted("Move the slider to set memory manually.")),
            );
        if let Some(warning) = choice.warning {
            basics = basics.child(div().text_color(rgb(RED)).child(warning));
        }
        if let Some(error) = &self.editor_save_error {
            basics = basics.child(div().text_color(rgb(RED)).child(error.clone()));
        }
        let mut advanced = panel().p_5().flex().flex_col().gap_4().child(
            self.button(
                "edit-advanced",
                if self.advanced {
                    "Hide advanced options"
                } else {
                    "Advanced options"
                },
                Act::Advanced,
                false,
                true,
                cx,
            )
            .w_full()
            .justify_start(),
        );
        if self.advanced {
            advanced = advanced
                .child(field("Java location", &self.edit_fields[4]))
                .child(field("Extra Java options", &self.edit_fields[5]))
                .child(muted(
                    "Leave these blank unless a trusted guide says otherwise.",
                ));
        }
        let mut danger = panel().p_5().flex().flex_col().gap_4().child(
            self.button(
                "edit-danger",
                if self.danger {
                    "Hide repair and removal"
                } else {
                    "Repair or remove pack"
                },
                Act::Danger,
                false,
                true,
                cx,
            )
            .justify_start(),
        );
        if self.danger {
            let blocked = if self.is_running(&p.id) {
                Some("Close Minecraft before changing this pack.")
            } else if self
                .preparations
                .get(&p.id)
                .is_some_and(|(_, _, active)| *active)
            {
                Some("Wait for installation to finish.")
            } else if self.editor_dirty(cx) {
                Some("Finish saving your changes first.")
            } else {
                None
            };
            let enabled = !self.busy && blocked.is_none();
            if let Some(reason) = blocked {
                danger = danger.child(muted(reason));
            }
            danger = danger
                .child(muted(
                    "Repair checks Java, Minecraft and the mod loader and downloads missing files.",
                ))
                .child(self.button(
                    "danger-repair",
                    "Repair game files",
                    Act::Prepare,
                    false,
                    enabled,
                    cx,
                ))
                .child(
                    div()
                        .border_t_1()
                        .border_color(rgb(EDGE))
                        .pt_4()
                        .child(muted(
                            "Removed packs and their worlds stay in Recovery for 30 days.",
                        )),
                )
                .child(
                    self.button(
                        "danger-delete",
                        "Remove pack…",
                        Act::Delete,
                        false,
                        enabled,
                        cx,
                    )
                    .text_color(rgb(RED)),
                );
        }
        let files = match &self.mods {
            Load::Ready(files) => files.as_slice(),
            _ => &[],
        };
        let mut mods = div().flex().flex_col();
        for (i, m) in files
            .iter()
            .enumerate()
            .filter(|(_, m)| m.optional || m.issue.is_some() || self.show_required)
        {
            let icon = if let Some(path) = &m.icon {
                div()
                    .size(px(36.))
                    .flex_shrink_0()
                    .rounded_md()
                    .overflow_hidden()
                    .child(img(path.clone()).size_full().object_fit(ObjectFit::Contain))
                    .into_any_element()
            } else {
                div()
                    .size(px(36.))
                    .flex_shrink_0()
                    .rounded_md()
                    .bg(rgb(SELECT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(MUTED))
                    .text_sm()
                    .child(
                        m.title
                            .chars()
                            .next()
                            .unwrap_or('M')
                            .to_uppercase()
                            .to_string(),
                    )
                    .into_any_element()
            };
            mods = mods.child(
                div()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(theme::DIVIDER))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(m.title.clone()),
                            )
                            .when_some(m.issue.as_ref(), |d, issue| {
                                d.child(div().text_sm().text_color(rgb(RED)).child(issue.clone()))
                            })
                            .when(!m.optional, |row| {
                                row.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child("Required by this pack"),
                                )
                            }),
                    )
                    .child(if m.optional {
                        self.button(
                            SharedString::from(format!("mod-toggle-{i}")),
                            if m.enabled { "On" } else { "Off" },
                            Act::ToggleMod(m.name.clone()),
                            m.enabled,
                            !self.busy,
                            cx,
                        )
                        .w(px(56.))
                        .px_2()
                        .h(px(34.))
                        .into_any_element()
                    } else {
                        div().w(px(56.)).into_any_element()
                    })
                    .when(self.advanced && m.optional, |d| {
                        d.child(
                            self.button(
                                SharedString::from(format!("remove-mod-{i}")),
                                "Remove",
                                Act::RemoveMod(m.name.clone()),
                                false,
                                !self.busy,
                                cx,
                            )
                            .h(px(34.))
                            .px_2(),
                        )
                    }),
            );
        }
        let optional_count = files.iter().filter(|m| m.optional).count();
        let issues = files.iter().filter(|m| m.issue.is_some()).count();
        let hidden = files.iter().any(|m| !m.optional && m.issue.is_none());
        let (heading_text, count) = if issues > 0 {
            ("Check your mods", issues)
        } else {
            ("Optional mods", optional_count)
        };
        let mut mod_panel = panel()
            .w(px(360.))
            .flex_shrink_0()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(heading_text),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(count.to_string()),
                    ),
            )
            .child(muted("Changes apply when the game is closed."))
            .child(div().id("optional-mod-list").child(mods));
        mod_panel = match &self.mods {
            Load::Loading => mod_panel.child(muted("Reading mods…")),
            Load::Failed(error) => mod_panel.child(muted(error.clone())).child(self.button(
                "retry-mods",
                "Try again",
                Act::RetryMods,
                false,
                !self.busy,
                cx,
            )),
            Load::Ready(_) => mod_panel
                .when(
                    optional_count == 0 && issues == 0 && !self.show_required,
                    |panel| panel.child(muted("This pack has no optional mods yet.")),
                )
                .when(hidden, |panel| {
                    panel.child(
                        self.button(
                            "mods-required",
                            if self.show_required {
                                "Hide required mods".into()
                            } else {
                                format!("View all {} mods", files.len())
                            },
                            Act::ShowRequired,
                            false,
                            true,
                            cx,
                        )
                        .w_full()
                        .h(px(36.)),
                    )
                }),
        };
        mod_panel = mod_panel
            .child(
                self.button(
                    "mods-add",
                    "Add your own mod",
                    Act::PickMod,
                    false,
                    !self.busy && matches!(self.mods, Load::Ready(_)),
                    cx,
                )
                .w_full(),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Find removed mods in Library → Recovery for 30 days."),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Only add mods you trust. Pack updates keep your choices."),
            );
        div().flex().flex_col().child(heading).child(
            div()
                .flex()
                .items_start()
                .gap_6()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_5()
                        .child(basics)
                        .child(advanced)
                        .child(danger),
                )
                .child(mod_panel),
        )
    }
    fn discover_v2(&self, cx: &mut Context<Self>) -> Div {
        if let Some(i) = self.detail {
            if let Some(p) = self.packs.get(i) {
                return self.pack_v2(p, cx);
            }
        }
        let available = store::providers(&self.preferences);
        let mut page = div().flex_shrink_0().flex().flex_col().child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap_6()
                .child(self.page_heading("TheBoysStore"))
                .child(div().w(px(300.)).flex_shrink_0().child(self.search.clone())),
        );
        if available.len() > 1 {
            page = page.child(div().mb_6().flex().gap_2().children(
                available.iter().enumerate().map(|(i, p)| {
                    self.button(
                        SharedString::from(format!("source-{i}")),
                        p.label(),
                        Act::Provider(i),
                        i == self.provider,
                        !self.busy,
                        cx,
                    )
                }),
            ));
        }
        if self.provider > 0 {
            return page
                .child(div().mb_4().child(self.button(
                    "external-search",
                    if matches!(self.hits, Load::Failed(_)) {
                        "Try again"
                    } else {
                        "Search this store"
                    },
                    Act::Search,
                    true,
                    !self.busy,
                    cx,
                )))
                .child(self.external_store_v2(cx));
        }
        let query = self.search.read(cx).content.to_string();
        let filtered = store::filter(&self.packs, &query, &self.category);
        let mut categories = vec!["All packs".to_owned()];
        for p in &self.packs {
            if let Some(c) = &p.entry.category {
                if !categories.contains(c) {
                    categories.push(c.clone());
                }
            }
        }
        page = page.child(
            div()
                .mb_6()
                .flex()
                .items_center()
                .gap_2()
                .children(categories.iter().enumerate().map(|(i, c)| {
                    self.button(
                        SharedString::from(format!("category-{i}")),
                        c.clone(),
                        Act::Category(c.clone()),
                        *c == self.category,
                        true,
                        cx,
                    )
                }))
                .child(div().flex_1())
                .child(muted(format!(
                    "{} pack{}",
                    filtered.len(),
                    if filtered.len() == 1 { "" } else { "s" }
                ))),
        );
        if filtered.is_empty() {
            let message = if self.packs.is_empty() && self.catalog_loading {
                "Checking the store for packs…"
            } else if self.packs.is_empty() {
                "No packs are available right now."
            } else {
                "No packs match. Try a different name or category."
            };
            page = page.child(panel().p_8().child(muted(message)));
        } else if self.packs.len() == 1 {
            let (i, p) = filtered[0];
            page = page.child(
                panel()
                    .id("store-featured")
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, w, cx| app.act(Act::StoreDetail(i), w, cx)))
                    .flex()
                    .min_h(px(366.))
                    .child(
                        div()
                            .w(relative(0.52))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .relative()
                            .child(self.art(i, Some(&p.entry.id)))
                            .child(div().absolute().left_5().top_5().child(pill(
                                if p.featured() {
                                    "Featured"
                                } else {
                                    "TheBoysStore"
                                },
                            ))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .p_8()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap_5()
                            .child(
                                div()
                                    .text_size(px(32.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(p.name()),
                            )
                            .child(
                                div()
                                    .line_height(relative(1.7))
                                    .text_color(rgb(MUTED))
                                    .child(p.entry.description.clone().unwrap_or_default()),
                            )
                            .child(div().text_sm().text_color(rgb(MUTED)).child(format!(
                                "By {} · {} GB recommended",
                                p.entry.author.as_deref().unwrap_or("TheBoys"),
                                ram::gb(p.entry.recommended_ram.unwrap_or(4096))
                            )))
                            .child(
                                div().flex().gap_2().flex_wrap().children(
                                    p.entry
                                        .tags
                                        .iter()
                                        .filter(|t| t.as_str() != "featured")
                                        .map(|t| pill(t.clone())),
                                ),
                            )
                            .child(div().mt_2().w(px(200.)).child(self.store_cta(
                                i,
                                "featured-install",
                                cx,
                            ))),
                    ),
            );
        } else {
            let mut grid = div().flex().flex_wrap().gap_6();
            for (i, p) in filtered {
                grid = grid.child(
                    panel()
                        .id(SharedString::from(format!("store-card-{i}")))
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |app, _, w, cx| app.act(Act::StoreDetail(i), w, cx)),
                        )
                        .w(relative(0.48))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(200.))
                                .overflow_hidden()
                                .child(self.art(i, Some(&p.entry.id))),
                        )
                        .child(
                            div()
                                .p_6()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(p.name()),
                                )
                                .child(muted(p.entry.description.clone().unwrap_or_default()))
                                .child(self.store_cta(
                                    i,
                                    SharedString::from(format!("store-pack-{i}")),
                                    cx,
                                )),
                        ),
                );
            }
            page = page.child(grid);
        }
        page.child(
            div()
                .mt_6()
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "{} · More stores are optional in Settings.",
                            self.catalog_status
                        )),
                )
                .child(
                    self.button(
                        "catalog-reload",
                        "Refresh store",
                        Act::Refresh,
                        false,
                        !self.catalog_loading && !self.preview,
                        cx,
                    )
                    .h(px(34.))
                    .text_xs(),
                ),
        )
    }
    fn pack_v2(&self, p: &store::Pack, cx: &mut Context<Self>) -> Div {
        let i = self.detail.unwrap_or(0);
        let memory = ram::pick(
            self.machine,
            ram::Policy {
                min_mb: p.entry.min_ram,
                recommended_mb: p.entry.recommended_ram,
                manual_mb: None,
            },
        );
        static SNAPSHOT: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("../assets/winter-details.json")).unwrap_or_default()
        });
        let snapshot = &*SNAPSHOT;
        let known =
            self.version == 0 && snapshot["source"].as_str() == Some(p.entry.pack_url.as_str());
        let mut overview = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_5()
            .child(div().rounded_xl().overflow_hidden().child(self.pack_banner(
                i,
                &p.entry.id,
                p.name(),
                format!(
                    "By {} · TheBoysStore",
                    p.entry.author.as_deref().unwrap_or("TheBoys")
                ),
                288.,
                true,
            )))
            .when_some(
                p.entry
                    .description
                    .as_ref()
                    .filter(|text| !text.trim().is_empty()),
                |d, text| {
                    d.child(
                        div()
                            .line_height(relative(1.6))
                            .text_color(rgb(MUTED))
                            .child(text.clone()),
                    )
                },
            );
        if let Some(changelog) = p
            .entry
            .changelog
            .as_ref()
            .filter(|text| !text.trim().is_empty())
        {
            overview = overview.child(
                div()
                    .pt_5()
                    .border_t_1()
                    .border_color(rgb(theme::DIVIDER))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Earlier release notes"),
                    )
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .line_height(relative(1.7))
                            .child(changelog.clone()),
                    ),
            );
        }
        if known {
            let mods = snapshot["mods"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let names = mods
                .iter()
                .filter_map(|m| m.as_str())
                .take(18)
                .map(|name| name.replace('-', " "))
                .collect::<Vec<_>>()
                .join(", ");
            if !names.is_empty() {
                overview = overview.child(
                    div()
                        .pt_5()
                        .border_t_1()
                        .border_color(rgb(theme::DIVIDER))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Mod preview · {} mods", mods.len())),
                        )
                        .child(muted(names)),
                );
            }
        }
        let tags = p
            .entry
            .tags
            .iter()
            .filter(|t| t.as_str() != "featured")
            .take(3)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ");
        let requirements = [
            p.entry
                .min_ram
                .map(|mb| format!("{} GB minimum", ram::gb(mb))),
            p.entry
                .recommended_ram
                .map(|mb| format!("{} GB recommended", ram::gb(mb))),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let mut aside = panel()
            .w(px(292.))
            .flex_shrink_0()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Pack details"),
            )
            .when(!tags.is_empty(), |d| d.child(muted(tags)));
        if known {
            aside = aside
                .child(self.metric(
                    "Preview version",
                    snapshot["version"].as_str().unwrap_or("Unknown").to_owned(),
                ))
                .child(
                    self.metric(
                        "Minecraft",
                        snapshot["minecraft"]
                            .as_str()
                            .unwrap_or("Automatic")
                            .to_owned(),
                    ),
                )
                .child(
                    self.metric(
                        "Mod loader",
                        snapshot["loader"]
                            .as_str()
                            .unwrap_or("Automatic")
                            .to_owned(),
                    ),
                )
                .child(muted(
                    "Preview from Dec 6, 2026. Files may change before installation.",
                ));
        }
        aside = aside
            .child(div().h(px(1.)).bg(rgb(theme::DIVIDER)))
            .child(self.metric(
                "Automatic memory",
                format!("{} GB on this PC", ram::gb(memory.heap)),
            ))
            .when(!requirements.is_empty(), |d| d.child(muted(requirements)))
            .children(
                memory
                    .warning
                    .map(|w| div().text_sm().text_color(rgb(RED)).child(w)),
            );
        if !p.versions.is_empty() {
            aside = aside.child(self.button(
                "version-current",
                "Current release",
                Act::Version(0),
                self.version == 0,
                true,
                cx,
            ));
            for (n, v) in p.versions.iter().enumerate() {
                aside = aside.child(self.button(
                    SharedString::from(format!("version-{n}")),
                    v.id.clone(),
                    Act::Version(n + 1),
                    self.version == n + 1,
                    true,
                    cx,
                ));
            }
        }
        div()
            .flex()
            .items_start()
            .gap_6()
            .child(overview)
            .child(aside)
    }
    fn click_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        primary: bool,
        enabled: bool,
        cx: &Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let mut b = self.button(id, label, Act::Close, primary, false, cx);
        b = b.when(enabled, |d| {
            d.text_color(rgb(if primary { BG } else { TEXT }))
                .bg(rgb(if primary { LIME } else { PANEL }))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(if primary { 0xf5f5f4 } else { SELECT })))
        });
        b.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |app, _, w, cx| {
                if enabled {
                    on_click(app, w, cx);
                }
            }))
    }
    fn store_cta(
        &self,
        index: usize,
        id: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.into();
        let Some(p) = self.packs.get(index) else {
            return div().into_any_element();
        };
        if let Some(profile) = self.profiles.iter().position(|q| q.id == p.entry.id) {
            return div()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(self.play_button(id, profile, cx))
                .into_any_element();
        }
        let accent = self.pack_accent(&p.entry.id);
        let pack = p.clone();
        self.click_button(id, "Install", true, !self.busy, cx, move |app, w, cx| {
            if app.modal.is_none() {
                app.store_pending = Some((pack.clone(), false));
                app.modal = Some(Modal::Store);
                w.focus(&app.root_focus);
                cx.notify();
            }
        })
        .bg(rgb(accent))
        .border_color(rgb(accent))
        .into_any_element()
    }
    fn pack_header(&self, p: &store::Pack, gutter: f32, cx: &mut Context<Self>) -> Div {
        let installed = self.profiles.iter().position(|q| q.id == p.entry.id);
        let accent = self.pack_accent(&p.entry.id);
        let mut header = div()
            .flex_shrink_0()
            .px(px(gutter))
            .py_3()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(theme::DIVIDER))
            .flex()
            .items_center()
            .gap_3()
            .child(self.button("pack-back", "Back to Discover", Act::Back, false, true, cx))
            .child(div().flex_1());
        if let Some(index) = installed {
            header = header
                .child(self.button(
                    "store-installed",
                    "Open in library",
                    Act::OpenProfile(index),
                    false,
                    !self.busy,
                    cx,
                ))
                .child(self.play_button("store-cta-top", index, cx));
        } else {
            // StoreInstall honors the version selected on this page. The quick
            // install action on a Discover card always uses the latest release.
            header = header.child(
                self.button(
                    "store-install",
                    "Install pack",
                    Act::StoreInstall,
                    true,
                    !self.busy,
                    cx,
                )
                .when(!self.busy, |d| d.bg(rgb(accent)).border_color(rgb(accent))),
            );
        }
        header
    }
    fn external_store_v2(&self, cx: &mut Context<Self>) -> Div {
        let mut page = div().flex_shrink_0().flex().flex_col().gap_4();
        let hits = match &self.hits {
            Load::Loading => return page.child(muted("Searching this store…")),
            Load::Failed(error) => return page.child(panel().p_6().child(muted(error.clone()))),
            Load::Ready(hits) if hits.is_empty() => {
                return page.child(muted(
                    "No packs found. Try a different name or clear the search.",
                ));
            }
            Load::Ready(hits) => hits,
        };
        for (i, h) in hits.iter().enumerate() {
            page = page.child(
                panel()
                    .p_6()
                    .flex()
                    .items_center()
                    .gap_8()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(model::clean(&h.title)),
                            )
                            .child(muted(model::clean(&h.description)))
                            .child(muted(model::downloads(h.downloads))),
                    )
                    .child(
                        if let Some(profile) = external_installed_index(
                            self.profiles.iter().map(|q| q.id.as_str()),
                            &self.discovery_origins,
                            &h.provider,
                            &h.project_id,
                        ) {
                            div()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(self.play_button(
                                    SharedString::from(format!("external-play-{i}")),
                                    profile,
                                    cx,
                                ))
                                .into_any_element()
                        } else {
                            let hit = h.clone();
                            self.click_button(
                                SharedString::from(format!("external-install-{i}")),
                                "Install",
                                true,
                                !self.busy && h.install_available,
                                cx,
                                move |app, w, cx| {
                                    if app.modal.is_none() {
                                        app.install_pending = Some(hit.clone());
                                        app.modal = Some(Modal::Install);
                                        w.focus(&app.root_focus);
                                        cx.notify();
                                    }
                                },
                            )
                            .into_any_element()
                        },
                    ),
            );
        }
        page
    }
    fn import_settings(&self, cx: &Context<Self>) -> Div {
        let mut card = panel().mt_6().p_6().flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .child("Copy packs from another launcher or file"),
                )
                .child(self.button(
                    "settings-import",
                    "Import packs",
                    Act::OpenImport,
                    false,
                    !self.busy,
                    cx,
                )),
        );
        if let Some((summary, review)) = self.import_batch.summary(&self.preparations) {
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .pt_3()
                .child(div().flex_1().child(summary));
            if let Some(id) = review {
                row = row.child(self.button(
                    "review-import",
                    "Review",
                    Act::ReviewImport(id),
                    true,
                    !self.busy,
                    cx,
                ));
            }
            card = card.child(row.child(self.button(
                "dismiss-imports",
                "Dismiss",
                Act::DismissImports,
                false,
                true,
                cx,
            )));
        }
        let history = self.profiles.iter().filter_map(|p| {
            let time = import_batch::playtime(self.pack_details.get(&p.id)?.imported_seconds)?;
            Some((&p.name, time))
        });
        if history.clone().next().is_some() {
            card = card.child(div().pt_3().child(self.button(
                "import-history",
                if self.show_playtime {
                    "Hide previous playtime"
                } else {
                    "Show previous playtime"
                },
                Act::ToggleHistory,
                false,
                true,
                cx,
            )));
            if self.show_playtime {
                for (name, time) in history {
                    card = card.child(
                        div()
                            .flex()
                            .gap_3()
                            .pt_2()
                            .child(div().flex_1().truncate().child(name.clone()))
                            .child(muted(time)),
                    );
                }
            }
        }
        card
    }

    fn settings_v2(&self, cx: &mut Context<Self>) -> Div {
        let seasonal =
            self.preferences.season == theme::Season::Auto && !self.preferences.reduce_motion;
        let data = if self.preview {
            "~/.local/share/theboyslauncher".into()
        } else {
            launcher_core::prepare_launcher_directories()
                .map(|d| d.data_dir)
                .unwrap_or_else(|_| "Unavailable".into())
        };
        div().flex().flex_col()
            .child(self.page_heading("Settings"))
            .child(self.import_settings(cx))
            .child(div().mt_3().child(self.button(
                "replay-welcome", "Show welcome screen again", Act::ReplayWelcome,
                false, self.library_loaded && !self.active(), cx,
            )))
            .child(panel().mt_6().p_6().flex().flex_col().gap_4()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Appearance and motion"))
                .child(div().flex().items_center().gap_6()
                    .child(div().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child("Reduce motion")).child(muted("Turns off particles and seasonal backgrounds.")))
                    .child(self.button("motion-toggle",if self.preferences.reduce_motion{"On"}else{"Off"},Act::ToggleMotion,self.preferences.reduce_motion,true,cx).w(px(110.))))
                .child(div().pt_4().border_t_1().border_color(rgb(theme::DIVIDER)).flex().items_center().gap_6()
                    .child(div().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child("Seasonal background")).when(self.preferences.reduce_motion, |d| d.child(muted("Off while Reduce motion is on."))))
                    .child(self.button("season-toggle",if seasonal{"On"}else{"Off"},Act::ToggleSeason,seasonal,!self.preferences.reduce_motion,cx).w(px(110.))))
                )
            .child(settings_cards_row()
                .child(panel().flex_1().min_w(px(SETTINGS_CARD_MIN)).p_7().flex().flex_col().gap_6()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Game"))
                    .child(muted("Use Edit pack to change memory or Java."))
                    .child(div().pt_3().border_t_1().border_color(rgb(theme::DIVIDER)).flex().flex_col().gap_2()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Game files"))
                        .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(data))
                        .child(self.button("settings-data","Open folder",Act::OpenData,false,true,cx))))
                .child(panel().flex_1().min_w(px(SETTINGS_CARD_MIN)).p_7().flex().flex_col().gap_6()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Stores"))
                    .child(muted("TheBoysStore always appears first in Discover."))
                    .child(div().flex().items_center().justify_between().child(div().child("Modrinth")).child(self.button("toggle-modrinth",if self.preferences.modrinth{"On"}else{"Off"},Act::ToggleSource(true),self.preferences.modrinth,!self.busy,cx)))
                    .child(div().flex().items_center().justify_between().child(div().child("CurseForge")).child(self.button("toggle-cf",if self.preferences.curseforge{"On"}else{"Off"},Act::ToggleSource(false),self.preferences.curseforge,!self.busy,cx)))
                    .child(div().pt_3().border_t_1().border_color(rgb(theme::DIVIDER)).flex().flex_col().gap_2()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Launcher updates"))

                        .child(div().text_xs().text_color(rgb(MUTED)).child(
                            if self.updater.is_none() && !self.preview {
                                format!("Version {}", self.update_state.version)
                            } else {
                                format!("Version {} · {}", self.update_state.version, if self.update_state.channel == launcher_update::Channel::Dev { "Early updates" } else { "Stable" })
                            }
                        ))
                        .child(muted(self.update_state.text.clone()))
                        .when(self.update_state.can_retry && !self.confirm_stable, |d| {
                            d.child(self.button("retry-update", "Check again", Act::RetryUpdateCheck, false, true, cx))
                        })
                        .when_some(self.update_state.download_percent, |d, pct| d.child(
                            div().flex().flex_col().gap_2()
                                .child(div().flex().justify_between().text_xs().child(div().child("Downloading update")).child(div().text_color(rgb(MUTED)).child(format!("{}%", pct.min(100)))))
                                .child(progress_bar(pct, LIME))))
                        .when(self.updater.is_some() || self.preview, |d| {
                            let label = if self.update_state.channel == launcher_update::Channel::Dev {
                                "Get early updates (dev) · On"
                            } else {
                                "Get early updates (dev) · Off"
                            };
                            d.child(self.button("update-channel", label, Act::UpdateChannel, false, !self.update_state.working && !self.confirm_stable, cx))
                                .child(muted("Updates download in the background and install next time you open the launcher."))
                        })
                        .when(self.confirm_stable, |d| d.child(
                            div().p_4().bg(rgb(SELECT)).border_1().border_color(rgb(theme::DIVIDER)).rounded_lg().flex().flex_col().gap_3()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child("Switch to stable?"))
                                .child(muted("This can install an older version of the launcher."))
                                .child(div().flex().gap_3()
                                    .child(self.button("cancel-stable", "Keep dev", Act::CancelStable, false, true, cx))
                                    .child(self.button("confirm-stable", "Switch to stable", Act::ConfirmStable, true, !self.update_state.working, cx)))
                        ))
                        .child(self.button("settings-uninstall", "Uninstall launcher…", Act::Uninstall, false, !self.active() && !self.update_state.working, cx))
                        .when(self.update_state.ready,|d|d.child(self.button("settings-update","Restart to update",Act::RestartUpdate,true,!self.active(),cx))))))
    }
    fn move_page_scroll(&self, y: Pixels, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let max = f32::from(self.page_scroll.max_offset().height);
        if max <= 0. {
            return;
        }
        let height = f32::from(bounds.size.height);
        let thumb = (height * height / (height + max)).max(36.);
        let fraction = ((f32::from(y - bounds.origin.y) - thumb / 2.) / (height - thumb).max(1.))
            .clamp(0., 1.);
        self.page_scroll
            .set_offset(point(px(0.), px(-fraction * max)));
        cx.notify();
    }
    pub(super) fn render_shell(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.first_frame_queued {
            self.first_frame_queued = true;
            let report = self.startup_report;
            self.startup_report = report && !self.preview && self.page == Page::Library;
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = weak.update(cx, |app, _| {
                    if !app.preview {
                        launcher_update::mark_healthy();
                    }
                    if report {
                        eprintln!("FIRST_FRAME_MS={}", app.started.elapsed().as_millis());
                    }
                    if !app.preview {
                        app.refresh_catalog(true);
                    }
                });
            });
        }
        // Wait until a real snapshot has rendered and foreground actions are enabled.
        if self.startup_report
            && self.library_loaded
            && !self.busy
            && self.page == Page::Library
            && self.editing.is_none()
            && self.import.is_none()
            && self.modal.is_none()
        {
            self.startup_report = false;
            let started = self.started;
            let count = self.profiles.len();
            window.on_next_frame(move |_, _| {
                eprintln!(
                    "LIBRARY_READY_MS={} PROFILES={count}",
                    started.elapsed().as_millis()
                );
            });
        }
        let layout = PageLayout::for_width(f32::from(window.viewport_size().width));
        let importing = self.page == Page::Settings && self.import.is_some();
        let content = match self.page {
            Page::Home => self.home_v2(cx),
            Page::Library => self.library_v2(window.viewport_size().height, cx),
            Page::Discover => self.discover_v2(cx),
            Page::Settings if importing => self.import_v2(cx),
            Page::Settings => self.settings_v2(cx),
        };
        let mut nav = div().flex().flex_col().gap_2();
        for (i, p) in Page::ALL.iter().enumerate() {
            nav = nav.child(
                self.button(
                    SharedString::from(format!("nav-{i}")),
                    "",
                    Act::Page(*p),
                    false,
                    true,
                    cx,
                )
                .w_full()
                .justify_start()
                .h(px(44.))
                .px_3()
                .rounded_lg()
                .when(self.page != *p, |d| {
                    d.bg(transparent_black()).border_color(transparent_black())
                })
                .when(self.page == *p, |d| d.bg(rgb(SELECT)))
                .focus(|s| s.border_color(rgb(LIME)))
                .text_color(rgb(if self.page == *p { TEXT } else { MUTED }))
                .child(nav_icon(*p, if self.page == *p { TEXT } else { MUTED }))
                .child(div().ml_3().child(p.label()))
                .child(div().flex_1())
                .when(*p == Page::Library, |d| {
                    d.child(div().text_xs().child(self.profiles.len().to_string()))
                }),
            );
        }
        let sidebar = div()
            .w(px(SIDEBAR_WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(PANEL))
            .pr(px(1.))
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .absolute()
                    .right_0()
                    .w(px(1.))
                    .h_full()
                    .bg(rgb(theme::DIVIDER)),
            )
            .child(div().px_3().pt_4().child(nav))
            .child(div().flex_1())
            .when_some(
                self.update_state
                    .download_percent
                    .filter(|_| !self.update_state.ready),
                |d, pct| {
                    d.child(
                        div()
                            .px_3()
                            .mt_4()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(div().child("Downloading update"))
                                    .child(div().child(format!("{}%", pct.min(100)))),
                            )
                            .child(progress_bar(pct, LIME)),
                    )
                },
            )
            .when(self.update_state.ready, |d| {
                d.child(
                    div().px_3().mt_4().child(
                        self.button(
                            "update-pill",
                            "Restart to update",
                            Act::RestartUpdate,
                            false,
                            !self.active(),
                            cx,
                        )
                        .text_xs()
                        .w_full(),
                    ),
                )
            })
            .child(div().mt_4().child(self.account_footer(cx)));
        let status = if self.preview {
            "Design preview · Sample library. Nothing will be installed.".to_owned()
        } else {
            self.status.clone()
        };
        let console = self.console_view(window, cx);
        let running = !self.running_ids.is_empty();
        let log_label = if self.console.open {
            "Hide log"
        } else if running {
            "Game running. View log"
        } else if self.console.crash_hint.is_some() {
            "Game crashed. View help"
        } else if !self.console.lines.is_empty() {
            "View last log"
        } else {
            ""
        };
        let workspace = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .relative()
            .when(
                theme::seasonal_snow(
                    self.preferences.season,
                    chrono::Datelike::month(&chrono::Local::now()),
                    self.preferences.reduce_motion,
                ) && window.is_window_active(),
                |d| {
                    d.child(effects::layer(
                        "december-snow",
                        theme::Effect::Snow,
                        TEXT,
                        false,
                        true,
                    ))
                },
            )
            .children(
                (self.page == Page::Discover)
                    .then(|| self.detail.and_then(|i| self.packs.get(i)))
                    .flatten()
                    .map(|p| self.pack_header(p, layout.gutter, cx)),
            )
            .child(
                div()
                    .id("page-scroll")
                    .track_scroll(&self.page_scroll)
                    .flex_1()
                    .min_h_0()
                    .when(!importing, |d| d.overflow_y_scroll())
                    .px(px(layout.gutter))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .when(importing, |d| d.h_full())
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .max_w(px(layout.max_width))
                                    .pt_6()
                                    .pb_8()
                                    .when(importing, |d| d.h_full().min_h_0().flex().flex_col())
                                    .when(!importing, |d| d.flex_shrink_0())
                                    .child(content.w_full().min_w_0()),
                            ),
                    ),
            )
            .children(console)
            .child(div().h(px(1.)).flex_shrink_0().bg(rgb(theme::DIVIDER)))
            .child(
                div()
                    .id("status-bar")
                    .bg(rgb(PANEL))
                    .h(px(35.))
                    .flex_shrink_0()
                    .px(px(layout.gutter))
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_xs()
                    .child(div().size(px(5.)).rounded_full().bg(rgb(if self.error {
                        RED
                    } else {
                        LIME
                    })))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(if self.error { RED } else { MUTED }))
                            .child(status),
                    )
                    .children(
                        self.progress
                            .map(|p| div().text_color(rgb(LIME)).child(format!("{p}%"))),
                    )
                    .when(self.auth_url.is_some(), |d| {
                        d.child(
                            self.button(
                                "copy-sign-in",
                                "Copy sign-in link",
                                Act::CopySignInLink,
                                false,
                                true,
                                cx,
                            )
                            .h(px(28.))
                            .px_2(),
                        )
                    })
                    .when(!log_label.is_empty(), |d| {
                        d.child(
                            div()
                                .id("console-toggle")
                                .tab_index(0)
                                .cursor_pointer()
                                .h_full()
                                .flex()
                                .items_center()
                                .px_2()
                                .text_color(rgb(if running { LIME } else { MUTED }))
                                .hover(|s| s.text_color(rgb(TEXT)))
                                .focus(|s| s.text_color(rgb(LIME)))
                                .on_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                                    if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                        app.act(Act::ConsoleOpen, w, cx);
                                        cx.stop_propagation();
                                    }
                                }))
                                .on_click(
                                    cx.listener(|app, _, w, cx| app.act(Act::ConsoleOpen, w, cx)),
                                )
                                .child(log_label),
                        )
                    }),
            );
        // The opaque titlebar, sidebar and workspace already cover the window.
        let root = div()
            .size_full()
            .text_color(rgb(TEXT))
            .font_family("Inter")
            .text_size(px(14.))
            .line_height(relative(1.5))
            .flex()
            .flex_col()
            .relative()
            .track_focus(&self.root_focus)
            .on_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "tab" {
                    if app.modal.is_none() || app.modal == Some(Modal::New) {
                        if e.keystroke.modifiers.shift {
                            w.focus_prev();
                        } else {
                            w.focus_next();
                        }
                    }
                    cx.stop_propagation();
                } else if e.keystroke.key == "escape" {
                    if app.console.open && app.modal.is_none() {
                        app.act(Act::ConsoleClose, w, cx);
                    } else if app.more_actions {
                        app.more_actions = false;
                        cx.notify();
                    } else if app.switcher.open {
                        app.switcher.open = false;
                        app.switcher.confirm = None;
                        cx.notify();
                    } else if app.modal.is_some() {
                        app.act(Act::Close, w, cx);
                    } else {
                        app.act(Act::Back, w, cx);
                    }
                } else if e.keystroke.key == "enter" {
                    // Uninstall requires an explicit button press.
                    if let Some(modal) = app.modal.filter(|m| *m != Modal::Uninstall) {
                        app.act(modal.confirmation(), w, cx);
                    }
                }
            }))
            .child(self.titlebar(window, cx));
        // Draw after the scroll content so the handle has this frame's measured extent.
        // This makes long, deliberately spacious pages visibly scrollable at 800px.
        let rail_height =
            (f32::from(window.viewport_size().height) - 36. - titlebar::HEIGHT).max(1.);
        let rail_bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let measured = rail_bounds.clone();
        let click_bounds = rail_bounds.clone();
        let drag_bounds = rail_bounds;
        let scroll = self.page_scroll.clone();
        let rail = div()
            .id("page-scrollbar")
            .absolute()
            .right_2()
            .top(px(72.))
            .w(px(12.))
            .h(px(rail_height))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                    app.move_page_scroll(event.position.y, click_bounds.get(), cx);
                }),
            )
            .on_mouse_move(cx.listener(move |app, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    app.move_page_scroll(event.position.y, drag_bounds.get(), cx);
                }
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        measured.set(bounds);
                    },
                    move |bounds, _, window, _| {
                        let max = f32::from(scroll.max_offset().height);
                        if max <= 0. {
                            return;
                        }
                        let height = f32::from(bounds.size.height);
                        let thumb = (height * height / (height + max)).max(36.);
                        let fraction = (-f32::from(scroll.offset().y) / max).clamp(0., 1.);
                        let rect = Bounds::new(
                            point(
                                bounds.origin.x + px(3.),
                                bounds.origin.y + px(fraction * (height - thumb)),
                            ),
                            size(px(5.), px(thumb)),
                        );
                        window.paint_quad(quad(
                            rect,
                            px(3.),
                            rgb(EDGE),
                            px(0.),
                            transparent_black(),
                            Default::default(),
                        ));
                    },
                )
                .size_full(),
            );
        let mut body = div()
            .flex_1()
            .min_h_0()
            .relative()
            .flex()
            .when(!self.onboarding.importing(), |d| d.child(sidebar))
            .child(workspace)
            .child(rail);
        if self.onboarding.welcoming() {
            body = self.welcome_view(window.viewport_size().height, cx);
        }
        if self.modal.is_some() {
            body = body.child(self.modal_view(cx));
        }
        if self.modal.is_none() && (self.install_foreground.is_some()) {
            body = body.child(self.install_layer(cx));
        }
        root.child(body)
            .children(titlebar::resize_handles(window))
            .into_any_element()
    }
}

fn external_installed_index<'a>(
    profile_ids: impl Iterator<Item = &'a str>,
    origins: &std::collections::HashMap<String, (String, String)>,
    provider: &str,
    project_id: &str,
) -> Option<usize> {
    profile_ids.enumerate().find_map(|(index, id)| {
        origins
            .get(id)
            .filter(|(p, q)| p == provider && q == project_id)
            .map(|_| index)
    })
}

/// Both target window sizes share a readable content boundary.
#[derive(Clone, Copy, Debug)]
struct PageLayout {
    gutter: f32,
    max_width: f32,
}
const SETTINGS_CARD_MIN: f32 = 380.;
const SIDEBAR_WIDTH: f32 = 208.;
impl PageLayout {
    fn for_width(width: f32) -> Self {
        Self {
            gutter: if width >= 2200. {
                64.
            } else if width >= 1600. {
                48.
            } else {
                32.
            },
            max_width: f32::MAX,
        }
    }
}
#[cfg(test)]
mod layout_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn settings_cards_stretch_to_the_same_row_height() {
        let mut row = settings_cards_row();
        assert_eq!(row.style().align_items, Some(AlignItems::Stretch));
    }

    #[::core::prelude::v1::test]
    fn content_grows_with_window_without_a_cap() {
        for (w, gutter) in [(1280., 32.), (1920., 48.), (2560., 64.)] {
            let l = PageLayout::for_width(w);
            assert_eq!(l.gutter, gutter);
            let content = w - SIDEBAR_WIDTH - 2. * l.gutter;
            assert!(content.min(l.max_width) == content);
        }
    }

    #[::core::prelude::v1::test]
    fn external_origin_lookup_never_guesses_by_title() {
        let mut origins = std::collections::HashMap::new();
        origins.insert("a".to_string(), ("modrinth".to_string(), "p1".to_string()));
        origins.insert(
            "b".to_string(),
            ("curseforge".to_string(), "p1".to_string()),
        );
        origins.insert("c".to_string(), ("modrinth".to_string(), "p2".to_string()));
        let ids = ["legacy", "a", "b", "c"];
        let find = |prov, proj| external_installed_index(ids.iter().copied(), &origins, prov, proj);
        assert_eq!(find("modrinth", "p1"), Some(1));
        assert_eq!(find("curseforge", "p1"), Some(2));
        assert_eq!(find("modrinth", "p2"), Some(3));
        assert_eq!(find("modrinth", "p3"), None);
    }
}
