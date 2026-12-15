//! Port of StreamOrder.java: the order a match's streams are tried in, and the drawer's rows. Pure; tests below
//! port tools/CheckOrder.java.

pub const KEEP: i64 = 60 * 60_000;

/// One stream's inputs to the order (StreamOrder.order's parallel arrays, as one struct).
#[derive(Debug, Clone, Default)]
pub struct Input {
    pub kbps: i32,
    pub fps: f64,
    pub height: i32,
    pub tput: i32,
    pub stalls: i32,
    pub lang: String,
    pub extra: bool,
    pub measured_at: i64,
    pub failed_at: i64,
    pub group: String,
}

/// Indices in play order (StreamOrder.order with height/tput/stalls).
pub fn order(s: &[Input], now: i64) -> Vec<usize> {
    let _ = (s, now);
    todo!()
}

pub fn score(height: i32, fps: f64, kbps: i32, tput: i32, stalls: i32) -> f64 {
    let _ = (height, fps, kbps, tput, stalls);
    todo!()
}

pub fn measured(kbps: i32, measured_at: i64, now: i64) -> bool {
    let _ = (kbps, measured_at, now);
    todo!()
}

pub fn failed(measured_at: i64, failed_at: i64, now: i64) -> bool {
    let _ = (measured_at, failed_at, now);
    todo!()
}

pub fn poor(kbps: i32, tput: i32) -> bool {
    let _ = (kbps, tput);
    todo!()
}

/// The drawer's rows from the streams' groups in play order ("" = no group).
pub fn rows(group: &[String]) -> Vec<Vec<usize>> {
    let _ = group;
    todo!()
}

/// failed_why[i]: None, or why stream i failed this match.
pub fn pick(row: &[usize], playing: usize, failed_why: &[Option<String>]) -> usize {
    let _ = (row, playing, failed_why);
    todo!()
}

/// None when the row has no other copy.
pub fn next(row: &[usize], playing: usize) -> Option<usize> {
    let _ = (row, playing);
    todo!()
}
