//! Microsoft account switcher: sidebar footer, popover, and cached player heads.
use super::*;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};
use uuid::Uuid;

const HEAD_MAX_BYTES: usize = 64 * 1024;
const HEAD_STALE_SECS: u64 = 7 * 24 * 3600;
const GRID: usize = 8;
const HEAD_MAX_SIDE: u32 = 512;

#[derive(Clone, Debug, PartialEq)]
pub struct AccountView {
    pub id: String,
    pub name: String,
    pub active: bool,
    /// 8x8 head pixels (0xRRGGBB), None until a head is cached.
    pub head: Option<Vec<u32>>,
}

#[derive(Clone, Debug)]
pub enum Op {
    Toggle,
    Switch(String),
    AskRemove(String),
    CancelRemove,
    ConfirmRemove,
    Add,
}

#[derive(Default)]
pub struct State {
    pub accounts: Vec<AccountView>,
    pub open: bool,
    pub confirm: Option<String>,
    /// Set when an outside mouse-down closed the menu, so the same click cannot reopen it.
    pub closed_at: Option<std::time::Instant>,
}

pub fn head_dir(cache_dir: &Path) -> PathBuf {
    cache_dir.join("heads")
}

fn head_path(cache_dir: &Path, uuid: Uuid) -> PathBuf {
    head_dir(cache_dir).join(format!("{}.png", uuid.simple()))
}

/// Only well-formed UUIDs and Minecraft-valid names ever reach the URL.
pub fn head_urls(uuid: Uuid, name: &str) -> Vec<String> {
    let mut urls = vec![format!("https://minotar.net/helm/{}/64", uuid.simple())];
    if (3..=16).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        urls.push(format!("https://minotar.net/helm/{name}/64"));
    }
    urls
}

pub fn decode_head(bytes: &[u8]) -> Option<Vec<u32>> {
    if bytes.len() > HEAD_MAX_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    // Check IHDR dimensions before any decoder allocation (PNG bombs).
    let dim = |i: usize| u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    if bytes.len() < 33 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let (w, h) = (dim(16), dim(20));
    if w != h || w < GRID as u32 || w > HEAD_MAX_SIDE {
        return None;
    }
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(HEAD_MAX_SIDE);
    limits.max_image_height = Some(HEAD_MAX_SIDE);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.to_rgba8();
    if image.dimensions() != (w, h) {
        return None;
    }
    let cell = w / GRID as u32;
    let mut out = Vec::with_capacity(GRID * GRID);
    for y in 0..GRID as u32 {
        for x in 0..GRID as u32 {
            let p = image.get_pixel(x * cell + cell / 2, y * cell + cell / 2).0;
            // Transparent helmet corners fall back to the stone panel.
            out.push(if p[3] < 128 {
                theme::PANEL
            } else {
                (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32
            });
        }
    }
    Some(out)
}

pub fn views(cache_dir: &Path, list: &[StoredMinecraftAccountSummary]) -> Vec<AccountView> {
    list.iter()
        .map(|a| AccountView {
            id: a.account_id.clone(),
            name: a.username.clone(),
            active: a.active,
            head: std::fs::read(head_path(cache_dir, a.uuid))
                .ok()
                .and_then(|b| decode_head(&b)),
        })
        .collect()
}

fn attempted() -> &'static Mutex<HashSet<Uuid>> {
    static SET: OnceLock<Mutex<HashSet<Uuid>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

fn needs_fetch(cache_dir: &Path, uuid: Uuid) -> bool {
    match std::fs::metadata(head_path(cache_dir, uuid)).and_then(|m| m.modified()) {
        Ok(t) => t
            .elapsed()
            .map(|e| e.as_secs() > HEAD_STALE_SECS)
            .unwrap_or(false),
        Err(_) => true,
    }
}

impl State {
    // Downloads can finish after an account switch, rename or removal.
    pub fn apply_heads(&mut self, heads: Vec<(String, Vec<u32>)>) {
        for (id, pixels) in heads {
            if let Some(account) = self.accounts.iter_mut().find(|a| a.id == id) {
                account.head = Some(pixels);
            }
        }
    }
}

/// Return just the new pixels. The account list may have changed during the fetch.
pub async fn fetch_heads(
    cache_dir: &Path,
    list: &[StoredMinecraftAccountSummary],
) -> Vec<(String, Vec<u32>)> {
    let todo: Vec<_> = list
        .iter()
        .filter(|a| needs_fetch(cache_dir, a.uuid))
        .filter(|a| {
            attempted()
                .lock()
                .map(|mut s| s.insert(a.uuid))
                .unwrap_or(false)
        })
        .collect();
    if todo.is_empty() {
        return Vec::new();
    }
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
    else {
        return Vec::new();
    };
    let _ = std::fs::create_dir_all(head_dir(cache_dir));
    let mut changed = Vec::new();
    for a in todo {
        for url in head_urls(a.uuid, &a.username) {
            let Ok(response) = client.get(&url).send().await else {
                continue;
            };
            if !response.status().is_success()
                || response
                    .content_length()
                    .is_some_and(|n| n as usize > HEAD_MAX_BYTES)
            {
                continue;
            }
            let Ok(bytes) = response.bytes().await else {
                continue;
            };
            let Some(pixels) = decode_head(&bytes) else {
                continue;
            };
            let path = head_path(cache_dir, a.uuid);
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                changed.push((a.account_id.clone(), pixels));
                break;
            }
        }
    }
    changed
}

