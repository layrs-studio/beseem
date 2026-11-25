//! Lists the models of each account logged in on this PC, as their CLIs report them,
//! and the fast model tasks and memory would use. No model is called.
//!
//!   cargo run -p beseem-server --example models

use beseem_server::{App, AppConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let app = App::new(AppConfig::new(dir.path().to_path_buf()))?;
    for account in app.accounts.detect().await? {
        let started = std::time::Instant::now();
        let models = app.accounts.models(&account.id).await?;
        println!("{} ({:?}, plan {:?}) in {} ms:", account.label, account.status, account.plan, started.elapsed().as_millis());
        for m in &models {
            println!("  {:<16} {} — {}", if m.id.is_empty() { "(default)" } else { &m.id }, m.label, m.hint.as_ref().map(|h| h.to_string()).unwrap_or_default());
        }
        println!("  fast model: {:?}", app.accounts.fast_model(&account).await);
    }
    app.stop().await;
    Ok(())
}
