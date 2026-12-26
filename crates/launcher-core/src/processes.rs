#[cfg(windows)]
use crate::WINDOWS_WINDOWLESS_PROCESS_FLAGS;
use crate::{
    apply_windowless_child_process, current_unix_seconds, display_path, ensure_safe_path_segment,
    write_private_file_atomic,
};
#[cfg(windows)]
use anyhow::Context;
use anyhow::{anyhow, bail, ensure, Result};
use shared::{
    LaunchPlan, LauncherDirectories, ManagedProcessState, ManagedProcessSummary,
    ProcessCommandSpec, ProcessEnvVar, ProcessLogExport, ProcessOutputLine, ProcessOutputStream,
    ProcessStartResult,
};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const PROCESS_OUTPUT_CAPACITY: usize = 1000;
const JAVA_ARG_FILE_THRESHOLD_CHARS: usize = 24_000;

pub fn build_process_command_spec(launch_plan: &LaunchPlan) -> Result<ProcessCommandSpec> {
    ensure!(
        !launch_plan.java_executable.trim().is_empty(),
        "java executable is required"
    );
    ensure!(
        !launch_plan.working_dir.trim().is_empty(),
        "working directory is required"
    );
    validate_launch_plan_java_executable(launch_plan)?;
    validate_launch_plan_artifacts(launch_plan)?;

    Ok(ProcessCommandSpec {
        executable: launch_plan.java_executable.clone(),
        args: launch_plan.arguments.clone(),
        working_dir: launch_plan.working_dir.clone(),
        env: vec![
            ProcessEnvVar {
                key: "THEBOYSLAUNCHER_PROFILE_ID".to_owned(),
                value: launch_plan.profile_id.clone(),
            },
            ProcessEnvVar {
                key: "THEBOYSLAUNCHER_PROFILE_NAME".to_owned(),
                value: launch_plan.profile_name.clone(),
            },
        ],
    })
}

fn validate_launch_plan_java_executable(launch_plan: &LaunchPlan) -> Result<()> {
    let executable = launch_plan.java_executable.trim();
    let path = Path::new(executable);
    let is_explicit_path =
        path.is_absolute() || executable.contains('/') || executable.contains('\\');
    if !is_explicit_path || path.is_file() {
        return Ok(());
    }
    bail!(
        "Java executable {} is missing. Install a managed Java runtime from Settings before launching.",
        executable
    )
}

fn validate_launch_plan_artifacts(launch_plan: &LaunchPlan) -> Result<()> {
    let missing = missing_launch_plan_artifacts(launch_plan)?;
    if missing.is_empty() {
        return Ok(());
    }
    if missing.len() == 1 {
        bail!(
            "launch artifact is missing: {}. Set up the profile files before launching.",
            missing[0]
        );
    }
    bail!(
        "launch artifacts are missing: {}. Set up the profile files before launching.",
        missing.join("; ")
    );
}

fn missing_launch_plan_artifacts(launch_plan: &LaunchPlan) -> Result<Vec<String>> {
    let mut missing = Vec::new();
    missing.extend(missing_launch_plan_classpath_entries(launch_plan)?);
    missing.extend(missing_launch_plan_module_path_entries(launch_plan)?);
    if let Some(asset_index) = missing_launch_plan_asset_index(launch_plan)? {
        missing.push(asset_index);
    }
    if let Some(natives_dir) = missing_launch_plan_natives_directory(launch_plan) {
        missing.push(natives_dir);
    }
    Ok(missing)
}

fn missing_launch_plan_classpath_entries(launch_plan: &LaunchPlan) -> Result<Vec<String>> {
    let Some((_, classpath)) = launch_plan_argument_value_for_any(
        &launch_plan.arguments,
        &["-cp", "-classpath", "--class-path"],
    )?
    else {
        return Ok(Vec::new());
    };

    let mut missing = Vec::new();
    for entry in classpath_entries(&classpath) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        if entry.contains('*') {
            if let Some(wildcard_issue) = classpath_wildcard_missing_artifact(entry)? {
                missing.push(wildcard_issue);
            }
            continue;
        }
        if !Path::new(entry).is_file() {
            missing.push(entry.to_owned());
        }
    }
    Ok(missing)
}

