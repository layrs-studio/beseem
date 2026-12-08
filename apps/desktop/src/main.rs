//! Beseem desktop app. Starts the Beseem server in-process on a free localhost port and
//! opens a native window (the system webview) on it. Closing the window stops the
//! server and settles any running AI turn.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use beseem_server::{default_data_dir, serve, App, AppConfig, RunningServer, ServeOptions};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

struct Backend {
    app: Arc<App>,
    server: RunningServer,
}

/// The built web app: bundled resources in a packaged app, the workspace build in dev.
fn web_dir(handle: &tauri::AppHandle) -> Option<PathBuf> {
    let bundled = handle.path().resource_dir().ok().map(|d| d.join("web"));
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../web/dist");
    bundled.filter(|d| d.join("index.html").is_file()).or_else(|| dev.join("index.html").is_file().then_some(dev))
}

async fn start_backend(web_dir: Option<PathBuf>) -> anyhow::Result<Backend> {
    let mut config = AppConfig::new(default_data_dir());
    config.fake_providers = std::env::var("BESEEM_FAKE_PROVIDER").is_ok_and(|v| v == "1");
    let app = App::new(config)?;
    let server = serve(app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir, allowed_origins: vec![], token: None }).await?;
    app.start().await?;
    Ok(Backend { app, server })
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let backend: Arc<Mutex<Option<Backend>>> = Arc::new(Mutex::new(None));
    let slot = backend.clone();
    let app = tauri::Builder::default()
        // Launching Beseem again brings the open window to the front.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .setup(move |app| {
            let started = tauri::async_runtime::block_on(start_backend(web_dir(app.handle())))?;
            tracing::info!(url = %started.server.url, "Beseem server started");
            let url: url::Url = started.server.app_url().parse()?;
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(started);
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title("Beseem")
                // The page opens links through the server here: the window cannot open tabs.
                .initialization_script("window.__BESEEM_DESKTOP__ = true;")
                .inner_size(1280.0, 820.0)
                .min_inner_size(720.0, 520.0)
                .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build the Beseem window");

    app.run(move |_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(Backend { app, server }) = backend.lock().unwrap_or_else(|p| p.into_inner()).take() {
                server.shutdown.cancel();
                tauri::async_runtime::block_on(app.stop());
            }
        }
    });
}
