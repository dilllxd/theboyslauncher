use crate::app::{clean, Action, App, Input, Modal, PAGES};
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Gauge, List, ListItem, Paragraph, Wrap},
    Frame,
};

pub const BG: Color = Color::Rgb(14, 18, 20);
const PANEL: Color = Color::Rgb(20, 26, 28);
const EDGE: Color = Color::Rgb(53, 65, 62);
const TEXT: Color = Color::Rgb(225, 233, 227);
const MUTED: Color = Color::Rgb(144, 161, 153);
const LIME: Color = Color::Rgb(195, 242, 107);
const SELECT: Color = Color::Rgb(39, 55, 43);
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
        .border_type(BorderType::Rounded)
        .border_style(style(EDGE))
        .style(style(TEXT))
}
fn button(f: &mut Frame, a: &mut App, area: Rect, label: &str, action: Action, primary: bool) {
    if area.is_empty() {
        return;
    }
    let color = if primary { LIME } else { TEXT };
    let mut widget = Paragraph::new(label).centered().style(
        Style::default()
            .fg(color)
            .bg(if primary { SELECT } else { PANEL })
            .add_modifier(Modifier::BOLD),
    );
    if area.height >= 3 {
        widget = widget.block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if primary { LIME } else { EDGE })),
        );
    }
    f.render_widget(widget, area);
    a.targets.push((area, action));
}
fn heading(f: &mut Frame, area: Rect, title: &str, subtitle: &str) {
    f.render_widget(
        Paragraph::new(title).style(bold(TEXT)),
        Rect::new(area.x, area.y, area.width, 1),
    );
    if area.height > 1 {
        text(
            f,
            Rect::new(area.x, area.y + 1, area.width, 1),
            subtitle,
            MUTED,
        );
    }
}
pub fn draw(f: &mut Frame, a: &mut App) {
    a.targets.clear();
    a.logs_area = Rect::default();
    a.list_area = Rect::default();
    let screen = f.area();
    f.render_widget(Block::default().style(style(TEXT)), screen);
    if screen.width < 64 || screen.height < 22 {
        text(f, screen.inner(Margin::new(1, 1)), "The Boys Launcher\n\nMake this window a little larger.\nRecommended size is 120 wide by 36 tall.", LIME);
        if screen.height > 0 {
            button(
                f,
                a,
                Rect::new(screen.x, screen.bottom() - 1, screen.width, 1),
                "Close launcher",
                Action::Quit,
                false,
            );
        }
        return;
    }
    let rows = split(
        screen,
        Direction::Vertical,
        &[
            Constraint::Length(3),
            Constraint::Min(12),
            Constraint::Length(2),
            Constraint::Length(3),
        ],
    );
    let header = split(
        rows[0],
        Direction::Horizontal,
        &[Constraint::Min(1), Constraint::Length(25)],
    );
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  THE BOYS ", bold(LIME)),
            Span::styled("LAUNCHER", bold(TEXT)),
        ]))
        .block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(style(EDGE)),
        ),
        header[0],
    );
    text(
        f,
        header[1],
        if a.preview {
            " SAMPLE DATA / PREVIEW"
        } else {
            " Minecraft, made simple."
        },
        MUTED,
    );
    let main = if screen.width >= 100 {
        let cols = split(
            rows[1],
            Direction::Horizontal,
            &[Constraint::Length(22), Constraint::Min(1)],
        );
        sidebar(f, a, cols[0]);
        cols[1].inner(Margin::new(2, 0))
    } else {
        let parts = split(
            rows[1],
            Direction::Vertical,
            &[Constraint::Length(3), Constraint::Min(1)],
        );
        let tabs = split(
            parts[0],
            Direction::Horizontal,
            &[Constraint::Percentage(25); 4],
        );
        for (i, name) in PAGES.iter().enumerate() {
            button(f, a, tabs[i], name, Action::Page(i), i == a.page);
        }
        parts[1].inner(Margin::new(1, 0))
    };
    match a.page {
        0 => home(f, a, main),
        1 => library(f, a, main),
        2 => discover(f, a, main),
        _ => settings(f, a, main),
    }
    let status = rows[2].inner(Margin::new(2, 0));
    let color = if a.error {
        RED
    } else if a.busy {
        LIME
    } else {
        MUTED
    };
    text(
        f,
        Rect::new(status.x, status.y, status.width, 1),
        clean(&a.status),
        color,
    );
    if let Some(percent) = a.progress {
        f.render_widget(
            Gauge::default()
                .gauge_style(Style::default().fg(LIME).bg(EDGE))
                .percent(percent.min(100) as u16)
                .label(format!("{percent}%")),
            Rect::new(status.x, status.y + 1, status.width, 1),
        );
    }
    let footer = split(
        rows[3],
        Direction::Horizontal,
        &[
            Constraint::Min(1),
            Constraint::Length(12),
            Constraint::Length(12),
        ],
    );
    text(
        f,
        footer[0].inner(Margin::new(2, 1)),
        if a.busy {
            "Working in the background. You can still look around."
        } else {
            "Click a button to get started."
        },
        MUTED,
    );
    button(f, a, footer[1], "Help", Action::Help, false);
    button(f, a, footer[2], "Quit", Action::Quit, false);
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
    for (i, name) in PAGES.iter().enumerate() {
        button(
            f,
            a,
            Rect::new(area.x + 1, area.y + 1 + i as u16 * 3, 20, 3),
            name,
            Action::Page(i),
            i == a.page,
        );
    }
    if area.height >= 20 {
        let y = area.bottom() - 6;
        text(
            f,
            Rect::new(area.x + 2, y, 18, 2),
            a.account
                .as_deref()
                .map(clean)
                .unwrap_or_else(|| "Not signed in".into()),
            MUTED,
        );
        button(
            f,
            a,
            Rect::new(area.x + 1, y + 2, 20, 3),
            if a.auth_url.is_some() {
                "Open sign-in"
            } else if a.account.is_some() {
                "Sign in again"
            } else {
                "Sign in"
            },
            Action::Login,
            false,
        );
    }
}
fn home(f: &mut Frame, a: &mut App, area: Rect) {
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(3),
            Constraint::Length(5),
            Constraint::Min(4),
        ],
    );
    heading(
        f,
        rows[0],
        "Let's play.",
        "Sign in, find something good, and make it your world.",
    );
    let cards = split(
        rows[1],
        Direction::Horizontal,
        &[
            Constraint::Percentage(33),
            Constraint::Percentage(34),
            Constraint::Percentage(33),
        ],
    );
    let steps = [
        (
            "1  Your account",
            if a.account.is_some() {
                "Account connected"
            } else {
                "Sign in with Microsoft"
            },
            Action::Login,
        ),
        ("2  Pick a pack", "Find modpacks", Action::Page(2)),
        ("3  Make it yours", "Play your world", Action::Page(1)),
    ];
    for (rect, (label, value, action)) in cards.into_iter().zip(steps) {
        text(
            f,
            Rect::new(rect.x + 1, rect.y, rect.width.saturating_sub(2), 1),
            label,
            MUTED,
        );
        button(
            f,
            a,
            Rect::new(rect.x, rect.y + 1, rect.width.saturating_sub(1), 3),
            value,
            action,
            a.account.is_none() && label.starts_with('1'),
        );
    }
    let parts = if rows[2].width >= 70 {
        split(
            rows[2],
            Direction::Horizontal,
            &[Constraint::Percentage(62), Constraint::Percentage(38)],
        )
    } else {
        split(
            rows[2],
            Direction::Vertical,
            &[Constraint::Min(3), Constraint::Length(3)],
        )
    };
    instance_list(f, a, parts[0], "Your worlds");
    if parts[1].height >= 7 {
        let inner = parts[1].inner(Margin::new(2, 1));
        heading(
            f,
            inner,
            &a.profiles
                .get(a.selected)
                .map(|p| clean(&p.name))
                .unwrap_or_else(|| "A world of your own".into()),
            if a.profiles.is_empty() {
                "Start fresh or install a pack."
            } else {
                "Ready when you are."
            },
        );
        button(
            f,
            a,
            Rect::new(inner.x, inner.y + 3, inner.width, 3),
            if a.profiles.is_empty() {
                "Create a world"
            } else {
                "Play"
            },
            if a.profiles.is_empty() {
                Action::New
            } else {
                Action::Play
            },
            true,
        );
        if inner.height >= 10 {
            button(
                f,
                a,
                Rect::new(inner.x, inner.y + 7, inner.width, 3),
                "Create a world",
                Action::New,
                false,
            );
        }
    } else {
        button(
            f,
            a,
            parts[1],
            if a.profiles.is_empty() {
                "Create a world"
            } else {
                "Play selected world"
            },
            if a.profiles.is_empty() {
                Action::New
            } else {
                Action::Play
            },
            true,
        );
    }
}
fn instance_list(f: &mut Frame, a: &mut App, area: Rect, label: &str) {
    a.list_area = area.inner(Margin::new(1, 1));
    let items: Vec<ListItem> = a
        .profiles
        .iter()
        .map(|p| {
            ListItem::new(vec![
                Line::from(vec![
                    Span::styled(clean(&p.name), bold(TEXT)),
                    Span::styled(
                        if a.running.contains(&p.id) {
                            "  Playing"
                        } else {
                            ""
                        },
                        style(LIME),
                    ),
                ]),
                Line::from(Span::styled(
                    format!(
                        "Minecraft {}  /  {}  /  {} MB",
                        clean(&p.game_version),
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
            Paragraph::new("\n  No worlds yet.\n\n  Find a modpack, or create a world.")
                .style(style(MUTED))
                .block(panel(label)),
            area,
        );
    } else {
        f.render_stateful_widget(
            List::new(items)
                .block(panel(label))
                .highlight_symbol("  ")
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
        .map(|s| Line::from(Span::styled(format!("  {}", clean(s)), style(MUTED))))
        .collect();
    f.render_widget(Paragraph::new(lines).block(panel("Recent activity")), area);
}
fn library(f: &mut Frame, a: &mut App, area: Rect) {
    let activity_height = if area.height >= 23 { 5 } else { 0 };
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(3),
            Constraint::Length(4),
            Constraint::Min(3),
            Constraint::Length(activity_height),
        ],
    );
    heading(
        f,
        rows[0],
        "Your library",
        "Pick a world, then click Play. Double-click works too.",
    );
    let buttons = split(
        rows[1],
        Direction::Horizontal,
        &[Constraint::Percentage(25); 4],
    );
    for (rect, (label, action, primary)) in buttons.iter().zip([
        ("Play", Action::Play, true),
        ("Check files", Action::Prepare, false),
        ("Create world", Action::New, false),
        ("Stop game", Action::Stop, false),
    ]) {
        button(
            f,
            a,
            Rect::new(rect.x, rect.y, rect.width.saturating_sub(1), 3),
            label,
            action,
            primary,
        );
    }
    let body = if area.width >= 70 {
        split(
            rows[2],
            Direction::Horizontal,
            &[Constraint::Percentage(62), Constraint::Percentage(38)],
        )
    } else {
        vec![rows[2]]
    };
    instance_list(f, a, body[0], "Installed worlds");
    if body.len() > 1 {
        f.render_widget(panel("About this world"), body[1]);
        let info = body[1].inner(Margin::new(2, 1));
        if let Some(p) = a.profiles.get(a.selected) {
            text(f, info, format!("{}\n\nMinecraft {}\n{}\n{} MB of memory\n\n{}\n\nMissing files are downloaded\nautomatically when you play.",
                clean(&p.name), clean(&p.game_version), loader(&p.loader), p.memory_mb,
                if a.running.contains(&p.id) { "Playing now" } else { "Not running" }), TEXT);
        } else {
            text(
                f,
                info,
                "Nothing installed yet.\n\nCreate a regular Minecraft world, or find a modpack.",
                MUTED,
            );
        }
    }
    if activity_height > 0 {
        activity(f, a, rows[3]);
    }
}
fn discover(f: &mut Frame, a: &mut App, area: Rect) {
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(4),
            Constraint::Min(3),
        ],
    );
    heading(
        f,
        rows[0],
        "Find your next world",
        "Search for a modpack, choose one, and click Install.",
    );
    let search = split(
        rows[1],
        Direction::Horizontal,
        &[Constraint::Min(20), Constraint::Length(14)],
    );
    input(f, search[0], "Search modpacks", &a.search, a.typing);
    a.targets.push((search[0], Action::SearchFocus));
    button(f, a, search[1], "Search", Action::Search, true);
    let providers = split(
        rows[2],
        Direction::Horizontal,
        &[
            Constraint::Length(18),
            Constraint::Length(18),
            Constraint::Min(1),
        ],
    );
    button(
        f,
        a,
        Rect {
            height: 3,
            ..providers[0]
        },
        "Modrinth",
        Action::Provider(0),
        a.provider == 0,
    );
    button(
        f,
        a,
        Rect {
            height: 3,
            ..providers[1]
        },
        "CurseForge",
        Action::Provider(1),
        a.provider == 1,
    );
    text(
        f,
        providers[2].inner(Margin::new(1, 1)),
        format!("{} packs", a.hits.len()),
        MUTED,
    );
    let body = if area.width >= 70 {
        split(
            rows[3],
            Direction::Horizontal,
            &[Constraint::Percentage(58), Constraint::Percentage(42)],
        )
    } else {
        vec![rows[3]]
    };
    // Narrow windows keep the list usable and offer an obvious Install button.
    let list = if body.len() == 1 {
        split(
            body[0],
            Direction::Vertical,
            &[Constraint::Min(1), Constraint::Length(3)],
        )
    } else {
        vec![body[0]]
    };
    a.list_area = list[0].inner(Margin::new(1, 1));
    if a.hits.is_empty() {
        f.render_widget(
            Paragraph::new(
                "\n  What would you like to play?\n\n  Click the search box above to begin.",
            )
            .style(style(MUTED))
            .block(panel("Modpacks")),
            list[0],
        );
    } else {
        let items: Vec<ListItem> = a
            .hits
            .iter()
            .map(|h| {
                ListItem::new(vec![
                    Line::from(Span::styled(clean(&h.title), bold(TEXT))),
                    Line::from(Span::styled(
                        format!("By {}  /  {}", clean(&h.author), downloads(h.downloads)),
                        style(MUTED),
                    )),
                ])
            })
            .collect();
        f.render_stateful_widget(
            List::new(items)
                .block(panel("Modpacks"))
                .highlight_symbol("  ")
                .highlight_style(Style::default().bg(SELECT).fg(LIME)),
            list[0],
            &mut a.list,
        );
        list_targets(a);
    }
    if body.len() > 1 {
        f.render_widget(panel("About this pack"), body[1]);
        let detail = body[1].inner(Margin::new(2, 1));
        if let Some(h) = a.hits.get(a.selected) {
            text(
                f,
                Rect::new(
                    detail.x,
                    detail.y,
                    detail.width,
                    detail.height.saturating_sub(4),
                ),
                format!(
                    "{}\n\n{}\n\nBy {}\nMinecraft {}\n{}",
                    clean(&h.title),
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
                Rect::new(detail.x, detail.bottom().saturating_sub(3), detail.width, 3),
                if h.install_available {
                    "Install pack"
                } else {
                    "Not available"
                },
                Action::Install,
                h.install_available,
            );
        } else {
            text(f, detail, "Something for everyone.\n\nBrowse packs from Modrinth or CurseForge.\n\nInstalling a pack adds a new world to your library.", MUTED);
        }
    } else {
        button(
            f,
            a,
            list[1],
            "Install selected pack",
            Action::Install,
            true,
        );
    }
}
fn settings(f: &mut Frame, a: &mut App, area: Rect) {
    let rows = split(
        area,
        Direction::Vertical,
        &[
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(4),
        ],
    );
    heading(
        f,
        rows[0],
        "Settings",
        "A few defaults. Most people can leave these alone.",
    );
    let cards = if area.width >= 70 {
        split(
            rows[1],
            Direction::Horizontal,
            &[Constraint::Percentage(60), Constraint::Percentage(40)],
        )
    } else {
        vec![rows[1]]
    };
    let card = cards[0];
    let compact = card.height < 15;
    for (i, label) in [
        "Offline player name",
        "Memory for new worlds (MB)",
        "Java location (optional)",
    ]
    .iter()
    .enumerate()
    {
        let r = Rect::new(
            card.x,
            card.y + i as u16 * if compact { 3 } else { 4 },
            card.width.saturating_sub(1),
            3,
        );
        input(f, r, label, &a.fields[i], a.field == Some(i));
        a.targets.push((r, Action::SettingsField(i)));
    }
    if cards.len() > 1 {
        text(f, cards[1].inner(Margin::new(2, 1)),
            "Your Microsoft account\n\nSigning in lets you play with your Minecraft account.\n\nMemory changes apply to new worlds.\n\nLeave Java location blank to find it automatically.", MUTED);
    }
    let buttons = split(
        rows[2],
        Direction::Horizontal,
        &[Constraint::Percentage(50); 2],
    );
    button(
        f,
        a,
        Rect {
            height: 3,
            ..buttons[0]
        },
        "Save changes",
        Action::Save,
        true,
    );
    button(
        f,
        a,
        Rect {
            height: 3,
            ..buttons[1]
        },
        if a.auth_url.is_some() {
            "Open sign-in"
        } else {
            "Sign in with Microsoft"
        },
        Action::Login,
        false,
    );
    if let Some(url) = &a.auth_url {
        // Keep the fallback link accessible without ever displaying tokens.
        let popup = Rect::new(
            area.x,
            area.y + 3,
            area.width,
            area.height.saturating_sub(7),
        );
        f.render_widget(Clear, popup);
        text(f, popup, format!("Finish signing in in your browser.\n\nIf it did not open, click Open sign-in.\nOr open this link on this computer.\n\n{url}"), LIME);
        a.targets.retain(|(r, _)| !r.intersects(popup));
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
    if focused && inner.width > 0 && inner.height > 0 {
        f.set_cursor_position((
            inner.x + (value.cursor - offset).min(width - 1) as u16,
            inner.y,
        ));
    }
}
fn modal(f: &mut Frame, a: &mut App, screen: Rect) {
    let width = screen.width.saturating_sub(4).min(68);
    let wanted_height = if matches!(a.modal, Some(Modal::New { .. })) {
        20
    } else if matches!(a.modal, Some(Modal::Help)) {
        22
    } else {
        15
    };
    let height = wanted_height.min(screen.height);
    let area = Rect::new(
        (screen.width - width) / 2,
        (screen.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, area);
    f.render_widget(panel("").border_style(style(LIME)), area);
    a.targets.clear();
    let inner = area.inner(Margin::new(2, 1));
    let mut fields_targets = Vec::new();
    match a.modal.as_ref().unwrap() {
        Modal::New { fields, field } => {
            text(f, Rect::new(inner.x, inner.y, inner.width, 1), "Create a Minecraft world", LIME);
            for (i, label) in ["World name", "Minecraft version (blank for latest)", "Memory (MB)"].iter().enumerate() {
                let rect = Rect::new(inner.x, inner.y + 2 + i as u16 * 4, inner.width, 3);
                input(f, rect, label, &fields[i], *field == i);
                fields_targets.push((rect, Action::ModalField(i)));
            }
        }
        Modal::Install(hit) => text(f, inner,
            format!("Install {}?\n\nWe'll download the pack and everything it needs.\nYour existing worlds will not be changed.\n\nPacks contain code made by other people.\nOnly install packs you trust.", clean(&hit.title)), TEXT),
        Modal::Help => text(f, inner,
            "Make yourself at home\n\nClick a page on the left (or across the top).\nClick a world to select it, then click Play.\nDouble-click a world to play right away.\nScroll the wheel to move through a list.\nClick a text box to type.\n\nOptional keyboard shortcuts\n1..4 or Tab     Change page\nArrow keys      Choose a world or pack\nEnter / p       Play a world\n/ then Enter    Search for packs\nn               Create a world\nEscape          Close a dialog or leave a text box\n?               Open this help\nq               Quit", TEXT),
        Modal::Quit => text(f, inner,
            "Close the launcher?\n\nDownloads in progress will be cancelled.\nGames opened by this launcher will be stopped.\n\nChoose Stay to keep playing.", TEXT),
    }
    a.targets.extend(fields_targets);
    let buttons = Rect::new(inner.x, area.bottom() - 4, inner.width, 3);
    let halves = split(
        buttons,
        Direction::Horizontal,
        &[Constraint::Percentage(50); 2],
    );
    if !matches!(a.modal, Some(Modal::Help)) {
        let label = match a.modal {
            Some(Modal::New { .. }) => "Create world",
            Some(Modal::Install(_)) => "Install pack",
            _ => "Close launcher",
        };
        button(f, a, halves[0], label, Action::Submit, true);
    }
    button(
        f,
        a,
        halves[1],
        if matches!(a.modal, Some(Modal::Quit)) {
            "Stay"
        } else {
            "Close"
        },
        Action::Close,
        false,
    );
}
fn downloads(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M downloads", n as f64 / 1_000_000.)
    } else if n >= 1_000 {
        format!("{:.0}K downloads", n as f64 / 1_000.)
    } else {
        format!("{n} downloads")
    }
}
fn loader(value: &shared::ModLoader) -> &'static str {
    match value {
        shared::ModLoader::Vanilla => "Standard Minecraft",
        shared::ModLoader::Fabric => "Fabric",
        shared::ModLoader::Quilt => "Quilt",
        shared::ModLoader::Forge => "Forge",
        shared::ModLoader::Neoforge => "NeoForge",
    }
}
