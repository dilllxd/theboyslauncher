use crate::app::{clean, Action, App, Input, Modal, PAGES};
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Gauge, List, ListItem, Paragraph, Wrap},
    Frame,
};

pub const BG: Color = Color::Rgb(14, 18, 20);
const PANEL: Color = Color::Rgb(20, 26, 28);
const EDGE: Color = Color::Rgb(43, 53, 55);
const TEXT: Color = Color::Rgb(221, 229, 224);
const MUTED: Color = Color::Rgb(123, 142, 137);
const LIME: Color = Color::Rgb(195, 242, 107);
const SELECT: Color = Color::Rgb(40, 55, 43);
const RED: Color = Color::Rgb(255, 139, 124);
fn style(fg: Color) -> Style {
    Style::default().fg(fg).bg(BG)
}
fn bold(fg: Color) -> Style {
    style(fg).add_modifier(Modifier::BOLD)
}
fn split(area: Rect, direction: Direction, constraints: &[Constraint]) -> Vec<Rect> {
    Layout::default()
        .direction(direction)
        .constraints(constraints)
        .split(area)
        .to_vec()
}
fn text(f: &mut Frame, area: Rect, value: impl Into<String>, color: Color) {
    f.render_widget(
        Paragraph::new(value.into())
            .style(style(color))
            .wrap(Wrap { trim: false }),
        area,
    );
}
fn panel(title: &str) -> Block<'_> {
    Block::default()
        .title(Line::from(format!(" {title} ")).style(style(MUTED)))
        .borders(Borders::ALL)
        .border_style(style(EDGE))
        .style(style(TEXT))
}
fn button(f: &mut Frame, a: &mut App, area: Rect, label: &str, action: Action, primary: bool) {
    let s = if primary {
        Style::default()
            .fg(BG)
            .bg(LIME)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(TEXT).bg(EDGE)
    };
    f.render_widget(Paragraph::new(label).centered().style(s), area);
    a.targets.push((area, action));
}
pub fn draw(f: &mut Frame, a: &mut App) {
    a.targets.clear();
    a.logs_area = Rect::default();
    a.list_area = Rect::default();
    let screen = f.area();
    f.render_widget(Block::default().style(style(TEXT)), screen);
    if screen.width < 80 || screen.height < 32 {
        text(
            f,
            screen.inner(Margin::new(2, 2)),
            "TheBoysLauncher\n\nResize to at least 80 x 32.\nPress q to leave.",
            LIME,
        );
        return;
    }
    let root = split(
        screen,
        Direction::Vertical,
        &[
            Constraint::Length(3),
            Constraint::Min(18),
            Constraint::Length(3),
            Constraint::Length(1),
        ],
    );
    let header = split(
        root[0],
        Direction::Horizontal,
        &[
            Constraint::Length(23),
            Constraint::Min(1),
            Constraint::Length(28),
        ],
    );
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  TBL ", bold(LIME)),
            Span::styled("/ TERMINAL", style(MUTED)),
        ]))
        .block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(style(EDGE)),
        ),
        header[0],
    );
    text(f, header[1], "\n THE BOYS LAUNCHER", MUTED);
    text(
        f,
        header[2],
        if a.preview {
            "\n SAMPLE DATA / PREVIEW"
        } else if a.busy {
            "\n WORKING / KEEP PLAYING"
        } else {
            "\n LOCAL FIRST / READY"
        },
        if a.preview { MUTED } else { LIME },
    );
    let columns = split(
        root[1],
        Direction::Horizontal,
        &[Constraint::Length(22), Constraint::Min(1)],
    );
    sidebar(f, a, columns[0]);
    let main = columns[1].inner(Margin::new(2, 0));
    match a.page {
        0 => home(f, a, main),
        1 => library(f, a, main),
        2 => discover(f, a, main),
        3 => friends(f, a, main),
        _ => settings(f, a, main),
    }
    let status = root[2].inner(Margin::new(1, 0));
    let color = if a.error {
        RED
    } else if a.busy {
        LIME
    } else {
        MUTED
    };
    if let Some(percent) = a.progress {
        f.render_widget(
            Gauge::default()
                .block(panel("TASK"))
                .gauge_style(Style::default().fg(LIME).bg(EDGE))
                .percent(percent.min(100) as u16)
                .label(format!("{}  {}%", clean(&a.status), percent)),
            status,
        );
    } else {
        f.render_widget(
            Paragraph::new(format!(
                " {}{}",
                if a.busy { "*  " } else { "   " },
                clean(&a.status)
            ))
            .style(style(color))
            .block(
                Block::default()
                    .borders(Borders::TOP)
                    .border_style(style(EDGE)),
            ),
            status,
        );
    }
    let footer = split(
        root[3],
        Direction::Horizontal,
        &[Constraint::Min(1), Constraint::Length(22)],
    );
    text(
        f,
        footer[0],
        "  1-5 tabs   j/k move   p play   / search   n new   l login   ? help",
        MUTED,
    );
    button(
        f,
        a,
        footer[1],
        "[ ? help ]  [ q quit ]",
        Action::Help,
        false,
    );
    a.targets.push((
        Rect::new(footer[1].x + 12, footer[1].y, 10, 1),
        Action::Quit,
    ));
    if a.modal.is_some() {
        modal(f, a, screen);
    }
}
fn sidebar(f: &mut Frame, a: &mut App, area: Rect) {
    f.render_widget(
        Block::default()
            .borders(Borders::RIGHT)
            .border_style(style(EDGE))
            .style(Style::default().bg(PANEL)),
        area,
    );
    text(
        f,
        Rect::new(area.x + 2, area.y + 1, 18, 1),
        "WORKSPACE",
        MUTED,
    );
    for (i, name) in PAGES.iter().enumerate() {
        let row = Rect::new(area.x + 1, area.y + 3 + i as u16 * 2, 20, 1);
        let selected = a.page == i;
        f.render_widget(
            Paragraph::new(format!(
                " {} {}  {}",
                if selected { ">" } else { " " },
                i + 1,
                name
            ))
            .style(if selected {
                Style::default()
                    .fg(LIME)
                    .bg(SELECT)
                    .add_modifier(Modifier::BOLD)
            } else {
                style(MUTED)
            }),
            row,
        );
        a.targets.push((row, Action::Page(i)));
    }
    let bottom = area.y + area.height - 8;
    text(f, Rect::new(area.x + 2, bottom, 17, 1), "ACCOUNT", MUTED);
    text(
        f,
        Rect::new(area.x + 2, bottom + 2, 17, 2),
        a.account
            .as_deref()
            .map(clean)
            .unwrap_or_else(|| "Offline session".into()),
        TEXT,
    );
    button(
        f,
        a,
        Rect::new(area.x + 2, bottom + 5, 17, 1),
        if a.auth_url.is_some() {
            "o open browser"
        } else {
            "l Microsoft login"
        },
        Action::Login,
        false,
    );
    text(
        f,
        Rect::new(area.x + 2, bottom + 7, 18, 1),
        "v0.1 / Rust core",
        MUTED,
    );
}
fn title(f: &mut Frame, area: Rect, eyebrow: &str, heading: &str) {
    text(f, Rect::new(area.x, area.y, area.width, 1), eyebrow, LIME);
    f.render_widget(
        Paragraph::new(heading).style(bold(TEXT)),
        Rect::new(area.x, area.y + 2, area.width, 1),
    );
}
fn home(f: &mut Frame, a: &mut App, area: Rect) {
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(5),
            Constraint::Length(4),
            Constraint::Min(7),
            Constraint::Length(6),
        ],
    );
    title(f, rows[0], "PLAY / YOUR SPACE", "A good place to get lost.");
    text(
        f,
        Rect::new(rows[0].x, rows[0].y + 4, rows[0].width, 1),
        "Your worlds, your people, one terminal.",
        MUTED,
    );
    let stats = split(
        rows[1],
        Direction::Horizontal,
        &[
            Constraint::Percentage(34),
            Constraint::Percentage(33),
            Constraint::Percentage(33),
        ],
    );
    for (rect, label, value) in [
        (
            stats[0],
            "LIBRARY",
            format!("{:02} instances", a.profiles.len()),
        ),
        (
            stats[1],
            "SESSION",
            if a.account.is_some() {
                "Microsoft".into()
            } else {
                "Offline".into()
            },
        ),
        (stats[2], "GAMES", format!("{:02} running", a.running.len())),
    ] {
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" ", style(TEXT)),
                Span::styled(value, bold(TEXT)),
            ]))
            .block(panel(label)),
            rect.inner(Margin::new(0, 0)),
        );
    }
    let content = split(
        rows[2],
        Direction::Horizontal,
        &[Constraint::Percentage(65), Constraint::Percentage(35)],
    );
    instance_list(f, a, content[0], "JUMP BACK IN");
    let info = content[1].inner(Margin::new(2, 1));
    text(f, Rect::new(info.x, info.y, info.width, 1), "NEXT UP", LIME);
    text(
        f,
        Rect::new(info.x, info.y + 2, info.width, 3),
        a.profiles
            .get(a.selected)
            .map(|p| clean(&p.name))
            .unwrap_or_else(|| "Your first world".into()),
        TEXT,
    );
    button(
        f,
        a,
        Rect::new(info.x, info.y + 5, info.width.min(22), 1),
        "p  PLAY INSTANCE",
        Action::Play,
        true,
    );
    if info.height > 8 {
        button(
            f,
            a,
            Rect::new(info.x, info.y + 7, info.width.min(22), 1),
            "n  New instance",
            Action::New,
            false,
        );
    }
    activity(f, a, rows[3]);
}
fn instance_list(f: &mut Frame, a: &mut App, area: Rect, label: &str) {
    a.list_area = area.inner(Margin::new(1, 1));
    let items: Vec<ListItem> = a
        .profiles
        .iter()
        .map(|p| {
            let running = a.running.contains(&p.id);
            ListItem::new(vec![
                Line::from(vec![
                    Span::styled(clean(&p.name), bold(TEXT)),
                    Span::styled(if running { "  LIVE" } else { "" }, style(LIME)),
                ]),
                Line::from(Span::styled(
                    format!(
                        "{} / {} / {} MB",
                        p.game_version,
                        loader(&p.loader),
                        p.memory_mb
                    ),
                    style(MUTED),
                )),
            ])
        })
        .collect();
    if items.is_empty() {
        f.render_widget(
            Paragraph::new(
                "\n  No instances yet.\n\n  Press n to create a world, or browse Discover.",
            )
            .style(style(MUTED))
            .block(panel(label)),
            area,
        );
    } else {
        f.render_stateful_widget(
            List::new(items)
                .block(panel(label))
                .highlight_symbol("> ")
                .highlight_style(Style::default().bg(SELECT).fg(LIME)),
            area,
            &mut a.list,
        );
        list_targets(a);
    }
}
fn list_targets(a: &mut App) {
    for row in 0..a.list_area.height / 2 {
        let i = a.list.offset() + row as usize;
        if i >= a.count() {
            break;
        }
        a.targets.push((
            Rect::new(a.list_area.x, a.list_area.y + row * 2, a.list_area.width, 2),
            Action::Select(i),
        ));
    }
}
fn activity(f: &mut Frame, a: &mut App, area: Rect) {
    a.logs_area = area;
    let height = area.height.saturating_sub(2) as usize;
    let end = a.logs.len().saturating_sub(a.log_scroll as usize);
    let start = end.saturating_sub(height);
    let lines: Vec<Line> = a
        .logs
        .iter()
        .skip(start)
        .take(end - start)
        .map(|s| {
            Line::from(vec![
                Span::styled("  . ", style(LIME)),
                Span::styled(clean(s), style(MUTED)),
            ])
        })
        .collect();
    f.render_widget(
        Paragraph::new(lines).block(panel("ACTIVITY / SCROLL TO REVIEW")),
        area,
    );
}
fn library(f: &mut Frame, a: &mut App, area: Rect) {
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(4),
            Constraint::Length(2),
            Constraint::Min(8),
            Constraint::Length(6),
        ],
    );
    title(
        f,
        rows[0],
        "LIBRARY / LOCAL",
        "All your worlds. Nothing in the way.",
    );
    let buttons = split(
        rows[1],
        Direction::Horizontal,
        &[
            Constraint::Length(17),
            Constraint::Length(17),
            Constraint::Length(17),
            Constraint::Min(1),
        ],
    );
    button(
        f,
        a,
        Rect {
            height: 1,
            ..buttons[0]
        },
        "p Play",
        Action::Play,
        true,
    );
    button(
        f,
        a,
        Rect {
            height: 1,
            ..buttons[1]
        },
        "r Prepare",
        Action::Prepare,
        false,
    );
    button(
        f,
        a,
        Rect {
            height: 1,
            ..buttons[2]
        },
        "n New",
        Action::New,
        false,
    );
    button(
        f,
        a,
        Rect {
            height: 1,
            ..buttons[3]
        },
        "x Stop game",
        Action::Stop,
        false,
    );
    let body = split(
        rows[2],
        Direction::Horizontal,
        &[Constraint::Percentage(60), Constraint::Percentage(40)],
    );
    instance_list(f, a, body[0], "INSTANCES");
    f.render_widget(panel("INSPECT"), body[1]);
    let info = body[1].inner(Margin::new(2, 1));
    if let Some(p) = a.profiles.get(a.selected) {
        let detail = format!("{}\n\nMinecraft    {}\nLoader       {}\nMemory       {} MB\n\n{}\n\nPlay prepares missing files.\nDouble-click an instance to play.",
            clean(&p.name), clean(&p.game_version), loader(&p.loader), p.memory_mb,
            if a.running.contains(&p.id) { "RUNNING / x to stop" } else { "STOPPED / p to launch" });
        text(f, info, detail, TEXT);
    } else {
        text(f, info, "A clean slate.\n\nCreate a vanilla instance with n, or install a modpack from Discover.", MUTED);
    }
    activity(f, a, rows[3]);
}
fn discover(f: &mut Frame, a: &mut App, area: Rect) {
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(4),
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Min(8),
        ],
    );
    title(
        f,
        rows[0],
        "DISCOVER / SOMETHING DIFFERENT",
        "Find your next rabbit hole.",
    );
    let search = split(
        rows[1],
        Direction::Horizontal,
        &[Constraint::Min(20), Constraint::Length(14)],
    );
    input(f, search[0], " / SEARCH MODPACKS ", &a.search, a.typing);
    a.targets.push((search[0], Action::SearchFocus));
    button(
        f,
        a,
        Rect::new(search[1].x + 1, search[1].y + 1, 13, 1),
        "Search",
        Action::Search,
        true,
    );
    let providers = split(
        rows[2],
        Direction::Horizontal,
        &[
            Constraint::Length(20),
            Constraint::Length(20),
            Constraint::Min(1),
        ],
    );
    button(
        f,
        a,
        Rect {
            height: 1,
            ..providers[0]
        },
        "m Modrinth",
        Action::Provider(0),
        a.provider == 0,
    );
    button(
        f,
        a,
        Rect {
            height: 1,
            ..providers[1]
        },
        "c CurseForge",
        Action::Provider(1),
        a.provider == 1,
    );
    text(
        f,
        providers[2],
        format!("  {} results", a.hits.len()),
        MUTED,
    );
    let body = split(
        rows[3],
        Direction::Horizontal,
        &[Constraint::Percentage(58), Constraint::Percentage(42)],
    );
    a.list_area = body[0].inner(Margin::new(1, 1));
    if a.hits.is_empty() {
        f.render_widget(Paragraph::new("\n  A whole world of other worlds.\n\n  Press / and search for a pack.\n  Enter searches the selected source.\n\n  CurseForge may need an API key.").style(style(MUTED)).block(panel("MODPACKS")), body[0]);
    } else {
        let items: Vec<ListItem> = a
            .hits
            .iter()
            .map(|h| {
                ListItem::new(vec![
                    Line::from(Span::styled(clean(&h.title), bold(TEXT))),
                    Line::from(Span::styled(
                        format!("{} / {} downloads", clean(&h.author), h.downloads),
                        style(MUTED),
                    )),
                ])
            })
            .collect();
        f.render_stateful_widget(
            List::new(items)
                .block(panel("MODPACKS"))
                .highlight_symbol("> ")
                .highlight_style(Style::default().bg(SELECT).fg(LIME)),
            body[0],
            &mut a.list,
        );
        list_targets(a);
    }
    f.render_widget(panel("PACK DETAILS"), body[1]);
    let detail = body[1].inner(Margin::new(2, 1));
    if let Some(h) = a.hits.get(a.selected) {
        text(
            f,
            Rect::new(detail.x, detail.y, detail.width, 2),
            clean(&h.title),
            LIME,
        );
        text(
            f,
            Rect::new(
                detail.x,
                detail.y + 3,
                detail.width,
                detail.height.saturating_sub(8),
            ),
            format!(
                "{}\n\nby {}\n{}\n{}",
                clean(&h.description),
                clean(&h.author),
                clean(&h.game_versions.join(", ")),
                clean(&h.loaders.join(", "))
            ),
            TEXT,
        );
        button(
            f,
            a,
            Rect::new(detail.x, detail.y + detail.height - 3, detail.width, 1),
            if h.install_available {
                "i Install pack"
            } else {
                "Unavailable"
            },
            Action::Install,
            h.install_available,
        );
    } else {
        text(f, detail, "MODRINTH + CURSEFORGE\n\nSearch, inspect, install.\n\nDownloads, extraction and\nlaunch preparation use the\nsame core as the desktop app.", MUTED);
    }
}
fn friends(f: &mut Frame, a: &mut App, area: Rect) {
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(4),
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(5),
        ],
    );
    title(f, rows[0], "FRIENDS / THE CREW", "Better together.");
    let buttons = split(
        rows[1],
        Direction::Horizontal,
        &[
            Constraint::Length(24),
            Constraint::Length(22),
            Constraint::Min(1),
        ],
    );
    button(
        f,
        a,
        Rect {
            height: 1,
            ..buttons[0]
        },
        "f Refresh friends",
        Action::Friends,
        true,
    );
    button(
        f,
        a,
        Rect {
            height: 1,
            ..buttons[1]
        },
        "l Microsoft login",
        Action::Login,
        false,
    );
    f.render_widget(panel("LAUNCHER.DYLAN.LOL / READ ONLY"), rows[2]);
    let inside = rows[2].inner(Margin::new(3, 2));
    if a.friends.is_empty() {
        text(
            f,
            inside,
            if a.friends_loaded {
                "No friend relationships found.\n\nYour account is connected to the hosted service.\nFriend requests and live presence are not implemented in this TUI."
            } else {
                "Your people belong here.\n\nSign in with Microsoft, then press f to load your existing\nfriend relationships from the hosted launcher service.\n\nNo sample friends. No simulated online status.\n\nFriend requests, names and live presence are not implemented yet."
            },
            MUTED,
        );
    } else {
        let lines: Vec<ListItem> = a
            .friends
            .iter()
            .map(|s| ListItem::new(vec![Line::from(clean(s)), Line::from("")]))
            .collect();
        a.list_area = rows[2].inner(Margin::new(1, 1));
        f.render_stateful_widget(
            List::new(lines)
                .block(panel("RELATIONSHIPS / ACCOUNT IDS"))
                .highlight_style(Style::default().fg(LIME).bg(SELECT)),
            rows[2],
            &mut a.list,
        );
        list_targets(a);
    }
    text(f, rows[3].inner(Margin::new(0, 1)), "Minecraft sign-in is exchanged only with the trusted hosted endpoint.\nThe TUI never creates development sessions or starts a local service.", MUTED);
}
fn settings(f: &mut Frame, a: &mut App, area: Rect) {
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(4),
            Constraint::Min(15),
            Constraint::Length(5),
        ],
    );
    title(
        f,
        rows[0],
        "SETTINGS / MAKE IT YOURS",
        "Small controls. Real changes.",
    );
    let cards = split(
        rows[1],
        Direction::Horizontal,
        &[Constraint::Percentage(58), Constraint::Percentage(42)],
    );
    f.render_widget(panel("LAUNCH DEFAULTS"), cards[0]);
    let card = cards[0].inner(Margin::new(2, 1));
    let labels = [
        "OFFLINE USERNAME",
        "MAXIMUM MEMORY / MB",
        "JAVA EXECUTABLE / BLANK FOR AUTO",
    ];
    for (i, label) in labels.iter().enumerate() {
        let r = Rect::new(card.x, card.y + i as u16 * 4, card.width, 3);
        input(f, r, label, &a.fields[i], a.field == Some(i));
        a.targets.push((r, Action::SettingsField(i)));
    }
    button(
        f,
        a,
        Rect::new(card.x, card.y + 13, card.width.min(22), 1),
        "s Save settings",
        Action::Save,
        true,
    );
    let note = cards[1].inner(Margin::new(3, 1));
    text(f, note, "ONE SHARED CORE\n\nSettings and instances are\nshared with the desktop app.\n\nMemory is a global default.\nExisting instances keep their\nown memory allocation.\n\nJava overrides are advanced.\nLeave blank for auto-detect.\n\nTelemetry is not changed.\n\nClick a field or press e.\nEnter saves. Esc leaves edit.", MUTED);
    if let Some(url) = &a.auth_url {
        text(
            f,
            rows[2],
            format!("Sign-in link (open on this machine)\n{url}"),
            LIME,
        );
    } else {
        text(f, rows[2].inner(Margin::new(0, 1)), "Microsoft PKCE sign-in opens your browser. Callback stays on localhost.\nNo client secret. Tokens stay inside launcher-core storage.", MUTED);
    }
}
fn input(f: &mut Frame, area: Rect, label: &str, value: &Input, focused: bool) {
    let inner = area.inner(Margin::new(1, 1));
    let width = inner.width as usize;
    let offset = value.cursor.saturating_sub(width.saturating_sub(1));
    let visible: String = value.text.chars().skip(offset).collect();
    f.render_widget(
        Paragraph::new(clean(&visible))
            .style(style(TEXT))
            .block(panel(label).border_style(style(if focused { LIME } else { EDGE }))),
        area,
    );
    if focused && inner.width > 0 {
        f.set_cursor_position((
            inner.x + (value.cursor - offset).min(width - 1) as u16,
            inner.y,
        ));
    }
}
fn modal(f: &mut Frame, a: &mut App, screen: Rect) {
    let width = screen.width.saturating_sub(8).min(66);
    let height = if matches!(a.modal, Some(Modal::New { .. })) {
        20
    } else if matches!(a.modal, Some(Modal::Help)) {
        23
    } else {
        13
    };
    let area = Rect::new(
        (screen.width - width) / 2,
        (screen.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, area);
    f.render_widget(
        Block::default()
            .style(style(TEXT))
            .borders(Borders::ALL)
            .border_style(style(LIME)),
        area,
    );
    a.targets.clear();
    let inner = area.inner(Margin::new(3, 1));
    let mut fields_targets = Vec::new();
    match a.modal.as_ref().unwrap() {
        Modal::New { fields, field } => {
            text(f, Rect::new(inner.x, inner.y, inner.width, 1), "NEW VANILLA INSTANCE", LIME);
            for (i, label) in ["NAME", "MINECRAFT VERSION / EXACT ID", "MEMORY / MB"].iter().enumerate() {
                let rect = Rect::new(inner.x, inner.y + 2 + i as u16 * 4, inner.width, 3);
                input(f, rect, label, &fields[i], *field == i);
                fields_targets.push((rect, Action::ModalField(i)));
            }
            text(f, Rect::new(inner.x, inner.y + 14, inner.width, 1), "Tab changes field. Enter creates. Esc cancels.", MUTED);
        }
        Modal::Install(hit) => {
            text(f, inner, format!("INSTALL PACK\n\n{}\n\nThis downloads the pack, game files and Java if needed.\nExisting instances are never overwritten.\n\nMod loaders run third-party code. Install trusted packs.", clean(&hit.title)), TEXT);
        }
        Modal::Help => text(f, inner,
            "THEBOYSLAUNCHER / FIELD GUIDE\n\n1..5 / Tab       Change workspace\nj k / arrows     Select a row\np / Enter        Play selected instance\nr                Prepare / repair selected instance\nx                Stop selected game\nn                New vanilla instance\n/                Focus Discover search\nm / c            Modrinth / CurseForge\ni                Install selected pack (confirmation)\ne / s            Edit / save settings\nl / o            Microsoft login / open sign-in link\nf                Refresh friends (Friends tab)\nR                Refresh library\nq / Ctrl-C       Quit (confirms active work)\n\nMouse clicks select, buttons act, wheel scrolls.\nDouble-click an instance to play.\nHold Shift to select/copy terminal text.", TEXT),
        Modal::Quit => text(f, inner, "LEAVE THE LAUNCHER?\n\nActive downloads will be cancelled.\nGames started by this TUI will be stopped.\n\nEnter confirms. Esc keeps everything running.", TEXT),
    }
    a.targets.extend(fields_targets);
    let buttons = Rect::new(inner.x, area.y + area.height - 3, inner.width, 1);
    let halves = split(
        buttons,
        Direction::Horizontal,
        &[Constraint::Percentage(50), Constraint::Percentage(50)],
    );
    if !matches!(a.modal, Some(Modal::Help)) {
        button(f, a, halves[0], "Enter / Confirm", Action::Submit, true);
    }
    button(f, a, halves[1], "Esc / Close", Action::Close, false);
}
fn loader(value: &shared::ModLoader) -> &'static str {
    match value {
        shared::ModLoader::Vanilla => "Vanilla",
        shared::ModLoader::Fabric => "Fabric",
        shared::ModLoader::Quilt => "Quilt",
        shared::ModLoader::Forge => "Forge",
        shared::ModLoader::Neoforge => "NeoForge",
    }
}
