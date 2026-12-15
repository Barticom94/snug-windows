//! Port of MainActivity's player machinery: the open-time scan, play order, poll, failover, buffering offer, spare
//! page, background probe, stats, caption, cover and drawer state, and the player's keys. Everything runs on the
//! event-loop thread; WebView2 answers arrive as ViewEvents.
//!
//! Android's Handler.postDelayed runnables are timestamps checked in tick() (every 100 ms). evaluateJavascript's
//! callbacks are eval(js, tag): the tag carries which callback it was and the generation Java captured (see tag()).

use crate::hud::{self, Caption, Drawer, DrawerRow, HudState};
use crate::order;
use crate::stats::{self, Stat, Stats};
use crate::web::{EmbedView, Role, ViewEvent, ViewId, WebCtx};
use crate::{log, now_ms};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use tao::window::Window;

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

const STAT_TTL: i64 = 10 * 60_000;
const RETRY_UNMEASURED: i64 = 2 * 60_000;
// The open-time scan (Adam, 5 Dec: score every stream within about 10 s, then play the best). Up to SCAN_SLOTS
// hidden pages at once, each running probe.js on one stream; a stream scored in the last SCORE_TTL isn't redone.
const SCAN_SLOTS: usize = 10;
const SCAN_MS: i64 = 10_000;
const SCAN_EACH: i64 = 9_000;
const SCORE_TTL: i64 = 10 * 60_000;

/// Runs in the embed page every second. The page runs JW Player, Clappr or a bare video, so this works on the
/// video element where it can: pins the video's player box over the page (players sit at any depth: Pitsport's
/// is nested), holds mute and pause where we want them (the page's own setup resets both) and reports the state.
/// With no player yet but an iframe on a player host (the golf source nests two), it hands back that frame's URL.
/// window.jwplayer can be an element (StreamFree's #jwplayer), so it's called only when it's a function.
const POLL: &str = concat!(
    "(()=>{try{const v=document.querySelector('video'),j0=typeof window.jwplayer==='function'?jwplayer():null,",
    "j=j0&&j0.getState?j0:null,c=window.__wasm_player;",
    "if(v||j){if(!window.__stv){window.__stv=1;const s=document.createElement('style');",
    // DamiTV's player keeps its black tap-to-play overlay over a video we've already started
    "s.textContent='iframe,.media-control,.jw-controls,.big-play-overlay,#unmuteBtn,#controls{display:none!important}",
    // Windows, 15 Dec: CDN Live TV's OPlayer shows its control bar (with the site's name) on pause, under hashed class
    // names; inside the pinned box, anything that isn't the video or holds it is the player's own chrome.
    "[data-stv] :not(video):not(:has(video)){display:none!important}",
    "[data-stv]{position:fixed!important;inset:0!important;width:100vw!important;height:100vh!important;z-index:2147483647!important;background:#000!important}';",
    "document.head.appendChild(s)}",
    "if(v){const b=v.closest('.jwplayer,#player,[class*=player]')||v;if(!b.hasAttribute('data-stv'))b.setAttribute('data-stv','')}",
    "if(j){try{j.setControls(false)}catch(e){}if(j.getMute()!==MUTE)j.setMute(MUTE)}",
    // DamiTV (Dec 2026) lays an ad link over the picture: a link at the centre that isn't the player goes
    "if(v){const t=document.elementFromPoint(innerWidth/2,innerHeight/2),l=t&&t.closest('a');if(l&&!l.closest('[data-stv]'))l.style.setProperty('display','none','important')}",
    "if(v&&v.muted!==MUTE)v.muted=MUTE;if(v)v.disableRemotePlayback=true;", // no cast button drawn over the picture
    "if(!PAUSED){if(j){const s=j.getState();if(s==='idle'||s==='paused')j.play()}",
    "else if(v&&v.paused){if(c&&c.play)c.play();else v.play().catch(()=>{})}}",
    "if(/Could not play video/.test(document.body.innerText))return 'state:error';",
    "const vp=v&&!v.paused&&v.readyState>2,a=v&&v.buffered.length?v.buffered.end(v.buffered.length-1)-v.currentTime:0;",
    "let st=j?j.getState():v.error?'error':vp?'playing':v.paused?'paused':'buffering';",
    "if(st==='playing'&&v&&!vp)st='buffering';", // JW can say playing over a stranded video: the video decides
    "return 'state:'+st+'|'+a.toFixed(1)}",
    "if(/Stream loading failed|Refresh the page|ready to watch/.test((document.body||{}).innerText||''))return 'state:cold';",
    "const f=[...document.querySelectorAll('iframe')].map(f=>f.src)",
    ".find(u=>{try{const x=new URL(u);return HOSTS.includes(x.hostname)&&x.pathname!=='/ad.html'}catch(e){return false}});",
    "return f?'frame:'+f:'wait'}catch(e){return 'wait'}})()"
);

/// The spare's warm-up: asked to play once (held, so it only loads: JW fetches nothing until play), and kept within
/// 12 s of the live edge every 15 s, so the swap only has to unpause what's buffered.
const WARM: &str = concat!(
    "(()=>{const v=document.querySelector('video');if(!v)return;const j0=typeof window.jwplayer==='function'?jwplayer():null,j=j0&&j0.getState?j0:null;",
    "if(!window.__stvKick){window.__stvKick=1;try{if(j)j.play();else v.play().catch(()=>{})}catch(e){}}",
    "const n=Date.now();if(v.seekable.length&&(!window.__stvSeek||n-window.__stvSeek>15000)){window.__stvSeek=n;",
    "const e=v.seekable.end(v.seekable.length-1);if(e-v.currentTime>12)v.currentTime=e-6}})()"
);

const SPARE_HUSH: &str = "document.querySelectorAll('video').forEach(v=>{v.muted=true;if(v.playbackRate)v.playbackRate=0})";

const RELEASE: &str = concat!(
    "window.__stvHold=0;document.querySelectorAll('video').forEach(v=>{v.playbackRate=1;try{if(v.seekable.length)",
    "v.currentTime=Math.max(v.currentTime,v.seekable.end(v.seekable.length-1)-6)}catch(e){}v.play().catch(()=>{})})"
);

// eval tags: which callback (low 3 bits), Java's captured `committed` (bit 3), the generation (the rest).
const T_POLL: u64 = 1;
const T_METRIC: u64 = 2;
const T_SCAN: u64 = 3;
const T_SPARE: u64 = 4;
const T_PROBE: u64 = 5;
const T_HUD: u64 = 6;

fn tag(kind: u64, generation: u64, committed: bool) -> u64 {
    kind | (committed as u64) << 3 | generation << 4
}

fn untag(t: u64) -> (u64, bool, u64) {
    (t & 7, t & 8 != 0, t >> 4)
}

// JSONObject's optString / optInt / optBoolean.
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}
fn int(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0) as i64
}
fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}
fn quote(x: &str) -> String {
    serde_json::to_string(x).unwrap_or_default()
}

/// POLL with this moment's mute, pause and embed hosts.
fn poll_js(mute: bool, paused: bool, hosts_json: &str) -> String {
    POLL.replace("MUTE", if mute { "true" } else { "false" })
        .replace("PAUSED", if paused { "true" } else { "false" })
        .replace("HOSTS", hosts_json)
}

/// Uri.getHost() for an embed URL.
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let auth = rest.split(['/', '?', '#']).next()?;
    let auth = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let host = auth.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

// Labels end in their site, "NOWTV (ppv.st)", for logs and checks; the screen shows the feed alone (Adam, 29 Oct).
fn label(st: &Value) -> String {
    let l = st.get("label").and_then(Value::as_str).or_else(|| st.get("language").and_then(Value::as_str)).unwrap_or("Unknown stream");
    if let Some(open) = l.rfind(" (")
        && l.ends_with(')')
        && !l[open + 2..l.len() - 1].contains(['(', ')'])
    {
        return l[..open].to_string();
    }
    l.to_string()
}

/// Another language ranks below English (or not saying), a spare camera below a broadcast.
fn tier_of(st: &Value) -> i32 {
    let l = s(st, "lang");
    (if flag(st, "extra") { 2 } else { 0 }) + if l.is_empty() || l.starts_with("en") { 0 } else { 1 }
}

