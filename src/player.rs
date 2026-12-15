//! Port of MainActivity's player machinery: the open-time scan, play order, poll, failover, buffering offer, spare
//! page, background probe, stats, caption, cover and drawer state, and the player's keys. Everything runs on the
//! event-loop thread; WebView2 answers arrive as ViewEvents.

use crate::web::{ViewEvent, WebCtx};

/// A remote key, from the keyboard (app.rs) or a gamepad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    PlayPause,
}

pub struct Player {
    // the implementer's fields: Stats, WebCtx, the views, MainActivity's state…
}

impl Player {
    pub fn new(ctx: WebCtx, stats: crate::stats::Stats, mute: bool) -> Player {
        let _ = (ctx, stats, mute);
        todo!()
    }

    /// TV.play(title, streamsJson, colorsJson) from the UI: captionColors + openPlayer. Ignored while the app is
    /// minimized (Android's `stopped`).
    pub fn play(&mut self, window: &tao::window::Window, title: &str, streams_json: &str, colors_json: &str) {
        let _ = (window, title, streams_json, colors_json);
        todo!()
    }

    /// Called every 100 ms by app.rs; runs the 1 s poll, the 500 ms scan tick and the caption's 4 s hide on its own
    /// clocks (crate::now_ms()).
    pub fn tick(&mut self, window: &tao::window::Window) {
        let _ = window;
        todo!()
    }

    pub fn on_view(&mut self, window: &tao::window::Window, ev: ViewEvent) {
        let _ = (window, ev);
        todo!()
    }

    /// A key while the player (or its scan) is up. repeat: an auto-repeat of a held key. Back comes on release.
    /// Returns true if it was the player's (false: not open, let the UI have it).
    pub fn key(&mut self, window: &tao::window::Window, k: Key, repeat: bool) -> bool {
        let _ = (window, k, repeat);
        todo!()
    }

    /// True from openPlayer until closePlayer (the scan included).
    pub fn is_open(&self) -> bool {
        todo!()
    }

    /// closePlayer(): Back, minimize, exit.
    pub fn close(&mut self) {
        todo!()
    }

    /// The window was minimized (true; Android's onStop: closes the player) or restored (false).
    pub fn set_stopped(&mut self, stopped: bool) {
        let _ = stopped;
        todo!()
    }

    pub fn resize(&mut self, window: &tao::window::Window) {
        let _ = window;
        todo!()
    }

    /// JS for the UI page queued since the last call (app.playing, app.played, app.toast), oldest first.
    pub fn take_ui_js(&mut self) -> Vec<String> {
        todo!()
    }

    /// --clearstats.
    pub fn clear_stats(&mut self) {
        todo!()
    }
}
