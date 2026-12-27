use crate::*;

pub const HEIGHT: f32 = 44.;

struct VersionTooltip(String);
impl Render for VersionTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::DIVIDER))
            .bg(rgb(0x252525))
            .text_xs()
            .text_color(rgb(TEXT))
            .shadow_md()
            .child(format!("Version {}", self.0))
    }
}

impl Desktop {
    pub fn titlebar(&self, window: &Window, cx: &Context<Self>) -> Div {
        let drag = div()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .when(cfg!(target_os = "windows"), |d| {
                // Use native caption hit testing for drag, snap, and double-click.
                // occlude() keeps the focusable root out of this hit test. Otherwise the
                // root's focus-on-mouse-down calls prevent_default(), and GPUI's WM_NCLBUTTONDOWN
                // path then returns 0, swallowing the native HTCAPTION move/double-click.
                d.window_control_area(WindowControlArea::Drag).occlude()
            })
            .when(!cfg!(target_os = "windows"), |d| {
                #[cfg(target_os = "macos")]
                let d = d.on_mouse_down(MouseButton::Left, |event, window, _| {
                    match event.click_count {
                        2 => window.zoom_window(),
                        1 => start_move(window),
                        _ => {}
                    }
                });
                #[cfg(not(target_os = "macos"))]
                let d = d
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, event: &MouseDownEvent, window, _| {
                            app.title_drag_origin =
                                (event.click_count == 1).then_some(event.position);
                            if event.click_count == 2 {
                                window.zoom_window();
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|app, _, _, _| app.title_drag_origin = None),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|app, _, _, _| app.title_drag_origin = None),
                    )
                    .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, window, _| {
                        if event.pressed_button != Some(MouseButton::Left) {
                            app.title_drag_origin = None;
                        } else if app.title_drag_origin.is_some_and(|origin| {
                            f32::from(origin.x - event.position.x).abs() >= 4.
                                || f32::from(origin.y - event.position.y).abs() >= 4.
                        }) {
                            app.title_drag_origin = None;
                            window.start_window_move();
                        }
                    }));
                d.on_mouse_down(MouseButton::Right, |event, window, _| {
                    window.show_window_menu(event.position);
                })
            })
            .child(
                div()
                    .id("titlebar-brand-version")
                    .tooltip({
                        let version = self.update_state.version.clone();
                        move |_, cx| cx.new(|_| VersionTooltip(version.clone())).into()
                    })
                    .w(px(208.))
                    .h_full()
                    .flex_shrink_0()
                    .bg(rgb(PANEL))
                    .border_r_1()
                    .border_color(rgb(theme::DIVIDER))
                    .pl(px(
                        if cfg!(target_os = "macos") && !window.is_fullscreen() {
                            82.
                        } else {
                            16.
                        },
                    ))
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(!cfg!(target_os = "macos") || window.is_fullscreen(), |d| {
                        d.child(
                            img(self.app_mark.clone())
                                .w(px(32.))
                                .h(px(28.))
                                .object_fit(ObjectFit::Contain)
                                .flex_shrink_0(),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(if cfg!(target_os = "macos") { 13. } else { 14. }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("TheBoysLauncher"),
                    ),
            )
            .child({
                let gutter = if f32::from(window.viewport_size().width) < 1600. {
                    32.
                } else {
                    48.
                };
                let mut crumb = div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(gutter))
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(self.page.label());
                let detail = if self.editing.is_some() {
                    Some("Pack settings".to_owned())
                } else {
                    self.detail
                        .and_then(|i| self.packs.get(i))
                        .map(|p| p.name().to_owned())
                };
                if let Some(detail) = detail {
                    crumb = crumb
                        .child(div().text_color(rgb(0x78716c)).child("/"))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(TEXT))
                                .child(detail),
                        );
                }
                crumb
            });
        let mut bar = div()
            .flex_shrink_0()
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .bg(rgb(BG))
            .pr_3()
            .gap_1()
            .child(drag);
        if !cfg!(target_os = "macos") {
            for control in [
                WindowControlArea::Min,
                WindowControlArea::Max,
                WindowControlArea::Close,
            ] {
                let (id, hover) = match control {
                    WindowControlArea::Min => ("minimize-window", 0x333130),
                    WindowControlArea::Max => ("maximize-window", 0x333130),
                    WindowControlArea::Close => ("close-window", 0x633c3b),
                    WindowControlArea::Drag => unreachable!(),
                };
                let invoke = cx.listener(move |app, _, window, cx| {
                    match control {
                        WindowControlArea::Min => window.minimize_window(),
                        WindowControlArea::Max => window.zoom_window(),
                        WindowControlArea::Close => app.act(Act::Quit, window, cx),
                        WindowControlArea::Drag => unreachable!(),
                    }
                    cx.stop_propagation();
                });
                bar = bar.child(
                    div()
                        .id(id)
                        .w(px(30.))
                        .h(px(28.))
                        .rounded(px(7.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |d| d.bg(rgb(hover)))
                        .active(move |d| {
                            d.bg(rgb(if control == WindowControlArea::Close {
                                0x754a48
                            } else {
                                0x41403f
                            }))
                        })
                        .when(cfg!(target_os = "windows"), |d| {
                            d.window_control_area(control).occlude()
                        })
                        // Windows handles these hitboxes natively, including WM_CLOSE.
                        .when(!cfg!(target_os = "windows"), |d| d.on_click(invoke))
                        .child(control_icon(control, window.is_maximized())),
                );
            }
        }
        bar
    }
}

