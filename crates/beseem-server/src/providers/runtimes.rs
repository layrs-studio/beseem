//! Downloads, verifies and updates the provider CLIs inside Beseem's data folder
//! (never globally), from the official npm packages that the providers' own SDKs
//! use. Each tarball is checked against the registry's sha512 integrity.
//!
//!   <data>/runtimes/<provider>/<release>/package/...   one folder per release
//!   <data>/runtimes/<provider>/active.json             pointer, swapped atomically

use super::executables::{parse_release, probe, version_string, ExecutableSource, ResolvedExecutable, Version};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use beseem_core::rpc::{RuntimePhase, RuntimeProgress};
use beseem_core::ProviderKind;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::{broadcast, Mutex};

#[derive(Debug, Clone)]
pub struct RuntimeSpec {
    pub provider: ProviderKind,
    /// npm package holding the native binary for this platform.
    pub package_name: String,
    /// Suffix appended to a release to get the platform package version ("" or "-win32-x64").
    pub version_suffix: String,
    /// Releases accepted by this build: same major, minor ≥ (and patch ≥ when same minor).
    pub min_release: Version,
    pub same_minor: bool,
    /// Paths (relative to the unpacked tarball) where the binary may be.
    pub binary_candidates: Vec<PathBuf>,
    /// Helper folders to put on PATH, relative to the binary's package root.
    pub path_dirs: Vec<PathBuf>,
    /// Oldest CLI (`--version`) accepted from the PC.
    pub min_cli_version: String,
}

impl RuntimeSpec {
    pub fn accepts(&self, release: &str) -> bool {
        let Some(v) = parse_release(release) else { return false };
        let min = self.min_release;
        v.0 == min.0 && if self.same_minor { v.1 == min.1 && v.2 >= min.2 } else { v >= min }
    }

    fn package_version(&self, release: &str) -> String {
        format!("{release}{}", self.version_suffix)
    }
}

fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// Versions this build was written against. Raise them with the protocol code;
/// newer CLIs are accepted, older ones are not.
pub fn default_specs() -> HashMap<ProviderKind, RuntimeSpec> {
    let key = platform_key();
    let triple = match key.as_str() {
        "win32-x64" => "x86_64-pc-windows-msvc",
        "win32-arm64" => "aarch64-pc-windows-msvc",
        "darwin-x64" => "x86_64-apple-darwin",
        "darwin-arm64" => "aarch64-apple-darwin",
        "linux-x64" => "x86_64-unknown-linux-musl",
        "linux-arm64" => "aarch64-unknown-linux-musl",
        _ => "unsupported",
    };
    let vendor = PathBuf::from("package").join("vendor").join(triple);
    HashMap::from([
        (
            ProviderKind::Claude,
            RuntimeSpec {
                provider: ProviderKind::Claude,
                // The Claude Agent SDK's native Claude Code build for this platform.
                package_name: format!("@anthropic-ai/claude-agent-sdk-{key}"),
                version_suffix: String::new(),
                min_release: (0, 3, 332),
                same_minor: true,
                binary_candidates: vec![PathBuf::from("package").join(exe("claude"))],
                path_dirs: vec![],
                min_cli_version: "2.1.332".into(),
            },
        ),
        (
            ProviderKind::Codex,
            RuntimeSpec {
                provider: ProviderKind::Codex,
                package_name: "@openai/codex".into(),
                version_suffix: format!("-{key}"),
                min_release: (0, 172, 0),
                same_minor: false,
                binary_candidates: vec![vendor.join("bin").join(exe("codex")), vendor.join("codex").join(exe("codex"))],
                path_dirs: vec![vendor.join("codex-path"), vendor.join("path")],
                min_cli_version: "0.172.0".into(),
            },
        ),
    ])
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveRuntime {
    pub release: String,
    pub path: PathBuf,
    pub path_dirs: Vec<PathBuf>,
    pub cli_version: String,
    pub integrity: String,
    pub installed_at: String,
}

impl ActiveRuntime {
    pub fn executable(&self) -> ResolvedExecutable {
        ResolvedExecutable {
            path: self.path.clone(),
            version: self.cli_version.clone(),
            source: ExecutableSource::Managed,
            path_dirs: self.path_dirs.clone(),
        }
    }
}

/// Replaces `<binary> --version` (tests).
pub type ProbeFn = Arc<dyn Fn(&Path) -> Option<String> + Send + Sync>;

pub struct RuntimeManager {
    probe: Option<ProbeFn>,
    data_dir: PathBuf,
    registry: String,
    http: reqwest::Client,
    specs: HashMap<ProviderKind, RuntimeSpec>,
    locks: HashMap<ProviderKind, Arc<Mutex<()>>>,
    progress: broadcast::Sender<RuntimeProgress>,
    max_download_bytes: u64,
}

impl RuntimeManager {
    pub fn new(data_dir: PathBuf, registry: Option<String>, specs: Option<HashMap<ProviderKind, RuntimeSpec>>) -> Self {
        let specs = specs.unwrap_or_else(default_specs);
        let locks = specs.keys().map(|k| (*k, Arc::new(Mutex::new(())))).collect();
        Self {
            probe: None,
            data_dir,
            registry: registry.unwrap_or_else(|| "https://registry.npmjs.org".into()).trim_end_matches('/').to_string(),
            // A stalled connection must fail, not hang every turn waiting for the CLI.
            http: reqwest::Client::builder()
                .user_agent(concat!("beseem/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(15))
                .read_timeout(std::time::Duration::from_secs(60))
                .build()
                .expect("http client"),
            specs,
            locks,
            progress: broadcast::channel(64).0,
            max_download_bytes: 600 * 1024 * 1024,
        }
    }

    pub fn with_probe(mut self, probe: ProbeFn) -> Self {
        self.probe = Some(probe);
        self
    }

    pub fn spec(&self, provider: ProviderKind) -> &RuntimeSpec {
        &self.specs[&provider]
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RuntimeProgress> {
        self.progress.subscribe()
    }

    fn emit(&self, provider: ProviderKind, phase: RuntimePhase, percent: Option<u8>) {
        let _ = self.progress.send(RuntimeProgress { provider, phase, percent });
    }

    fn dir(&self, provider: ProviderKind) -> PathBuf {
        self.data_dir.join("runtimes").join(provider.as_str())
    }

    /// The installed runtime in use, if its binary is still there.
    pub fn active(&self, provider: ProviderKind) -> Option<ActiveRuntime> {
        let raw = std::fs::read_to_string(self.dir(provider).join("active.json")).ok()?;
        let active: ActiveRuntime = serde_json::from_str(&raw).ok()?;
        active.path.exists().then_some(active)
    }

    async fn get_json(&self, url: &str, accept: &str) -> Result<Value> {
        let response = self.http.get(url).header("accept", accept).send().await?;
        if !response.status().is_success() {
            bail!("Registre indisponible ({}).", response.status());
        }
        Ok(response.json().await?)
    }

    fn package_url(&self, spec: &RuntimeSpec) -> String {
        format!("{}/{}", self.registry, spec.package_name.replacen('/', "%2F", 1))
    }

    /// Newest release this build accepts, according to the registry.
    pub async fn latest_release(&self, provider: ProviderKind) -> Result<Option<String>> {
        let spec = self.spec(provider);
        // Abbreviated packument: only what installers need.
        let doc = self.get_json(&self.package_url(spec), "application/vnd.npm.install-v1+json").await?;
        let published: Vec<String> = doc["versions"].as_object().map(|v| v.keys().cloned().collect()).unwrap_or_default();
        let has = |release: &str| published.iter().any(|v| *v == spec.package_version(release));
        if let Some(latest) = doc.pointer("/dist-tags/latest").and_then(Value::as_str) {
            if spec.accepts(latest) && has(latest) {
                return Ok(Some(latest.to_string()));
            }
        }
        let mut releases: Vec<Version> = published
            .iter()
            .filter_map(|v| v.strip_suffix(spec.version_suffix.as_str()))
            .filter(|r| spec.accepts(r) && has(r))
            .filter_map(parse_release)
            .collect();
        releases.sort();
        Ok(releases.last().copied().map(version_string))
    }

    /// Installs the newest accepted release unless one is already active.
    pub async fn ensure(&self, provider: ProviderKind) -> Result<ActiveRuntime> {
        let _guard = self.locks[&provider].lock().await;
        if let Some(active) = self.active(provider) {
            return Ok(active);
        }
        let release = self
            .latest_release(provider)
            .await?
            .ok_or_else(|| anyhow!("Aucune version compatible n'est disponible au téléchargement."))?;
        self.install(provider, &release).await
    }

    /// Installs a newer accepted release if any. Running turns keep the binary they
    /// started with; new turns use the new one.
    pub async fn update(&self, provider: ProviderKind) -> Result<Option<ActiveRuntime>> {
        let _guard = self.locks[&provider].lock().await;
        let Some(release) = self.latest_release(provider).await? else { return Ok(None) };
        if let Some(active) = self.active(provider) {
            if parse_release(&release) <= parse_release(&active.release) {
                return Ok(None);
            }
        }
        self.install(provider, &release).await.map(Some)
    }

    async fn install(&self, provider: ProviderKind, release: &str) -> Result<ActiveRuntime> {
        let result = self.install_inner(provider, release).await;
        if result.is_err() {
            self.emit(provider, RuntimePhase::Failed, None);
        }
        result
    }

    async fn install_inner(&self, provider: ProviderKind, release: &str) -> Result<ActiveRuntime> {
        let spec = self.spec(provider).clone();
        if !spec.accepts(release) {
            bail!("Version {release} refusée.");
        }
        let base = self.dir(provider);
        tokio::fs::create_dir_all(&base).await?;
        let nonce = crate::util::random_token()[..8].to_string();
        let staging = base.join(format!(".staging-{release}-{nonce}"));
        let archive = base.join(format!(".staging-{release}-{nonce}.tgz"));
        let _cleanup = Cleanup(vec![staging.clone(), archive.clone()]);

        self.emit(provider, RuntimePhase::Metadata, None);
        let meta = self
            .get_json(&format!("{}/{}", self.package_url(&spec), spec.package_version(release)), "application/json")
            .await?;
        let tarball = meta.pointer("/dist/tarball").and_then(Value::as_str).ok_or_else(|| anyhow!("Métadonnées incomplètes."))?;
        let integrity = meta.pointer("/dist/integrity").and_then(Value::as_str).ok_or_else(|| anyhow!("Métadonnées incomplètes."))?;
        if !integrity.starts_with("sha512-") {
            bail!("Empreinte du paquet non prise en charge.");
        }
        if !tarball.starts_with(&format!("{}/", self.registry)) {
            bail!("Origine du téléchargement inattendue.");
        }

        self.download(provider, tarball, &archive, integrity).await?;

        self.emit(provider, RuntimePhase::Unpacking, None);
        let (archive_path, staging_path) = (archive.clone(), staging.clone());
        tokio::task::spawn_blocking(move || unpack(&archive_path, &staging_path)).await??;
        let relative = spec
            .binary_candidates
            .iter()
            .find(|c| staging.join(c).is_file())
            .cloned()
            .ok_or_else(|| anyhow!("Binaire introuvable dans le paquet téléchargé."))?;
        let binary = staging.join(&relative);
        let cli_version = match &self.probe {
            Some(probe) => probe(&binary),
            None => probe(&binary).await,
        }
        .ok_or_else(|| anyhow!("Le binaire téléchargé ne démarre pas."))?;

        let target = base.join(release);
        if target.exists() {
            tokio::fs::remove_dir_all(&target).await.ok();
        }
        rename_with_retry(&staging, &target).await?;
        let path_dirs = spec.path_dirs.iter().map(|d| target.join(d)).filter(|d| d.is_dir()).collect();
        let active = ActiveRuntime {
            release: release.to_string(),
            path: target.join(&relative),
            path_dirs,
            cli_version,
            integrity: integrity.to_string(),
            installed_at: crate::util::now_iso(),
        };
        let tmp = base.join(format!(".active-{nonce}.json"));
        tokio::fs::write(&tmp, serde_json::to_vec_pretty(&active)?).await?;
        rename_with_retry(&tmp, &base.join("active.json")).await?;
        self.emit(provider, RuntimePhase::Done, Some(100));
        self.prune(provider, release);
        Ok(active)
    }

    async fn download(&self, provider: ProviderKind, url: &str, file: &Path, integrity: &str) -> Result<()> {
        let response = self.http.get(url).send().await?;
        if !response.status().is_success() {
            bail!("Téléchargement refusé ({}).", response.status());
        }
        let total = response.content_length();
        if total.is_some_and(|t| t > self.max_download_bytes) {
            bail!("Téléchargement trop volumineux.");
        }
        let mut out = tokio::fs::File::create(file).await.with_context(|| format!("creating {}", file.display()))?;
        let mut hash = Sha512::new();
        let mut received: u64 = 0;
        let mut last_percent = None;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            received += chunk.len() as u64;
            if received > self.max_download_bytes {
                bail!("Téléchargement trop volumineux.");
            }
            hash.update(&chunk);
            out.write_all(&chunk).await?;
            if let Some(total) = total {
                let percent = ((received * 100) / total.max(1)).min(100) as u8;
                if last_percent != Some(percent) {
                    last_percent = Some(percent);
                    self.emit(provider, RuntimePhase::Downloading, Some(percent));
                }
            }
        }
        out.flush().await?;
        let actual = format!("sha512-{}", base64::engine::general_purpose::STANDARD.encode(hash.finalize()));
        if actual != integrity {
            bail!("Le fichier téléchargé est corrompu (empreinte invalide).");
        }
        Ok(())
    }

    /// Keeps the active release and the previous one.
    fn prune(&self, provider: ProviderKind, keep: &str) {
        let Ok(entries) = std::fs::read_dir(self.dir(provider)) else { return };
        let mut releases: Vec<(Version, PathBuf)> = entries
            .flatten()
            .filter_map(|e| Some((parse_release(&e.file_name().to_string_lossy())?, e.path())))
            .collect();
        releases.sort_by_key(|r| std::cmp::Reverse(r.0));
        let keep = parse_release(keep);
        let previous = releases.iter().map(|r| r.0).find(|v| Some(*v) != keep);
        for (version, path) in releases {
            if Some(version) != keep && Some(version) != previous {
                // Still in use on Windows: removed by a later prune.
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
}

/// Unpacks a .tgz; the tar crate refuses entries escaping the destination.
fn unpack(archive: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    let file = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    tar.set_preserve_permissions(true);
    for entry in tar.entries()? {
        let mut entry = entry?;
        if !entry.unpack_in(dest)? {
            bail!("Archive refusée : chemin hors du dossier.");
        }
    }
    Ok(())
}

async fn rename_with_retry(from: &Path, to: &Path) -> Result<()> {
    // Antivirus scanners briefly lock freshly written executables on Windows.
    let mut attempt = 0;
    loop {
        match tokio::fs::rename(from, to).await {
            Ok(()) => return Ok(()),
            Err(_) if attempt < 10 => {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(200 * attempt)).await;
            }
            Err(error) => return Err(error).with_context(|| format!("renaming {}", from.display())),
        }
    }
}

struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}