fn missing_launch_plan_module_path_entries(launch_plan: &LaunchPlan) -> Result<Vec<String>> {
    let Some((_, module_path)) =
        launch_plan_argument_value_for_any(&launch_plan.arguments, &["-p", "--module-path"])?
    else {
        return Ok(Vec::new());
    };

    let mut missing = Vec::new();
    for entry in classpath_entries(&module_path) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        if entry.contains('*') {
            if let Some(wildcard_issue) = classpath_wildcard_missing_artifact(entry)? {
                missing.push(format!("module path {wildcard_issue}"));
            }
            continue;
        }
        if !Path::new(entry).is_file() {
            missing.push(format!("module path {entry}"));
        }
    }
    Ok(missing)
}

fn missing_launch_plan_asset_index(launch_plan: &LaunchPlan) -> Result<Option<String>> {
    let assets_dir = launch_plan_argument_value_checked(&launch_plan.arguments, "--assetsDir")?;
    let asset_index = launch_plan_argument_value_checked(&launch_plan.arguments, "--assetIndex")?;
    let (assets_dir, asset_index) = match (assets_dir, asset_index) {
        (Some(assets_dir), Some(asset_index)) => (assets_dir, asset_index),
        (Some(_), None) => return Ok(None),
        (None, Some(_)) => {
            return Ok(Some(
                "asset launch argument --assetIndex requires --assetsDir".to_owned(),
            ));
        }
        (None, None) => return Ok(None),
    };
    ensure_safe_path_segment(&asset_index, "Minecraft asset index id")?;
    let asset_index_path = PathBuf::from(assets_dir)
        .join("indexes")
        .join(format!("{asset_index}.json"));
    if asset_index_path.is_file() {
        return Ok(None);
    }
    Ok(Some(format!(
        "asset index {}",
        display_path(&asset_index_path)
    )))
}

fn missing_launch_plan_natives_directory(launch_plan: &LaunchPlan) -> Option<String> {
    let natives_dir = launch_plan
        .arguments
        .iter()
        .find_map(|argument| argument.strip_prefix("-Djava.library.path="))?;
    if Path::new(natives_dir).is_dir() {
        return None;
    }
    Some(format!("natives directory {natives_dir}"))
}

#[cfg(test)]
pub(super) fn launch_plan_argument_value(arguments: &[String], name: &str) -> Option<String> {
    arguments
        .windows(2)
        .find_map(|pair| (pair[0] == name).then(|| pair[1].clone()))
}

fn launch_plan_argument_value_for_any<'a>(
    arguments: &[String],
    names: &'a [&'a str],
) -> Result<Option<(&'a str, String)>> {
    for name in names {
        if let Some(value) = launch_plan_argument_value_checked(arguments, name)? {
            return Ok(Some((name, value)));
        }
    }
    Ok(None)
}

fn launch_plan_argument_value_checked(arguments: &[String], name: &str) -> Result<Option<String>> {
    let Some(index) = arguments.iter().position(|argument| argument == name) else {
        return Ok(None);
    };
    let value = arguments
        .get(index + 1)
        .ok_or_else(|| anyhow!("launch argument '{name}' is missing a value"))?
        .trim();
    ensure!(
        !value.is_empty(),
        "launch argument '{name}' is missing a value"
    );
    ensure!(
        !looks_like_launch_option(value),
        "launch argument '{name}' is missing a value"
    );
    Ok(Some(value.to_owned()))
}

fn looks_like_launch_option(value: &str) -> bool {
    value.starts_with('-')
}

pub(super) fn classpath_entries(classpath: &str) -> Vec<&str> {
    let separator = if cfg!(windows) { ';' } else { ':' };
    classpath.split(separator).collect()
}

fn classpath_wildcard_missing_artifact(entry: &str) -> Result<Option<String>> {
    if !entry.contains('*') {
        return Ok(None);
    }
    let Some(parent) = entry
        .strip_suffix("/*")
        .or_else(|| entry.strip_suffix("\\*"))
    else {
        return Ok(Some(format!("unsupported classpath wildcard {entry}")));
    };
    ensure!(
        !parent.trim().is_empty(),
        "classpath wildcard parent directory is required"
    );
    let parent = Path::new(parent);
    if parent.is_dir() {
        return Ok(None);
    }
    Ok(Some(format!(
        "classpath wildcard directory {}",
        display_path(parent)
    )))
}

pub fn prepare_process_working_dir(spec: &ProcessCommandSpec) -> Result<()> {
    ensure!(
        !spec.working_dir.trim().is_empty(),
        "working directory is required"
    );
    fs::create_dir_all(&spec.working_dir)?;
    fs::create_dir_all(Path::new(&spec.working_dir).join("tmp/jna"))?;
    Ok(())
}