/// Stays up while a stream is starting or paused; otherwise for 4 s.
fn caption_body(row: usize, rows: usize, status: &str) -> String {
    format!("Stream {row} of {rows}{}", if status.is_empty() { String::new() } else { format!("\n{status}") })
}

fn scan_body(done: usize, total: usize) -> String {
    format!("Finding the best stream… {done} of {total}")
}

fn offer_text(why: &str, same_row: bool, to_row: usize) -> String {
    if same_row {
        format!("{why} Press OK to switch to its backup.")
    } else {
        format!("{why} Press OK to switch to stream {to_row}.")
    }
}

/// The buffering offer's target: the spare when ready (about 1 s), else the next stream that hasn't failed.
fn offer_pick(idx: usize, n: usize, spare_ready: Option<usize>, failed: &[bool]) -> Option<usize> {
    spare_ready.or_else(|| (1..n).map(|k| (idx + k) % n).find(|&j| !failed[j]))
}

/// The stream to upgrade to: same tier or better, scored at least 5 points above the playing one; None if none.
/// score: scoreOf per stream (-1 unknown); blocked: failed or a bad spare in the last 2 min.
fn upgrade_pick(idx: usize, score: &[f64], tier: &[i32], blocked: &[bool]) -> Option<usize> {
    let here = score[idx];
    if here < 0.0 {
        return None;
    }
    let (mut best, mut to) = (here + 0.05, None);
    for j in 0..score.len() {
        if j == idx || blocked[j] || tier[j] > tier[idx] {
            continue;
        }
        if score[j] > best {
            best = score[j];
            to = Some(j);
        }
    }
    to
}

/// The drawer row's tag. playing: this row shows the playing stream; why: why it failed this match; s: its Stat;
/// now: the playing stream's; above: the streams the rows above show; measuring: the probe is on it.
#[allow(clippy::too_many_arguments)]
fn tag_text(playing: bool, paused: bool, started: bool, why: Option<&str>, s: Option<&Stat>, now: Option<&Stat>, above: &[Option<&Stat>], measuring: bool) -> String {
    if playing {
        return (if paused { "Playing, paused" } else if started { "Playing" } else { "Starting…" }).into();
    }
    if let Some(w) = why {
        return (if w == "didn't start" { "Didn't start" } else { "Stopped working" }).into();
    }
    if let Some(s) = s.filter(|s| !s.feed.is_empty()) {
        if now.is_some_and(|p| p.feed == s.feed) {
            return "Same feed as playing".into();
        }
        for (j, o) in above.iter().enumerate() {
            if o.is_some_and(|o| o.feed == s.feed) {
                return format!("Same feed as stream {}", j + 1); // the number on its tile
            }
        }
    }
    if measuring {
        return "Measuring…".into();
    }
    if s.is_some_and(|s| !s.err.is_empty()) {
        return "Couldn't measure".into();
    }
    // Android's probes(i) is always true now (the page's first .m3u8 is caught natively), so never "Measured when played".
    if s.is_none_or(|s| s.w == 0) {
        return "Waiting to measure".into();
    }
    String::new()
}

/// One of the open-time scan's pages, or the spare.
struct Slot {
    w: EmbedView,
    committed: bool,
    ready: bool,
    upgrade: bool,
    i: Option<usize>,
    generation: u64,
    unwraps: u32,
    at: i64,
}

impl Slot {
    fn new(w: EmbedView) -> Slot {
        Slot { w, committed: false, ready: false, upgrade: false, i: None, generation: 0, unwraps: 0, at: 0 }
    }
}

pub struct Player {
    ctx: WebCtx,
    stats: Stats,
    mute: bool,                                  // --mute, for silent tests
    stopped: bool,                               // a stream lookup that lands after minimize mustn't open a player
    ui_js: Vec<String>,
    metric_js: String,
    probe_js: String,                            // sps.js + probe.js, read once
    hosts_json: String,                          // the embed hosts as a JS array, for the poll's and probe's frame check

    // The overlay over the player (Android's cover, caption and drawer views) and what the page has confirmed.
    hud: HudState,
    hud_ok: Option<HudState>,
    hud_sent: Option<HudState>,
    hud_sent_at: i64,
    hud_seq: u64,

    title: String,
    streams: Vec<Value>,
    player: Option<EmbedView>,
    cover_view: Option<EmbedView>,               // the Player view made early to show the cover during the scan
    idx: usize,
    failures: usize,
    unwraps: u32,
    generation: u64,
    loaded_at: i64,
    steady_since: i64,                           // playing without a stall since then (0 = not)
    stall_since: i64,
    reloaded_at: i64,
    cold_at: i64,                                // when an idle CDNLiveTV channel last got its reload (0 = never cold)
    ahead: f64,                                  // seconds of video buffered past the playhead
    started: bool,
    paused: bool,
    committed: bool,
    stall_counted: bool,
    failed_why: Vec<Option<String>>,             // per stream: None, or why it failed this match
    failed_when: Vec<i64>,                       // per stream: when it failed this match
    // The drawer's rows: one per channel, its copies from other sites inside (order::rows), and each stream's row.
    // The caption and messages number streams by row, as the drawer's tiles do.
    rows: Vec<Vec<usize>>,
    row_of: Vec<usize>,
    poll_at: Option<i64>,
    hide_at: Option<i64>,

    slots: Option<Vec<Slot>>,                    // Some while scanning
    scan_queue: Vec<usize>,
    scan_list: Vec<Value>,
    scan_start: i64,
    scan_done: usize,
    scan_total: usize,
    scan_at: Option<i64>,

    // The spare (Adam, 5 Dec: a swap must take under 3 s). Once the playing stream has run steadily for 8 s, the next
    // stream in the order is loaded in a hidden page with autoplay held: its page and player are set up, nothing
    // plays. A failover or a switch to it moves that page to the front and starts it, instead of loading a page from
    // scratch. Then a new spare is made for the stream after it.
    spare: Option<Slot>,
    spare_bad: HashMap<usize, i64>,              // stream -> when its spare page didn't set up; retried after 2 min (feeds come on at kick-off)
    swapped_at: i64,                             // when the last swap happened, for the start-time log
    offer_to: Option<usize>,                     // the stream OK switches to while the offer shows

    // The background probe: the other streams' numbers, measured one at a time in a hidden page that never plays
    // (assets/player/probe.js), and only while the playing stream runs smoothly, so measuring never costs the match.
    probe: Option<EmbedView>,
    probe_idx: Option<usize>,
    probe_gen: u64,
    probe_unwraps: u32,
    probe_at: i64,
    probe_end: i64,
    probe_hold: i64,
    probe_committed: bool,

    drawer_open: bool,                           // false from the first frame of closing
    sel: usize,
}

fn asset(path: &str) -> String {
    crate::net::ASSETS.get_file(path).and_then(|f| f.contents_utf8()).unwrap_or_else(|| panic!("missing asset {path}")).to_string()
}

impl Player {
    pub fn new(ctx: WebCtx, stats: Stats, mute: bool) -> Player {
        Player {
            ctx,
            stats,
            mute,
            stopped: false,
            ui_js: Vec::new(),
            metric_js: asset("player/metric.js"),
            probe_js: asset("player/sps.js") + "\n;\n" + &asset("player/probe.js"),
            hosts_json: "[]".into(),
            hud: HudState { room: ["#4a1a28".into(), "#1e1626".into()], ..HudState::default() },
            hud_ok: None,
            hud_sent: None,
            hud_sent_at: 0,
            hud_seq: 0,
            title: String::new(),
            streams: Vec::new(),
            player: None,
            cover_view: None,
            idx: 0,
            failures: 0,
            unwraps: 0,
            generation: 0,
            loaded_at: 0,
            steady_since: 0,
            stall_since: 0,
            reloaded_at: 0,
            cold_at: 0,
            ahead: 0.0,
            started: false,
            paused: false,
            committed: false,
            stall_counted: false,
            failed_why: Vec::new(),
            failed_when: Vec::new(),
            rows: Vec::new(),
            row_of: Vec::new(),
            poll_at: None,
            hide_at: None,
            slots: None,
            scan_queue: Vec::new(),
            scan_list: Vec::new(),
            scan_start: 0,
            scan_done: 0,
            scan_total: 0,
            scan_at: None,
            spare: None,
            spare_bad: HashMap::new(),
            swapped_at: 0,
            offer_to: None,
            probe: None,
            probe_idx: None,
            probe_gen: 0,
            probe_unwraps: 0,
            probe_at: 0,
            probe_end: 0,
            probe_hold: 0,
            probe_committed: false,
            drawer_open: false,
            sel: 0,
        }
    }

