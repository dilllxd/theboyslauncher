use super::*;

fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .line_height(relative(1.6))
        .text_color(rgb(MUTED))
        .child(text.into())
}
fn eyebrow(text: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(LIME))
        .child(text.into())
}
fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(38.))
        .line_height(relative(1.15))
        .font_weight(FontWeight::BOLD)
        .child(text.into())
}
fn panel() -> Div {
    div()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(EDGE))
        .rounded_xl()
        .flex_shrink_0()
        .overflow_hidden()
}
fn pill(text: impl Into<SharedString>) -> Div {
    div()
        .px_3()
        .py_1()
        .rounded_full()
        .bg(rgb(SELECT))
        .text_xs()
        .text_color(rgb(LIME))
        .child(text.into())
}
fn field(label: &str, input: &Entity<TextInput>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(muted(label.to_owned()))
        .child(input.clone())
}

impl Desktop {
    fn art(&self, index: usize, id: Option<&str>) -> AnyElement {
        if let Some(path) = id.and_then(|id| self.icons.get(id)) {
            img(path.clone())
                .absolute()
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        } else {
            img(self.illustrations[index % 2].clone())
                .absolute()
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        }
    }
    fn page_heading(&self, kicker: &str, heading: &str, sub: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .mb_9()
            .child(eyebrow(kicker.to_owned()))
            .child(title(heading.to_owned()))
            .child(muted(sub.to_owned()))
    }
    fn play_button(&self, id: &str, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        // Set the selected pack before invoking Play. One click, no detail-page detour.
        let enabled = !self.busy;
        div()
            .id(SharedString::from(id.to_owned()))
            .track_focus(&cx.focus_handle())
            .tab_index(0)
            .px_5()
            .py_3()
            .rounded_lg()
            .bg(rgb(if enabled { LIME } else { EDGE }))
            .text_color(rgb(BG))
            .font_weight(FontWeight::BOLD)
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0xd7ff8c)))
            .on_click(cx.listener(move |app, _, window, cx| {
                if enabled {
                    app.selected = index;
                    app.act(Act::Play, window, cx);
                }
            }))
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                if enabled && (event.keystroke.key == "enter" || event.keystroke.key == "space") {
                    app.selected = index;
                    app.act(Act::Play, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child("Play")
    }
    fn home_v2(&self, cx: &mut Context<Self>) -> Div {
        let mut page = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(self.page_heading(
                "YOUR NEXT ADVENTURE",
                "Pick up where you left off.",
                "Your worlds, your people. One click away.",
            ));
        if self.profiles.is_empty() {
            return page.child(panel().h(px(340.)).flex()
                .child(div().w(relative(0.5)).p_8().flex().flex_col().gap_8().justify_center()
                    .child(eyebrow("A FRESH START")).child(title("A world worth getting lost in."))
                    .child(muted("Find a pack in TheBoys Store, or make a new world of your own."))
                    .child(self.button("home-store","Explore our packs",Act::Page(Page::Discover),true,true,cx)))
                .child(div().flex_1().overflow_hidden().child(self.art(0,None))))
                .child(div().mt_8().child(self.button("first-new","Create a personal pack",Act::New,false,!self.busy,cx)));
        }
        let mut cards = div().flex().gap_8();
        for (i, p) in self.profiles.iter().take(2).enumerate() {
            let last = p
                .last_played
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| format!("Last played {}", d.format("%b %-d")))
                .unwrap_or_else(|| "Not played yet".into());
            cards = cards.child(
                panel()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .h(px(184.))
                            .relative()
                            .overflow_hidden()
                            .child(self.art(i, Some(&p.id)))
                            .child(div().absolute().top_3().left_3().child(pill(if i == 0 {
                                "READY WHEN YOU ARE"
                            } else {
                                model::loader(&p.loader)
                            }))),
                    )
                    .child(
                        div()
                            .p_7()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(p.name.clone()),
                            )
                            .child(muted(format!(
                                "Minecraft {}  ·  {}",
                                p.game_version,
                                model::loader(&p.loader)
                            )))
                            .child(
                                div()
                                    .mt_2()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(muted(last))
                                    .child(self.play_button(&format!("recent-play-{i}"), i, cx)),
                            )
                            .child(self.button(
                                SharedString::from(format!("recent-details-{i}")),
                                "Pack details",
                                Act::OpenProfile(i),
                                false,
                                !self.busy,
                                cx,
                            )),
                    ),
            );
        }
        page = page
            .child(
                div()
                    .mb_3()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Recently played"),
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
            .child(cards);
        page.child(
            div()
                .mt_9()
                .pt_7()
                .border_t_1()
                .border_color(rgb(EDGE))
                .flex()
                .items_center()
                .gap_8()
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Something new?"),
                        )
                        .child(muted("Our hand-picked packs. No endless scrolling.")),
                )
                .child(self.button(
                    "quick-store",
                    "Browse TheBoys Store",
                    Act::Page(Page::Discover),
                    false,
                    true,
                    cx,
                ))
                .child(self.button(
                    "quick-new",
                    "Create a pack",
                    Act::New,
                    false,
                    !self.busy,
                    cx,
                )),
        )
    }
    fn library_v2(&self, cx: &mut Context<Self>) -> Div {
        if self.editing {
            return self.editor_v2(cx);
        }
        let mut page = div().flex_shrink_0().flex().flex_col().child(
            div()
                .flex()
                .justify_between()
                .items_start()
                .child(self.page_heading(
                    "MAKE YOURSELF AT HOME",
                    "Your library",
                    "Everything installed on this PC. Nothing else.",
                ))
                .child(self.button(
                    "library-new",
                    "Create a pack",
                    Act::New,
                    true,
                    !self.busy,
                    cx,
                )),
        );
        let mut tabs = div().flex().gap_3().mb_9().flex_wrap();
        for (i, p) in self.profiles.iter().enumerate() {
            tabs = tabs.child(self.button(
                SharedString::from(format!("lib-tab-{i}")),
                &p.name,
                Act::Select(i),
                self.selected == i,
                !self.busy,
                cx,
            ));
        }
        page = page.child(tabs);
        let Some(p) = self.profiles.get(self.selected) else {
            return page.child(muted(
                "No packs yet. Visit Discover or create a personal pack.",
            ));
        };
        let choice = ram::pick(
            self.machine,
            if self.preview {
                ram::Policy {
                    min_mb: Some(4096),
                    recommended_mb: Some(6144),
                    manual_mb: None,
                }
            } else {
                ram::load(&p.id)
            },
        );
        let mut main = div().flex().gap_10();
        main = main.child(
            panel()
                .w(relative(0.4))
                .flex_shrink_0()
                .h(px(288.))
                .overflow_hidden()
                .child(self.art(self.selected, Some(&p.id))),
        );
        let mut info = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_6()
            .py_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(pill("INSTALLED"))
                    .child(pill(model::loader(&p.loader))),
            )
            .child(title(p.name.clone()))
            .child(muted(format!(
                "Minecraft {}  ·  Pack version {}",
                p.game_version,
                p.installed_pack_version.as_deref().unwrap_or("personal")
            )))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child(choice.explanation.clone()),
            );
        if let Some(warning) = choice.warning {
            info = info.child(div().text_sm().text_color(rgb(RED)).child(warning));
        }
        main = main.child(
            info.child(
                div()
                    .mt_4()
                    .flex()
                    .flex_wrap()
                    .gap_4()
                    .child(self.play_button("library-play", self.selected, cx))
                    .child(self.button(
                        "library-edit",
                        "Edit pack",
                        Act::EditProfile,
                        false,
                        !self.busy,
                        cx,
                    ))
                    .child(self.button(
                        "library-folder",
                        "Open folder",
                        Act::OpenFolder,
                        false,
                        !self.busy,
                        cx,
                    )),
            ),
        );
        page = page.child(main);
        let source = self.packs.iter().find(|s| s.entry.id == p.id);
        page=page.child(panel().mt_9().p_7().flex().items_center().gap_8()
            .child(div().flex_1().flex().flex_col().gap_2()
                .child(eyebrow(if source.is_some() {"FROM THEBOYS STORE"}else{"YOUR PERSONAL PACK"}))
                .child(muted(source.and_then(|s|s.entry.description.clone()).unwrap_or_else(||"You control the version, loader and mods. Make it yours in Edit pack.".into()))))
            .child(self.button("library-update","Check for pack updates",Act::UpdatePack,false,!self.busy && source.is_some(),cx)));
        page.child(
            div()
                .mt_8()
                .flex()
                .gap_4()
                .child(self.button(
                    "library-duplicate",
                    "Duplicate pack",
                    Act::Duplicate,
                    false,
                    !self.busy,
                    cx,
                ))
                .child(self.button(
                    "library-prepare",
                    "Repair game files",
                    Act::Prepare,
                    false,
                    !self.busy,
                    cx,
                ))
                .child(self.button(
                    "library-delete",
                    "Delete pack",
                    Act::Delete,
                    false,
                    !self.busy,
                    cx,
                ))
                .child(self.button(
                    "library-stop",
                    "Stop game",
                    Act::Stop,
                    false,
                    !self.busy,
                    cx,
                )),
        )
    }
    fn slider(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.memory_choice().heap;
        let max = 16384u32
            .max(value)
            .max(self.memory_policy.recommended_mb.unwrap_or(0));
        let proportion = ((value.saturating_sub(1024)) as f32 / (max - 1024) as f32).clamp(0., 1.);
        let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let record = bounds.clone();
        let click = bounds.clone();
        let drag = bounds.clone();
        div()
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
                    .track_focus(&cx.focus_handle())
                    .tab_index(0)
                    .h(px(32.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                            let b = click.get();
                            if b.size.width > px(0.) {
                                let f = ((e.position.x - b.origin.x) / b.size.width).clamp(0., 1.);
                                let mb = (1024. + f * (max - 1024) as f32) as u32 / 256 * 256;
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
                                let mb = (1024. + f * (max - 1024) as f32) as u32 / 256 * 256;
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
                            "left" => app.act(
                                Act::SetMemory(current.saturating_sub(256).max(1024)),
                                w,
                                cx,
                            ),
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
                    .child(muted("1 GB"))
                    .child(muted(format!("{} GB", ram::gb(max)))),
            )
    }
    fn editor_v2(&self, cx: &mut Context<Self>) -> Div {
        let Some(p) = self.profiles.get(self.selected) else {
            return div().child("Choose a pack first");
        };
        let choice = self.memory_choice();
        let heading = div()
            .flex()
            .items_center()
            .gap_6()
            .mb_9()
            .child(self.button(
                "edit-back",
                "Back to pack",
                Act::Back,
                false,
                !self.busy,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .child(title("Make it yours."))
                    .child(muted(p.name.clone())),
            )
            .child(self.button(
                "edit-save",
                "Save changes",
                Act::SaveProfile,
                true,
                !self.busy,
                cx,
            ));
        let mut settings = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                panel()
                    .p_7()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Pack details"),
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
                    .child(field("Pack name", &self.edit_fields[0]))
                    .child(
                        div()
                            .flex()
                            .gap_6()
                            .flex_col()
                            .child(field("Minecraft version", &self.edit_fields[1]))
                            .child(field("Mod loader", &self.edit_fields[2])),
                    ),
            )
            .child(
                panel()
                    .p_7()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Memory"))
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
                            .text_color(rgb(LIME))
                            .child(choice.explanation.clone()),
                    )
                    .child(muted(format!(
                        "{} GB installed  ·  {} GB available now",
                        ram::gb(self.machine.total),
                        ram::gb(self.machine.available)
                    )))
                    .child(self.slider(cx)),
            );
        if let Some(w) = choice.warning {
            settings = settings.child(div().text_sm().text_color(rgb(RED)).child(w));
        }
        settings = settings.child(
            panel()
                .p_7()
                .flex()
                .flex_col()
                .gap_4()
                .child(field(
                    "Java path · leave blank for automatic",
                    &self.edit_fields[4],
                ))
                .child(field(
                    "Java arguments · separate with spaces",
                    &self.edit_fields[5],
                ))
                .child(muted(
                    "Automatic Java matches Minecraft. Safe GC defaults are added at launch.",
                )),
        );
        let mut mods = div().flex().flex_col().gap_1();
        if self.mod_files.is_empty() {
            mods = mods.child(div().py_8().child(muted(
                "No mod files found. Add trusted .jar files to get started.",
            )));
        }
        for (i, m) in self.mod_files.iter().enumerate() {
            mods = mods.child(
                div()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .truncate()
                                    .child(m.name.trim_end_matches(".disabled").to_owned()),
                            )
                            .child(muted(if m.enabled { "Enabled" } else { "Disabled" })),
                    )
                    .child(self.button(
                        SharedString::from(format!("mod-toggle-{i}")),
                        if m.enabled { "On" } else { "Off" },
                        Act::ToggleMod(m.name.clone()),
                        m.enabled,
                        !self.busy,
                        cx,
                    ))
                    .child(self.button(
                        SharedString::from(format!("mod-remove-{i}")),
                        "Remove",
                        Act::RemoveMod(m.name.clone()),
                        false,
                        !self.busy,
                        cx,
                    )),
            );
        }
        div().flex().flex_col().child(heading).child(
            div().flex().gap_8().items_start().child(settings).child(
                panel()
                    .w(px(440.))
                    .flex_shrink_0()
                    .p_7()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Mods  ({})", self.mod_files.len())),
                            )
                            .child(self.button(
                                "mods-add",
                                "Add mod",
                                Act::PickMod,
                                true,
                                !self.busy,
                                cx,
                            )),
                    )
                    .child(muted("Changes apply immediately. Only add mods you trust."))
                    .child(mods)
                    .child(muted(
                        "Removed mods are kept in .removed-mods, so you can recover them.",
                    )),
            ),
        )
    }
    fn discover_v2(&self, cx: &mut Context<Self>) -> Div {
        if let Some(i) = self.detail {
            if let Some(p) = self.packs.get(i) {
                return self.pack_v2(p, cx);
            }
        }
        let mut page = div().flex_shrink_0().flex().flex_col();
        let available = store::providers(&self.preferences);
        let mut sources = div().flex().gap_2();
        for (i, provider) in available.iter().enumerate() {
            sources = sources.child(self.button(
                SharedString::from(format!("source-{i}")),
                provider.label(),
                Act::Provider(i),
                i == self.provider,
                !self.busy,
                cx,
            ));
        }
        page = page.child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .mb_7()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(eyebrow("GOOD PACKS. GOOD COMPANY."))
                        .child(title(if self.provider == 0 {
                            "TheBoys Store"
                        } else {
                            available
                                .get(self.provider)
                                .map(|p| p.label())
                                .unwrap_or("Discover")
                        })),
                )
                .child(
                    div()
                        .w(px(360.))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(self.search.clone())
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(self.button(
                                    "store-search",
                                    "Search packs",
                                    Act::Search,
                                    false,
                                    !self.busy,
                                    cx,
                                ))
                                .child(self.button(
                                    "store-refresh",
                                    "Refresh",
                                    Act::Refresh,
                                    false,
                                    !self.busy,
                                    cx,
                                )),
                        ),
                ),
        );
        if available.len() > 1 {
            page = page.child(sources.mb_7());
        }
        if self.provider > 0 {
            return page.child(self.external_store_v2(cx));
        }
        let query = self.search.read(cx).content.to_string();
        let filtered = store::filter(&self.packs, &query, &self.category);
        if query.is_empty() && self.category == "All packs" {
            if let Some((i, p)) = self
                .packs
                .iter()
                .enumerate()
                .find(|(_, p)| p.featured())
                .or_else(|| self.packs.iter().enumerate().next())
            {
                page = page.child(
                    panel()
                        .h(px(296.))
                        .flex()
                        .mb_7()
                        .child(
                            div()
                                .w(relative(0.48))
                                .p_7()
                                .flex()
                                .flex_col()
                                .gap_4()
                                .justify_center()
                                .child(eyebrow("THE FEATURED PACK"))
                                .child(
                                    div()
                                        .text_size(px(32.))
                                        .font_weight(FontWeight::BOLD)
                                        .child(p.name()),
                                )
                                .child(
                                    div()
                                        .text_color(rgb(MUTED))
                                        .text_sm()
                                        .child(p.entry.description.clone().unwrap_or_default()),
                                )
                                .child(div().mt_2().child(self.button(
                                    "featured-details",
                                    "Explore pack",
                                    Act::StoreDetail(i),
                                    true,
                                    !self.busy,
                                    cx,
                                ))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .child(self.art(i, Some(&p.entry.id))),
                        ),
                );
            }
        }
        let mut categories = vec!["All packs".to_owned()];
        for pack in &self.packs {
            if let Some(c) = &pack.entry.category {
                if !categories.contains(c) {
                    categories.push(c.clone());
                }
            }
            for t in &pack.entry.tags {
                if !categories.contains(t) {
                    categories.push(t.clone());
                }
            }
        }
        let mut chips = div().flex().gap_2().mb_4().flex_wrap();
        for (i, c) in categories.iter().take(8).enumerate() {
            chips = chips.child(self.button(
                SharedString::from(format!("category-{i}")),
                c,
                Act::Category(c.clone()),
                *c == self.category,
                true,
                cx,
            ));
        }
        page = page.child(chips);
        if filtered.is_empty() {
            page = page.child(muted("No packs match. Try another search."));
        }
        let mut row = div().flex().gap_6().flex_wrap();
        for (i, p) in filtered {
            row = row.child(
                panel()
                    .w(relative(0.48))
                    .min_h(px(172.))
                    .flex()
                    .child(
                        div()
                            .w(px(160.))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(self.art(i, Some(&p.entry.id))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .p_6()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(p.name()),
                            )
                            .child(muted(
                                p.entry
                                    .author
                                    .clone()
                                    .map(|a| format!("by {a}"))
                                    .unwrap_or_else(|| "TheBoys".into()),
                            ))
                            .child(self.button(
                                SharedString::from(format!("catalog-pack-{i}")),
                                "View pack",
                                Act::StoreDetail(i),
                                false,
                                !self.busy,
                                cx,
                            )),
                    ),
            );
        }
        page.child(row).child(div().mt_4().child(muted(format!(
            "{}  ·  External stores are off unless you enable them in Settings.",
            self.catalog_status
        ))))
    }
    fn pack_v2(&self, p: &store::Pack, cx: &mut Context<Self>) -> Div {
        let i = self.detail.unwrap_or(0);
        let installed = self
            .profiles
            .iter()
            .position(|profile| profile.id == p.entry.id);
        let policy = ram::Policy {
            min_mb: p.entry.min_ram,
            recommended_mb: p.entry.recommended_ram,
            manual_mb: None,
        };
        let memory = ram::pick(self.machine, policy);
        let mut page=div().flex().flex_col()
            .child(div().mb_4().child(self.button("pack-back","Back to store",Act::Back,false,true,cx)))
            .child(panel().h(px(256.)).relative().overflow_hidden().child(self.art(i,Some(&p.entry.id)))
                .child(div().absolute().left_5().bottom_5().child(pill("THEBOYS STORE · HAND PICKED"))))
            .child(div().mt_9().flex().items_start().gap_8()
                .child(div().flex_1().flex().flex_col().gap_6()
                    .child(title(p.name())).child(muted(p.entry.author.clone().map(|a|format!("Made by {a}")).unwrap_or_else(||"Made for the boys".into())))
                    .child(div().text_color(rgb(TEXT)).child(p.entry.description.clone().unwrap_or_default()))
                    .child(div().flex().gap_2().flex_wrap().children(p.entry.tags.iter().map(|t|pill(t.clone()))))
                    .child(muted("Minecraft version and the exact mod loader are read from pack.toml when you install. Native downloads, no Java bootstrap.")))
                .child(panel().w(px(340.)).p_7().flex().flex_col().gap_6()
                    .child(eyebrow(if installed.is_some(){"IN YOUR LIBRARY"}else{"READY FOR A NEW WORLD?"}))
                    .child(if let Some(index)=installed {
                        self.button("store-installed","Open in library",Act::OpenProfile(index),true,!self.busy,cx).into_any_element()
                    } else {self.button("store-install","Install pack",Act::StoreInstall,true,!self.busy,cx).into_any_element()})
                    .child(muted(memory.explanation))
                    .child(muted(format!("Minimum {} GB  ·  Recommended {} GB",ram::gb(p.entry.min_ram.unwrap_or(2048)),ram::gb(p.entry.recommended_ram.unwrap_or(4096)))))
                    .children(memory.warning.map(|w|div().text_sm().text_color(rgb(RED)).child(w)))));
        if !p.versions.is_empty() {
            let mut versions = div().mt_4().flex().gap_2().child(self.button(
                "version-current",
                "Current release",
                Act::Version(0),
                self.version == 0,
                true,
                cx,
            ));
            for (i, v) in p.versions.iter().enumerate() {
                versions = versions.child(self.button(
                    SharedString::from(format!("version-{i}")),
                    &v.id,
                    Act::Version(i + 1),
                    self.version == i + 1,
                    true,
                    cx,
                ));
            }
            page = page.child(versions);
        }
        page
    }
    fn external_store_v2(&self, cx: &mut Context<Self>) -> Div {
        let mut page = div().flex_shrink_0().flex().flex_col().gap_4();
        if self.hits.is_empty() {
            return page.child(muted("Search this store to find packs. CurseForge requires its API key in your environment."));
        }
        for (i, h) in self.hits.iter().enumerate() {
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
                    .child(self.button(
                        SharedString::from(format!("external-select-{i}")),
                        if i == self.selected {
                            "Selected"
                        } else {
                            "Choose"
                        },
                        Act::Select(i),
                        i == self.selected,
                        !self.busy,
                        cx,
                    )),
            );
        }
        page.child(self.button(
            "external-install",
            "Install selected pack",
            Act::Install,
            true,
            !self.busy && !self.hits.is_empty(),
            cx,
        ))
    }
    fn settings_v2(&self, cx: &mut Context<Self>) -> Div {
        let mut account = panel()
            .p_7()
            .flex()
            .items_center()
            .gap_8()
            .child(
                div()
                    .size(px(45.))
                    .rounded_full()
                    .bg(rgb(SELECT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(LIME))
                    .font_weight(FontWeight::BOLD)
                    .child("MC"),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div().font_weight(FontWeight::SEMIBOLD).child(
                            self.account
                                .clone()
                                .unwrap_or_else(|| "Make yourself at home".into()),
                        ),
                    )
                    .child(muted(if self.account.is_some() {
                        "Microsoft account connected"
                    } else {
                        "Sign in once to play with your Minecraft account."
                    })),
            )
            .child(self.button(
                "account-sign-in",
                if self.account.is_some() {
                    "Switch account"
                } else {
                    "Sign in with Microsoft"
                },
                Act::Login,
                true,
                !self.busy,
                cx,
            ));
        if self.auth_url.is_some() {
            account = account
                .child(self.button(
                    "auth-browser",
                    "Open sign-in",
                    Act::Browser,
                    false,
                    true,
                    cx,
                ))
                .child(self.button(
                    "auth-copy",
                    "Copy sign-in link",
                    Act::CopyAuth,
                    false,
                    true,
                    cx,
                ));
        }
        let data = if self.preview {
            "~/.local/share/theboyslauncher".into()
        } else {
            launcher_core::prepare_launcher_directories()
                .map(|d| d.data_dir)
                .unwrap_or_else(|_| "Unavailable".into())
        };
        div().flex().flex_col()
            .child(div().flex().items_start().justify_between()
                .child(self.page_heading("JUST THE ESSENTIALS","Settings","Set it once. Get back to playing."))
                .child(self.button("settings-save","Save settings",Act::Save,true,!self.busy,cx)))
            .child(account)
            .child(div().mt_8().flex().gap_8().items_start()
                .child(panel().flex_1().p_7().flex().flex_col().gap_6()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Game defaults"))
                    .child(field("Name for offline play",&self.fields[0]))
                    .child(field("Default memory (MB) · personal packs",&self.fields[1]))
                    .child(field("Java path · blank means automatic",&self.fields[2]))
                    .child(muted("Store packs choose memory automatically. Override it in Edit pack."))
                    .child(div().pt_3().border_t_1().border_color(rgb(EDGE)).flex().flex_col().gap_2()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Game files"))
                        .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(data))
                        .child(self.button("settings-data","Open launcher folder",Act::OpenData,false,true,cx))
                        .child(muted("Set THEBOYS_LAUNCHER_ROOT_DIR before opening the launcher to use a different folder."))))
                .child(panel().flex_1().p_7().flex().flex_col().gap_6()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Your Discover page"))
                    .child(muted("TheBoys Store is always first. Add other stores only if you want them."))
                    .child(field("TheBoys Store catalog",&self.catalog_field))
                    .child(div().flex().items_center().justify_between().child(div().child("Modrinth")).child(self.button("toggle-modrinth",if self.preferences.modrinth{"On"}else{"Off"},Act::ToggleSource(true),self.preferences.modrinth,!self.busy,cx)))
                    .child(div().flex().items_center().justify_between().child(div().child("CurseForge")).child(self.button("toggle-cf",if self.preferences.curseforge{"On"}else{"Off"},Act::ToggleSource(false),self.preferences.curseforge,!self.busy,cx)))
                    .child(muted("CurseForge needs CURSEFORGE_API_KEY. Provider toggles save immediately."))
                    .child(div().pt_3().border_t_1().border_color(rgb(EDGE)).flex().flex_col().gap_2()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Launcher updates"))
                        .child(muted("Development build · install launcher updates manually. Pack updates are available in your library.")).child(self.button("settings-quit","Close launcher",Act::Quit,false,true,cx)))))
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
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = weak.update(cx, |app, cx| {
                    if app.startup_report {
                        eprintln!("FIRST_FRAME_MS={}", app.started.elapsed().as_millis());
                    }
                    if !app.preview {
                        app.dispatch(Command::Refresh, cx);
                    }
                });
            });
        }
        let layout = PageLayout::for_width(f32::from(window.viewport_size().width));
        let content = match self.page {
            Page::Home => self.home_v2(cx),
            Page::Library => self.library_v2(cx),
            Page::Discover => self.discover_v2(cx),
            Page::Settings => self.settings_v2(cx),
        };
        let mut nav = div().flex().items_center().gap_2();
        for (i, p) in Page::ALL.iter().enumerate() {
            nav = nav.child(self.button(
                SharedString::from(format!("nav-{i}")),
                p.label(),
                Act::Page(*p),
                self.page == *p,
                true,
                cx,
            ));
        }
        let status = if self.preview {
            "DESIGN PREVIEW · Sample library. Nothing will be installed.".to_owned()
        } else {
            self.status.clone()
        };
        let mut root =
            div()
                .size_full()
                .bg(rgb(BG))
                .text_color(rgb(TEXT))
                .font_family("Inter")
                .text_size(px(14.))
                .line_height(relative(1.5))
                .flex()
                .flex_col()
                .relative()
                .track_focus(&self.root_focus)
                .on_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" {
                        if app.modal.is_some() {
                            app.act(Act::Close, w, cx);
                        } else {
                            app.act(Act::Back, w, cx);
                        }
                    } else if e.keystroke.key == "enter" {
                        match app.modal {
                            Some(Modal::Store) => app.act(Act::ConfirmStore, w, cx),
                            Some(Modal::Delete) => app.act(Act::ConfirmDelete, w, cx),
                            Some(Modal::Install) => app.act(Act::ConfirmInstall, w, cx),
                            Some(Modal::New) => app.act(Act::Create, w, cx),
                            Some(Modal::Quit) => app.act(Act::ConfirmQuit, w, cx),
                            None => {}
                        }
                    }
                }))
                .child(
                    div()
                        .h(px(88.))
                        .flex_shrink_0()
                        .px(px(layout.gutter))
                        .border_b_1()
                        .border_color(rgb(EDGE))
                        .flex()
                        .items_center()
                        .gap_8()
                        .child(
                            div()
                                .flex()
                                .gap_4()
                                .items_center()
                                .child(
                                    div()
                                        .size(px(34.))
                                        .bg(rgb(LIME))
                                        .rounded_lg()
                                        .text_color(rgb(BG))
                                        .font_weight(FontWeight::EXTRA_BOLD)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child("b."),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .text_lg()
                                        .child("theboys"),
                                ),
                        )
                        .child(nav)
                        .child(div().flex_1())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_end()
                                .gap_1()
                                .child(
                                    div().text_sm().child(
                                        self.account
                                            .clone()
                                            .unwrap_or_else(|| "Not signed in".into()),
                                    ),
                                )
                                .child(div().text_xs().text_color(rgb(MUTED)).child(
                                    if self.preview {
                                        "PREVIEW"
                                    } else {
                                        "MINECRAFT LAUNCHER"
                                    },
                                )),
                        ),
                )
                .child(
                    div()
                        .id("page-scroll")
                        .track_scroll(&self.page_scroll)
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(layout.gutter))
                        .child(
                            div().w_full().flex().justify_center().child(
                                div()
                                    .w_full()
                                    .max_w(px(layout.max_width))
                                    .flex_shrink_0()
                                    .pt_12()
                                    .pb_16()
                                    .child(content),
                            ),
                        ),
                )
                .child(
                    div()
                        .h(px(36.))
                        .flex_shrink_0()
                        .px(px(layout.gutter))
                        .border_t_1()
                        .border_color(rgb(EDGE))
                        .flex()
                        .items_center()
                        .gap_4()
                        .text_xs()
                        .child(div().size(px(6.)).rounded_full().bg(rgb(if self.error {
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
                        .child(div().text_color(rgb(MUTED)).child("THEBOYS / DESKTOP")),
                );
        // Draw after the scroll content so the handle has this frame's measured extent.
        // This makes long, deliberately spacious pages visibly scrollable at 800px.
        let rail_height = (f32::from(window.viewport_size().height) - 124.).max(1.);
        let rail_bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let measured = rail_bounds.clone();
        let click_bounds = rail_bounds.clone();
        let drag_bounds = rail_bounds;
        let scroll = self.page_scroll.clone();
        let rail = div()
            .id("page-scrollbar")
            .absolute()
            .right_2()
            .top(px(88.))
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
                            rgb(0x536359),
                            px(0.),
                            transparent_black(),
                            Default::default(),
                        ));
                    },
                )
                .size_full(),
            );
        root = root.child(rail);
        if self.modal.is_some() {
            root = root.child(self.modal_view(cx));
        }
        root.into_any_element()
    }
}

/// Both target window sizes share a readable content boundary.
#[derive(Clone, Copy, Debug)]
struct PageLayout {
    gutter: f32,
    max_width: f32,
}
impl PageLayout {
    fn for_width(width: f32) -> Self {
        Self {
            gutter: if width >= 1600. { 80. } else { 48. },
            max_width: 1248.,
        }
    }
}
#[cfg(test)]
mod layout_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn target_sizes_keep_breathing_room_and_bound_content() {
        let compact = PageLayout::for_width(1280.);
        let wide = PageLayout::for_width(1920.);
        assert_eq!(compact.gutter, 48.);
        assert_eq!(wide.gutter, 80.);
        assert_eq!((1280. - 2. * compact.gutter).min(compact.max_width), 1184.);
        assert_eq!((1920. - 2. * wide.gutter).min(wide.max_width), 1248.);
    }
}