pub(super) fn process_spawn_args(spec: &ProcessCommandSpec) -> Result<Vec<String>> {
    if !should_use_java_argument_file(spec) {
        return Ok(spec.args.clone());
    }

    let arg_file = materialize_java_argument_file(spec)?;
    Ok(vec![format!("@{}", display_path(&arg_file))])
}

fn should_use_java_argument_file(spec: &ProcessCommandSpec) -> bool {
    if !is_java_executable(&spec.executable) {
        return false;
    }
    spec.args.iter().map(|arg| arg.len() + 1).sum::<usize>() > JAVA_ARG_FILE_THRESHOLD_CHARS
}

fn is_java_executable(executable: &str) -> bool {
    Path::new(executable)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.to_ascii_lowercase().starts_with("java"))
        .unwrap_or(false)
}

fn materialize_java_argument_file(spec: &ProcessCommandSpec) -> Result<PathBuf> {
    let arg_file_dir = PathBuf::from(&spec.working_dir)
        .join(".theboyslauncher")
        .join("launch-args");
    fs::create_dir_all(&arg_file_dir)?;
    let arg_file = arg_file_dir.join(format!("{}.args", Uuid::new_v4()));
    let contents = spec
        .args
        .iter()
        .map(|arg| quote_java_argument_file_arg(arg))
        .collect::<Vec<_>>()
        .join("\n");
    write_private_file_atomic(&arg_file, contents.as_bytes())?;
    Ok(arg_file)
}