    /// TV.play(title, streamsJson, colorsJson) from the UI: captionColors + openPlayer. Ignored while the app is
    /// minimized (Android's `stopped`).
    pub fn play(&mut self, window: &Window, title: &str, streams_json: &str, colors_json: &str) {
        // streams: the match's [{embedUrl, label, referer, probe, viewers, lang, extra, group}] in the sites' order.
        let list: Vec<Value> = match serde_json::from_str(streams_json) {
            Ok(l) => l,
            Err(e) => {
                log(&format!("play: bad stream list {e}"));
                return;
            }
        };
        if list.is_empty() {
            return;
        }
        self.caption_colors(colors_json);
        self.open_player(window, title, list);
        self.flush_hud();
    }

    /// Called every 100 ms by app.rs; runs the 1 s poll, the 500 ms scan tick and the caption's 4 s hide on its own
    /// clocks (crate::now_ms()).
    pub fn tick(&mut self, window: &Window) {
        let now = now_ms();
        if self.scan_at.is_some_and(|t| now >= t) {
            self.scan_tick(window);
        }
        if self.poll_at.is_some_and(|t| now >= t) {
            self.poll(window);
        }
        if self.hide_at.is_some_and(|t| now >= t) {
            self.hide_at = None;
            if self.started && !self.paused {
                self.hud.caption = None;
            }
        }
        self.flush_hud();
    }

    pub fn on_view(&mut self, window: &Window, ev: ViewEvent) {
        match ev {
            ViewEvent::Eval { id, tag, result } => self.on_eval(window, id, tag, &result),
            ViewEvent::Committed(id) => {
                // onPageStarted. The new page has a fresh overlay: send it the state again.
                if self.player.as_ref().is_some_and(|p| p.id() == id) {
                    self.committed = true;
                    self.hud_ok = None;
                } else if self.cover_view.as_ref().is_some_and(|v| v.id() == id) {
                    self.hud_ok = None;
                } else if let Some(sp) = self.spare.as_mut().filter(|sp| sp.w.id() == id) {
                    sp.committed = true;
                } else if self.probe.as_ref().is_some_and(|p| p.id() == id) {
                    self.probe_committed = true;
                } else if let Some(sl) = self.slots.as_mut().and_then(|v| v.iter_mut().find(|sl| sl.w.id() == id)) {
                    sl.committed = true;
                }
            }
            ViewEvent::Gone { id, crashed } => {
                if self.spare.as_ref().is_some_and(|sp| sp.w.id() == id) {
                    self.drop_spare();
                } else if self.probe.as_ref().is_some_and(|p| p.id() == id) {
                    self.drop_probe();
                } else if self.cover_view.as_ref().is_some_and(|v| v.id() == id)
                    || self.slots.as_ref().is_some_and(|v| v.iter().any(|sl| sl.w.id() == id))
                {
                    self.stop_scan();
                } else if self.player.as_ref().is_some_and(|p| p.id() == id) {
                    // A page that crashes the renderer goes last; not a low-memory kill, nor while the probe's page was
                    // up (on Android every WebView shared the renderer, so that crash could be the probe's).
                    if crashed && self.probe_idx.is_none() {
                        self.stat(self.idx).failed_at = now_ms();
                    }
                    self.close();
                }
            }
            ViewEvent::Focused(_) | ViewEvent::Mouse { .. } => {} // app.rs: focus back to the UI; the mouse via mouse()
        }
        self.flush_hud();
    }

    /// A key while the player (or its scan) is up. repeat: an auto-repeat of a held key. Back comes on release.
    /// Returns true if it was the player's (false: not open, let the UI have it).
    pub fn key(&mut self, window: &Window, k: Key, repeat: bool) -> bool {
        let mine = self.on_key(window, k, !repeat);
        self.flush_hud();
        mine
    }

    /// Windows: the mouse over the player (web::NO_POINTER), as the remote's keys. row: the drawer row under the
    /// pointer, -1 off the drawer, -2 on it between rows. A move shows the caption (Up's job) or, on the drawer,
    /// highlights the row under it; a click is OK (on a drawer row: that row; off the open drawer: closes it); a right
    /// click opens or closes the drawer; the wheel opens it and then moves its highlight.
    pub fn mouse(&mut self, win: &Window, kind: &str, row: i64, dy: f64) {
        if self.slots.is_some() || self.player.is_none() {
            return; // the scan: only Back, which comes as a key
        }
        let on_row = (row >= 0 && (row as usize) < self.rows.len()).then_some(row as usize);
        match kind {
            "move" if self.drawer_open => {
                if let Some(r) = on_row.filter(|&r| r != self.sel) {
                    self.sel = r;
                    self.render_drawer();
                }
            }
            "move" => {
                self.on_key(win, Key::Up, true);
            }
            "click" if self.drawer_open => match on_row {
                Some(r) => {
                    self.sel = r;
                    self.on_key(win, Key::Ok, true);
                }
                None if row == -1 => self.close_drawer(),
                None => {}
            },
            "click" => {
                self.on_key(win, Key::Ok, true);
            }
            "menu" if self.drawer_open => self.close_drawer(),
            "menu" => self.open_drawer(),
            "wheel" if self.drawer_open => {
                self.on_key(win, if dy > 0.0 { Key::Down } else { Key::Up }, false);
            }
            "wheel" => self.open_drawer(),
            _ => {}
        }
        self.flush_hud();
    }

    /// True from openPlayer until closePlayer (the scan included).
    pub fn is_open(&self) -> bool {
        self.slots.is_some() || self.player.is_some()
    }

    /// closePlayer(): Back, minimize, exit.
    pub fn close(&mut self) {
        self.stop_scan();
        self.cover_view = None;
        self.drop_spare();
        self.spare_bad.clear();
        self.poll_at = None;
        self.drop_probe();
        if self.player.is_none() {
            return;
        }
        self.stats.save(); // every match's end, minimize included (set_stopped closes it)
        self.drawer_open = false;
        self.player = None; // dropping the view stops sound and data at once
        self.hud.drawer = None;
        self.hud.caption = None;
        self.hud.cover = false;
        self.hud_ok = None;
        self.hide_at = None;
        crate::app::keep_awake(false);
        // Android's ui.requestFocus(): on Windows the UI webview keeps focus throughout.
        self.ui_js.push("window.app&&app.playing(false)".into());
    }

    /// The window was minimized (true; Android's onStop: closes the player) or restored (false).
    /// app.rs sends app.visible(false) first, so the player closing doesn't start a health round.
    pub fn set_stopped(&mut self, stopped: bool) {
        self.stopped = stopped;
        if stopped {
            self.close(); // Home or another app: the stream stops
        }
    }

    pub fn resize(&mut self, window: &Window) {
        for v in [&self.player, &self.cover_view].into_iter().flatten() {
            v.resize(window);
        }
    }

    /// JS for the UI page queued since the last call (app.playing, app.played, app.toast), oldest first.
    pub fn take_ui_js(&mut self) -> Vec<String> {
        std::mem::take(&mut self.ui_js)
    }

    /// --clearstats.
    pub fn clear_stats(&mut self) {
        self.stats.clear();
        self.stats.save();
        log("stats cleared");
    }

    // ---- streams

    fn url(&self, i: usize) -> String {
        s(&self.streams[i], "embedUrl").to_string()
    }
    fn referer(&self, i: usize) -> String {
        s(&self.streams[i], "referer").to_string()
    }
    fn stat(&mut self, i: usize) -> &mut Stat {
        let u = self.url(i);
        self.stats.entry(&u)
    }

    /// Before kick-off (and its first 10 min) most feeds aren't on yet (Adam, 5 Dec): a stream that fails then is
    /// skipped for this match only, never marked failed for the hour nor counted against its site's health.
    fn prematch(&self) -> bool {
        flag(&self.streams[self.idx], "prematch")
    }

    /// The UI's health check counts each source's streams that start or fail to start (app.js app.played).
    fn played(&mut self, ok: bool) {
        let p = quote(s(&self.streams[self.idx], "provider"));
        self.ui_js.push(format!("window.app&&app.played({p},{ok})"));
    }

