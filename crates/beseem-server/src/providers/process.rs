//! Spawning provider CLIs: no console window, explicit environment, killed on drop.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

pub fn command(program: &Path, args: &[String], env: &HashMap<String, String>, cwd: Option<&Path>) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a short command to completion (version probes, status checks).
pub async fn run_capture(program: &Path, args: &[&str], env: &HashMap<String, String>, timeout: Duration) -> Option<Output> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut cmd = command(program, &args, env, None);
    cmd.stdin(Stdio::null());
    let child = cmd.spawn().ok()?;
    let out = tokio::time::timeout(timeout, child.wait_with_output()).await.ok()?.ok()?;
    Some(Output {
        success: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// The current environment (used for probes that do not belong to an account).
pub fn current_env() -> HashMap<String, String> {
    std::env::vars().collect()
}