fn quote_java_argument_file_arg(arg: &str) -> String {
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    for character in arg.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

pub fn spawn_process(spec: &ProcessCommandSpec) -> Result<ProcessStartResult> {
    ensure!(!spec.executable.trim().is_empty(), "executable is required");
    prepare_process_working_dir(spec)?;
    let spawn_args = process_spawn_args(spec)?;

    let mut command = Command::new(&spec.executable);
    command
        .args(&spawn_args)
        .current_dir(&spec.working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for env_var in &spec.env {
        command.env(&env_var.key, &env_var.value);
    }
    apply_windowless_child_process(&mut command);

    let child = command.spawn()?;
    Ok(ProcessStartResult {
        process_id: child.id(),
        command: spec.clone(),
    })
}

pub struct ProcessRegistry {
    processes: Mutex<BTreeMap<Uuid, ManagedProcess>>,
    subscribers: Arc<Mutex<Vec<Sender<ManagedProcessSummary>>>>,
}

struct ManagedProcess {
    child: Child,
    #[cfg(windows)]
    job: Option<WindowsProcessJob>,
    command: ProcessCommandSpec,
    state: ManagedProcessState,
    exit_code: Option<i32>,
    stop_requested: bool,
    started_at_unix_seconds: u64,
    exited_at_unix_seconds: Option<u64>,
    output: Arc<Mutex<ProcessOutput>>,
    lifecycle: Arc<Mutex<ProcessLifecycleSnapshot>>,
}

#[derive(Clone)]
struct ProcessLifecycleSnapshot {
    state: ManagedProcessState,
    stop_requested: bool,
    exit_code: Option<i32>,
    exited_at_unix_seconds: Option<u64>,
}

impl ProcessRegistry {
    pub fn new() -> Self {
        Self {
            processes: Mutex::new(BTreeMap::new()),
            subscribers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn spawn(&self, spec: ProcessCommandSpec) -> Result<ManagedProcessSummary> {
        ensure!(!spec.executable.trim().is_empty(), "executable is required");
        prepare_process_working_dir(&spec)?;
        let spawn_args = process_spawn_args(&spec)?;

        let mut command = Command::new(&spec.executable);
        command
            .args(&spawn_args)
            .current_dir(&spec.working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for env_var in &spec.env {
            command.env(&env_var.key, &env_var.value);
        }
        apply_windowless_child_process(&mut command);

        #[cfg(windows)]
        let (mut child, job) = spawn_windows_managed_process(&mut command)?;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Give each launch its own group before the wrapper can spawn Java.
            command.process_group(0);
        }
        #[cfg(not(windows))]
        let mut child = command.spawn()?;
        let process_id = child.id();
        let id = Uuid::new_v4();
        let output = Arc::new(Mutex::new(ProcessOutput::default()));
        let started_at_unix_seconds = current_unix_seconds();
        let lifecycle = Arc::new(Mutex::new(ProcessLifecycleSnapshot {
            state: ManagedProcessState::Running,
            stop_requested: false,
            exit_code: None,
            exited_at_unix_seconds: None,
        }));
        if let Some(stdout) = child.stdout.take() {
            spawn_output_reader(
                stdout,
                ProcessOutputStream::Stdout,
                ProcessUpdateContext {
                    id,
                    process_id,
                    command: spec.clone(),
                    started_at_unix_seconds,
                    output: Arc::clone(&output),
                    lifecycle: Arc::clone(&lifecycle),
                    subscribers: Arc::clone(&self.subscribers),
                },
            );
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_output_reader(
                stderr,
                ProcessOutputStream::Stderr,
                ProcessUpdateContext {
                    id,
                    process_id,
                    command: spec.clone(),
                    started_at_unix_seconds,
                    output: Arc::clone(&output),
                    lifecycle: Arc::clone(&lifecycle),
                    subscribers: Arc::clone(&self.subscribers),
                },
            );
        }
        let managed = ManagedProcess {
            child,
            #[cfg(windows)]
            job: Some(job),
            command: spec,
            state: ManagedProcessState::Running,
            exit_code: None,
            stop_requested: false,
            started_at_unix_seconds,
            exited_at_unix_seconds: None,
            output,
            lifecycle,
        };
        let summary = managed.summary(id, process_id);

        self.processes
            .lock()
            .map_err(|_| anyhow!("process registry lock is poisoned"))?
            .insert(id, managed);

        self.broadcast(&summary)?;
        Ok(summary)
    }

    pub fn list(&self) -> Result<Vec<ManagedProcessSummary>> {
        let mut processes = self
            .processes
            .lock()
            .map_err(|_| anyhow!("process registry lock is poisoned"))?;
        let changed = refresh_processes(&mut processes)?;

        let summaries = processes
            .iter()
            .map(|(id, process)| process.summary(*id, process.child.id()))
            .collect::<Vec<_>>();
        drop(processes);
        for summary in changed {
            self.broadcast(&summary)?;
        }
        Ok(summaries)
    }

    pub fn clear_exited(&self) -> Result<Vec<ManagedProcessSummary>> {
        let mut processes = self
            .processes
            .lock()
            .map_err(|_| anyhow!("process registry lock is poisoned"))?;
        let changed = refresh_processes(&mut processes)?;
        processes.retain(|_, process| process.state != ManagedProcessState::Exited);
        let summaries = processes
            .iter()
            .map(|(id, process)| process.summary(*id, process.child.id()))
            .collect::<Vec<_>>();
        drop(processes);
        for summary in changed {
            self.broadcast(&summary)?;
        }
        Ok(summaries)
    }

    pub fn stop(&self, id: Uuid) -> Result<ManagedProcessSummary> {
        let (changed, stop_requested, summary) = {
            let mut processes = self
                .processes
                .lock()
                .map_err(|_| anyhow!("process registry lock is poisoned"))?;
            let changed = refresh_processes(&mut processes)?;

            let process = processes
                .get_mut(&id)
                .ok_or_else(|| anyhow!("managed process not found: {id}"))?;
            let mut stop_requested = None;
            if process.state != ManagedProcessState::Exited {
                process.state = ManagedProcessState::StopRequested;
                process.stop_requested = true;
                process.sync_lifecycle_snapshot()?;
                stop_requested = Some(process.summary(id, process.child.id()));
                #[cfg(windows)]
                process
                    .job
                    .as_ref()
                    .context("running process has no Windows job")?
                    .terminate()?;
                #[cfg(not(windows))]
                terminate_child_process(&mut process.child)?;
                let status = process.child.wait()?;
                process.exit_code = status.code();
                #[cfg(windows)]
                {
                    process
                        .job
                        .as_ref()
                        .context("running process has no Windows job")?
                        .wait_until_empty()?;
                    process.job.take();
                }
                process.state = ManagedProcessState::Exited;
                process.exited_at_unix_seconds = Some(current_unix_seconds());
                process.sync_lifecycle_snapshot()?;
            }

            (
                changed,
                stop_requested,
                process.summary(id, process.child.id()),
            )
        };
        let already_broadcast = changed
            .iter()
            .any(|changed_summary| changed_summary.id == id);
        let stop_was_requested = stop_requested.is_some();
        for changed_summary in changed {
            self.broadcast(&changed_summary)?;
        }
        if let Some(stop_requested) = stop_requested {
            self.broadcast(&stop_requested)?;
        }
        if stop_was_requested && !already_broadcast {
            self.broadcast(&summary)?;
        }
        Ok(summary)
    }

    pub fn wait_for_startup(
        &self,
        id: Uuid,
        grace_period: Duration,
    ) -> Result<ManagedProcessSummary> {
        let deadline = Instant::now() + grace_period;
        loop {
            let (changed, summary) = {
                let mut processes = self
                    .processes
                    .lock()
                    .map_err(|_| anyhow!("process registry lock is poisoned"))?;
                let changed = refresh_processes(&mut processes)?;
                let process = processes
                    .get(&id)
                    .ok_or_else(|| anyhow!("managed process not found: {id}"))?;
                (changed, process.summary(id, process.child.id()))
            };
            for changed_summary in changed {
                self.broadcast(&changed_summary)?;
            }
            if summary.state != ManagedProcessState::Running || Instant::now() >= deadline {
                return Ok(summary);
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn export_log(
        &self,
        id: Uuid,
        directories: &LauncherDirectories,
    ) -> Result<ProcessLogExport> {
        let (changed, summary) = {
            let mut processes = self
                .processes
                .lock()
                .map_err(|_| anyhow!("process registry lock is poisoned"))?;
            let changed = refresh_processes(&mut processes)?;
            let process = processes
                .get(&id)
                .ok_or_else(|| anyhow!("managed process not found: {id}"))?;
            (changed, process.summary(id, process.child.id()))
        };
        for changed_summary in changed {
            self.broadcast(&changed_summary)?;
        }
        export_process_log(&summary, directories)
    }

    pub fn subscribe(&self) -> Result<Receiver<ManagedProcessSummary>> {
        let (tx, rx) = mpsc::channel();
        self.subscribers
            .lock()
            .map_err(|_| anyhow!("process registry subscriber list is poisoned"))?
            .push(tx);
        Ok(rx)
    }

    fn broadcast(&self, summary: &ManagedProcessSummary) -> Result<()> {
        broadcast_process_summary(&self.subscribers, summary)
    }
}

impl Default for ProcessRegistry {
    fn default() -> Self {
        Self::new()
    }
}

// A job is private to one launch and inherited by all descendants. Never
// rediscover Java by image name or PID ancestry: a wrapper may already be gone,
// and a reused PID can identify an unrelated process.
#[cfg(windows)]
struct WindowsProcessJob(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl WindowsProcessJob {
    fn new() -> Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        // SAFETY: null attributes create a non-inheritable, unnamed job. The
        // successful handle is immediately owned and closed exactly once.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        ensure!(
            !raw.is_null(),
            "create Windows game job: {}",
            std::io::Error::last_os_error()
        );
        let job = Self(unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // No BREAKAWAY flags or UI limits. This supports nested launcher jobs
        // on Windows 8+ without letting game children escape their launch job.
        let result = unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        };
        ensure!(
            result != 0,
            "configure Windows game job: {}",
            std::io::Error::last_os_error()
        );
        Ok(job)
    }

    fn active_processes(&self) -> Result<u32> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the owned job remains live and the buffer matches the class.
        let result = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of_val(&accounting) as u32,
                std::ptr::null_mut(),
            )
        };
        ensure!(
            result != 0,
            "query Windows game job: {}",
            std::io::Error::last_os_error()
        );
        Ok(accounting.ActiveProcesses)
    }

    fn terminate(&self) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: this private job contains only this launch's process tree.
        let result = unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0.as_raw_handle(), 1)
        };
        ensure!(
            result != 0,
            "stop Windows game job: {}",
            std::io::Error::last_os_error()
        );
        Ok(())
    }

    fn wait_until_empty(&self) -> Result<()> {
        // TerminateJobObject is asynchronous. Do not advertise Exited or release
        // the job until every descendant is gone. Polling can finish a slow stop
        // later, and another Stop can retry a failed termination.
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.active_processes()? != 0 {
            ensure!(
                Instant::now() < deadline,
                "Windows game processes are still stopping"
            );
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}

#[cfg(windows)]
fn spawn_windows_managed_process(command: &mut Command) -> Result<(Child, WindowsProcessJob)> {
    use std::os::windows::{io::AsRawHandle, process::CommandExt};
    use windows_sys::Win32::System::{
        JobObjects::AssignProcessToJobObject, Threading::CREATE_SUSPENDED,
    };
    let job = WindowsProcessJob::new()?;
    // The primary thread cannot execute Java or spawn a wrapper child before
    // assignment. Preserve the existing console-hiding flags when suspending.
    command.creation_flags(WINDOWS_WINDOWLESS_PROCESS_FLAGS | CREATE_SUSPENDED);
    let mut child = command.spawn().context("spawn suspended Windows game")?;
    let setup = (|| -> Result<()> {
        // SAFETY: both handles are borrowed live objects. Empty jobs nest under
        // any inherited outer job; failure is explicit, never an untracked launch.
        let assigned =
            unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), child.as_raw_handle()) };
        ensure!(
            assigned != 0,
            "assign Windows game job: {}",
            std::io::Error::last_os_error()
        );
        resume_windows_game_thread(child.id())
    })();
    if let Err(error) = setup {
        // A failed assignment leaves a suspended child outside our job. Kill
        // and reap that exact Child handle as well as closing the private job.
        if let Err(cleanup_error) = child.kill() {
            return Err(error.context(format!(
                "could not clean up suspended game: {cleanup_error}"
            )));
        }
        let _ = child.wait();
        return Err(error);
    }
    Ok((child, job))
}