    fn probe_call(&self, file: &str) -> String {
        format!("window.__stvHosts={};window.__stvFile={};\n{}", self.hosts_json, quote(file), self.probe_js)
    }

    fn open_player(&mut self, win: &Window, title: &str, list: Vec<Value>) {
        if self.stopped {
            return;
        }
        self.close();
        // okHold/okArmed belong to the UI's keys (app.rs).
        self.title = title.to_string();
        // The hosts of the open match's embed pages. ppv.st's embeds sit on a disguise domain that changes, so the
        // player and the probe may load whatever host the match's own embed URLs name, and nothing else.
        let hosts: HashSet<String> = list.iter().filter_map(|v| host_of(s(v, "embedUrl"))).collect();
        self.hosts_json = serde_json::to_string(&hosts.iter().collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into());
        for h in &hosts {
            self.ctx.clear_origin(&format!("https://{h}")); // drops a cached "sandboxed" verdict (kept 1 h)
        }
        self.ctx.set_hosts(hosts);
        self.start_scan(win, list);
    }

    /// After the scan: the streams best first, and the best one plays.
    fn finish_open(&mut self, win: &Window, list: Vec<Value>) {
        if self.stopped {
            return;
        }
        self.streams = self.by_best(&list);
        let group: Vec<String> = self.streams.iter().map(|v| s(v, "group").to_string()).collect();
        self.rows = order::rows(&group);
        self.row_of = vec![0; group.len()];
        for (r, row) in self.rows.iter().enumerate() {
            for &i in row {
                self.row_of[i] = r;
            }
        }
        self.idx = 0; // load() reads the row of the stream before it
        self.sel = 0;
        self.failures = 0;
        self.failed_why = vec![None; list.len()];
        self.failed_when = vec![0; list.len()];
        self.probe_hold = 0;
        self.reloaded_at = 0;
        // The scan's cover view becomes the player (Android made it here; we needed it earlier for the cover).
        let p = match self.cover_view.take() {
            Some(v) => v,
            None => EmbedView::new(win, Role::Player, &mut self.ctx),
        };
        self.player = Some(p);
        self.hud_ok = None;
        if list.len() > 1 {
            self.make_probe(win);
        }
        crate::app::keep_awake(true);
        self.load(win, 0, "");
        self.poll_at = Some(now_ms() + 1000);
        self.ui_js.push("window.app&&app.playing(true)".into()); // no health round while a stream plays
    }

    // ---- the open-time scan

    fn start_scan(&mut self, win: &Window, list: Vec<Value>) {
        // Best guess first, so the 10 s go on the likely winners. Another language ranks below English (or not
        // saying) whatever its score, and a spare camera below a broadcast, so neither is scanned while a stream
        // in a better tier exists.
        self.streams = self.by_best(&list); // url(i), referer(i) and stat(i) read it during the scan
        let now = now_ms();
        let best = self.streams.iter().map(tier_of).min().unwrap_or(9);
        self.scan_queue = (0..self.streams.len())
            .filter(|&i| tier_of(&self.streams[i]) <= best)
            .filter(|&i| {
                let fresh = self.stats.get(&self.url(i)).is_some_and(|st| {
                    if st.kbps > 0 { now - st.at < SCORE_TTL } else { now - st.at < RETRY_UNMEASURED }
                });
                !fresh
            })
            .collect();
        if list.len() < 2 || self.scan_queue.is_empty() {
            self.finish_open(win, list);
            return;
        }
        self.scan_list = list;
        self.scan_start = now;
        self.scan_done = 0;
        self.scan_total = self.scan_queue.len();
        let n = SCAN_SLOTS.min(self.scan_queue.len());
        let slots = (0..n).map(|_| Slot::new(EmbedView::new(win, Role::Scan, &mut self.ctx))).collect(); // under the UI: loaded, never seen
        self.slots = Some(slots);
        for k in 0..n {
            self.next_scan(k);
        }
        // Android's cover and caption were native views over the UI; ours live in a Player page, so the player's view
        // is made now, blank, to carry them.
        let v = EmbedView::new(win, Role::Player, &mut self.ctx);
        v.blank();
        self.cover_view = Some(v);
        self.hud_ok = None;
        self.hud.cover = true;
        self.scan_caption();
        self.scan_at = Some(now + 500);
    }

    fn scan_caption(&mut self) {
        self.hud.caption = Some(Caption { head: self.title.clone(), body: scan_body(self.scan_done, self.scan_total) });
        self.hide_at = None;
    }

    fn next_scan(&mut self, k: usize) {
        let next = (!self.scan_queue.is_empty()).then(|| self.scan_queue.remove(0));
        let target = next.map(|i| (self.url(i), self.referer(i)));
        let Some(sl) = self.slots.as_mut().map(|v| &mut v[k]) else { return };
        sl.generation += 1;
        sl.i = next;
        match target {
            None => sl.w.blank(),
            Some((u, r)) => {
                sl.at = now_ms();
                sl.unwraps = 0;
                sl.committed = false;
                sl.w.go(&u, &r); // the captured .m3u8 resets with go()
            }
        }
    }

    fn scan_tick(&mut self, win: &Window) {
        let Some(n) = self.slots.as_ref().map(Vec::len) else { return };
        let now = now_ms();
        let mut busy = false;
        for k in 0..n {
            let Some(sl) = self.slots.as_ref().map(|v| &v[k]) else { break };
            if sl.i.is_none() {
                continue;
            }
            busy = true;
            if now - sl.at > SCAN_EACH {
                self.scan_failed(k, "no answer");
                continue;
            }
            if !sl.committed {
                continue;
            }
            sl.w.eval(&self.probe_call(&sl.w.first_m3u8()), tag(T_SCAN, sl.generation, false));
        }
        if self.slots.is_none() {
            return; // a failure above may have ended it
        }
        if !busy || now - self.scan_start >= SCAN_MS {
            self.end_scan(win);
            return;
        }
        self.scan_caption();
        self.scan_at = Some(now + 500);
    }

    fn on_scan(&mut self, k: usize, g: u64, r: &str) {
        let Some(sl) = self.slots.as_mut().map(|v| &mut v[k]) else { return };
        if g != sl.generation {
            return;
        }
        let Some(i) = sl.i else { return };
        if let Some(inner) = r.strip_prefix("frame:") {
            sl.unwraps += 1;
            if sl.unwraps > 3 {
                self.scan_failed(k, "nested too deep");
                return;
            }
            let outer = sl.w.url();
            sl.generation += 1;
            sl.committed = false;
            sl.w.go(inner, &outer);
        } else if r == "abort" {
            self.scan_failed(k, "started playing by itself");
        } else if let Some(done) = r.strip_prefix("done:") {
            match serde_json::from_str::<Value>(done) {
                Ok(m) if m.get("err").is_some() => self.scan_failed(k, &err_text(&m)),
                Ok(m) => {
                    stats::apply(self.stat(i), &m, now_ms());
                    self.scan_done += 1;
                    self.next_scan(k);
                }
                Err(_) => self.scan_failed(k, "bad answer"),
            }
        }
    }

    /// Not scored this time: it sorts with the unknowns, after every scored stream, and is retried in 2 min.
    fn scan_failed(&mut self, k: usize, why: &str) {
        let Some(i) = self.slots.as_ref().and_then(|v| v[k].i) else { return };
        let st = self.stat(i);
        st.err = why.to_string();
        st.at = now_ms();
        log(&format!("scan {}: {why}", self.url(i)));
        self.next_scan(k);
    }

    fn drop_slots(&mut self) {
        self.scan_at = None;
        self.slots = None; // dropping the views closes them
    }

    fn end_scan(&mut self, win: &Window) {
        if self.slots.is_none() {
            return;
        }
        self.drop_slots();
        log(&format!("scan: {} of {} scored in {} ms", self.scan_done, self.scan_total, now_ms() - self.scan_start));
        self.stats.save();
        let list = std::mem::take(&mut self.scan_list);
        self.finish_open(win, list);
    }

    /// Back, minimize or a renderer death during the scan: nothing plays.
    fn stop_scan(&mut self) {
        if self.slots.is_none() {
            return;
        }
        self.drop_slots();
        self.stats.save();
        self.cover_view = None; // takes the cover and caption with it
        self.hud.cover = false;
        self.hud.caption = None;
        self.hide_at = None;
    }

