//! Spawning provider CLIs: no console window, explicit environment, and the whole
//! process tree in one group (a Job Object on Windows, a process group on Unix), so
//! stopping a turn also stops whatever the CLI started. The group dies with Beseem.

use command_group::{AsyncCommandGroup, AsyncGroupChild};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

fn base_command(program: &Path, args: &[String], env: &HashMap<String, String>, cwd: Option<&Path>) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args).env_clear().envs(env).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd
}

/// Spawns `program` in its own process group, killed when the handle is dropped.
pub fn spawn_group(program: &Path, args: &[String], env: &HashMap<String, String>, cwd: Option<&Path>) -> io::Result<AsyncGroupChild> {
    let mut cmd = base_command(program, args, env, cwd);
    let mut group = cmd.group();
    group.kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        group.creation_flags(CREATE_NO_WINDOW);
    }
    group.spawn()
}

pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a short command to completion (version probes, status checks); killed on timeout.
pub async fn run_capture(program: &Path, args: &[&str], env: &HashMap<String, String>, timeout: Duration) -> Option<Output> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut child = spawn_group(program, &args, env, None).ok()?;
    drop(child.inner().stdin.take());
    let out = tokio::time::timeout(timeout, child.wait_with_output()).await.ok()?.ok()?;
    Some(Output {
        success: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// The current environment (probes that do not belong to an account).
pub fn current_env() -> HashMap<String, String> {
    std::env::vars().collect()
}
