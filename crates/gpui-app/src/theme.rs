//! Stone chrome, accessible art-derived pack accents, and opt-in motion policy.
use serde::{Deserialize, Serialize};

pub const BG: u32 = 0x171717;
pub const PANEL: u32 = 0x232323;
pub const EDGE: u32 = 0x78716c;
pub const TEXT: u32 = 0xf5f5f4;
pub const MUTED: u32 = 0xb8b2ad;
pub const ACCENT: u32 = 0xe7e5e4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Snow,
    Boo,
    #[default]
    #[serde(other)]
    None,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Season {
    #[default]
    Auto,
    Off,
}
impl Season {
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Off,
            Self::Off => Self::Auto,
        }
    }
}
pub fn seasonal_snow(season: Season, month: u32, reduce_motion: bool) -> bool {
    !reduce_motion && season == Season::Auto && month == 12
}
pub fn parse_hex(s: &str) -> Option<u32> {
    let s = s.strip_prefix('#')?;
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(s, 16).ok())
        .flatten()
}
fn channel(v: u32) -> f32 {
    let v = v as f32 / 255.;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn luminance(c: u32) -> f32 {
    0.2126 * channel((c >> 16) & 255) + 0.7152 * channel((c >> 8) & 255) + 0.0722 * channel(c & 255)
}
pub fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0., 1.);
    let c = |shift: u32| {
        let x = ((a >> shift) & 255u32) as f32;
        let y = ((b >> shift) & 255u32) as f32;
        (x + (y - x) * t).round() as u32
    };
    (c(16) << 16) | (c(8) << 8) | c(0)
}
/// Pack buttons always use Stone-dark labels. Normalize arbitrary catalog colors to >=7:1.
pub fn accessible_accent(mut color: u32) -> u32 {
    for _ in 0..32 {
        if contrast(color, BG) >= 7. {
            return color;
        }
        color = mix(color, TEXT, 0.1);
    }
    ACCENT
}
const FALLBACKS: [u32; 8] = [
    0x93c5fd, 0x86efac, 0xfcd34d, 0xf9a8d4, 0xc4b5fd, 0x5eead4, 0xfdba74, 0xfca5a5,
];
pub fn fallback_accent(id: &str) -> u32 {
    let hash = id.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    });
    accessible_accent(FALLBACKS[(hash % FALLBACKS.len() as u64) as usize])
}
pub fn tile_bg(accent: u32) -> u32 {
    mix(0x292929, accent, 0.16)
}
pub fn from_art(bytes: &[u8]) -> Option<u32> {
    use image::ImageReader;
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(40, 40).to_rgb8();
    let mut bins = std::collections::BTreeMap::<u32, u32>::new();
    for p in image.pixels() {
        let [r, g, b] = p.0;
        let lo = r.min(g).min(b) as u32;
        let hi = r.max(g).max(b) as u32;
        if hi < 36 || lo > 235 {
            continue;
        }
        let key = ((r as u32 / 32) * 32 + 16) << 16
            | ((g as u32 / 32) * 32 + 16) << 8
            | ((b as u32 / 32) * 32 + 16);
        *bins.entry(key).or_default() += 1 + (hi - lo) / 20;
    }
    bins.into_iter()
        .max_by_key(|(_, weight)| *weight)
        .map(|(color, _)| accessible_accent(color))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stone_is_aa_and_pack_buttons_are_aaa() {
        for surface in [BG, PANEL, 0x292929, 0x333333] {
            for text in [TEXT, MUTED] {
                assert!(contrast(text, surface) >= 4.5, "{text:x} on {surface:x}");
            }
        }
        assert!(contrast(EDGE, PANEL) >= 3.);
        for c in [0, 0xff0000, 0x00ff00, 0x0000ff, 0x192843, 0xffffff] {
            assert!(contrast(accessible_accent(c), BG) >= 7.);
        }
    }
    #[test]
    fn fallback_palette_is_stable_distinct_and_readable() {
        assert_eq!(fallback_accent("abc"), fallback_accent("abc"));
        let ids = [
            "a-fresh-start",
            "creative-sandbox",
            "survival",
            "skyblock",
            "modded",
            "pack-six",
        ];
        let set: std::collections::BTreeSet<u32> = ids.iter().map(|i| fallback_accent(i)).collect();
        assert!(set.len() >= 4, "{set:?}");
        for c in FALLBACKS {
            let a = accessible_accent(c);
            assert!(contrast(a, tile_bg(a)) >= 4.5);
        }
    }
    #[test]
    fn seasonal_background_defaults_on_and_has_only_two_states() {
        assert_eq!(Season::default(), Season::Auto);
        assert_eq!(Season::default().next(), Season::Off);
        assert_eq!(Season::default().next().next(), Season::Auto);
    }
    #[test]
    fn motion_policy_and_colors() {
        assert!(seasonal_snow(Season::Auto, 12, false));
        assert!(!seasonal_snow(Season::Auto, 11, false));
        assert!(!seasonal_snow(Season::Auto, 12, true));
        assert!(!seasonal_snow(Season::Off, 12, false));
        assert_eq!(parse_hex("#aBc123"), Some(0xabc123));
        assert_eq!(parse_hex("red"), None);
    }
}