    // ---- play

    fn load(&mut self, win: &Window, i: usize, status: &str) {
        if self.sel == self.row_of[self.idx] {
            self.sel = self.row_of[i]; // the drawer's highlight follows a failover
        }
        self.offer_to = None;
        if self.spare.as_ref().is_some_and(|sp| sp.ready && sp.i == Some(i)) && i != self.idx {
            self.swap_to_spare(win, status);
            return;
        }
        self.drop_spare(); // a spare is for the stream after the playing one
        if i != self.idx {
            self.reloaded_at = 0; // a different stream gets its own one reload
        }
        self.idx = i;
        self.reset_play();
        self.end_probe(None); // the new stream's start gets the whole line
        self.loaded_at = now_ms();
        self.generation += 1;
        self.committed = false;
        let (u, r) = (self.url(i), self.referer(i));
        if let Some(p) = &self.player {
            p.go(&u, &r);
        }
        self.hud.cover = true; // the embed's own poster and controls never show while it starts
        self.show_caption(if status.is_empty() { "Starting…" } else { status });
    }

    fn reset_play(&mut self) {
        self.started = false;
        self.paused = false;
        self.unwraps = 0;
        self.steady_since = 0;
        self.stall_since = 0;
        self.cold_at = 0;
        self.ahead = 0.0;
    }

    /// The match's streams best first (order::order): English first, then smooth, then bitrate, from what the last
    /// hour measured, each channel's copies from other sites straight after its best. Nothing is measured before playback.
    fn by_best(&self, list: &[Value]) -> Vec<Value> {
        let now = now_ms();
        let inputs: Vec<order::Input> = list
            .iter()
            .map(|v| {
                let mut x = order::Input { lang: s(v, "lang").into(), extra: flag(v, "extra"), group: s(v, "group").into(), ..Default::default() };
                if let Some(st) = self.stats.get(s(v, "embedUrl")) {
                    x.kbps = st.kbps;
                    x.fps = st.fps;
                    x.measured_at = st.measured_at;
                    x.failed_at = st.failed_at;
                    x.height = st.h;
                    x.tput = st.tput;
                    x.stalls = if now - st.stall_at < order::KEEP { st.stalls } else { 0 };
                }
                x
            })
            .collect();
        let mut line = String::from("order");
        let mut out = Vec::with_capacity(list.len());
        for i in order::order(&inputs, now) {
            let x = &inputs[i];
            out.push(list[i].clone());
            let score = if order::measured(x.kbps, x.measured_at, now) {
                (100.0 * order::score(x.height, x.fps, x.kbps, x.tput, x.stalls)).round() as i64
            } else {
                -1
            };
            line += &format!(
                " | {} {} {} {}p {}fps {}/{} stalls {} score {score}",
                s(&list[i], "label"),
                x.group,
                x.lang,
                x.height,
                x.fps.round() as i64,
                x.kbps,
                x.tput,
                x.stalls
            );
        }
        log(&line);
        out
    }

    fn poll(&mut self, win: &Window) {
        let Some(p) = &self.player else {
            self.poll_at = None;
            return;
        };
        self.poll_at = Some(now_ms() + 1000);
        // A poll answered by the page we just left (it lives on until the new one commits) is dropped, not applied.
        let (g, c) = (self.generation, self.committed);
        p.eval(&poll_js(self.mute, self.paused, &self.hosts_json), tag(T_POLL, g, c));
        p.eval(&self.metric_js, tag(T_METRIC, g, c));
        self.probe_tick(win);
        self.spare_tick(win);
        if self.drawer_open {
            self.render_drawer();
        }
    }

    fn on_eval(&mut self, win: &Window, id: ViewId, t: u64, r: &str) {
        let (kind, c, g) = untag(t);
        let is_player = self.player.as_ref().is_some_and(|p| p.id() == id);
        match kind {
            T_POLL if is_player => {
                let r = if g == self.generation && c { r } else { "wait" };
                self.on_poll(win, r);
            }
            T_METRIC if is_player && g == self.generation && c => self.on_metric(r),
            T_SCAN => {
                if let Some(k) = self.slots.as_ref().and_then(|v| v.iter().position(|sl| sl.w.id() == id)) {
                    self.on_scan(k, g, r);
                }
            }
            T_SPARE => self.on_spare(id, g, r),
            T_PROBE => {
                if self.probe.as_ref().is_some_and(|p| p.id() == id) && g == self.probe_gen && c && self.probe_idx.is_some() {
                    self.on_probe(r);
                }
            }
            T_HUD => {
                if g == self.hud_seq && r == "true" {
                    self.hud_ok = self.hud_sent.take();
                }
            }
            _ => {}
        }
    }

    fn on_poll(&mut self, win: &Window, r: &str) {
        if self.player.is_none() {
            return;
        }
        if let Some(inner) = r.strip_prefix("frame:") {
            self.unwraps += 1;
            if self.unwraps > 3 {
                self.fail(win, "didn't start");
                return;
            }
            self.loaded_at = now_ms();
            self.generation += 1;
            self.committed = false;
            if let Some(p) = &self.player {
                let outer = p.url();
                p.go(inner, &outer);
            }
            return;
        }
        let body = r.strip_prefix("state:").unwrap_or("");
        let (state, ahead) = match body.split_once('|') {
            Some((st, a)) => (st, a.parse().unwrap_or(0.0)),
            None => (body, 0.0),
        };
        self.ahead = ahead;
        let now = now_ms();
        if state == "playing" {
            if !self.started {
                self.started = true;
                self.failures = 0;
                self.failed_why[self.idx] = None;
                self.show_caption("");
                if self.swapped_at > 0 {
                    log(&format!("spare: playing {} ms after the swap", now_ms() - self.swapped_at));
                    self.swapped_at = 0;
                }
                self.played(true);
                self.hud.cover = false; // hud.js fades it out (250 ms)
            }
            if self.steady_since == 0 {
                self.steady_since = now;
            }
            self.stall_since = 0;
            if self.offer_to.is_some() {
                self.offer_to = None;
                self.show_caption("");
            }
            return;
        }
        if self.steady_since > 0 && self.started && !self.paused && (self.probe_idx.is_some() || now - self.probe_end < 10_000) {
            self.probe_hold = (self.probe_hold * 2).clamp(30_000, 600_000); // the probe may have caused this stall
        }
        self.steady_since = 0;
        let row = self.row_of[self.idx] + 1;
        if state == "cold" && !self.started && !self.paused && now - self.loaded_at <= 45_000 {
            // An idle CDNLiveTV channel starts when its playlist is first asked for, but its page then says "Stream
            // loading failed. Please refresh." and never retries. Waking took up to 46 s on 29 Oct, so it gets a reload
            // every 6 s and 45 s in all.
            if self.cold_at == 0 {
                self.cold_at = now;
            } else if now - self.cold_at >= 6000 {
                self.cold_at = now;
                self.generation += 1;
                self.committed = false;
                let (u, rf) = (self.url(self.idx), self.referer(self.idx));
                if let Some(p) = &self.player {
                    p.go(&u, &rf);
                }
            }
        } else if state == "error" || state == "complete" {
            if self.paused {
                // no surprise switch; it's dealt with once resumed
            } else if !self.started {
                self.fail(win, "didn't start"); // never played: the next one is tried (picking, not changing)
            } else {
                self.offer_switch(&format!("Stream {row} stopped."));
            }
        } else if !self.started && !self.paused && now - self.loaded_at > if self.cold_at > 0 { 45_000 } else { 25_000 } {
            // (the Streamer can take 15 s to start a page)
            self.fail(win, "didn't start");
        } else if self.started && !self.paused {
            // A stream that played and then stuck. The page's own fallback can strand its player, so after 20 s:
            // reload it once, then treat it as failed.
            if self.stall_since == 0 {
                self.stall_since = now;
                self.stall_counted = false;
            } else if !self.stall_counted && now - self.stall_since >= 2000 {
                // a stall the viewer sees: it costs the stream's score (prematch: not counted)
                self.stall_counted = true;
                if !self.prematch() {
                    let st = self.stat(self.idx);
                    st.stalls = if now - st.stall_at < order::KEEP { st.stalls } else { 0 } + 1;
                    st.stall_at = now;
                }
            }
            // Adam (5 Dec): never change stream by itself; after 2 s of buffering offer the switch (OK takes it).
            // The only stream gets its reload after 20 s.
            if self.stall_since > 0 && now - self.stall_since > 2000 && self.streams.len() > 1 {
                self.offer_switch("Buffering.");
            }
            if self.stall_since > 0 && now - self.stall_since > 20_000 && now - self.reloaded_at > 120_000 {
                self.reloaded_at = now;
                self.load(win, self.idx, &format!("Stream {row} stalled. Reloading it."));
            }
        }
    }

