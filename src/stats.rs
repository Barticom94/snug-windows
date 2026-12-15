//! What we know about each stream (MainActivity.Stat), kept an hour in %LOCALAPPDATA%\Snug\stats.json, plus the
//! small pure helpers MainActivity had beside it: apply(), numbers(), shade().

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// What we know about one stream: measured live while it plays, or by the background probe. at: the probe's retry
/// clock (a failed probe sets it too); measured_at: when real numbers last came in; failed_at: when it last didn't
/// start, stopped working or took the player down.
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

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl Stats {
    /// loadStats(): measurements and failures from the last hour outlive the app, so a match reopened later starts on
    /// its best. Drops entries older than order::KEEP and any with a time in the future. A missing or corrupt file
    /// reads as empty.
    pub fn load(path: PathBuf) -> Stats {
        let all: HashMap<String, Stat> =
            std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let now = now();
        let map = all
            .into_iter()
            // A time in the future means the clock was set back; such an entry can't be ordered against new ones.
            .filter(|(_, s)| s.at.max(s.measured_at).max(s.failed_at) <= now)
            .filter(|(_, s)| now - s.measured_at.max(s.failed_at) < crate::order::KEEP)
            .collect();
        Stats { map, path }
    }
    /// saveStats(): writes entries younger than order::KEEP.
    pub fn save(&self) {
        let now = now();
        let all: HashMap<&String, &Stat> =
            self.map.iter().filter(|(_, s)| now - s.measured_at.max(s.failed_at) < crate::order::KEEP).collect();
        // Android logged and carried on when it couldn't save; so do we.
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&self.path, serde_json::to_string(&all).unwrap_or_default());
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

/// MainActivity.apply: a probe's numbers (probe.js done:{...}) into a Stat. The probe reads the playlist but never
/// plays it, so it refreshes the numbers without clearing a failure.
pub fn apply(s: &mut Stat, m: &serde_json::Value, now: i64) {
    let num = |k: &str| m.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
    let int = |k: &str| num(k) as i32; // optInt truncates
    let text = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    if int("w") > 0 {
        s.w = int("w");
        s.h = int("h");
    }
    if num("fps") > 0.0 {
        s.fps = num("fps");
    }
    if int("kbps") > 0 {
        s.kbps = int("kbps");
    }
    if int("tput") > 0 {
        s.tput = int("tput");
    }
    if !text("codec").is_empty() {
        s.codec = text("codec");
    }
    if !text("feed").is_empty() {
        s.feed = text("feed");
    }
    s.err.clear();
    s.at = now;
    if !crate::order::failed(s.measured_at, s.failed_at, s.at) {
        s.measured_at = s.at;
    }
}

/// MainActivity.numbers: "1080p, 50 fps, 8.3 Mb/s, 11 watching".
pub fn numbers(s: Option<&Stat>, viewers: i64) -> String {
    let mut parts = Vec::new();
    if let Some(s) = s {
        // 16:9 reads as "1080p", short enough for the numbers and viewers on one line; odd sizes stay W×H.
        if s.w > 0 {
            let size = if (s.w * 9 - s.h * 16).abs() <= s.h / 8 { format!("{}p", s.h) } else { format!("{}×{}", s.w, s.h) };
            parts.push(size + if s.codec == "hevc" { " HEVC" } else { "" });
        }
        if s.fps > 0.0 {
            parts.push(format!("{} fps", s.fps.round() as i64)); // 59.94 reads as 60: one line, no decimals
        }
        if s.kbps > 0 {
            // Tenths in integers: Java's %.1f rounds half up (8250 -> 8.3), Rust's {:.1} would give 8.2.
            let t = (s.kbps + 50) / 100;
            parts.push(if s.kbps >= 1000 { format!("{}.{} Mb/s", t / 10, t % 10) } else { format!("{} kb/s", s.kbps) });
        }
    }
    if viewers > 0 {
        let v = if viewers >= 10_000 { format!("{}k", (viewers as f64 / 1000.0).round() as i64) } else { uk(viewers) };
        parts.push(v + " watching");
    }
    parts.join(", ")
}

/// NumberFormat.getIntegerInstance(Locale.UK) for 0..9999: "1,234".
fn uk(n: i64) -> String {
    if n >= 1000 { format!("{},{:03}", n / 1000, n % 1000) } else { n.to_string() }
}

const INK: u32 = 0x141B2D;
const LUM: [f64; 3] = [0.2126, 0.7152, 0.0722];

/// MainActivity.shade = app.js shade(): a club colour 0xRRGGBB mixed 75% toward Ink, then further until its luminance
/// is at most 0.06, as the UI's room (so secondary type on it is at least 5:1). Returns 0xRRGGBB.
pub fn shade(rgb: u32) -> u32 {
    let ch = |c: u32, i: usize| ((c >> (16 - 8 * i)) & 255) as f64;
    let mut m = [0u32; 3];
    let mut k = 0.75;
    loop {
        let mut lum = 0.0;
        for i in 0..3 {
            // Java's Math.round: half up, same as f64::round for these non-negative values
            m[i] = (ch(rgb, i) * (1.0 - k) + ch(INK, i) * k).round() as u32;
            let x = m[i] as f64 / 255.0;
            lum += if x <= 0.03928 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) } * LUM[i];
        }
        k += 0.03;
        if !(lum > 0.06 && k < 1.0) {
            break;
        }
    }
    m[0] << 16 | m[1] << 8 | m[2]
}