fn initials(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into())
}

fn head(account: &AccountView, size: f32) -> Div {
    let frame = div()
        .size(px(size))
        .flex_shrink_0()
        .overflow_hidden()
        .rounded_sm();
    match &account.head {
        Some(pixels) => {
            let mut col = frame.flex().flex_col();
            for row in pixels.chunks(GRID) {
                let mut r = div().flex().flex_1();
                for p in row {
                    r = r.child(div().flex_1().h_full().bg(rgb(*p)));
                }
                col = col.child(r);
            }
            col
        }
        None => frame
            .bg(rgb(0x333333))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(MUTED))
            .child(initials(&account.name)),
    }
}

impl Desktop {
    pub(super) fn account_op(&mut self, op: Op, window: &mut Window, cx: &mut Context<Self>) {
        match op {
            Op::Toggle => {
                self.switcher.open = !self.switcher.open;
                self.switcher.confirm = None;
            }
            Op::Switch(id) => {
                self.switcher.open = false;
                self.switcher.confirm = None;
                if !self
                    .switcher
                    .accounts
                    .iter()
                    .any(|a| a.id == id && a.active)
                {
                    self.dispatch(Command::AccountSwitch(id), cx);
                }
            }
            Op::AskRemove(id) => self.switcher.confirm = Some(id),
            Op::CancelRemove => self.switcher.confirm = None,
            Op::ConfirmRemove => {
                self.switcher.open = false;
                if let Some(id) = self.switcher.confirm.take() {
                    self.dispatch(Command::AccountRemove(id), cx);
                }
            }
            Op::Add => {
                self.switcher.open = false;
                self.act(Act::Login, window, cx);
            }
        }
        cx.notify();
    }

    fn account_target(&self) -> Option<&AccountView> {
        self.switcher.accounts.iter().find(|a| a.active)
    }