#[cfg(windows)]
fn resume_windows_game_thread(process_id: u32) -> Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                THREADENTRY32,
            },
            Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
        },
    };
    // Rust 1.99 has no stable Child::main_thread_handle. The process was created
    // suspended, so it cannot have created additional application threads.
    // Enumerate only to locate its initial thread, never to find/kill game PIDs.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    ensure!(
        raw != INVALID_HANDLE_VALUE,
        "snapshot suspended game thread: {}",
        std::io::Error::last_os_error()
    );
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        if entry.th32OwnerProcessID == process_id {
            let raw = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            ensure!(
                !raw.is_null(),
                "open suspended game thread: {}",
                std::io::Error::last_os_error()
            );
            let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
            let previous_count = unsafe { ResumeThread(thread.as_raw_handle()) };
            ensure!(
                previous_count == 1,
                "resume suspended game thread (suspend count {previous_count}): {}",
                std::io::Error::last_os_error()
            );
            return Ok(());
        }
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    bail!("could not locate suspended Windows game thread")
}

#[cfg(not(windows))]
fn terminate_child_process(child: &mut Child) -> Result<()> {
    #[cfg(unix)]
    {
        let leader = libc::pid_t::try_from(child.id())?;
        // The registry holds the unreaped Child and its lock until wait(), so this
        // PID cannot be recycled. Never target a group inferred from a stale ID,
        // the launcher's own group, or a group the child joined after starting.
        // SAFETY: getpgid/getpgrp take no pointers. killpg is called only with
        // the verified positive ID assigned by process_group(0) at spawn.
        unsafe {
            if leader > 1 && leader != libc::getpgrp() && libc::getpgid(leader) == leader {
                if libc::killpg(leader, libc::SIGKILL) == 0 {
                    return Ok(());
                }
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error.into());
                }
            }
        }
    }
    child.kill()?;
    Ok(())
}