    /// The playing stream's live numbers (assets/player/metric.js). Unknown fields keep what we had.
    fn on_metric(&mut self, r: &str) {
        if self.player.is_none() || !r.starts_with('{') {
            return;
        }
        let m: Value = match serde_json::from_str(r) {
            Ok(m) => m,
            Err(_) => {
                log(&format!("metric: {r}"));
                return;
            }
        };
        let (w, kbps) = (int(&m, "w"), int(&m, "kbps"));
        if w <= 0 && kbps <= 0 {
            return; // nothing playing yet
        }
        let started = self.started;
        let now = now_ms();
        let st = self.stat(self.idx);
        if w > 0 {
            st.w = w as i32;
            st.h = int(&m, "h") as i32;
        }
        let fps = m.get("fps").and_then(Value::as_f64).unwrap_or(0.0);
        if fps > 0.0 {
            st.fps = fps;
        }
        if kbps > 0 && st.tput == 0 {
            st.kbps = kbps as i32; // a probed stream keeps the probe's bitrate: its headroom was measured against it
        }
        if !s(&m, "feed").is_empty() {
            st.feed = s(&m, "feed").into();
        }
        st.err.clear();
        st.at = now;
        if started {
            st.measured_at = st.at; // only a stream that really plays clears its failure
        }
    }

    fn fail(&mut self, win: &Window, why: &str) {
        let pre = self.prematch();
        if !self.started && !pre {
            self.played(false); // one that played and then stopped still started
        }
        let n = self.streams.len();
        let was = self.row_of[self.idx] + 1;
        let next = match &self.spare {
            Some(sp) if sp.ready => sp.i.unwrap_or(0),
            _ => (self.idx + 1) % n,
        };
        let now = now_ms();
        self.failed_why[self.idx] = Some(why.to_string());
        self.failed_when[self.idx] = now;
        if !pre {
            self.stat(self.idx).failed_at = now; // tried last next time, until it plays again
        }
        self.stats.save();
        self.failures += 1;
        if self.failures >= n {
            let msg = format!("No working stream for {} right now. Try again in a few minutes.", self.title);
            self.close();
            self.ui_js.push(format!("app.toast({})", quote(&msg)));
            return;
        }
        // The same channel from another site comes next in the order, before the next channel.
        let then = if self.row_of[next] == self.row_of[self.idx] { ". Trying its backup." } else { ". Trying the next one." };
        self.load(win, next, &format!("Stream {was} {why}{then}"));
    }

    fn toggle_pause(&mut self) {
        if !self.started {
            self.show_caption("Starting…"); // nothing to pause yet; the poll would start it anyway
            return;
        }
        self.paused = !self.paused;
        self.stall_since = 0; // a pause isn't a stall, and resuming starts a fresh clock
        let act = if self.paused { "if(j)j.pause();else if(v)v.pause()" } else { "if(j)j.play();else if(v)v.play().catch(()=>{})" };
        if let Some(p) = &self.player {
            p.run(&format!(
                "(()=>{{const j0=typeof window.jwplayer==='function'?jwplayer():null,j=j0&&j0.getState?j0:null,v=document.querySelector('video');{act}}})()"
            ));
        }
        if !self.paused {
            self.loaded_at = now_ms(); // a long pause before it started isn't a failure
        }
        self.show_caption(if self.paused { "Paused" } else { "" });
    }

    // ---- the spare

    fn spare_tick(&mut self, win: &Window) {
        let now = now_ms();
        let n = self.streams.len();
        let Some(sp) = &self.spare else {
            if !self.started || self.paused || self.steady_since == 0 || now - self.steady_since < 8000 || n < 2 || self.ahead < 6.0 {
                return;
            }
            // A stream measured (by the background probe) clearly better than the playing one is the spare, and is
            // swapped to once ready: the open-time scan only reaches a few streams.
            let mut next = self.upgrade_to();
            let up = next.is_some();
            for k in 1..n {
                if next.is_some() {
                    break;
                }
                let j = (self.idx + k) % n;
                if (self.failed_why[j].is_none() || now - self.failed_when[j] > 120_000) && now - self.spare_bad.get(&j).copied().unwrap_or(0) > 120_000 {
                    next = Some(j);
                }
            }
            let Some(next) = next else { return };
            let mut sl = Slot::new(EmbedView::new(win, Role::Spare, &mut self.ctx)); // under the UI: loaded, never seen
            sl.i = Some(next);
            sl.at = now;
            sl.upgrade = up;
            let u = self.url(next);
            sl.w.go(&u, &self.referer(next));
            self.spare = Some(sl);
            log(&format!("spare: loading {u}"));
            return;
        };
        let (si, upgrade, ready, at, committed) = (sp.i.unwrap_or(0), sp.upgrade, sp.ready, sp.at, sp.committed);
        if !upgrade && self.upgrade_to().is_some() {
            self.drop_spare(); // a better stream was measured since
            return;
        }
        if !ready && now - at > 20_000 {
            log(&format!("spare: never set up {}", self.url(si)));
            self.spare_bad.insert(si, now_ms());
            self.drop_spare();
            return;
        }
        if !committed {
            return;
        }
        let Some(sp) = &self.spare else { return };
        sp.w.run(SPARE_HUSH); // the page's player resets both
        if ready {
            sp.w.run(WARM);
            return; // never switched to by itself: a buffering offer or the drawer uses it
        }
        // Ready only once the probe has read its playlist and fetched a segment: a page with a player but no live
        // stream behind it (a feed not on yet) would be a swap to nothing.
        sp.w.eval(&self.probe_call(&sp.w.first_m3u8()), tag(T_SPARE, sp.generation, false));
    }

    fn on_spare(&mut self, id: ViewId, g: u64, r: &str) {
        let Some(sp) = self.spare.as_mut().filter(|sp| sp.w.id() == id && sp.generation == g) else { return };
        let si = sp.i.unwrap_or(0);
        if let Some(inner) = r.strip_prefix("frame:") {
            sp.unwraps += 1;
            if sp.unwraps > 3 {
                self.spare_bad.insert(si, now_ms());
                self.drop_spare();
                return;
            }
            let outer = sp.w.url();
            sp.generation += 1;
            sp.committed = false;
            sp.w.go(inner, &outer);
        } else if let Some(done) = r.strip_prefix("done:") {
            match serde_json::from_str::<Value>(done) {
                Ok(m) if m.get("err").is_some() => {
                    log(&format!("spare: {} {}", err_text(&m), self.url(si)));
                    self.spare_bad.insert(si, now_ms());
                    self.drop_spare();
                }
                Ok(m) => {
                    let at = sp.at;
                    sp.ready = true;
                    stats::apply(self.stat(si), &m, now_ms());
                    log(&format!("spare: ready in {} ms {} {m}", now_ms() - at, self.url(si)));
                }
                Err(_) => {
                    self.spare_bad.insert(si, now_ms());
                    self.drop_spare();
                }
            }
        } else if r == "abort" {
            sp.w.run("window.__stvp=null"); // it started by itself and was paused: measure again
        }
    }

    fn upgrade_to(&self) -> Option<usize> {
        let now = now_ms();
        let n = self.streams.len();
        let score: Vec<f64> = (0..n).map(|i| self.score_of(i)).collect();
        let tier: Vec<i32> = self.streams.iter().map(tier_of).collect();
        let blocked: Vec<bool> = (0..n)
            .map(|j| {
                self.failed_why[j].is_some() && now - self.failed_when[j] <= 120_000
                    || now - self.spare_bad.get(&j).copied().unwrap_or(0) <= 120_000
            })
            .collect();
        upgrade_pick(self.idx, &score, &tier, &blocked)
    }

