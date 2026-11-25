//! Finding the provider CLIs.

use super::process::{current_env, run_capture};
use beseem_core::ProviderKind;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutableSource {
    /// Already installed on the PC.
    System,
    /// Downloaded by Beseem into its data folder.
    Managed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedExecutable {
    pub path: PathBuf,
    pub version: String,
    pub source: ExecutableSource,
    /// Folders to prepend to PATH for this binary (helper executables shipped with it).
    pub path_dirs: Vec<PathBuf>,
}

pub type Version = (u32, u32, u32);

/// First `x.y.z` in a text.
pub fn parse_version(text: &str) -> Option<Version> {
    let re = regex::Regex::new(r"(\d+)\.(\d+)\.(\d+)").expect("valid regex");
    let c = re.captures(text)?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?))
}

/// Exactly `x.y.z` (no pre-release suffix).
pub fn parse_release(text: &str) -> Option<Version> {
    let re = regex::Regex::new(r"^(\d+)\.(\d+)\.(\d+)$").expect("valid regex");
    let c = re.captures(text.trim())?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?))
}

pub fn version_string(v: Version) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// `<binary> --version`, parsed.
pub async fn probe(binary: &std::path::Path) -> Option<String> {
    let out = run_capture(binary, &["--version"], &current_env(), Duration::from_secs(15)).await?;
    if !out.success {
        return None;
    }
    parse_version(&out.stdout).map(version_string)
}

async fn find_on_path(name: &str) -> Vec<PathBuf> {
    let (finder, args): (&str, Vec<&str>) = if cfg!(windows) { ("where", vec![name]) } else { ("which", vec!["-a", name]) };
    let Some(out) = run_capture(std::path::Path::new(finder), &args, &current_env(), Duration::from_secs(10)).await else {
        return Vec::new();
    };
    if !out.success {
        return Vec::new();
    }
    out.stdout.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).collect()
}

/// The CLI already on the PC, when it works and is recent enough for this build.
/// Windows `.cmd`/`.ps1` shims are skipped: only native binaries are spawned.
pub async fn find_system(provider: ProviderKind, min_version: &str) -> Option<ResolvedExecutable> {
    let min = parse_version(min_version)?;
    for candidate in find_on_path(provider.as_str()).await {
        if cfg!(windows) && !candidate.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
            continue;
        }
        let Some(version) = probe(&candidate).await else { continue };
        if parse_version(&version).is_some_and(|v| v >= min) {
            return Some(ResolvedExecutable { path: candidate, version, source: ExecutableSource::System, path_dirs: Vec::new() });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("2.1.332 (Claude Code)"), Some((2, 1, 332)));
        assert_eq!(parse_version("codex-cli 0.172.0"), Some((0, 172, 0)));
        assert_eq!(parse_release("0.172.0-win32-x64"), None);
        assert_eq!(parse_release("0.3.332"), Some((0, 3, 332)));
    }
}
