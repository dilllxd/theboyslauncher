use crate::theme::{EDGE, PANEL, TEXT};
use gpui::{prelude::*, *};
use std::collections::VecDeque;
use std::time::Duration;

pub const LIFETIME: Duration = Duration::from_secs(15);
pub const MAX_VISIBLE: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub error: bool,
    remaining: Duration,
    hovered: bool,
    last: Duration,
}

/// Clock-free toast queue. Callers pass a monotonic "now" so tests are deterministic.
#[derive(Default)]
pub struct Toasts {
    items: VecDeque<Toast>,
    next_id: u64,
}

impl Toasts {
    pub fn items(&self) -> impl Iterator<Item = &Toast> {
        self.items.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Showing the same text again restarts its clock instead of stacking. The queue is bounded.
    pub fn push(&mut self, text: String, error: bool, now: Duration) {
        self.tick(now);
        if let Some(t) = self
            .items
            .iter_mut()
            .find(|t| t.text == text && t.error == error)
        {
            t.remaining = LIFETIME;
            t.last = now;
            return;
        }
        self.next_id += 1;
        self.items.push_back(Toast {
            id: self.next_id,
            text,
            error,
            remaining: LIFETIME,
            hovered: false,
            last: now,
        });
        while self.items.len() > MAX_VISIBLE {
            self.items.pop_front();
        }
    }

    /// Spends elapsed time on every toast that is not hovered, then drops expired ones.
    pub fn tick(&mut self, now: Duration) {
        for t in self.items.iter_mut() {
            if !t.hovered {
                t.remaining = t.remaining.saturating_sub(now.saturating_sub(t.last));
            }
            t.last = now;
        }
        self.items.retain(|t| t.hovered || !t.remaining.is_zero());
    }

    /// Hovering pauses the remaining time; leaving resumes it without resetting.
    pub fn set_hover(&mut self, id: u64, hovered: bool, now: Duration) {
        self.tick(now);
        if let Some(t) = self.items.iter_mut().find(|t| t.id == id) {
            t.hovered = hovered;
        }
    }

    pub fn dismiss(&mut self, id: u64) {
        self.items.retain(|t| t.id != id);
    }

    /// Time until the next toast expires, or None when nothing is counting down.
    pub fn next_wake(&self) -> Option<Duration> {
        self.items
            .iter()
            .filter(|t| !t.hovered)
            .map(|t| t.remaining)
            .min()
    }
}

impl super::Desktop {
    pub(super) fn toast_now(&self) -> Duration {
        self.toast_epoch.elapsed()
    }

    pub(super) fn show_toast(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        let now = self.toast_now();
        self.toasts.push(text, error, now);
        self.schedule_toast_wake(cx);
        cx.notify();
    }

    pub(super) fn sync_status_toast(&mut self, cx: &mut Context<Self>) {
        if !self.error {
            self.toast_seen.clear();
        } else if self.toast_seen != self.status {
            self.toast_seen = self.status.clone();
            let text = self.status.clone();
            self.show_toast(text, true, cx);
        }
    }

    fn schedule_toast_wake(&mut self, cx: &mut Context<Self>) {
        self.toast_wake = None;
        let Some(wait) = self.toasts.next_wake() else {
            return;
        };
        self.toast_wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(wait + Duration::from_millis(20))
                .await;
            let _ = this.update(cx, |app, cx| {
                let now = app.toast_now();
                app.toasts.tick(now);
                app.schedule_toast_wake(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn toast_layer(&self, cx: &Context<Self>) -> Option<Div> {
        if self.toasts.is_empty() {
            return None;
        }
        let mut stack = div()
            .absolute()
            .right_5()
            .bottom_5()
            .flex()
            .flex_col()
            .gap_2()
            .items_end();
        for t in self.toasts.items() {
            let (id, hover_id, close_id) = (t.id, t.id, t.id);
            stack = stack.child(
                div()
                    .id(("toast", id as usize))
                    // Block underlying controls only within this visible toast,
                    // not the empty area around the notification stack.
                    .occlude()
                    .w(px(420.))
                    .max_w(px(420.))
                    .p_4()
                    .pr_3()
                    .rounded_lg()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(if t.error { 0xffa3a3 } else { EDGE }))
                    .text_color(rgb(TEXT))
                    .flex()
                    .gap_3()
                    .items_start()
                    .on_hover(cx.listener(move |app, hovered: &bool, _, cx| {
                        let now = app.toast_now();
                        app.toasts.set_hover(hover_id, *hovered, now);
                        app.schedule_toast_wake(cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(t.text.clone()),
                    )
                    .child(
                        div()
                            .id(("toast-close", id as usize))
                            .cursor_pointer()
                            .flex_shrink_0()
                            .px_2()
                            .child("Close")
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.toasts.dismiss(close_id);
                                app.schedule_toast_wake(cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        Some(stack)
    }
}

#[cfg(test)]
mod tests {
    use super::{Toasts, MAX_VISIBLE};
    use std::time::Duration;
    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn expires_at_fifteen_seconds() {
        let mut t = Toasts::default();
        t.push("a".into(), false, S(0));
        t.tick(S(14));
        assert!(!t.is_empty());
        t.tick(S(15));
        assert!(t.is_empty());
    }

    #[test]
    fn hover_pauses_and_resumes_without_reset() {
        let mut t = Toasts::default();
        t.push("a".into(), false, S(0));
        t.set_hover(1, true, S(10));
        t.tick(S(100));
        assert!(!t.is_empty());
        assert_eq!(t.next_wake(), None);
        t.set_hover(1, false, S(100));
        assert_eq!(t.next_wake(), Some(S(5)));
        t.tick(S(104));
        assert!(!t.is_empty());
        t.tick(S(105));
        assert!(t.is_empty());
    }

    #[test]
    fn new_toast_has_full_clock_and_old_keeps_its_own() {
        let mut t = Toasts::default();
        t.push("a".into(), false, S(0));
        t.push("b".into(), false, S(10));
        t.tick(S(15));
        assert_eq!(
            t.items().map(|x| x.text.as_str()).collect::<Vec<_>>(),
            ["b"]
        );
        t.tick(S(25));
        assert!(t.is_empty());
    }

    #[test]
    fn repeat_restarts_and_queue_is_bounded() {
        let mut t = Toasts::default();
        t.push("a".into(), true, S(0));
        t.push("a".into(), true, S(10));
        assert_eq!(t.items().count(), 1);
        t.tick(S(20));
        assert!(!t.is_empty());
        for i in 0..10 {
            t.push(format!("m{i}"), false, S(20));
        }
        assert_eq!(t.items().count(), MAX_VISIBLE);
    }

    #[test]
    fn errors_expire_and_manual_dismiss_works() {
        let mut t = Toasts::default();
        t.push("bad".into(), true, S(0));
        t.push("ok".into(), false, S(0));
        t.dismiss(2);
        assert_eq!(t.items().count(), 1);
        t.tick(S(15));
        assert!(t.is_empty());
    }
}
