//! Beseem's local server: orchestrator (modeled on T3 Code's orchestrator v2), AI
//! providers driven through their CLIs, the per-turn MCP gateway and the web app's
//! JSON-RPC socket. Used by the `beseem-server` binary and the desktop shell.

pub mod actions;
pub mod activity;
pub mod app;
pub mod catalog;
pub mod connectors;
pub mod services;
pub mod sources;
pub mod db;
pub mod demo;
pub mod logins;
pub mod mcp;
pub mod memory;
pub mod orchestrator;
pub mod prompt;
pub mod providers;
pub mod rpc;
pub mod runs;
pub mod store;
pub mod tools;
pub mod util;
pub mod vault;
pub mod worker;

pub use app::{App, AppConfig};
pub use rpc::{serve, RunningServer, ServeOptions};

use std::path::PathBuf;

/// Beseem's data folder: BESEEM_HOME, else the platform's app data folder.
pub fn default_data_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("BESEEM_HOME") {
        return PathBuf::from(home);
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming")).join("Beseem")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support").join("Beseem")
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local").join("share")).join("beseem")
    }
}
