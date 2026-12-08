//! Headless Beseem server (development, and the backend of the web app in a browser).
//!
//!   BESEEM_HOME=...  BESEEM_PORT=4317  BESEEM_FAKE_PROVIDER=1  beseem-server [--dev]

use anyhow::Result;
use beseem_server::{default_data_dir, serve, App, AppConfig, ServeOptions};
use std::path::PathBuf;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(beseem_server::util::quiet_secrets(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())))
        .init();

    let dev = std::env::args().any(|a| a == "--dev");
    let data_dir = default_data_dir();
    let mut config = AppConfig::new(data_dir.clone());
    config.fake_providers = std::env::var("BESEEM_FAKE_PROVIDER").is_ok_and(|v| v == "1");
    let port: u16 = std::env::var("BESEEM_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(4317);
    let web_dir = std::env::var_os("BESEEM_WEB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/web/dist"));

    let app = App::new(config.clone())?;
    let server = serve(
        app.clone(),
        ServeOptions {
            host: "127.0.0.1".into(),
            port,
            web_dir: Some(web_dir),
            // The Vite dev server is trusted only in dev mode.
            allowed_origins: if dev { vec!["http://localhost:5173".into(), "http://127.0.0.1:5173".into()] } else { vec![] },
            token: std::env::var("BESEEM_TOKEN").ok().filter(|t| t.len() >= 16),
        },
    )
    .await?;
    app.start().await?;
    tracing::info!(data = %data_dir.display(), fake = config.fake_providers, "Beseem is running");
    println!("\n  Open Beseem: {}\n", server.app_url());

    tokio::signal::ctrl_c().await?;
    server.shutdown.cancel();
    app.stop().await;
    let _ = server.handle.await;
    Ok(())
}
