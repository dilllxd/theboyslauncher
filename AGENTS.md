# TheBoysLauncher

- Native desktop work targets `integrate`. Start with [the project guide](README.md). The Tauri frontend on `main` has a separate release history.
- Keep UI and background coordination in `crates/gpui-app`, launcher behavior in `crates/launcher-core`, and installation recovery in `crates/launcher-update`. Reuse existing code paths before adding new ones.
- Keep the launcher simple. Use Microsoft sign-in, the fixed TheBoysStore catalog, automatic defaults and plain language. Preserve the artist-provided logo variants.
- Test the changed behavior. Use temporary directories for profiles, settings and installs. Keep credentials and sign-in URLs out of logs and fixtures.
- Keep build output, test transcripts and agent handoffs out of Git. Document lasting changes where users or maintainers already look.
- Use the checks in the README. The manual installer workflow publishes by default. Choose verification only for tests.
