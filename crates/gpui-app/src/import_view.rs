use super::*;
use crate::import_ui::{self as iu, Stage};

fn muted(t: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .line_height(relative(1.6))
        .text_color(rgb(MUTED))
        .child(t.into())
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
fn heading(t: &str, sub: &str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(px(34.))
                .line_height(relative(1.15))
                .font_weight(FontWeight::BOLD)
                .child(t.to_owned()),
        )
        .child(muted(sub.to_owned()))
}
fn check(on: bool) -> Div {
    div()
        .size(px(22.))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .border_color(rgb(if on { LIME } else { MUTED }))
        .bg(rgb(if on { LIME } else { BG }))
        .text_color(rgb(BG))
        .font_weight(FontWeight::BOLD)
        .text_size(px(14.))
        .child(if on { "✓" } else { "" })
}
fn chip(t: impl Into<SharedString>) -> Div {
    div()
        .px_3()
        .py_1()
        .rounded_full()
        .bg(rgb(SELECT))
        .text_xs()
        .text_color(rgb(TEXT))
        .child(t.into())
}

impl Desktop {
    pub(super) fn import_fixture(&mut self, requested: &str) {
        use launcher_core::imports::{FullImportPlan, ImportFile, ImportSource};
        let src = |name: &str, fmt: &str, v: &str, loader: &str| -> ImportSource {
            serde_json::from_value(serde_json::json!({
                "id": name, "format": fmt, "path": format!("/home/alex/.local/share/{fmt}/instances/{name}"),
                "gameDir": "/x", "name": name, "gameVersion": v, "loader": loader, "jvmArgs": [], "warnings": []
            })).expect("fixture source")
        };
        let found = vec![
            src("Create Above and Beyond", "prism", "1.18.2", "fabric"),
            src("Vanilla survival", "official", "1.21.4", "vanilla"),
            src("All the Mods 9", "curse_forge", "1.20.1", "forge"),
            src("Cozy village", "at_launcher", "1.20.1", "fabric"),
        ];
        let Some(st) = self.import.as_mut() else {
            return;
        };
        if requested != "interactive-review" {
            st.set_found(found);
            st.rows[0].checked = true;
            st.rows[1].checked = true;
        }
        if requested == "library-import" {
            return;
        }
        let f = |p: &str, n: u64| ImportFile {
            source: "s".into(),
            relative_path: p.into(),
            bytes: n,
            sha256: String::new(),
        };
        let mut files1 = vec![];
        for i in 0..150 {
            files1.push(f(&format!("mods/mod{i}.jar"), 2_200_000));
        }
        for i in 0..120 {
            files1.push(f(&format!("saves/World/region{i}.mca"), 3_400_000));
        }
        for i in 0..90 {
            files1.push(f(&format!("config/c{i}.toml"), 22_000));
        }
        for i in 0..6 {
            files1.push(f(&format!("resourcepacks/p{i}.zip"), 14_000_000));
        }
        files1.push(f("options.txt", 4_000));
        let mk = |source: ImportSource, files: Vec<ImportFile>, warnings: Vec<String>| {
            let mut profile = model::sample_profiles()[0].clone();
            profile.name = source.name.clone();
            let total = files.iter().map(|x| x.bytes).sum();
            FullImportPlan {
                source,
                profile,
                destination_path: "/dst".into(),
                files,
                total_bytes: total,
                archive_contents: None,
                warnings,
            }
        };
        let files2 = vec![
            f("saves/Survival/level.dat", 300_000_000),
            f("options.txt", 4_000),
        ];
        let plans: iu::Plans = st
            .selected()
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                let mut plan = if i == 0 {
                    mk(
                        row.src.clone(),
                        std::mem::take(&mut files1),
                        vec!["Launch hooks and account details are never copied.".into()],
                    )
                } else {
                    mk(row.src.clone(), files2.clone(), vec![])
                };

                plan.profile.id = format!("preview-{i}");
                if let Some(version) = &row.src.game_version {
                    plan.profile.game_version = version.clone();
                }
                if let Some(loader) = &row.src.loader {
                    plan.profile.loader = loader.clone();
                }
                (row.src.name.clone(), Ok(plan))
            })
            .collect();
        st.start_check();
        let summary = iu::summarize(&plans);
        st.finish_check(plans, summary);
        if requested == "library-import-running" {
            st.stage = Stage::Running;
            self.progress = Some(45);
            self.status = "Copying Vanilla survival (2 of 2)".into();
        }
        if requested == "library-import-done" {
            st.stage = Stage::Done;
            st.result = Some(Ok(
                "Imported 2 packs. Your originals were not touched".into()
            ));
        }
    }

    pub(super) fn import_v2(&self, cx: &mut Context<Self>) -> Div {
        let s = self.import.as_ref().expect("import state");
        let busy = matches!(s.stage, Stage::Checking | Stage::Running);
        let mut page = div().flex_1().min_h_0().flex().flex_col().gap_6().child(
            div().flex().items_start().gap_6()
                .child(self.button("import-close", if s.stage == Stage::Done { "Done" } else { "Not now" }, Act::ImportClose, false, !busy, cx))
                .child(heading(
                    match s.stage {
                        Stage::Choose | Stage::Checking => "Import your packs",
                        Stage::Preview if !s.can_import() => "No packs are ready to copy",
                        Stage::Preview => "Here is what will be copied",
                        Stage::Running => "Copying your packs",
                        Stage::Done => "All done",
                    },
                    match s.stage {
                        Stage::Choose | Stage::Checking => "Pick the packs you want to bring over. We only make copies, so your other launchers keep everything.",
                        Stage::Preview if !s.can_import() => "Nothing was copied. Review the issues below, then change your selection and try again.",
                        Stage::Preview => "Nothing has been copied yet. Look it over, then start the import.",
                        Stage::Running => "Please keep the launcher open.",
                        Stage::Done => "Your new packs are in the library.",
                    },
                )),
        );
        let safe = panel().px_5().py_4().flex().items_center().gap_4().bg(rgb(SELECT))
            .child(chip("Copy only"))
            .child(div().flex_1().child(muted("Your original files are never changed or moved. Choose a folder or a .mrpack or .zip export.")));
        if !self.onboarding.importing() {
            page = page.child(safe.flex_shrink_0());
        }
        // Only the choose list scrolls inside a fixed frame; other stages scroll as one block.
        let scroll_body = |c: Div| {
            div()
                .id("import-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(c)
        };
        match s.stage {
            Stage::Choose | Stage::Checking => page = page.child(self.import_choose(s, cx)),
            Stage::Preview => page = page.child(scroll_body(self.import_preview(s, cx))),
            Stage::Running => {
                let pct = self.progress.unwrap_or(0) as f32;
                page = page.child(
                    panel()
                        .p_6()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.status.clone()),
                        )
                        .child(
                            div().h(px(10.)).w_full().rounded_full().bg(rgb(BG)).child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(LIME))
                                    .w(relative(pct / 100.)),
                            ),
                        )
                        .child(muted(format!("{}% complete", pct as u32))),
                );
            }
            Stage::Done => {
                let (ok, text) = match &s.result {
                    Some(Ok(t)) => (true, t.clone()),
                    Some(Err(e)) => (false, e.clone()),
                    None => (true, String::new()),
                };
                page = page.child(
                    panel()
                        .p_6()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(if ok { LIME } else { RED }))
                                .child(if ok {
                                    "Import finished"
                                } else {
                                    "Import stopped"
                                }),
                        )
                        .child(muted(model::clean(&text)))
                        .child(div().flex().gap_3().child(self.button(
                            "import-finish",
                            "Go to library",
                            Act::ImportClose,
                            true,
                            true,
                            cx,
                        ))),
                );
            }
        }
        page
    }

    fn import_choose(&self, s: &iu::State, cx: &mut Context<Self>) -> Div {
        let checking = s.stage == Stage::Checking;
        let mut list = div().flex().flex_col().gap_2();
        if s.rows.is_empty() {
            list = list.child(div().p_6().child(muted(if s.scanning {
                "Looking for other launchers on this computer…"
            } else {
                "Choose a pack folder, a .mrpack file or a .zip export to get started."
            })));
        }
        for (i, r) in s.rows.iter().enumerate() {
            let c = &r.src;
            let meta = [
                c.game_version.clone().or_else(|| c.version_label.clone()),
                c.loader.as_ref().map(|l| model::loader(l).to_string()),
                crate::import_batch::playtime(c.playtime_seconds).map(|t| format!("{t} played")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            let size = c
                .warnings
                .first()
                .map(|_| "Has a note".to_string())
                .unwrap_or_else(|| "Size shown next".into());
            list = list.child(
                div()
                    .id(SharedString::from(format!("import-row-{i}")))
                    .tab_index(0)
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .flex()
                    .items_center()
                    .gap_4()
                    .border_color(rgb(if r.checked { LIME } else { PANEL }))
                    .bg(rgb(if r.checked { SELECT } else { PANEL }))
                    .focus(|d| d.border_color(rgb(LIME)))
                    .when(!checking, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.bg(rgb(SELECT)))
                            .on_click(cx.listener(move |app, _, w, cx| {
                                app.act(Act::ImportToggle(i), w, cx)
                            }))
                            .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                    app.act(Act::ImportToggle(i), w, cx);
                                    cx.stop_propagation();
                                }
                            }))
                    })
                    .child(check(r.checked))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(c.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .truncate()
                                    .child(crate::path_display::display(&c.path)),
                            ),
                    )
                    .child(chip(iu::launcher_name(&c.format)))
                    .child(
                        div()
                            .w(px(120.))
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .child(meta),
                    )
                    .child(
                        div()
                            .w(px(190.))
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .child(size),
                    ),
            );
        }
        let n = s.selected().len();
        panel()
            .flex_1()
            .min_h_0()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Packs ({})", s.rows.len())),
                    )
                    .child(self.button(
                        "import-all",
                        if s.all_checked() {
                            "Clear all"
                        } else {
                            "Select all"
                        },
                        Act::ImportAll(!s.all_checked()),
                        false,
                        !checking && !s.rows.is_empty(),
                        cx,
                    ))
                    .child(self.button(
                        "import-pick",
                        "Choose a folder…",
                        Act::ImportPickFolder,
                        false,
                        !checking && !self.busy,
                        cx,
                    ))
                    .child(self.button(
                        "import-archive",
                        "Choose a file…",
                        Act::ImportPickArchive,
                        false,
                        !checking && !self.busy,
                        cx,
                    )),
            )
            .child(
                div()
                    .id("import-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_4()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(rgb(if s.result.as_ref().is_some_and(|r| r.is_err()) {
                                RED
                            } else {
                                MUTED
                            }))
                            .child(match &s.result {
                                Some(Err(e)) => model::clean(e),
                                _ => {
                                    if let Some(n) = &s.notice {
                                        n.clone()
                                    } else if checking {
                                        "Checking your files…".into()
                                    } else {
                                        format!("{n} selected")
                                    }
                                }
                            }),
                    )
                    .child(self.button(
                        "import-check",
                        if checking {
                            "Cancel check"
                        } else {
                            "See what will be copied"
                        },
                        if checking {
                            Act::ImportCancelCheck
                        } else {
                            Act::ImportCheck
                        },
                        !checking,
                        if checking {
                            !s.cancelling()
                        } else {
                            n > 0 && !self.busy
                        },
                        cx,
                    )),
            )
    }

    fn import_preview(&self, s: &iu::State, cx: &mut Context<Self>) -> Div {
        let sum = &s.summary;
        let mut body = div().flex().flex_col().gap_5();
        body = body.child(
            div()
                .flex()
                .gap_5()
                .child(self.metric("Packs", sum.packs.to_string()).flex_1())
                .child(self.metric("Files", sum.files.to_string()).flex_1())
                .child(self.metric("Total size", iu::bytes(sum.bytes)).flex_1())
                .child(
                    self.metric("Notes", sum.warnings.len().to_string())
                        .flex_1(),
                ),
        );
        for (name, p) in &s.plans {
            if let Err(e) = p {
                body = body.child(div().text_sm().text_color(rgb(RED)).child(format!(
                    "Can’t import {}. {}",
                    model::clean(name),
                    model::clean(e)
                )));
            }
        }
        for w in &sum.warnings {
            body = body.child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(format!("Note: {}", model::clean(w))),
            );
        }
        let mut cats = div().flex().flex_col();
        for (name, f, b) in &sum.categories {
            cats = cats.child(
                div()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .flex()
                    .gap_4()
                    .child(div().flex_1().child(*name))
                    .child(
                        div()
                            .w(px(120.))
                            .text_color(rgb(MUTED))
                            .child(iu::files(*f)),
                    )
                    .child(
                        div()
                            .w(px(100.))
                            .text_color(rgb(MUTED))
                            .child(iu::bytes(*b)),
                    ),
            );
        }
        body = body.child(cats);
        panel().p_6().flex().flex_col().gap_5().child(body).child(
            div()
                .flex()
                .gap_3()
                .child(self.button(
                    "import-back",
                    "Change selection",
                    Act::ImportBack,
                    false,
                    true,
                    cx,
                ))
                .when(s.can_import(), |row| {
                    row.child(self.button(
                        "import-go",
                        format!(
                            "Copy {} pack{}",
                            sum.packs,
                            if sum.packs == 1 { "" } else { "s" }
                        ),
                        Act::ImportRun,
                        true,
                        true,
                        cx,
                    ))
                }),
        )
    }
}
