//! The player's caption, start cover and stream drawer. On Android these were native views over the player WebView;
//! here they are a DOM overlay (assets in hud/hud.js) that web.rs injects at document start into Player and Spare
//! pages, drawn in the top layer above the embed's own page. player.rs renders it with render_js().

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct HudState {
    /// The room over the player until its video plays ("Finding the best stream…" and "Starting…" sit on it).
    pub cover: bool,
    /// The room's two colours, "#rrggbb", already shaded (stats::shade); claret default ["#4a1a28", "#1e1626"].
    pub room: [String; 2],
    /// The caption's club tabs, home over away, "#rrggbb" unshaded; None hides them.
    pub tabs: Option<[String; 2]>,
    /// None: the caption fades out (160 ms); Some: in (200 ms, rising 1rem) or updated in place.
    pub caption: Option<Caption>,
    /// None: the drawer is closed (slides out).
    pub drawer: Option<Drawer>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Caption {
    /// The match title.
    pub head: String,
    /// "Stream 1 of 4" and, on a second line, a status ("Starting…", "Buffering. Press OK to switch…").
    pub body: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Drawer {
    pub rows: Vec<DrawerRow>,
    /// The row that plays.
    pub playing: usize,
    /// The highlighted row.
    pub sel: usize,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct DrawerRow {
    /// "NOWTV" (the site already stripped).
    pub label: String,
    /// stats::numbers.
    pub numbers: String,
    /// "Playing", "Didn't start", "Same feed as stream 2"…; "" for none.
    pub tag: String,
    /// Failed this match: drawn dimmed.
    pub bad: bool,
}

/// The overlay script injected at document start (hud/hud.js with the bundled fonts). Built once.
pub fn script() -> &'static str {
    todo!()
}

/// JS that applies a state: `window.__snugHud&&__snugHud.render({...})`.
pub fn render_js(state: &HudState) -> String {
    let _ = state;
    todo!()
}