// Tiny app-drawn line icons, no platform font glyphs or OS-colored buttons.
fn control_icon(control: WindowControlArea, maximized: bool) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x;
            let y = bounds.origin.y;
            let mut p = PathBuilder::stroke(px(1.2));
            let mut line = |points: &[(f32, f32)]| {
                if let Some(&(a, b)) = points.first() {
                    p.move_to(point(x + px(a), y + px(b)));
                    for &(a, b) in &points[1..] {
                        p.line_to(point(x + px(a), y + px(b)));
                    }
                }
            };
            match control {
                WindowControlArea::Min => line(&[(4., 8.), (12., 8.)]),
                WindowControlArea::Max if maximized => {
                    line(&[(3., 7.), (7., 7.), (7., 3.)]);
                    line(&[(13., 9.), (9., 9.), (9., 13.)]);
                    line(&[(3., 13.), (7., 9.)]);
                    line(&[(13., 3.), (9., 7.)]);
                }
                WindowControlArea::Max => {
                    line(&[(9., 3.), (13., 3.), (13., 7.)]);
                    line(&[(7., 13.), (3., 13.), (3., 9.)]);
                    line(&[(9., 7.), (13., 3.)]);
                    line(&[(7., 9.), (3., 13.)]);
                }
                WindowControlArea::Close => {
                    line(&[(4., 4.), (12., 12.)]);
                    line(&[(12., 4.), (4., 12.)]);
                }
                WindowControlArea::Drag => {}
            }
            if let Ok(path) = p.build() {
                window.paint_path(path, rgb(TEXT));
            }
        },
    )
    .size(px(16.))
}

#[cfg(target_os = "macos")]
fn start_move(window: &Window) {
    use objc::{msg_send, runtime::Object, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // GPUI supplies a live NSView on the UI thread, inside the mouse-down dispatch.
    unsafe {
        let view = handle.ns_view.as_ptr().cast::<Object>();
        let native: *mut Object = msg_send![view, window];
        if !native.is_null() {
            let event: *mut Object = msg_send![native, currentEvent];
            if !event.is_null() {
                let _: () = msg_send![native, performWindowDragWithEvent: event];
            }
        }
    }
}

pub fn resize_handles(window: &Window) -> Vec<Div> {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return vec![];
    };
    if window.is_maximized() || window.is_fullscreen() {
        return vec![];
    }
    use ResizeEdge::*;
    let edge = |side, cursor| {
        div()
            .absolute()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, w, _| {
                w.start_window_resize(side);
            })
    };
    let mut handles = Vec::with_capacity(8);
    let w = px(4.);
    let c = px(8.);
    if !tiling.left {
        handles.push(
            edge(Left, CursorStyle::ResizeLeftRight)
                .left_0()
                .top_0()
                .bottom_0()
                .w(w),
        );
    }
    if !tiling.right {
        handles.push(
            edge(Right, CursorStyle::ResizeLeftRight)
                .right_0()
                .top_0()
                .bottom_0()
                .w(w),
        );
    }
    if !tiling.top {
        handles.push(
            edge(Top, CursorStyle::ResizeUpDown)
                .top_0()
                .left_0()
                .right_0()
                .h(w),
        );
    }
    if !tiling.bottom {
        handles.push(
            edge(Bottom, CursorStyle::ResizeUpDown)
                .bottom_0()
                .left_0()
                .right_0()
                .h(w),
        );
    }
    if !tiling.top && !tiling.left {
        handles.push(
            edge(TopLeft, CursorStyle::ResizeUpLeftDownRight)
                .top_0()
                .left_0()
                .size(c),
        );
    }
    if !tiling.top && !tiling.right {
        handles.push(
            edge(TopRight, CursorStyle::ResizeUpRightDownLeft)
                .top_0()
                .right_0()
                .size(c),
        );
    }
    if !tiling.bottom && !tiling.left {
        handles.push(
            edge(BottomLeft, CursorStyle::ResizeUpRightDownLeft)
                .bottom_0()
                .left_0()
                .size(c),
        );
    }
    if !tiling.bottom && !tiling.right {
        handles.push(
            edge(BottomRight, CursorStyle::ResizeUpLeftDownRight)
                .bottom_0()
                .right_0()
                .size(c),
        );
    }
    handles
}
