//! Port of StreamOrder.java: the order a match's streams are tried in, and the drawer's rows. Pure; tests below
//! port tools/CheckOrder.java.
//!
//! Adam's quality score (5 Dec): resolution 0.1, fps 0.1, bitrate 0.2, reliability 0.7 (doesn't buffer or pause
//! mid-stream). Language still comes first (29 Oct: English, or not saying, before other languages), spare cameras
//! after real broadcasts, and a stream that failed since it last played goes last. Within that: scored streams by
//! score, best first; unscored in the sites' order; then scored ones too slow to try before an unknown (poor).

pub const KEEP: i64 = 60 * 60_000;

/// One stream's inputs to the order (StreamOrder.order's parallel arrays, as one struct): kbps (0 = unknown), fps
/// (0 = unknown), picture height (0 = unknown), download speed in kb/s from the probe's segment fetch (0 = unknown),
/// stalls while played in the last hour, lang ("en", "es"…, "" = unknown), extra (a spare camera such as a MotoGP
/// onboard, after every real broadcast), when it was measured, when it last failed (0 = never) and its group (the
/// same channel from several sites shares one; "" = none).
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

/// Indices in play order (StreamOrder.order with height/tput/stalls): sorted as above, then each group's other
/// streams straight after its best, so failover tries the same channel on another site before the next channel. One
/// that failed stays with the failures.
pub fn order(s: &[Input], now: i64) -> Vec<usize> {
    let sc: Vec<f64> = s
        .iter()
        .map(|x| if measured(x.kbps, x.measured_at, now) { score(x.height, x.fps, x.kbps, x.tput, x.stalls) } else { -1.0 })
        .collect();
    let fail = |i: usize| failed(s[i].measured_at, s[i].failed_at, now);
    let key = |i: usize| {
        let x = &s[i];
        (
            fail(i) as u8,
            x.extra as u8,
            if x.lang.is_empty() || x.lang.starts_with("en") { 0 } else { 1 },
            if sc[i] < 0.0 { 1 } else if poor(x.kbps, x.tput) { 2 } else { 0 },
        )
    };
    let mut is: Vec<usize> = (0..s.len()).collect();
    // sort_by is stable: ties keep the sites' order
    is.sort_by(|&a, &b| key(a).cmp(&key(b)).then((-sc[a]).total_cmp(&-sc[b])));
    let mut out = Vec::with_capacity(is.len());
    let mut placed = vec![false; is.len()];
    for &i in &is {
        for &j in &is {
            // i, then the rest of its group, in sorted order
            let with = j == i || grouped(s, i, j) && fail(i) == fail(j);
            if placed[j] || !with {
                continue;
            }
            placed[j] = true;
            out.push(j);
        }
    }
    out
}

pub fn grouped(s: &[Input], i: usize, j: usize) -> bool {
    !s[i].group.is_empty() && s[i].group == s[j].group
}

/// 0..1. Each part is 0..1: height to 1080 (unknown 0.7); fps to 50 (unknown 0.6, as HEVC and variable rates read
/// none); bitrate to 8 Mb/s; reliability = download headroom (segment fetched at 1x real time = 0, 4x or more = 1;
/// measured only by playback = 0.7) shrunk by each stall in the last hour (1 stall halves it). The weights add up to
/// 1.1, so the sum is divided by 1.1. ponytail: linear caps, tune from what the TV logs.
pub fn score(height: i32, fps: f64, kbps: i32, tput: i32, stalls: i32) -> f64 {
    let res = if height > 0 { height.min(1080) as f64 / 1080.0 } else { 0.7 };
    let smooth = if fps > 0.0 { fps.min(50.0) / 50.0 } else { 0.6 };
    let rate = kbps.min(8000) as f64 / 8000.0;
    let head = if tput > 0 && kbps > 0 { ((tput as f64 / kbps as f64 - 1.0) / 3.0).clamp(0.0, 1.0) } else { 0.7 };
    let rel = head / (1 + stalls.max(0)) as f64;
    (0.1 * res + 0.1 * smooth + 0.2 * rate + 0.7 * rel) / 1.1
}

pub fn measured(kbps: i32, measured_at: i64, now: i64) -> bool {
    kbps > 0 && now - measured_at < KEEP
}

/// Failed in the last hour and not measured since: the player asks this too, before a probe may clear it.
pub fn failed(measured_at: i64, failed_at: i64, now: i64) -> bool {
    now - failed_at < KEEP && failed_at >= measured_at
}

/// Downloads slower than 1.2x real time: it will buffer, so an unknown stream is a better bet.
pub fn poor(kbps: i32, tput: i32) -> bool {
    tput > 0 && (tput as f64) < 1.2 * kbps as f64
}

