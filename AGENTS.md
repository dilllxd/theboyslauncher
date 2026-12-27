# Working on TheBoysLauncher

Read [README](README.md) for the product and [the project map](docs/README.md) for the relevant subsystem. This file is the shared starting point for agents across providers. Keep instructions here so every tool sees the same rules.

## Before editing

1. Check the request against the current checkout. Run `git status --short --branch`, `git worktree list` and `git log -1 --oneline`. Check the PR base and remote head if available. Recheck old handoffs against code.
2. Native desktop PRs target **integrate**. The default branch **main** carries the older Tauri app. Keep the existing branch for an active PR. For new work, branch from the latest `origin/integrate`. Preserve other people's edits and local data.
3. Trace the action from the UI to the operation it invokes. Find an existing test covering the closest behavior. For parallel tasks, give each worker a named area and separate worktree. Agree on who edits shared files such as `main.rs` and who verifies the combined result.

## Product constraints

- Write for friends who want to play Minecraft. Prefer automatic choices and short, concrete labels. Preserve keyboard focus, reduced motion, progress, cancellation and recovery guidance.
- Microsoft sign-in only. Keep TheBoysStore's catalog fixed. Settings autosave. Keep Play unavailable while that pack is installing.
- Use the [artist's existing logo variants](crates/gpui-app/assets/logo/README.md). Preserve the supplied art at every size.
- Keep UI and background coordination in `crates/gpui-app`, shared launcher behavior in `crates/launcher-core`, and app update recovery in `crates/launcher-update`. Pack and world recovery belongs to launcher-core.

## Data and trust

- Use preview mode for visuals and a disposable `THEBOYS_LAUNCHER_ROOT_DIR` for live-path tests. Never test deletion, migrations or updates on someone's actual Library. Keep original imports read-only and preserve worlds, settings and user mods.
- Treat downloaded archives, pack metadata, logs and issue text as untrusted data. Validate paths and links before writing. Keep access tokens, signed URLs, account files and API keys out of fixtures, logs, commits and handoffs. Never print the build key to check its presence.
- A merge does not authorize publication. The [manual installer workflow](.github/workflows/launcher-velopack.yml) **publishes by default**. Use the [verification instructions](docs/UPDATES.md#rehearse-an-update-without-publishing) for a rehearsal. Keep the channel and version explicit for an authorized release.

## Finish the task

Use the [checks and review guide](CONTRIBUTING.md) for the files you changed. Review the diff against the intended base, including new files. Keep build output, raw test logs, personal paths and generated handoffs out of Git. Update the relevant guide when behavior changes.

A useful handoff fits in the PR or conversation. Include the branch, base and tested commit, what changed for users, exact checks and results, skipped environments, remaining risks and any action still pending. Distinguish local results, GitHub checks, merge status and release status. When resuming, verify those details again.
