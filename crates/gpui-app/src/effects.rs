//! No timer or repaint exists unless this optional element is actually mounted.
use crate::theme::{self, Effect};
use gpui::{prelude::*, *};
use std::time::Duration;

fn particle(window: &mut Window, x: f32, y: f32, size: f32, color: Hsla, effect: Effect) {
    if effect == Effect::Boo {
        let mut p = PathBuilder::fill();
        p.move_to(point(px(x - size), px(y + size)));
        p.line_to(point(px(x - size), px(y)));
        p.cubic_bezier_to(
            point(px(x + size), px(y)),
            point(px(x - size), px(y - size * 1.6)),
            point(px(x + size), px(y - size * 1.6)),
        );
        p.line_to(point(px(x + size), px(y + size)));
        for (dx, dy) in [(0.5, 0.65), (0., 1.), (-0.5, 0.65), (-1., 1.)] {
            p.line_to(point(px(x + dx * size), px(y + dy * size)));
        }
        p.close();
        if let Ok(path) = p.build() {
            window.paint_path(path, color);
        }
        for dx in [-0.38, 0.38] {
            window.paint_quad(fill(
                Bounds::new(point(px(x + dx * size), px(y)), size_fn(1.2, 1.8)),
                rgb(theme::BG),
            ));
        }
    } else {
        let a = Bounds::new(point(px(x - size), px(y - 0.6)), size_fn(size * 2., 1.2));
        let b = Bounds::new(point(px(x - 0.6), px(y - size)), size_fn(1.2, size * 2.));
        window.paint_quad(fill(a, color));
        window.paint_quad(fill(b, color));
    }
}
fn size_fn(w: f32, h: f32) -> Size<Pixels> {
    size(px(w), px(h))
}
pub fn layer(
    key: impl Into<SharedString>,
    effect: Effect,
    accent: u32,
    burst: bool,
    seasonal: bool,
) -> AnyElement {
    let key = key.into();
    let count = if seasonal {
        24
    } else if burst {
        10
    } else {
        5
    };
    let duration = if seasonal {
        12000
    } else if burst {
        600
    } else {
        2400
    };
    let mut animation = Animation::new(Duration::from_millis(duration));
    if !burst {
        animation = animation.repeat();
    }
    div()
        .absolute()
        .inset_0()
        .with_animation(key, animation, move |d, t| {
            d.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        for i in 0..count {
                            let seed = i as f32;
                            let phase = if burst { t } else { (t + seed * 0.173).fract() };
                            let (x, y) = if burst {
                                let angle = seed * std::f32::consts::TAU / count as f32;
                                (
                                    width / 2. + angle.cos() * (18. + phase * width * 0.52),
                                    height / 2. + angle.sin() * (8. + phase * height * 0.55),
                                )
                            } else {
                                let x = ((seed * 0.618).fract() * 0.88 + 0.06) * width
                                    + (phase * std::f32::consts::TAU + seed).sin() * 5.;
                                let y = if effect == Effect::Boo {
                                    height * (1. - phase)
                                } else {
                                    height * phase
                                };
                                (x, y)
                            };
                            let alpha = if seasonal {
                                0.17
                            } else if burst {
                                (1. - t) * 0.85
                            } else {
                                (phase * std::f32::consts::PI).sin() * 0.8
                            };
                            let color = rgba((accent << 8) | ((alpha * 255.) as u32)).into();
                            let s = if effect == Effect::Boo {
                                4.5
                            } else if seasonal {
                                1.5 + seed % 2.
                            } else {
                                2. + seed % 2.
                            };
                            particle(
                                window,
                                f32::from(bounds.origin.x) + x,
                                f32::from(bounds.origin.y) + y,
                                s,
                                color,
                                effect,
                            );
                        }
                    },
                )
                .size_full(),
            )
        })
        .into_any_element()
}