impl ManagedProcess {
    fn sync_lifecycle_snapshot(&self) -> Result<()> {
        let mut lifecycle = self
            .lifecycle
            .lock()
            .map_err(|_| anyhow!("process lifecycle lock is poisoned"))?;
        lifecycle.state = self.state.clone();
        lifecycle.stop_requested = self.stop_requested;
        lifecycle.exit_code = self.exit_code;
        lifecycle.exited_at_unix_seconds = self.exited_at_unix_seconds;
        Ok(())
    }

    fn summary(&self, id: Uuid, process_id: u32) -> ManagedProcessSummary {
        let runtime_until = self
            .exited_at_unix_seconds
            .unwrap_or_else(current_unix_seconds)
            .max(self.started_at_unix_seconds);
        let (total_output_line_count, output) = self
            .output
            .lock()
            .map(|output| output.snapshot())
            .unwrap_or_default();
        let dropped_output_line_count = total_output_line_count.saturating_sub(output.len() as u64);
        ManagedProcessSummary {
            id,
            process_id,
            command: redact_process_command_spec(&self.command),
            state: self.state.clone(),
            stop_requested: self.stop_requested,
            exit_code: self.exit_code,
            started_at_unix_seconds: self.started_at_unix_seconds,
            exited_at_unix_seconds: self.exited_at_unix_seconds,
            runtime_seconds: runtime_until.saturating_sub(self.started_at_unix_seconds),
            total_output_line_count,
            dropped_output_line_count,
            output,
        }
    }
}

