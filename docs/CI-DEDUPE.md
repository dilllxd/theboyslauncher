# Native test compilation

Based on dev.5 (5c25dfd), not the older origin/integrate tip.

Both entry workflows now compile all selected native test targets with one Cargo invocation. The runner reads Cargo's JSON artifact records, then executes each selected test binary once. The core binary accepts the union of its original filters (Windows job objects on Windows, imports and Minecraft year versions in verification runs). Updater and GPUI retain their full original suites. Serial execution inside each binary is preserved. No test is removed and no new third-party runner is installed.

The CurseForge build secret and release version are consistent across native test targets. Previously the Windows core invocation alone had the build secret, making later invocations eligible to rebuild the same crate with a different compile-time environment. A single Cargo invocation also unifies dependency features across selected packages.

Verification concurrency is isolated by branch and cancels superseded verification runs. Release concurrency remains serialized and non-cancelling. Existing platform matrix parallelism is retained.

## Important limit

The shipping profile uses panic=abort. Stable Rust test harnesses require unwind. Giving them the same profile name does not remove that fundamental code-generation difference. This patch does not change shipping panic handling or claim all test dependencies can be shared with packaging. Splitting tests into new jobs would also lose the local target directory and require cache/artifact round-trips. Nextest would not eliminate compilation and adds setup cost; these small, intentionally serial suites do not justify it yet.

## Measurement

Original verification run https://github.com/dilllxd/theboyslauncher/actions/runs/47716931640
Native test steps total 847 seconds on Windows, 161 seconds on Linux, 237 seconds on macOS.

Original packaging run https://github.com/dilllxd/theboyslauncher/actions/runs/47719477387
Native test steps total 139 seconds on Windows, 6 seconds on Linux, 11 seconds on macOS. Build/package steps are 345, 200 and 229 seconds respectively.

Experiment https://github.com/dilllxd/theboyslauncher/actions/runs/47721968024
Dispatched with verify_only=true, so packaging, artifacts and publication are disabled. No release or feed changes are authorized. Results must be checked before claiming measured savings. Baseline step data is in CI-DEDUPE-MEASUREMENTS.json. Different cache warmth and shared hosted-runner load make this an observational comparison, not a controlled benchmark.

The worktree lives in /dev/shm/tbl-ci-dedupe because the default filesystem had only 3MB free. Source and documentation commits are retained in Git. No build caches or other worktrees were deleted.
