use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use base64::Engine;
use beseem_core::rpc::RuntimePhase;
use beseem_core::ProviderKind;
use beseem_server::providers::runtimes::{RuntimeManager, RuntimeSpec};
use serde_json::{json, Value};
use sha2::{Digest, Sha512};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Registry {
    latest: String,
    packages: HashMap<String, Vec<u8>>,
    corrupt: Option<String>,
}

type Shared = Arc<Mutex<Registry>>;

/// A package tarball holding package/cli.bin whose content is "version <v>".
fn tarball(version: &str) -> Vec<u8> {
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let body = format!("version {version}");
    let mut header = tar::Header::new_gnu();
    header.set_size(body.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    builder.append_data(&mut header, "package/cli.bin", body.as_bytes()).unwrap();
    builder.into_inner().unwrap().finish().unwrap()
}

async fn start_registry(state: Shared) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let meta_base = base.clone();
    let app = Router::new()
        .route(
            "/{name}",
            get(|State(s): State<Shared>| async move {
                let s = s.lock().unwrap();
                Json(json!({ "dist-tags": { "latest": s.latest }, "versions": s.packages.keys().map(|v| (v.clone(), json!({}))).collect::<serde_json::Map<_, _>>() }))
            }),
        )
        .route(
            "/{name}/{version}",
            get(move |State(s): State<Shared>, Path((_name, version)): Path<(String, String)>| {
                let base = meta_base.clone();
                async move {
                    let s = s.lock().unwrap();
                    let body = s.packages[&version].clone();
                    let hashed = if s.corrupt.as_deref() == Some(version.as_str()) { b"x".to_vec() } else { body };
                    let integrity = format!("sha512-{}", base64::engine::general_purpose::STANDARD.encode(Sha512::digest(&hashed)));
                    Json(json!({ "dist": { "tarball": format!("{base}/tgz/{version}"), "integrity": integrity } }))
                }
            }),
        )
        .route("/tgz/{version}", get(|State(s): State<Shared>, Path(version): Path<String>| async move { s.lock().unwrap().packages[&version].clone() }))
        .with_state(state);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn spec() -> RuntimeSpec {
    RuntimeSpec {
        provider: ProviderKind::Claude,
        package_name: "fakecli".into(),
        version_suffix: String::new(),
        min_release: (1, 0, 0),
        same_minor: false,
        binary_candidates: vec![PathBuf::from("package").join("cli.bin")],
        path_dirs: vec![],
        min_cli_version: "1.0.0".into(),
    }
}

fn manager(dir: &std::path::Path, registry: String) -> RuntimeManager {
    RuntimeManager::new(dir.to_path_buf(), Some(registry), Some(HashMap::from([(ProviderKind::Claude, spec())])))
        .with_probe(Arc::new(|path| {
            let text = std::fs::read_to_string(path).ok()?;
            text.strip_prefix("version ").map(str::to_string)
        }))
}

#[tokio::test]
async fn downloads_verifies_and_activates_the_newest_accepted_release() {
    let state: Shared = Arc::new(Mutex::new(Registry {
        latest: "2.0.0".into(),
        packages: HashMap::from([("1.0.0".into(), tarball("1.0.0")), ("1.4.0".into(), tarball("1.4.0")), ("2.0.0".into(), tarball("2.0.0"))]),
        corrupt: None,
    }));
    let registry = start_registry(state.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let rm = manager(dir.path(), registry);
    let mut progress = rm.subscribe();

    let active = rm.ensure(ProviderKind::Claude).await.unwrap();
    assert_eq!((active.release.as_str(), active.cli_version.as_str()), ("1.4.0", "1.4.0")); // 2.x is another major
    assert!(active.path.exists() && active.path.starts_with(dir.path()));
    let mut phases = vec![];
    while let Ok(p) = progress.try_recv() {
        phases.push(p.phase);
    }
    assert!(phases.contains(&RuntimePhase::Downloading) && phases.last() == Some(&RuntimePhase::Done));
    assert_eq!(rm.ensure(ProviderKind::Claude).await.unwrap().installed_at, active.installed_at);
}

#[tokio::test]
async fn updates_to_a_newer_release_and_refuses_a_corrupt_download() {
    let state: Shared = Arc::new(Mutex::new(Registry {
        latest: "1.0.0".into(),
        packages: HashMap::from([("1.0.0".into(), tarball("1.0.0"))]),
        corrupt: None,
    }));
    let registry = start_registry(state.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let rm = manager(dir.path(), registry);
    rm.ensure(ProviderKind::Claude).await.unwrap();
    assert!(rm.update(ProviderKind::Claude).await.unwrap().is_none());

    {
        let mut s = state.lock().unwrap();
        s.packages.insert("1.1.0".into(), tarball("1.1.0"));
        s.latest = "1.1.0".into();
    }
    assert_eq!(rm.update(ProviderKind::Claude).await.unwrap().unwrap().release, "1.1.0");
    assert!(dir.path().join("runtimes/claude/1.0.0").exists(), "previous release kept");

    {
        let mut s = state.lock().unwrap();
        s.packages.insert("1.2.0".into(), tarball("1.2.0"));
        s.latest = "1.2.0".into();
        s.corrupt = Some("1.2.0".into());
    }
    let error = rm.update(ProviderKind::Claude).await.unwrap_err();
    assert!(error.to_string().contains("corrupted"), "{error}");
    assert_eq!(rm.active(ProviderKind::Claude).unwrap().release, "1.1.0");
    assert!(!dir.path().join("runtimes/claude/1.2.0").exists());
    let _: Option<Value> = None;
}