    /// The buffering offer: the caption names the stream OK would switch to (the spare when ready: about 1 s).
    fn offer_switch(&mut self, why: &str) {
        let ready = self.spare.as_ref().filter(|sp| sp.ready).and_then(|sp| sp.i);
        let failed: Vec<bool> = self.failed_why.iter().map(Option::is_some).collect();
        let Some(to) = offer_pick(self.idx, self.streams.len(), ready, &failed) else { return };
        if self.offer_to != Some(to) {
            self.offer_to = Some(to);
            self.show_caption(&offer_text(why, self.row_of[to] == self.row_of[self.idx], self.row_of[to] + 1));
            self.hide_at = None; // stays up until it plays again or OK
        }
    }

    /// A stream's quality score from what's known (-1: not measured in the last hour, or failed).
    fn score_of(&self, i: usize) -> f64 {
        let now = now_ms();
        let Some(st) = self.stats.get(&self.url(i)) else { return -1.0 };
        if !order::measured(st.kbps, st.measured_at, now) || order::failed(st.measured_at, st.failed_at, now) {
            return -1.0;
        }
        if order::poor(st.kbps, st.tput) {
            return 0.0;
        }
        order::score(st.h, st.fps, st.kbps, st.tput, if now - st.stall_at < order::KEEP { st.stalls } else { 0 })
    }

    fn drop_spare(&mut self) {
        self.spare = None;
    }

    fn swap_to_spare(&mut self, win: &Window, status: &str) {
        let Some(mut sl) = self.spare.take() else { return };
        sl.w.promote(win);
        self.player = Some(sl.w); // the old player is dropped (destroyed) here
        self.hud_ok = None; // the spare's page has its own overlay: send it the state
        let i = sl.i.unwrap_or(0);
        if i != self.idx {
            self.reloaded_at = 0;
        }
        self.idx = i;
        self.reset_play();
        self.end_probe(None);
        self.loaded_at = now_ms();
        self.swapped_at = self.loaded_at;
        self.generation += 1;
        self.committed = true; // the page is already up: released, it starts at once
        if let Some(p) = &self.player {
            p.run(RELEASE);
        }
        self.hud.cover = true;
        self.show_caption(if status.is_empty() { "Starting…" } else { status });
        log(&format!("spare: swapped to {}", self.url(self.idx)));
    }

    // ---- the background probe

    fn probe_tick(&mut self, win: &Window) {
        let now = now_ms();
        // Every page shares the renderer's time, and a probe page's scripts take seconds of it on the Streamer: start
        // only with 20 s of steady play, and stop if the buffer runs low.
        let steady = self.started && !self.paused && self.steady_since > 0 && now - self.steady_since >= 20_000;
        if self.probe_idx.is_some() {
            if !steady {
                self.end_probe(None); // tried again once the playing stream settles
                return;
            }
            if self.ahead < 1.5 {
                // below the normal swing's ~2 s floor: this probe is draining the match
                self.probe_hold = (self.probe_hold * 2).clamp(30_000, 600_000);
                self.end_probe(None);
                return;
            }
            if now - self.probe_at > 40_000 {
                self.end_probe(Some("no answer"));
                return;
            }
            if let Some(p) = &self.probe {
                p.eval(&self.probe_call(&p.first_m3u8()), tag(T_PROBE, self.probe_gen, self.probe_committed));
            }
            return;
        }
        // At most one a minute, only with 8 s buffered and never while the spare page sets up: a probe page loading on
        // the Streamer froze a 1080p picture with 5 s buffered on 5 Dec (one renderer thread for every page).
        if !steady || self.ahead < 8.0 || now - self.probe_end < 60_000 + self.probe_hold || self.spare.as_ref().is_some_and(|sp| !sp.ready) {
            return;
        }
        // Never-measured streams first, then ones due a fresh look: the list is best-first, so this still covers all.
        for pass in 0..2 {
            for i in 0..self.streams.len() {
                let st = self.stats.get(&self.url(i));
                if i == self.idx
                    || pass == 0 && st.is_some()
                    || st.is_some_and(|st| now - st.at < if st.w > 0 { STAT_TTL } else { RETRY_UNMEASURED })
                {
                    continue;
                }
                self.start_probe(win, i);
                return;
            }
        }
    }

    fn make_probe(&mut self, win: &Window) {
        self.probe = Some(EmbedView::new(win, Role::Probe, &mut self.ctx)); // under the UI: loaded, never seen
    }

    fn start_probe(&mut self, win: &Window, i: usize) {
        if self.probe.is_none() {
            self.make_probe(win); // after a renderer death
        }
        self.probe_idx = Some(i);
        self.probe_at = now_ms();
        self.probe_unwraps = 0;
        self.probe_gen += 1;
        self.probe_committed = false;
        let (u, r) = (self.url(i), self.referer(i));
        if let Some(p) = &self.probe {
            p.go(&u, &r); // the captured .m3u8 resets with go()
        }
    }

    fn on_probe(&mut self, r: &str) {
        if let Some(inner) = r.strip_prefix("frame:") {
            self.probe_unwraps += 1;
            if self.probe_unwraps > 3 {
                self.end_probe(Some("nested too deep"));
                return;
            }
            self.probe_gen += 1;
            self.probe_committed = false;
            if let Some(p) = &self.probe {
                let outer = p.url();
                p.go(inner, &outer);
            }
        } else if r == "abort" {
            self.end_probe(Some("started playing by itself"));
        } else if let Some(done) = r.strip_prefix("done:") {
            match serde_json::from_str::<Value>(done) {
                Ok(m) if m.get("err").is_some() => self.end_probe(Some(&err_text(&m))),
                Ok(m) => {
                    if let Some(i) = self.probe_idx {
                        stats::apply(self.stat(i), &m, now_ms());
                    }
                    self.probe_hold = 0;
                    self.end_probe(None);
                    self.stats.save();
                }
                Err(_) => self.end_probe(Some("bad answer")),
            }
        }
    }

    /// err: why this stream couldn't be measured (kept, so it's retried in 2 min); None: measured, or interrupted.
    fn end_probe(&mut self, err: Option<&str>) {
        let Some(i) = self.probe_idx else { return };
        if let Some(err) = err {
            let st = self.stat(i);
            st.err = err.to_string();
            st.at = now_ms();
            log(&format!("probe {}: {err}", self.url(i)));
        }
        self.probe_idx = None;
        self.probe_gen += 1;
        self.probe_end = now_ms();
        if let Some(p) = &self.probe {
            p.blank(); // unloads the page: no idle requests, memory back
        }
    }

    fn drop_probe(&mut self) {
        self.probe_idx = None;
        self.probe_gen += 1;
        self.probe = None;
    }

    // ---- the stream drawer: Right opens it over the player

    fn open_drawer(&mut self) {
        self.sel = self.row_of[self.idx];
        self.drawer_open = true;
        self.render_drawer();
    }

    fn close_drawer(&mut self) {
        self.drawer_open = false;
        self.hud.drawer = None;
    }

    /// One row per channel, showing the copy that plays, else the one OK would play.
    fn render_drawer(&mut self) {
        let mut at: Vec<usize> = Vec::with_capacity(self.rows.len());
        let mut rows = Vec::with_capacity(self.rows.len());
        let playing = self.stats.get(&self.url(self.idx));
        for r in 0..self.rows.len() {
            let i = order::pick(&self.rows[r], self.idx, &self.failed_why);
            at.push(i);
            let v = &self.streams[i];
            let st = self.stats.get(&self.url(i));
            let above: Vec<Option<&Stat>> = at[..r].iter().map(|&j| self.stats.get(&self.url(j))).collect();
            rows.push(DrawerRow {
                label: label(v),
                numbers: stats::numbers(st, int(v, "viewers")),
                tag: tag_text(i == self.idx, self.paused, self.started, self.failed_why[i].as_deref(), st, playing, &above, self.probe_idx == Some(i)),
                bad: i != self.idx && self.failed_why[i].is_some(),
            });
        }
        self.hud.drawer = Some(Drawer { rows, playing: self.row_of[self.idx], sel: self.sel });
    }

    // ---- caption: Snug's lower third over the player, the match over "Stream 1 of 4". Not the stream's label: names
    // like "Carabao Cup" read as the competition.

