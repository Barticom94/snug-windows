// Snug for Windows: the Android TV app's UI and providers (E:\Streamed TV\assets, shared, unchanged) in WebView2,
// with MainActivity's player machinery ported to Rust. Spec: docs/spec.md.
#![windows_subsystem = "windows"]

mod app;
mod hud;
mod net;
mod order;
mod player;
mod stats;
mod web;

use std::io::Write;
use std::path::PathBuf;

/// Everything that reaches the event loop from other threads and from WebView2 callbacks.
#[derive(Debug)]
pub enum UserEvent {
    /// A message from the UI page's `window.ipc.postMessage` (JSON).
    Ipc(String),
    /// Something from an embed view (player, spare, probe, scan).
    View(web::ViewEvent),
    /// A gamepad button, already mapped to a remote key. down: pressed (true) or released (false).
    Pad { key: player::Key, down: bool },
}

/// %LOCALAPPDATA%\Snug: stats.json, snug.log and the WebView2 data folders.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let d = base.join("Snug");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Milliseconds since the Unix epoch, like Java's System.currentTimeMillis().
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Android's Log.i: one line to snug.log (and stderr in debug builds). ponytail: never rotated; trim by hand if it grows.
pub fn log(msg: &str) {
    if cfg!(debug_assertions) {
        eprintln!("{msg}");
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(data_dir().join("snug.log")) {
        let _ = writeln!(f, "{} {msg}", now_ms());
    }
}

fn main() {
    app::run();
}
