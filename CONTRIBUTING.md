# Contributing to the native launcher

Start from `origin/integrate`. For a new task in a separate checkout, pick a descriptive branch and an unused sibling directory.

```sh
git fetch origin integrate
git worktree add -b fix/library-scroll ../tbl-library-scroll origin/integrate
cd ../tbl-library-scroll
```

Check [AGENTS.md](AGENTS.md) for product decisions and data handling. The [project map](docs/README.md) connects common tasks to their source and tests. Use stable Rust with rustfmt and Clippy, Python 3 and the platform libraries for GPUI. The [native workflow](.github/workflows/native-pr.yml) lists Ubuntu packages. Native desktop development does not require Node.

## Choose the smallest useful check first

| Changed area | Local check |
| --- | --- |
| Desktop behavior | `cargo test --locked -p theboyslauncher-gpui --bin tbl-desktop -- --test-threads=1` |
| Pack removal and backups | `cargo test --locked -p launcher-core --lib profiles::recovery -- --test-threads=1` |
| Importers | `cargo test --locked -p launcher-core --lib imports:: -- --test-threads=1` |
| Update and rollback | `cargo test --locked -p launcher-update --lib -- --test-threads=1` |
| Log privacy | `cargo test --locked -p tbl-log-redact` |
| Packaging and branding | `python3 -m unittest discover -s tools -p 'test_*.py'` |
| Workflow YAML | `actionlint` from the repository root |

Check the number of tests that ran. A misspelled filter can return success with zero matches. Use temporary fixtures for filesystem behavior. Start with a failing example for a bug and keep a regression test when it protects a meaningful user outcome. Leave opt-in tests requiring real services or downloads disabled unless the task calls for them.

## Review a desktop change

```sh
cargo run --locked -p theboyslauncher-gpui --bin tbl-desktop -- --preview --preview-no-season --page library
```

Check the affected page at 1080 × 720 and the default 1280 × 800. Try keyboard navigation, a long name, empty data and an interrupted operation where applicable. Preview uses sample data. Verify actual file operations separately with a disposable launcher root. See the [desktop guide](crates/gpui-app/README.md) for performance measurements.

## Verify the combined change

Run the same native packages as Linux and Windows CI when changes cross boundaries.

```sh
cargo fmt --all --check
cargo test --locked -p theboyslauncher-gpui -p launcher-core -p launcher-update -p tbl-log-redact -p shared -- --test-threads=1
cargo clippy --locked -p theboyslauncher-gpui -p launcher-core -p launcher-update -p tbl-log-redact -p shared --all-targets -- -D warnings
git diff --check origin/integrate
git status --short
```

Check legacy callers if a shared interface changes. Review changes with `git diff origin/integrate...HEAD` after committing. Target `integrate` explicitly in the PR. Include visible behavior, test evidence, any migration or data risk and what could not be verified. Check results against the latest PR commit. Build and release are separate operations. See the [release runbook](docs/RELEASE_RUNBOOK.md) for installer work.

## Clean up

After merge, confirm the branch tip is included in the target, check for local changes and preserve any needed untracked files. Remove only the task's worktree from another checkout with `git worktree remove <path>`. Use `git branch -d <branch>` for a merged local branch. If Git refuses, inspect the difference before proceeding.