    /// colors: the match's two "#rrggbb" club colours as JSON; anything else hides the tabs and gives the claret room.
    fn caption_colors(&mut self, colors: &str) {
        let mut room = [0x4a1a28u32, 0x1e1626]; // app.js ROOM
        let club = serde_json::from_str::<Vec<String>>(colors)
            .ok()
            .filter(|c| c.len() == 2)
            .and_then(|c| Some([stats::parse_hex(&c[0])?, stats::parse_hex(&c[1])?]));
        let hex = |c: u32| format!("#{c:06x}");
        self.hud.tabs = club.map(|c| {
            room = [stats::shade(c[0]), stats::shade(c[1])];
            [hex(c[0]), hex(c[1])]
        });
        self.hud.room = [hex(room[0]), hex(room[1])];
    }

    /// Stays up while a stream is starting or paused; otherwise for 4 s (hidden only if it then plays unpaused).
    fn show_caption(&mut self, status: &str) {
        self.hud.caption = Some(Caption { head: self.title.clone(), body: caption_body(self.row_of[self.idx] + 1, self.rows.len(), status) });
        self.hide_at = Some(now_ms() + 4000);
    }

    /// Sends the overlay state to the page that shows it when it changed, until that page confirms it has the overlay
    /// (it's injected at document start, so a fresh page may not have it yet: retried every 300 ms).
    fn flush_hud(&mut self) {
        let Some(v) = self.player.as_ref().or(self.cover_view.as_ref()) else { return };
        if self.hud_ok.as_ref() == Some(&self.hud) {
            return;
        }
        let now = now_ms();
        if self.hud_sent.as_ref() == Some(&self.hud) && now - self.hud_sent_at < 300 {
            return;
        }
        self.hud_seq += 1;
        v.eval(&format!("(()=>{{if(!window.__snugHud)return false;{};return true}})()", hud::render_js(&self.hud)), tag(T_HUD, self.hud_seq, false));
        self.hud_sent = Some(self.hud.clone());
        self.hud_sent_at = now;
    }

    // ---- keys (dispatchKeyEvent's player part). first: not an auto-repeat.

    fn on_key(&mut self, win: &Window, k: Key, first: bool) -> bool {
        if self.slots.is_some() {
            // scanning: Back cancels, every other key waits
            if k == Key::Back {
                self.stop_scan();
            }
            return true;
        }
        if self.player.is_none() {
            return false;
        }
        if self.drawer_open {
            match k {
                Key::Back => {
                    self.close_drawer();
                    return true;
                }
                Key::Left => {
                    if first {
                        self.close_drawer();
                    }
                    return true;
                }
                Key::Right => {
                    // On the playing row, its next copy from another site. Nothing on screen says so (Adam: don't overexplain).
                    if first && self.sel == self.row_of[self.idx] {
                        if let Some(next) = order::next(&self.rows[self.sel], self.idx) {
                            self.failures = 0;
                            self.load(win, next, "Trying its backup.");
                            self.render_drawer();
                        }
                    }
                    return true;
                }
                Key::Up | Key::Down => {
                    let max = self.rows.len().saturating_sub(1);
                    self.sel = if k == Key::Down { (self.sel + 1).min(max) } else { self.sel.saturating_sub(1) };
                    self.render_drawer();
                    return true;
                }
                Key::Ok => {
                    if first {
                        self.close_drawer();
                        if self.sel != self.row_of[self.idx] {
                            self.failures = 0;
                            let to = order::pick(&self.rows[self.sel], self.idx, &self.failed_why);
                            self.load(win, to, "");
                        }
                    }
                    return true;
                }
                Key::PlayPause => {} // media keys fall through to the player's
            }
        }
        match k {
            Key::Back => self.close(),
            Key::Right if first => self.open_drawer(),
            Key::Left | Key::Up | Key::Down if first => {
                self.show_caption(if self.paused { "Paused" } else if self.started { "" } else { "Starting…" })
            }
            Key::PlayPause if first => self.toggle_pause(),
            Key::Ok if first => match self.offer_to.take() {
                Some(to) => {
                    self.failures = 0;
                    self.load(win, to, "");
                }
                None => self.toggle_pause(),
            },
            _ => {}
        }
        true
    }
}

/// m.optString("err").
fn err_text(m: &Value) -> String {
    match m.get("err") {
        Some(Value::String(e)) => e.clone(),
        Some(e) => e.to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tags_round_trip() {
        assert_eq!(untag(tag(T_PROBE, 12345, true)), (T_PROBE, true, 12345));
        assert_eq!(untag(tag(T_POLL, 0, false)), (T_POLL, false, 0));
    }

    #[test]
    fn poll_substitution() {
        let js = poll_js(true, false, r#"["a.com"]"#);
        assert!(js.contains("if(j.getMute()!==true)j.setMute(true)"));
        assert!(js.contains("if(!false){"));
        assert!(js.contains(r#"return ["a.com"].includes(x.hostname)"#));
        assert!(!js.contains("MUTE") && !js.contains("PAUSED") && !js.contains("HOSTS"));
    }

    #[test]
    fn captions() {
        assert_eq!(caption_body(1, 4, ""), "Stream 1 of 4");
        assert_eq!(caption_body(2, 4, "Starting…"), "Stream 2 of 4\nStarting…");
        assert_eq!(scan_body(3, 7), "Finding the best stream… 3 of 7");
        assert_eq!(offer_text("Buffering.", true, 1), "Buffering. Press OK to switch to its backup.");
        assert_eq!(offer_text("Stream 1 stopped.", false, 3), "Stream 1 stopped. Press OK to switch to stream 3.");
    }

    #[test]
    fn labels_hosts_tiers() {
        assert_eq!(label(&json!({"label": "NOWTV (ppv.st)"})), "NOWTV");
        assert_eq!(label(&json!({"label": "Sky (UK) (a.b)"})), "Sky (UK)");
        assert_eq!(label(&json!({"language": "English"})), "English");
        assert_eq!(label(&json!({})), "Unknown stream");
        assert_eq!(host_of("https://User@Emb.Example.com:8443/x?y#z").as_deref(), Some("emb.example.com"));
        assert_eq!(host_of("nope"), None);
        assert_eq!(tier_of(&json!({"lang": "en-GB"})), 0);
        assert_eq!(tier_of(&json!({"lang": "es", "extra": true})), 3);
    }

    #[test]
    fn offer_and_upgrade() {
        assert_eq!(offer_pick(0, 3, Some(2), &[false, false, false]), Some(2));
        assert_eq!(offer_pick(1, 3, None, &[false, false, true]), Some(0));
        assert_eq!(offer_pick(0, 2, None, &[false, true]), None);
        // 5 points above, same tier or better, not blocked
        assert_eq!(upgrade_pick(0, &[0.5, 0.54, 0.9, 0.8], &[0, 0, 1, 0], &[false; 4]), Some(3));
        assert_eq!(upgrade_pick(0, &[0.5, 0.9], &[0, 0], &[false, true]), None);
        assert_eq!(upgrade_pick(0, &[-1.0, 0.9], &[0, 0], &[false, false]), None);
    }

    #[test]
    fn tags() {
        let st = |feed: &str, w: i32, err: &str| Stat { feed: feed.into(), w, err: err.into(), ..Default::default() };
        assert_eq!(tag_text(true, true, true, None, None, None, &[], false), "Playing, paused");
        assert_eq!(tag_text(true, false, false, None, None, None, &[], false), "Starting…");
        assert_eq!(tag_text(false, false, true, Some("didn't start"), None, None, &[], false), "Didn't start");
        assert_eq!(tag_text(false, false, true, Some("stopped"), None, None, &[], false), "Stopped working");
        let (a, b) = (st("f1", 1920, ""), st("f1", 1280, ""));
        assert_eq!(tag_text(false, false, true, None, Some(&a), Some(&b), &[], false), "Same feed as playing");
        assert_eq!(tag_text(false, false, true, None, Some(&a), None, &[None, Some(&b)], false), "Same feed as stream 2");
        assert_eq!(tag_text(false, false, true, None, None, None, &[], true), "Measuring…");
        assert_eq!(tag_text(false, false, true, None, Some(&st("", 0, "x")), None, &[], false), "Couldn't measure");
        assert_eq!(tag_text(false, false, true, None, None, None, &[], false), "Waiting to measure");
        assert_eq!(tag_text(false, false, true, None, Some(&st("", 1920, "")), None, &[], false), "");
    }
}
