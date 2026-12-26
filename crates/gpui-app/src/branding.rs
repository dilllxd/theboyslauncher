//! Native application identity. Images are embedded; no runtime file paths.
pub const APP_ID: &str = "dev.dylan.TheBoysLauncher";
pub const SMALL_PNG: &[u8] = include_bytes!("../assets/logo/tbl-32.png");

pub fn set_native_icon(_window: &gpui::Window) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        set_x11_icon()?;
    }
    #[cfg(target_os = "macos")]
    set_macos_icon();
    // Windows uses the executable's icon resource 1, loaded by GPUI.
    Ok(())
}

#[cfg(target_os = "linux")]
fn set_x11_icon() -> anyhow::Result<()> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConnectionExt, PropMode},
        wrapper::ConnectionExt as _,
    };
    let (conn, screen) = x11rb::connect(None)?;
    // GPUI 0.2.2's public X11 raw-window-handle accessor panics. Resolve only
    // this process's exact app-class window, including a WM reparenting frame.
    let root = conn.setup().roots[screen].root;
    let pid_atom = conn.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
    let mut pending = vec![(root, 0)];
    let mut target = None;
    let mut visited = 0;
    while let Some((parent, depth)) = pending.pop() {
        if visited >= 256 || depth > 3 {
            continue;
        }
        let Ok(tree) = conn.query_tree(parent)?.reply() else {
            continue;
        };
        for child in tree.children {
            if visited >= 256 {
                break;
            }
            visited += 1;
            let pid = conn
                .get_property(false, child, pid_atom, AtomEnum::CARDINAL, 0, 1)?
                .reply();
            if let Ok(pid) = pid {
                if pid.value32().and_then(|mut values| values.next()) == Some(std::process::id()) {
                    let class = conn
                        .get_property(false, child, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?
                        .reply()?;
                    if class
                        .value
                        .split(|v| *v == 0)
                        .any(|v| v == APP_ID.as_bytes())
                    {
                        target = Some(child);
                        break;
                    }
                }
            }
            if depth < 3 {
                pending.push((child, depth + 1));
            }
        }
        if target.is_some() {
            break;
        }
    }
    let Some(id) = target else {
        anyhow::bail!("TBL X11 window not found");
    };
    let atom = conn.intern_atom(false, b"_NET_WM_ICON")?.reply()?.atom;
    let mut icons = Vec::new();
    for png in [
        include_bytes!("../assets/logo/tbl-16.png").as_slice(),
        SMALL_PNG,
        include_bytes!("../assets/logo/tbl-64.png").as_slice(),
        include_bytes!("../assets/logo/tbl-128.png").as_slice(),
    ] {
        icons.extend(argb_icon(png)?);
    }
    conn.change_property32(PropMode::REPLACE, id, atom, AtomEnum::CARDINAL, &icons)?
        .check()?;
    conn.flush()?;
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn argb_icon(png: &[u8]) -> anyhow::Result<Vec<u32>> {
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png)?.into_rgba8();
    let mut out = Vec::with_capacity((image.width() * image.height()) as usize + 2);
    out.extend([image.width(), image.height()]);
    for p in image.pixels() {
        out.push(u32::from_be_bytes([p[3], p[0], p[1], p[2]]));
    }
    Ok(out)
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn set_macos_icon() {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    let bytes = include_bytes!("../assets/logo/tbl-512.png");
    // Called on GPUI's main thread. NSImage owns its data; NSApplication retains
    // its applicationIconImage. This also works when running an unbundled binary.
    unsafe {
        let data: *mut Object = msg_send![class!(NSData),
            dataWithBytes: bytes.as_ptr() length: bytes.len()];
        let allocated: *mut Object = msg_send![class!(NSImage), alloc];
        let icon: *mut Object = msg_send![allocated, initWithData: data];
        if !icon.is_null() {
            let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![app, setApplicationIconImage: icon];
            let _: () = msg_send![icon, release];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn icons_have_transparent_borders_and_correct_argb_payload() {
        let pixels = argb_icon(SMALL_PNG).unwrap();
        assert_eq!(&pixels[..2], &[32, 32]);
        assert_eq!(pixels.len(), 32 * 32 + 2);
        assert_eq!(pixels[2], 0);
        assert!(pixels[2..].iter().any(|v| v >> 24 > 0));
        assert!(pixels[2..].iter().any(|v| v >> 24 > 0 && v >> 24 < 255));
    }

    #[::core::prelude::v1::test]
    fn embedded_icons_have_expected_dimensions() {
        for (bytes, size) in [
            (include_bytes!("../assets/logo/tbl-16.png").as_slice(), 16),
            (include_bytes!("../assets/logo/tbl-48.png").as_slice(), 48),
            (include_bytes!("../assets/logo/tbl-64.png").as_slice(), 64),
            (
                include_bytes!("../assets/logo/tbl-1024.png").as_slice(),
                1024,
            ),
        ] {
            let image = image::load_from_memory(bytes).unwrap();
            assert_eq!((image.width(), image.height()), (size, size));
        }
    }
}
