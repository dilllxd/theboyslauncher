use crate::{
    app::{Action, App, Input, Modal},
    ui,
};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::{backend::TestBackend, Terminal};

fn key(a: &mut App, code: KeyCode) {
    a.event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}
fn mouse(a: &mut App, kind: MouseEventKind, x: u16, y: u16) {
    a.event(Event::Mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    }));
}
fn render(a: &mut App, width: u16, height: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
    t.draw(|f| ui::draw(f, a)).unwrap();
    t.backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect()
}
#[test]
fn all_tabs_render_real_widgets_and_disclose_preview() {
    let mut a = App::preview();
    for (page, expected) in [
        "A good place",
        "All your worlds",
        "Find your next",
        "Better together",
        "Small controls",
    ]
    .iter()
    .enumerate()
    {
        a.action(Action::Page(page));
        let content = render(&mut a, 120, 36);
        assert!(content.contains(expected), "tab {page}");
        assert!(content.contains("SAMPLE DATA / PREVIEW"));
        assert!(!a.targets.is_empty());
    }
}
#[test]
fn tiny_and_minimum_terminals_never_panic() {
    let mut a = App::preview();
    for (w, h) in [(0, 0), (1, 1), (40, 12), (80, 32), (120, 36), (160, 48)] {
        for page in 0..5 {
            a.action(Action::Page(page));
            render(&mut a, w, h);
        }
    }
}
#[test]
fn keyboard_tabs_and_selection_are_bounded() {
    let mut a = App::preview();
    key(&mut a, KeyCode::Char('2'));
    for _ in 0..20 {
        key(&mut a, KeyCode::Char('j'));
    }
    assert_eq!(a.selected, a.profiles.len() - 1);
    key(&mut a, KeyCode::Home);
    assert_eq!(a.selected, 0);
    key(&mut a, KeyCode::BackTab);
    assert_eq!(a.page, 0);
    key(&mut a, KeyCode::BackTab);
    assert_eq!(a.page, 4);
}
#[test]
fn mouse_tabs_rows_play_and_double_click() {
    let mut a = App::preview();
    render(&mut a, 120, 36);
    let tab = a
        .targets
        .iter()
        .find(|(_, v)| *v == Action::Page(1))
        .unwrap()
        .0;
    mouse(
        &mut a,
        MouseEventKind::Down(MouseButton::Left),
        tab.x,
        tab.y,
    );
    assert_eq!(a.page, 1);
    render(&mut a, 120, 36);
    let row = a
        .targets
        .iter()
        .find(|(_, v)| *v == Action::Select(2))
        .unwrap()
        .0;
    mouse(
        &mut a,
        MouseEventKind::Down(MouseButton::Left),
        row.x,
        row.y,
    );
    assert_eq!(a.selected, 2);
    mouse(
        &mut a,
        MouseEventKind::Down(MouseButton::Left),
        row.x,
        row.y,
    );
    assert!(a.status.contains("Preview only"));
    let play = a
        .targets
        .iter()
        .find(|(_, v)| *v == Action::Play)
        .unwrap()
        .0;
    mouse(
        &mut a,
        MouseEventKind::Down(MouseButton::Left),
        play.x,
        play.y,
    );
    assert!(a.status.contains("Preview only"));
}
#[test]
fn mouse_wheel_scrolls_lists_and_activity_separately() {
    let mut a = App::preview();
    render(&mut a, 120, 36);
    let r = a.list_area;
    mouse(&mut a, MouseEventKind::ScrollDown, r.x, r.y);
    assert_eq!(a.selected, 1);
    let r = a.logs_area;
    mouse(&mut a, MouseEventKind::ScrollUp, r.x, r.y);
    assert!(a.log_scroll > 0);
    mouse(&mut a, MouseEventKind::ScrollDown, r.x, r.y);
    assert_eq!(a.log_scroll, 0);
}
#[test]
fn list_click_targets_follow_scroll_offset() {
    let mut a = App::preview();
    a.action(Action::Page(1));
    for i in 0..30 {
        let mut p = a.profiles[0].clone();
        p.id = format!("id{i}");
        a.profiles.push(p);
    }
    key(&mut a, KeyCode::End);
    render(&mut a, 120, 36);
    assert!(a.list.offset() > 0);
    let first = a
        .targets
        .iter()
        .find_map(|(_, v)| {
            if let Action::Select(i) = v {
                Some(*i)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(first, a.list.offset());
}
#[test]
fn modal_captures_mouse_instead_of_background() {
    let mut a = App::preview();
    a.action(Action::New);
    render(&mut a, 120, 36);
    assert!(a
        .targets
        .iter()
        .all(|(_, v)| matches!(v, Action::Submit | Action::Close | Action::ModalField(_))));
    let field = a
        .targets
        .iter()
        .find(|(_, v)| *v == Action::ModalField(1))
        .unwrap()
        .0;
    mouse(
        &mut a,
        MouseEventKind::Down(MouseButton::Left),
        field.x,
        field.y,
    );
    assert!(matches!(a.modal, Some(Modal::New { field: 1, .. })));
    key(&mut a, KeyCode::Esc);
    assert!(a.modal.is_none());
}
#[test]
fn unicode_editing_and_control_filtering() {
    let mut input = Input::new("café");
    input.key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    input.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    assert_eq!(input.text, "caé");
    input.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert!(input.text.is_empty());
    assert_eq!(input.cursor, 0);
    assert_eq!(
        crate::app::clean("hi\u{1b}\n\u{202e}bad"),
        "hi[bad".replace('[', "")
    );
}
#[test]
fn paste_targets_search_modal_and_settings_and_is_bounded() {
    let mut a = App::preview();
    a.action(Action::Page(2));
    a.action(Action::SearchFocus);
    a.event(Event::Paste("héllo\n".into()));
    assert_eq!(a.search.text, "héllo");
    a.action(Action::Page(4));
    a.action(Action::SettingsField(0));
    a.fields[0] = Input::default();
    a.event(Event::Paste("newname".into()));
    assert_eq!(a.fields[0].text, "newname");
    a.action(Action::New);
    a.event(Event::Paste("z".repeat(900)));
    match a.modal {
        Some(Modal::New { fields, .. }) => assert_eq!(fields[0].text.chars().count(), 512),
        _ => panic!(),
    }
}
#[test]
fn settings_validation_preserves_other_preferences() {
    let mut a = App::preview();
    a.action(Action::Page(4));
    a.fields[1] = Input::new("0");
    a.action(Action::Save);
    assert!(a.error);
    assert!(a.status.contains("Memory"));
    a.fields[1] = Input::new("8192");
    a.action(Action::Save);
    assert!(a.status.contains("Preview only"));
}
#[test]
fn new_instance_validation_keeps_modal_open() {
    let mut a = App::preview();
    a.action(Action::New);
    if let Some(Modal::New { fields, .. }) = &mut a.modal {
        fields[2] = Input::new("oops");
    }
    a.action(Action::Submit);
    assert!(a.modal.is_some());
    assert!(a.error);
}
#[test]
fn quit_confirms_active_work_and_escape_cancels() {
    let mut a = App::preview();
    a.busy = true;
    key(&mut a, KeyCode::Char('q'));
    assert!(matches!(a.modal, Some(Modal::Quit)));
    assert!(!a.quit);
    key(&mut a, KeyCode::Esc);
    assert!(a.modal.is_none());
    key(&mut a, KeyCode::Char('q'));
    key(&mut a, KeyCode::Enter);
    assert!(a.quit);
}
#[test]
fn friends_never_fakes_presence() {
    let mut a = App::preview();
    a.action(Action::Page(3));
    let text = render(&mut a, 120, 36);
    assert!(text.contains("No simulated online status"));
    assert!(a.friends.is_empty());
}
#[test]
fn all_dialogs_render_at_minimum_size() {
    let mut a = App::preview();
    for modal in [Modal::Help, Modal::Quit, Modal::Install(a.hits[0].clone())] {
        a.modal = Some(modal);
        render(&mut a, 80, 32);
    }
    a.action(Action::New);
    render(&mut a, 80, 32);
}
