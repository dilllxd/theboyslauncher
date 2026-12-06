use crate::*;

pub const HEIGHT: f32 = 34.;

impl Desktop {
    pub fn titlebar(&self, window: &Window, cx: &Context<Self>) -> Div {
        let drag = div()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .gap_2()
            .pl(px(
                if cfg!(target_os = "macos") && !window.is_fullscreen() {
                    82.
                } else {
                    14.
                },
            ))
            .when(cfg!(target_os = "windows"), |d| {
                // Use native caption hit testing for drag, snap, and double-click.
                d.window_control_area(WindowControlArea::Drag)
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
                    .size(px(18.))
                    .rounded(px(4.))
                    .bg(rgb(LIME))
                    .text_color(rgb(BG))
                    .text_xs()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("b."),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("The Boys Launcher"),
            );
        let mut bar = div()
            .flex_shrink_0()
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .bg(rgb(0x232323))
            .border_b_1()
            .border_color(rgb(EDGE))
            .child(drag);
        if !cfg!(target_os = "macos") {
            for control in [
                WindowControlArea::Min,
                WindowControlArea::Max,
                WindowControlArea::Close,
            ] {
                let (id, hover, glyph) = match control {
                    WindowControlArea::Min => ("minimize-window", 0x41403f, "−"),
                    WindowControlArea::Max if window.is_maximized() => {
                        ("restore-window", 0x41403f, "❐")
                    }
                    WindowControlArea::Max => ("maximize-window", 0x41403f, "□"),
                    WindowControlArea::Close => ("close-window", 0xc42b1c, "×"),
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
                        .w(px(46.))
                        .h_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(17.))
                        .line_height(relative(1.))
                        .hover(move |d| d.bg(rgb(hover)).text_color(rgb(0xffffff)))
                        .active(move |d| {
                            d.bg(rgb(if control == WindowControlArea::Close {
                                0xa62316
                            } else {
                                0x504f4e
                            }))
                        })
                        .when(cfg!(target_os = "windows"), |d| {
                            d.window_control_area(control)
                        })
                        // Windows handles these hitboxes natively, including WM_CLOSE.
                        .when(!cfg!(target_os = "windows"), |d| d.on_click(invoke))
                        .child(glyph),
                );
            }
        }
        bar
    }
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
