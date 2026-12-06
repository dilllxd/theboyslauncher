Linux validation for the lean terminal client

The old stripped debug binary and new stripped, size-optimized LTO build were compared over five launches in isolated 120 by 36 PTYs on the same host. Startup is process spawn to first visible library refresh. RSS and CPU were sampled after startup during a two-second idle window.

| Metric | Before | After |
| --- | ---: | ---: |
| Binary bytes | 13,500,968 | 2,778,664 |
| Unique Linux runtime dependencies, Cargo tree normal edges | 178 | 174 |
| Median startup | 95.78 ms | 3.94 ms |
| Median idle RSS | 7,596 KiB | 5,060 KiB |
| Median idle CPU | 5.999% | 0% measured |
| Terminal bytes during idle | 575 | 0 |

The distribution excludes snapshots and has no idle redraw timer. The client only periodically checks owned game processes while a game is active. Full reports and four sample-data screenshots are in /home/kit/tbl-tui.

The opt-in Linux test exercised local Modrinth-style archive installation, duplicate-directory protection, real Mojang downloads and native extraction, Java process startup, last-played marking and managed stop. Both vanilla Minecraft 1.20.1 and a Fabric 0.16.14 archive ran under Xvfb and reached render-thread texture creation. This was offline mode with synthetic, mod-free pack archives. Full Microsoft sign-in, paid-account play, and live third-party pack installs were not tested. The test requires Xvfb, compatible Java, network, a disposable /dev/shm/tbl-live-* root, and about 750 MB of spare space. Set THEBOYS_TUI_LIVE_TEST_ROOT to that root and optionally THEBOYS_TUI_LIVE_FABRIC=1; run the ignored live_linux_archive_install_and_real_game_start test by name.

The unchanged core suite has four pre-existing Linux platform fixture failures. The failures assume Windows paths, natives or classpaths. With those four filtered, 339 core tests passed and 23 were ignored. No core tests were changed. Strict no-deps Clippy applies to the terminal crate; the core has pre-existing lint warnings.
