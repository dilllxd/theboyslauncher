# Desktop spacing pass

Page content is centered with a 1248px maximum width. Windows below 1600px use 48px side gutters; wider windows use 80px minimum gutters. At the requested sizes, content is 1184px wide at 1280 and 1248px wide at 1920. Top content padding is 48px, with 64px bottom padding.

Home shows two recent packs rather than three. Card gaps are 32px, card padding is 28px, page headings are 38px with tighter display leading, and supporting copy uses 1.6 line height. Section gaps are 32–40px. Catalog cards use two columns. The library editor gives version and loader separate rows.

Long pages scroll rather than compressing controls into an 800px-tall window. A visible, clickable and draggable scroll thumb indicates the remaining content. Mouse-wheel scrolling remains native. Opening another page or detail resets scroll position. Art is clipped to its own viewport so cover-cropped illustrations cannot overlap titles.

## Verification

Commands run on the isolated fireboy-build host:

- CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo build -p theboyslauncher-gpui -j 3
- CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo test -p theboyslauncher-gpui -j 3
- CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo clippy -p theboyslauncher-gpui --all-targets --no-deps -j 3 -- -D warnings

Desktop tests passed (21 passed, two opt-in live-download tests ignored). Clippy covers desktop targets, not the unchanged core crate's pre-existing lint backlog. Cargo reports a transitive proc-macro-error2 future-compatibility notice.

Screenshots are native GPUI windows under Xvfb/Openbox and software Vulkan, not HTML mockups. Six sample-data preview pages are captured at each requested client size in /home/kit/tbl-gpui-v2/1280 and /home/kit/tbl-gpui-v2/1920. Long editor/settings pages intentionally continue below the viewport at 1280x800.
