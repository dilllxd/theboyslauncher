# Windows game ownership validation

The desktop service builds the authenticated launch plan, builds its command spec, and calls its shared ProcessRegistry::spawn. The executable is the selected Java or javaw path, not a cmd/powershell wrapper. The Minecraft or Forge main class remains a JVM argument. Long JVM command lines use a Java argument file, without adding a shell process.

On Windows, the registry creates an unnamed non-inheritable private Job Object with kill-on-close and no breakaway flags. It spawns the root suspended, assigns the root before it can create children, then resumes its initial thread. The registry owns both the Child and the job handle. Descendants inherit job membership, not ownership of the job handle. Two separate reader threads drain the stdout and stderr pipes without blocking the registry mutex on pipe reads.

Registry list refreshes the root's retained process handle and the private job's active-process count. Wrapper exit alone must not mark a still-running game tree exited. Stop terminates only that job, waits for the root and job descendants, and releases the job. It does not discover or kill Java processes by executable name or PID ancestry.

The reported dev.4 failure has no proven core Job Object cause from source inspection. Desktop state bugs were identified separately: StopRequested was omitted by running/stop-target checks, and the status text was not cleared when the running profile set became empty. Desktop fixes are separate from these core fixtures.

## Added real-process fixtures

The existing windows_job tests already cover a detached child surviving root exit. New tests exercise a detached three-level process tree whose game inherits real stdout/stderr pipes and writes more than the anonymous pipe buffers on both streams. The wrapper and middle process exit before the game is stopped or released.

The Stop fixture holds a real synchronization handle to the exact game process and verifies its death, rather than trusting the registry's state alone. An unmanaged process running the same executable image remains alive. The owning job handle must not have HANDLE_FLAG_INHERIT. The natural-exit fixture verifies the exact game handle signals, a fresh registry snapshot reports Exited, an exit notification is published, the job handle is released, and clear_exited empties the registry.

Run on an authorized Windows machine or a verification-only Windows CI job before publishing:

    cargo test --locked --profile gpui-release -p launcher-core --lib windows_job -- --test-threads=1

The existing release workflow's Windows process-tree step already selects these tests. Adding fixtures does not authorize starting that workflow or publishing a release.

## Current evidence

Source inspection and scoped Rust syntax/format validation are complete. On the combined Linux snapshot, launcher-core compiled and the portable process_registry selector passed all 13 tests; managed_process_lifecycle passed all 3 tests. The run used the shared target directory with debug info disabled, incremental compilation disabled, and two build jobs. The native log is /home/kit/tbl-dev5-process-tests.log on fireboy-build. Native Windows compilation and execution of the new fixtures were not performed and remain pending authorized platform execution. Linux core tests cannot execute cfg(windows) bodies and are not Windows acceptance evidence. No user PC was accessed, no process outside disposable fixture trees was changed, and no CI/publish action was started for this audit.