    pub(super) fn account_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.account_target().cloned();
        let name = active
            .as_ref()
            .map(|a| a.name.clone())
            .or_else(|| self.account.clone())
            .unwrap_or_else(|| "Not signed in".into());
        let avatar = active.clone().unwrap_or(AccountView {
            id: String::new(),
            name: name.clone(),
            active: true,
            head: None,
        });
        let signed_out = self.account.is_none() && active.is_none() && !self.preview;
        let open = self.switcher.open;
        let footer = div()
            .id("account-switcher")
            .tab_index(0)
            .px_5()
            .py_4()
            .border_t_1()
            .border_color(rgb(EDGE))
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .bg(rgb(if open { SELECT } else { 0x191919 }))
            .hover(|s| s.bg(rgb(SELECT)))
            .focus(|s| s.bg(rgb(SELECT)))
            .on_click(cx.listener(move |app, _, window, cx| {
                let just_closed = app
                    .switcher
                    .closed_at
                    .take()
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(300));
                if signed_out {
                    app.account_op(Op::Add, window, cx);
                } else if !just_closed {
                    app.account_op(Op::Toggle, window, cx);
                }
            }))
            .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| {
                match e.keystroke.key.as_str() {
                    "enter" | "space" => {
                        let op = if signed_out { Op::Add } else { Op::Toggle };
                        app.account_op(op, window, cx);
                        cx.stop_propagation();
                    }
                    "escape" if app.switcher.open => {
                        app.account_op(Op::Toggle, window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(head(&avatar, 32.))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_sm().truncate().child(name))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(if self.preview {
                                "Design preview"
                            } else if signed_out {
                                "Click to sign in"
                            } else {
                                "Switch account"
                            }),
                    ),
            )
            .when(!signed_out, |d| {
                d.child(div().text_xs().text_color(rgb(MUTED)).child(if open {
                    "▾"
                } else {
                    "▴"
                }))
            });
        let mut wrap = div().relative().child(footer);
        if open && !signed_out {
            wrap = wrap.child(self.account_popover(cx));
        }
        wrap.into_any_element()
    }

    fn account_popover(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col().gap_1().p_2();
        for (i, a) in self.switcher.accounts.iter().enumerate() {
            let id = a.id.clone();
            let rid = a.id.clone();
            if self.switcher.confirm.as_deref() == Some(a.id.as_str()) {
                list = list.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(0x2a2020))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_sm().child(format!("Remove {}?", a.name)))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("You can add it back by signing in again."),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(self.account_chip(
                                    format!("rm-yes-{i}"),
                                    "Remove",
                                    Op::ConfirmRemove,
                                    true,
                                    cx,
                                ))
                                .child(self.account_chip(
                                    format!("rm-no-{i}"),
                                    "Keep",
                                    Op::CancelRemove,
                                    false,
                                    cx,
                                )),
                        ),
                );
                continue;
            }
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id(SharedString::from(format!("acct-{i}")))
                            .tab_index(0)
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(if a.active { SELECT } else { PANEL }))
                            .hover(|s| s.bg(rgb(SELECT)))
                            .focus(|s| s.bg(rgb(SELECT)))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.account_op(Op::Switch(id.clone()), window, cx)
                            }))
                            .child(head(a, 28.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .truncate()
                                    .child(a.name.clone()),
                            )
                            .when(a.active, |d| {
                                d.child(div().text_sm().text_color(rgb(LIME)).child("✓"))
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("acct-rm-{i}")))
                            .tab_index(0)
                            .size(px(28.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .hover(|s| s.bg(rgb(0x3a2626)).text_color(rgb(0xf0a0a0)))
                            .focus(|s| s.bg(rgb(0x3a2626)))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.account_op(Op::AskRemove(rid.clone()), window, cx)
                            }))
                            .child("✕"),
                    ),
            );
        }
        list = list.child(
            self.account_chip("acct-add", "+ Add Microsoft account", Op::Add, false, cx)
                .w_full(),
        );
        div().child(
            deferred(
                anchored()
                    .anchor(Corner::BottomLeft)
                    .offset(point(px(8.), px(-8.)))
                    .snap_to_window_with_margin(px(12.))
                    .child(
                        div()
                            .w(px(192.))
                            .occlude()
                            .bg(rgb(PANEL))
                            .border_1()
                            .border_color(rgb(EDGE))
                            .rounded_lg()
                            .shadow_lg()
                            .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                                app.switcher.open = false;
                                app.switcher.confirm = None;
                                app.switcher.closed_at = Some(std::time::Instant::now());
                                cx.notify();
                            }))
                            .child(list),
                    ),
            )
            .with_priority(10),
        )
    }

    fn account_chip(
        &self,
        id: impl Into<SharedString>,
        label: &str,
        op: Op,
        danger: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        div()
            .id(id)
            .tab_index(0)
            .h(px(32.))
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .border_1()
            .border_color(rgb(if danger { 0xc96a6a } else { EDGE }))
            .text_color(rgb(if danger { 0xf0a0a0 } else { TEXT }))
            .hover(|s| s.bg(rgb(SELECT)))
            .focus(|s| s.bg(rgb(SELECT)))
            .on_click(cx.listener(move |app, _, window, cx| app.account_op(op.clone(), window, cx)))
            .child(label.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn png(size: u32, color: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(size, size, image::Rgba(color));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn late_heads_only_update_accounts_still_in_the_switcher() {
        let mut state = State::default();
        state.accounts.push(AccountView {
            id: "kept".into(),
            name: "Renamed".into(),
            active: true,
            head: None,
        });
        state.apply_heads(vec![
            ("removed".into(), vec![1; 64]),
            ("kept".into(), vec![2; 64]),
        ]);
        assert_eq!(state.accounts.len(), 1);
        let current = &state.accounts[0];
        assert!(current.active);
        assert_eq!(current.name, "Renamed");
        assert_eq!(current.head, Some(vec![2; 64]));
    }

    #[test]
    fn urls_prefer_uuid_then_safe_name_only() {
        let u = Uuid::parse_str("12345678-1234-5678-9234-567812345678").unwrap();
        assert_eq!(
            head_urls(u, "Dilll"),
            vec![
                "https://minotar.net/helm/12345678123456789234567812345678/64".to_owned(),
                "https://minotar.net/helm/Dilll/64".to_owned()
            ]
        );
        assert_eq!(head_urls(u, "../evil?x=1").len(), 1);
    }

    #[test]
    fn decodes_valid_heads_and_rejects_bad_ones() {
        assert_eq!(
            decode_head(&png(64, [10, 20, 30, 255])).unwrap()[0],
            0x0a141e
        );
        assert_eq!(
            decode_head(&png(64, [1, 2, 3, 0])).unwrap()[0],
            theme::PANEL
        );
        assert!(decode_head(b"<html>not a png</html>").is_none());
        assert!(decode_head(&png(4, [0, 0, 0, 255])).is_none());
        assert!(decode_head(&vec![0x89; HEAD_MAX_BYTES + 1]).is_none());
        // Tiny compressed file declaring a huge canvas must be rejected before decoding.
        let mut bomb = png(64, [0, 0, 0, 255]);
        bomb[16..20].copy_from_slice(&60000u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&60000u32.to_be_bytes());
        assert!(bomb.len() < HEAD_MAX_BYTES);
        assert!(decode_head(&bomb).is_none());
        assert!(decode_head(&png(513, [0, 0, 0, 255])).is_none());
    }

    #[test]
    fn views_use_cached_heads_and_mark_active() {
        let dir = tempfile::tempdir().unwrap();
        let u = Uuid::parse_str("12345678-1234-5678-9234-567812345678").unwrap();
        std::fs::create_dir_all(head_dir(dir.path())).unwrap();
        std::fs::write(head_path(dir.path(), u), png(64, [9, 9, 9, 255])).unwrap();
        // A rejected/garbage cache file must not produce a head.
        let bad = Uuid::parse_str("22345678-1234-5678-9234-567812345678").unwrap();
        std::fs::write(head_path(dir.path(), bad), b"nope").unwrap();
        let mk = |id: &str, uuid, active| StoredMinecraftAccountSummary {
            account_id: id.into(),
            username: id.into(),
            uuid,
            expires_at_unix_seconds: None,
            active,
        };
        let v = views(dir.path(), &[mk("a", u, true), mk("b", bad, false)]);
        assert!(v[0].active && v[0].head.is_some());
        assert!(!v[1].active && v[1].head.is_none());
        assert_eq!(initials("zed"), "Z");
    }
}