fn refresh_processes(
    processes: &mut BTreeMap<Uuid, ManagedProcess>,
) -> Result<Vec<ManagedProcessSummary>> {
    let mut changed = Vec::new();
    for (id, process) in processes.iter_mut() {
        if process.state != ManagedProcessState::Exited {
            let status = process.child.try_wait()?;
            #[cfg(windows)]
            let tree_exited = process
                .job
                .as_ref()
                .context("running process has no Windows job")?
                .active_processes()?
                == 0;
            #[cfg(not(windows))]
            let tree_exited = true;
            if let Some(status) = status.filter(|_| tree_exited) {
                process.exit_code = status.code();
                #[cfg(windows)]
                process.job.take();
                process.state = ManagedProcessState::Exited;
                process.exited_at_unix_seconds = Some(current_unix_seconds());
                process.sync_lifecycle_snapshot()?;
                changed.push(process.summary(*id, process.child.id()));
            }
        }
    }
    Ok(changed)
}

pub fn export_process_log(
    summary: &ManagedProcessSummary,
    directories: &LauncherDirectories,
) -> Result<ProcessLogExport> {
    ensure!(
        !directories.log_dir.trim().is_empty(),
        "log directory is required"
    );
    let output_dir = PathBuf::from(&directories.log_dir).join("processes");
    fs::create_dir_all(&output_dir)?;
    let path = output_dir.join(format!(
        "{}-{}.log",
        summary.started_at_unix_seconds, summary.id
    ));
    fs::write(&path, format_process_log(summary))?;
    Ok(ProcessLogExport {
        managed_process_id: summary.id,
        process_id: summary.process_id,
        path: display_path(&path),
        line_count: summary.output.len(),
        total_output_line_count: summary.total_output_line_count,
        dropped_output_line_count: summary.dropped_output_line_count,
    })
}

fn format_process_log(summary: &ManagedProcessSummary) -> String {
    let mut lines = vec![
        format!("managedProcessId: {}", summary.id),
        format!("processId: {}", summary.process_id),
        format!("state: {:?}", summary.state),
        format!("exitCode: {:?}", summary.exit_code),
        format!("startedAtUnixSeconds: {}", summary.started_at_unix_seconds),
        format!("exitedAtUnixSeconds: {:?}", summary.exited_at_unix_seconds),
        format!("runtimeSeconds: {}", summary.runtime_seconds),
        format!("totalOutputLineCount: {}", summary.total_output_line_count),
        format!(
            "droppedOutputLineCount: {}",
            summary.dropped_output_line_count
        ),
        format!("capturedOutputLineCount: {}", summary.output.len()),
        format!("executable: {}", summary.command.executable),
        format!("workingDir: {}", summary.command.working_dir),
        format!(
            "args: {}",
            redact_process_args(&summary.command.args).join(" ")
        ),
        "env:".to_owned(),
    ];
    for env_var in redact_process_env(&summary.command.env) {
        lines.push(format!("  {}={}", env_var.key, env_var.value));
    }
    lines.extend([String::new(), "output:".to_owned()]);
    for line in &summary.output {
        lines.push(format!("{:?}: {}", line.stream, line.line));
    }
    lines.push(String::new());
    lines.join("\n")
}

fn redact_process_command_spec(spec: &ProcessCommandSpec) -> ProcessCommandSpec {
    ProcessCommandSpec {
        executable: spec.executable.clone(),
        args: redact_process_args(&spec.args),
        working_dir: spec.working_dir.clone(),
        env: redact_process_env(&spec.env),
    }
}

fn redact_process_args(args: &[String]) -> Vec<String> {
    let mut redacted = Vec::with_capacity(args.len());
    let mut redact_next = false;
    for argument in args {
        if redact_next {
            redacted.push("[redacted]".to_owned());
            redact_next = false;
            continue;
        }
        if is_sensitive_process_arg(argument) {
            redacted.push(argument.clone());
            redact_next = true;
        } else if let Some((key, _)) = argument.split_once('=') {
            if is_sensitive_process_arg(key) {
                redacted.push(format!("{key}=[redacted]"));
            } else {
                redacted.push(argument.clone());
            }
        } else {
            redacted.push(argument.clone());
        }
    }
    redacted
}