/// "#rrggbb" -> 0xRRGGBB (None for anything else).
pub fn parse_hex(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(h, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order::KEEP;
    use serde_json::json;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("snug-stats-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("stats.json")
    }

    #[test]
    fn save_load_round_trip() {
        let p = tmp("rt");
        let t = now() - 60_000;
        let mut st = Stats::load(p.clone());
        assert!(st.map.is_empty(), "missing file = empty");
        *st.entry("fresh") = Stat { w: 1920, h: 1080, kbps: 5000, fps: 50.0, codec: "hevc".into(), at: t, measured_at: t, ..Default::default() };
        *st.entry("old") = Stat { kbps: 1, at: t - KEEP, measured_at: t - KEEP, ..Default::default() };
        st.save();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("\"measuredAt\"") && text.contains("\"stallAt\"") && !text.contains("old"), "{text}");
        let back = Stats::load(p.clone());
        assert_eq!(back.map.len(), 1);
        let f = back.get("fresh").unwrap();
        assert_eq!((f.w, f.h, f.kbps, f.fps, f.codec.as_str(), f.measured_at), (1920, 1080, 5000, 50.0, "hevc", t));
        std::fs::write(&p, "{not json").unwrap();
        assert!(Stats::load(p).map.is_empty(), "corrupt file = empty");
    }

    #[test]
    fn load_drops_future_and_old() {
        let p = tmp("drop");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let n = now();
        let all = json!({
            "ok": { "kbps": 3000, "measuredAt": n - 60_000, "at": n - 60_000 },
            "future": { "kbps": 3000, "measuredAt": n - 60_000, "at": n + 3_600_000 },
            "old": { "failedAt": n - KEEP - 60_000 },
            "failed": { "failedAt": n - 60_000 }
        });
        std::fs::write(&p, all.to_string()).unwrap();
        let mut keys: Vec<_> = Stats::load(p).map.into_keys().collect();
        keys.sort();
        assert_eq!(keys, ["failed", "ok"]);
    }

    #[test]
    fn numbers_formats() {
        let s = Stat { w: 1920, h: 1080, fps: 59.94, kbps: 8250, ..Default::default() };
        assert_eq!(numbers(Some(&s), 11), "1080p, 60 fps, 8.3 Mb/s, 11 watching");
        let s = Stat { w: 1440, h: 1080, codec: "hevc".into(), kbps: 800, ..Default::default() };
        assert_eq!(numbers(Some(&s), 1234), "1440×1080 HEVC, 800 kb/s, 1,234 watching");
        let s = Stat { w: 1280, h: 720, codec: "hevc".into(), kbps: 1000, ..Default::default() };
        assert_eq!(numbers(Some(&s), 12_499), "720p HEVC, 1.0 Mb/s, 12k watching");
        assert_eq!(numbers(None, 12_500), "13k watching");
        assert_eq!(numbers(None, 9_999), "9,999 watching");
        assert_eq!(numbers(None, 0), "");
        // 1366×768 is within h/8 of 16:9: "768p"
        let s = Stat { w: 1366, h: 768, ..Default::default() };
        assert_eq!(numbers(Some(&s), 0), "768p");
    }

    #[test]
    fn shade_matches_app_js() {
        // Expected values from app.js shade() run in node.
        assert_eq!(shade(0x7a263a), 0x2e1e30); // claret
        assert_eq!(shade(0xffffff), 0x3a3f4f); // white
        assert_eq!(shade(0xffff00), 0x414624); // yellow
        assert_eq!(shade(0x000000), 0x0f1422);
        assert_eq!(shade(0x6cabdd), 0x2a3f59);
        assert_eq!(shade(0xef0107), 0x4b1524);
    }

    #[test]
    fn hex() {
        assert_eq!(parse_hex("#7a263A"), Some(0x7a263a));
        assert_eq!(parse_hex("7a263a"), None);
        assert_eq!(parse_hex("#7a263"), None);
        assert_eq!(parse_hex("#+7a263"), None);
        assert_eq!(parse_hex("red"), None);
    }

    #[test]
    fn apply_probe() {
        let n = 1_800_000_000_000;
        let mut s = Stat { w: 1280, h: 720, codec: "avc".into(), err: "timeout".into(), measured_at: n - 600_000, ..Default::default() };
        apply(&mut s, &json!({ "w": 1920, "h": 1080, "fps": 50, "kbps": 6000.7, "tput": 0, "codec": "", "feed": "abc" }), n);
        assert_eq!((s.w, s.h, s.fps, s.kbps, s.tput), (1920, 1080, 50.0, 6000, 0));
        assert_eq!((s.codec.as_str(), s.feed.as_str(), s.err.as_str()), ("avc", "abc", ""));
        assert_eq!((s.at, s.measured_at), (n, n));
        // Failed since its last measurement: the probe refreshes numbers but doesn't clear the failure.
        let mut f = Stat { measured_at: n - 600_000, failed_at: n - 60_000, ..Default::default() };
        apply(&mut f, &json!({ "kbps": 3000 }), n);
        assert_eq!((f.kbps, f.at, f.measured_at), (3000, n, n - 600_000));
    }
}
