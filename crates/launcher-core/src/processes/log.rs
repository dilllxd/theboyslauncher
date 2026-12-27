//! Keep credentials out of public process summaries and exported game logs.
use super::{
    LauncherDirectories, ManagedProcessSummary, ProcessCommandSpec, ProcessEnvVar, ProcessLogExport,
};
use crate::{display_path, write_private_file_atomic};
use anyhow::{ensure, Result};
use std::path::PathBuf;

pub fn export_process_log(
    summary: &ManagedProcessSummary,
    directories: &LauncherDirectories,
) -> Result<ProcessLogExport> {
    ensure!(
        !directories.log_dir.trim().is_empty(),
        "log directory is required"
    );
    let output_dir = PathBuf::from(&directories.log_dir).join("processes");
    let path = output_dir.join(format!(
        "{}-{}.log",
        summary.started_at_unix_seconds, summary.id
    ));
    write_private_file_atomic(&path, format_process_log(summary).as_bytes())?;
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
    tbl_log_redact::redact(&lines.join(
        "
",
    ))
}

pub(super) fn redact_process_command_spec(spec: &ProcessCommandSpec) -> ProcessCommandSpec {
    ProcessCommandSpec {
        executable: spec.executable.clone(),
        args: redact_process_args(&spec.args),
        working_dir: spec.working_dir.clone(),
        env: redact_process_env(&spec.env),
    }
}

pub(super) fn redact_process_args(args: &[String]) -> Vec<String> {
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
    let Some(key) = argument
        .strip_prefix("--")
        .or_else(|| argument.strip_prefix("-D"))
    else {
        return false;
    };
    matches!(
        key.to_ascii_lowercase().replace(['-', '_'], "").as_str(),
        "accesstoken"
            | "token"
            | "session"
            | "sessionid"
            | "clienttoken"
            | "refreshtoken"
            | "password"
            | "apikey"
            | "authorization"
    )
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

pub(super) fn is_sensitive_process_env_key(key: &str) -> bool {
    let normalized = key.to_ascii_lowercase().replace(['-', '_'], "");
    normalized.contains("token")
        || normalized.contains("secret")
        || normalized.contains("password")
        || normalized.contains("credential")
        || normalized.contains("apikey")
        || normalized.contains("authorization")
}