/// The drawer's rows from the streams' groups in play order ("" = no group): one row per group, where its first
/// stream falls, and one per stream without a group. Each row lists its streams in play order.
pub fn rows(group: &[String]) -> Vec<Vec<usize>> {
    let mut by: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, g) in group.iter().enumerate() {
        let k = if g.is_empty() { format!("#{i}") } else { g.clone() };
        match by.iter_mut().find(|(n, _)| *n == k) {
            Some((_, l)) => l.push(i),
            None => by.push((k, vec![i])),
        }
    }
    by.into_iter().map(|(_, l)| l).collect()
}

/// The stream a drawer row stands for, and what OK on it plays: the playing one if it's in the row, else the first
/// that hasn't failed this match, else the first. failed_why[i]: None, or why stream i failed this match.
pub fn pick(row: &[usize], playing: usize, failed_why: &[Option<String>]) -> usize {
    if row.contains(&playing) {
        return playing;
    }
    row.iter().copied().find(|&i| failed_why[i].is_none()).unwrap_or(row[0])
}

/// What Right on the playing row switches to: the copy after the playing one in its row, round to the first. None
/// when the row has no other copy.
pub fn next(row: &[usize], playing: usize) -> Option<usize> {
    if row.len() < 2 {
        return None;
    }
    row.iter().position(|&i| i == playing).map(|k| row[(k + 1) % row.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;
    const FRESH: i64 = NOW - 5 * MIN;
    const OLD: i64 = NOW - 61 * MIN;

    /// One stream as the player knows it (CheckOrder.S).
    fn s() -> Input {
        Input::default()
    }
    impl Input {
        fn h(mut self, x: i32) -> Self { self.height = x; self }
        fn tput(mut self, x: i32) -> Self { self.tput = x; self }
        fn stalls(mut self, x: i32) -> Self { self.stalls = x; self }
        fn kbps(mut self, k: i32, f: f64) -> Self { self.kbps = k; self.fps = f; self.measured_at = FRESH; self }
        fn lang(mut self, l: &str) -> Self { self.lang = l.into(); self }
        fn extra(mut self) -> Self { self.extra = true; self }
        fn at(mut self, t: i64) -> Self { self.measured_at = t; self }
        fn failed(mut self, t: i64) -> Self { self.failed_at = t; self }
        fn group(mut self, g: &str) -> Self { self.group = g.into(); self }
    }

    fn eq(name: &str, got: Vec<usize>, want: &[usize]) {
        assert_eq!(got, want, "{name}");
    }
    fn o(ss: Vec<Input>) -> Vec<usize> {
        order(&ss, NOW)
    }

    #[test]
    fn language_and_score() {
        eq("nothing known: the sites' order", o(vec![s(), s(), s()]), &[0, 1, 2]);
        // Language first (Adam, 29 Oct): English, or a stream that doesn't say, before any other language.
        eq("English before another language", o(vec![s().lang("es"), s().lang("en"), s()]), &[1, 2, 0]);
        eq("another language measured smooth still after English unmeasured", o(vec![s().lang("pt").kbps(9000, 60.0), s().lang("en")]), &[1, 0]);
        eq("en-GB style codes count as English", o(vec![s().lang("fr"), s().lang("en-gb")]), &[1, 0]);
        // Then the quality score (Adam, 5 Dec): resolution 0.1, fps 0.1, bitrate 0.2, reliability 0.7.
        eq("same reliability: higher bitrate wins over fps", o(vec![s().kbps(3000, 50.0), s().kbps(8000, 25.0)]), &[1, 0]);
        eq("same bitrate: smoother wins", o(vec![s().kbps(5000, 25.0), s().kbps(5000, 30.0), s().kbps(5000, 50.0)]), &[2, 1, 0]);
        eq("same bitrate and fps: taller picture wins", o(vec![s().kbps(5000, 50.0).h(720), s().kbps(5000, 50.0).h(1080)]), &[1, 0]);
        eq("headroom beats bitrate: 1080p at 1.2x after 720p at 5x", o(vec![s().kbps(8000, 50.0).h(1080).tput(9600), s().kbps(3000, 50.0).h(720).tput(15000)]), &[1, 0]);
        eq("a stall halves reliability", o(vec![s().kbps(6000, 50.0).stalls(1), s().kbps(4000, 50.0)]), &[1, 0]);
        eq("hopeless headroom goes after unknowns", o(vec![s().kbps(8000, 50.0).h(1080).tput(7000), s()]), &[1, 0]);
        eq("measured before unmeasured, same language", o(vec![s(), s().kbps(2000, 25.0)]), &[1, 0]);
        eq("equal measurements keep the sites' order", o(vec![s().kbps(5000, 50.0), s().kbps(5000, 50.0)]), &[0, 1]);
        eq("a measurement over an hour old counts as unknown", o(vec![s(), s().kbps(9000, 60.0).at(OLD), s().kbps(3000, 25.0)]), &[2, 0, 1]);
        eq("probed but no bitrate is unknown", o(vec![s(), s().kbps(0, 50.0)]), &[0, 1]);
    }

    #[test]
    fn failures_and_extras() {
        // Failures go last whatever their language or numbers, until the stream plays again.
        eq("failed since its measurement: last", o(vec![s().kbps(9000, 60.0).at(FRESH - MIN).failed(FRESH), s().kbps(5000, 50.0), s()]), &[1, 2, 0]);
        eq("failed English after working Spanish", o(vec![s().lang("en").failed(FRESH), s().lang("es")]), &[1, 0]);
        eq("measured again after failing: back in its place", o(vec![s().kbps(9000, 60.0).failed(FRESH - MIN), s().kbps(5000, 60.0)]), &[0, 1]);
        eq("a failure over an hour old is forgotten", o(vec![s().failed(OLD), s(), s()]), &[0, 1, 2]);
        eq("one stream", o(vec![s()]), &[0]);
        // A spare camera (a MotoGP onboard) comes after every real broadcast, even another language's, but before failures.
        eq("extra camera after a German broadcast", o(vec![s().extra(), s().lang("de"), s().lang("en")]), &[2, 1, 0]);
        eq("extra camera measured smooth still after unmeasured broadcasts", o(vec![s().extra().kbps(9000, 60.0), s().lang("pt")]), &[1, 0]);
        eq("extra camera before a failed broadcast", o(vec![s().lang("en").failed(FRESH), s().extra()]), &[1, 0]);
        assert!(
            failed(FRESH - MIN, FRESH, NOW) && !failed(0, OLD, NOW) && !failed(FRESH, FRESH - MIN, NOW),
            "failed(): recent and unmeasured since, never once over an hour old"
        );
    }

    #[test]
    fn groups() {
        // One channel from several sites is a group (rank.js): its copies come straight after its best, so failover
        // tries the same channel elsewhere before the next one. Bears v Seahawks, 29 Oct: ppv's ESPN and CDNLiveTV's.
        eq("ESPN's copy from another site before the next channel",
            o(vec![s().lang("en").group("espn|US"), s().lang("en").group("skysportsnfl|UK"), s().lang("en").group("espn|US")]), &[0, 2, 1]);
        eq("a group sits where its best falls", o(vec![s().group("a"), s().kbps(5000, 60.0).group("b"), s().group("a"), s().group("b")]), &[1, 3, 0, 2]);
        eq("an unmeasured copy before a measured next channel", o(vec![s().kbps(8000, 60.0).group("a"), s().kbps(5000, 60.0).group("b"), s().group("a")]), &[0, 2, 1]);
        eq("streams with no group never pull each other", o(vec![s(), s().kbps(5000, 50.0), s()]), &[1, 0, 2]);
        eq("a failed copy stays with the failures", o(vec![s().group("a"), s().group("b"), s().group("a").failed(FRESH)]), &[0, 1, 2]);
        eq("among the failures a group stays together", o(vec![s().group("a").failed(FRESH), s().group("c").failed(FRESH), s().group("a").failed(FRESH), s()]), &[3, 0, 2, 1]);
        eq("a measured copy leads its group, its other copy next", o(vec![s().group("b"), s().group("a"), s().kbps(5000, 60.0).group("a")]), &[2, 1, 0]);
    }

    /// The drawer's rows for streams already in play order, each as its streams' indices joined by "+".
    fn r(group: &[&str]) -> String {
        let g: Vec<String> = group.iter().map(|x| x.to_string()).collect();
        rows(&g).iter().map(|r| r.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("+")).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn drawer() {
        // The drawer: one row per group where its first stream falls, a failed copy still in its row.
        assert_eq!(r(&["a", "a", "b"]), "0+1 2", "rows: one per group");
        assert_eq!(r(&["", "", ""]), "0 1 2", "rows: no group, a row each");
        assert_eq!(r(&["a", "b", "", "a"]), "0+3 1 2", "rows: a copy at the end stays in its group's row");
        // Java's "null is no group" case: Rust has no null group, "" stands for it.
        assert_eq!(r(&["", "a", "", "a"]), "0 1+3 2", "rows: null is no group");
        // A row shows, and OK on it plays, the copy that's playing, else the first that hasn't failed this match.
        let ds = || Some("didn't start".to_string());
        let none = vec![None; 4];
        let first = vec![ds(), None, None, None];
        let both = vec![ds(), None, None, Some("stalled".into())];
        assert_eq!(pick(&[0, 3], 3, &none), 3, "pick: the playing copy");
        assert_eq!(pick(&[0, 3], 1, &none), 0, "pick: else the best");
        assert_eq!(pick(&[0, 3], 1, &first), 3, "pick: past one that failed");
        assert_eq!(pick(&[0, 3], 1, &both), 0, "pick: all failed, the best");
        // Right on the playing row tries its next copy by hand, round to the first; a row of one has none.
        assert_eq!(next(&[0, 3, 5], 3), Some(5), "next: the copy after the playing one");
        assert_eq!(next(&[0, 3], 3), Some(0), "next: after the last, the first");
        assert_eq!(next(&[2], 2), None, "next: a row of one has none");
    }
}
