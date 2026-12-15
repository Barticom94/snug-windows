//! What we know about each stream (MainActivity.Stat), kept an hour in %LOCALAPPDATA%\Snug\stats.json, plus the
//! small pure helpers MainActivity had beside it: apply(), numbers(), shade().

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// Field names match the Android JSON (w, h, kbps, tput, stalls, stallAt, fps, codec, feed, err, at, measuredAt, failedAt).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Stat {
    pub w: i32,
    pub h: i32,
    pub kbps: i32,
    pub tput: i32,
    pub stalls: i32,
    pub stall_at: i64,
    pub fps: f64,
    pub codec: String,
    pub feed: String,
    pub err: String,
    pub at: i64,
    pub measured_at: i64,
    pub failed_at: i64,
}

/// By embed URL, kept across matches.
#[derive(Debug, Default)]
pub struct Stats {
    pub map: HashMap<String, Stat>,
    path: PathBuf,
}

impl Stats {
    /// loadStats(): drops entries older than order::KEEP and any with a time in the future.
    pub fn load(path: PathBuf) -> Stats {
        let _ = path;
        todo!()
    }
    /// saveStats(): writes entries younger than order::KEEP.
    pub fn save(&self) {
        todo!()
    }
    pub fn get(&self, url: &str) -> Option<&Stat> {
        self.map.get(url)
    }
    /// computeIfAbsent.
    pub fn entry(&mut self, url: &str) -> &mut Stat {
        self.map.entry(url.to_string()).or_default()
    }
    pub fn clear(&mut self) {
        self.map.clear();
    }
}

/// MainActivity.apply: a probe's numbers (probe.js done:{...}) into a Stat.
pub fn apply(s: &mut Stat, m: &serde_json::Value, now: i64) {
    let _ = (s, m, now);
    todo!()
}

/// MainActivity.numbers: "1080p, 50 fps, 8.3 Mb/s, 11 watching".
pub fn numbers(s: Option<&Stat>, viewers: i64) -> String {
    let _ = (s, viewers);
    todo!()
}

/// MainActivity.shade: a club colour 0xRRGGBB mixed toward Ink until luminance <= 0.06. Returns 0xRRGGBB.
pub fn shade(rgb: u32) -> u32 {
    let _ = rgb;
    todo!()
}

/// "#rrggbb" -> 0xRRGGBB (None for anything else).
pub fn parse_hex(s: &str) -> Option<u32> {
    let _ = s;
    todo!()
}
