// Keep static marks in GPUI's sprite atlas. Drawing them as canvas paths makes
// Blade clear and resolve a window-sized intermediate texture on every scroll.
use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

pub(super) struct Icons;

// Name, square view box, stroke width (zero for filled shapes), path.
const MARKS: &[(&str, u8, f32, &str)] = &[
    ("import",24,2.,"M12 3V15M6 9L12 15L18 9M3 14V21H21V14"),
    ("home", 20, 1.55, "M2 8L10 2L18 8V18H12V12H8V18H2Z"),
    ("library", 20, 1.55, "M3 3V17M7 3V17M11 3V17M14 4L18 17"),
    (
        "discover",
        20,
        1.55,
        "M13.5 13.5L18 18M2 8.5A6.5 6.5 0 0 1 15 8.5A6.5 6.5 0 0 1 2 8.5",
    ),
    (
        "settings",
        20,
        1.55,
        "M2 5H5M9 5H18M5 3.5H9V6.5H5ZM2 10H11M15 10H18M11 8.5H15V11.5H11ZM2 15H5M9 15H18M5 13.5H9V16.5H5Z",
    ),
    ("star",24,1.8,"M12 2L15 8.5L22 9.5L17 14.5L18 22L12 18.5L6 22L7 14.5L2 9.5L9 8.5Z"),
    ("starred",24,0.,"M12 2L15 8.5L22 9.5L17 14.5L18 22L12 18.5L6 22L7 14.5L2 9.5L9 8.5Z"),
    ("chevron-down", 16, 1.8, "M3 6L8 11L13 6"),
    ("play", 14, 0., "M2 1L12 7L2 13Z"),
    ("minimize", 16, 1.2, "M4 8H12"),
    ("maximize", 16, 1.2, "M9 3H13V7M7 13H3V9M9 7L13 3M7 9L3 13"),
    ("restore", 16, 1.2, "M3 7H7V3M13 9H9V13M3 13L7 9M13 3L9 7"),
    ("close", 16, 1.2, "M4 4L12 12M12 4L4 12"),
];

impl AssetSource for Icons {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let Some(&(_, size, width, d)) = MARKS.iter().find(|mark| mark.0 == path) else {
            return Ok(None);
        };
        let fill = if width == 0. { "black" } else { "none" };
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}"><path fill="{fill}" stroke="black" stroke-width="{width}" d="{d}"/></svg>"#
        );
        Ok(Some(Cow::Owned(svg.into_bytes())))
    }

    fn list(&self, prefix: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(MARKS
            .iter()
            .map(|mark| mark.0)
            .filter(|name| name.starts_with(prefix))
            .map(Into::into)
            .collect())
    }
}
