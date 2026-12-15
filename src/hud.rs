//! The player's caption, start cover and stream drawer. On Android these were native views over the player WebView;
//! here they are a DOM overlay (assets in hud/hud.js) that web.rs injects at document start into Player and Spare
//! pages, drawn in the top layer above the embed's own page. player.rs renders it with render_js().

use serde::Serialize;
use std::sync::OnceLock;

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
    static SCRIPT: OnceLock<String> = OnceLock::new();
    SCRIPT.get_or_init(|| {
        // The fonts go in as base64 for FontFace: @font-face doesn't apply inside the HUD's shadow root, and a URL would
        // be fetched under the embed page's CSP. The block keeps the 900 KB of strings out of the page's globals.
        format!("{{const __snugFonts={{sans:\"{}\",cond:\"{}\"}};\n{}\n}}", b64(SANS), b64(COND), HUD_JS)
    })
}

/// JS that applies a state: `window.__snugHud&&__snugHud.render({...})`.
pub fn render_js(state: &HudState) -> String {
    // JSON is a JS expression (U+2028/2029 are legal in JS strings since ES2019).
    format!("window.__snugHud&&__snugHud.render({})", serde_json::to_string(state).expect("HudState serializes"))
}

const HUD_JS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/hud/hud.js"));
// The shared assets beside this repo (E:\Streamed TV; a junction in the worktrees), as net::ASSETS embeds them.
static SANS: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../Streamed TV/assets/tv/fonts/SofiaSans.ttf"));
static COND: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../Streamed TV/assets/tv/fonts/SofiaSansExtraCondensed.ttf"));

/// Standard base64 with padding; a dependency for 10 lines wasn't worth it.
fn b64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_js_wraps_the_state() {
        let s = HudState {
            cover: true,
            room: ["#4a1a28".into(), "#1e1626".into()],
            tabs: None,
            caption: Some(Caption { head: "Leeds United v Ipswich Town".into(), body: "Stream 1 of 4\nStarting…".into() }),
            drawer: Some(Drawer {
                rows: vec![DrawerRow { label: "Sky Sports \"Main\" Event".into(), numbers: "".into(), tag: "".into(), bad: true }],
                playing: 0,
                sel: 0,
            }),
        };
        let js = render_js(&s);
        let json = js.strip_prefix("window.__snugHud&&__snugHud.render(").and_then(|j| j.strip_suffix(')')).unwrap();
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(v["tabs"], serde_json::Value::Null);
        assert_eq!(v["caption"]["body"], "Stream 1 of 4\nStarting…");
        assert_eq!(v["drawer"]["rows"][0]["label"], "Sky Sports \"Main\" Event");
        assert_eq!(v["drawer"]["rows"][0]["bad"], true);
        assert_eq!(v["room"][1], "#1e1626");
    }

    #[test]
    fn b64_pads() {
        assert_eq!(b64(b"Man"), "TWFu");
        assert_eq!(b64(b"Ma"), "TWE=");
        assert_eq!(b64(b"M"), "TQ==");
        assert!(script().contains("__snugHud") && script().starts_with("{const __snugFonts={sans:\"AAEAAA"));
    }
}