fn is_sensitive_process_arg(argument: &str) -> bool {
    matches!(argument, "--accessToken" | "--access_token" | "--token")
}

fn redact_process_env(env: &[ProcessEnvVar]) -> Vec<ProcessEnvVar> {
    env.iter()
        .map(|env_var| ProcessEnvVar {
            key: env_var.key.clone(),
            value: if is_sensitive_process_env_key(&env_var.key) {
                "[redacted]".to_owned()
            } else {
                env_var.value.clone()
            },
        })
        .collect()
}

fn is_sensitive_process_env_key(key: &str) -> bool {
    let normalized = key.to_ascii_lowercase();
    normalized.contains("token")
        || normalized.contains("secret")
        || normalized.contains("password")
        || normalized.contains("credential")
}

#[derive(Default)]
struct ProcessOutput {
    total: u64,
    lines: VecDeque<ProcessOutputLine>,
}

impl ProcessOutput {
    fn push(&mut self, line: ProcessOutputLine) {
        if self.lines.len() == PROCESS_OUTPUT_CAPACITY {
            self.lines.pop_front();
        }
        self.total += 1;
        self.lines.push_back(line);
    }

    fn snapshot(&self) -> (u64, Vec<ProcessOutputLine>) {
        (self.total, self.lines.iter().cloned().collect())
    }
}

struct ProcessUpdateContext {
    id: Uuid,
    process_id: u32,
    command: ProcessCommandSpec,
    started_at_unix_seconds: u64,
    output: Arc<Mutex<ProcessOutput>>,
    lifecycle: Arc<Mutex<ProcessLifecycleSnapshot>>,
    subscribers: Arc<Mutex<Vec<Sender<ManagedProcessSummary>>>>,
}

fn spawn_output_reader<R>(reader: R, stream: ProcessOutputStream, context: ProcessUpdateContext)
where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if bytes.last() == Some(&b'\n') {
                bytes.pop();
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
            }
            // A mod or native library may print local-encoding bytes. Keep draining
            // the pipe so later diagnostics still reach the console.
            let line = String::from_utf8_lossy(&bytes).into_owned();
            let (total_output_line_count, output_snapshot) = {
                let Ok(mut output) = context.output.lock() else {
                    break;
                };
                output.push(ProcessOutputLine {
                    stream: stream.clone(),
                    line,
                });
                // The native desktop polls the registry. Only live subscribers need
                // a full history and command snapshot for each incoming line.
                if !context.subscribers.lock().is_ok_and(|s| !s.is_empty()) {
                    continue;
                }
                output.snapshot()
            };
            let dropped_output_line_count =
                total_output_line_count.saturating_sub(output_snapshot.len() as u64);
            let lifecycle = match context.lifecycle.lock() {
                Ok(lifecycle) => lifecycle.clone(),
                Err(_) => break,
            };
            let runtime_until = lifecycle
                .exited_at_unix_seconds
                .unwrap_or_else(current_unix_seconds)
                .max(context.started_at_unix_seconds);
            let summary = ManagedProcessSummary {
                id: context.id,
                process_id: context.process_id,
                command: redact_process_command_spec(&context.command),
                state: lifecycle.state,
                stop_requested: lifecycle.stop_requested,
                exit_code: lifecycle.exit_code,
                started_at_unix_seconds: context.started_at_unix_seconds,
                exited_at_unix_seconds: lifecycle.exited_at_unix_seconds,
                runtime_seconds: runtime_until.saturating_sub(context.started_at_unix_seconds),
                total_output_line_count,
                dropped_output_line_count,
                output: output_snapshot,
            };
            let _ = broadcast_process_summary(&context.subscribers, &summary);
        }
    });
}

fn broadcast_process_summary(
    subscribers: &Arc<Mutex<Vec<Sender<ManagedProcessSummary>>>>,
    summary: &ManagedProcessSummary,
) -> Result<()> {
    let mut subscribers = subscribers
        .lock()
        .map_err(|_| anyhow!("process registry subscriber list is poisoned"))?;
    subscribers.retain(|subscriber| subscriber.send(summary.clone()).is_ok());
    Ok(())
}

#[cfg(test)]
mod tests;
