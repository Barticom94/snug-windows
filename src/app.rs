//! The window, the UI webview, keys and gamepad, and lifecycle. Ports MainActivity.onCreate, dispatchKeyEvent,
//! onStart/onStop and the TV bridge.

use crate::player::{Key, Player};
use crate::web::{ViewEvent, WebCtx};
use crate::{UserEvent, log, net};
use std::borrow::Cow;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::IconExtWindows;
use tao::window::{Fullscreen, Icon, Window, WindowBuilder};
use wry::http::{Request, Response};
use wry::{NewWindowResponse, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

const BASE: &str = "https://snug.localhost/";
const INK: (u8, u8, u8, u8) = (0x14, 0x1B, 0x2D, 255);
const HOLD: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(100);

/// At document start in the UI page. window.TV replaces Android's addJavascriptInterface Bridge. The keys: the UI
/// webview has keyboard focus, so the host only sees what this posts. app.js handles the arrows itself and ignores
/// Enter when window.TV exists, so OK, Back and play/pause go to the host as Android's dispatchKeyEvent saw them;
/// while the player is up (window.__snugPlayer, set by the host) every key is the host's. isTrusted: the pad arrows
/// the host dispatches into the page must reach app.js, not come back.
const SHIM: &str = r#"(() => {
  const post = m => window.ipc.postMessage(JSON.stringify(m));
  window.TV = { play(title, streams, colors) { post({ play: [String(title), String(streams), String(colors || '[]')] }); } };
  window.__snugPlayer = false;
  const host = new Set(['Enter', 'Escape', 'Backspace', ' ', 'MediaPlayPause', 'F11']);
  const on = e => {
    if (!e.isTrusted || !window.__snugPlayer && !host.has(e.key)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    post({ key: e.key, down: e.type === 'keydown', repeat: e.repeat });
  };
  addEventListener('keydown', on, true);
  // The mouse's back button is Back (the forward one does nothing), as Esc is.
  addEventListener('mouseup', e => { if (e.button === 3) { post({ key: 'Escape', down: true, repeat: false }); post({ key: 'Escape', down: false, repeat: false }); } }, true);
  addEventListener('mousedown', e => { if (e.button === 3 || e.button === 4) e.preventDefault(); }, true);
  addEventListener('keyup', on, true);
})();"#;

/// Keeps the display awake while a stream plays (FLAG_KEEP_SCREEN_ON).
pub fn keep_awake(on: bool) {
    use windows::Win32::System::Power::*;
    let f = if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    unsafe { SetThreadExecutionState(f) };
}

struct App {
    window: Window,
    ui: WebView,
    player: Player,
    proxy: EventLoopProxy<UserEvent>,
    ok_armed: bool, // this OK went down in the UI, not the player
    ok_held: bool,
    hold_at: Option<Instant>,
    back_down: bool,
    exit_on_up: bool,
    pad_held: Vec<Key>, // pad keys down now: a second down is a repeat
    stopped: bool,
    was_open: bool,
}

/// One Snug per data folder: a second launch brings the running one to the front and leaves. Two copies can't share
/// the WebView2 data folder (the second one's webview fails to start), and on a TV there's only ever one app open.
/// Keyed by the data folder, so a test run with its own LOCALAPPDATA is a separate instance.
fn already_running() -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow};
    use windows::core::{HSTRING, w};
    let key = crate::data_dir().to_string_lossy().to_lowercase().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let name = HSTRING::from(format!("Local\\Snug-{key:016x}"));
    // The handle stays open for the process's life: that's what marks this copy as the running one.
    let mine = unsafe { CreateMutexW(None, false, &name) };
    if mine.is_err() || unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return false;
    }
    if let Ok(h) = unsafe { FindWindowW(None, w!("Snug")) } {
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
    }
    true
}

/// A windows-subsystem app has no console: a failure to start is said in a box, not a silent exit.
fn fatal(msg: &str) -> ! {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
    use windows::core::{HSTRING, w};
    log(msg);
    unsafe { MessageBoxW(None, &HSTRING::from(msg), w!("Snug"), MB_ICONERROR) };
    std::process::exit(1);
}

pub fn run() {
    if already_running() {
        return;
    }
    let args: Vec<String> = std::env::args().collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let (mute, windowed, debug) = (flag("--mute"), flag("--windowed"), flag("--debug"));

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("Snug")
        .with_background_color(INK)
        .with_window_icon(Icon::from_resource(1, None).ok()) // build.rs puts res/snug.ico in the exe as resource 1
        .with_inner_size(LogicalSize::new(1280, 720))
        .with_decorations(windowed) // see the F11 toggle
        .with_fullscreen((!windowed).then_some(Fullscreen::Borderless(None)))
        .build(&event_loop)
        .expect("window");

    // The proxy sends the UI webview's own user agent (Android's uiAgent); known once the webview exists, needed
    // only after the page has loaded.
    let ua = Arc::new(RwLock::new(String::new()));
    let proxy = event_loop.create_proxy();
    // WebCtx first: it owns the main environment (data folder, browser args, --debug's CDP port), and the UI built
    // after it stacks above the 1x1 hidden views and below the Player.
    let ctx = WebCtx::new(proxy.clone(), mute);
    let ipc = proxy.clone();
    let ua2 = ua.clone();
    let ui = WebViewBuilder::new()
        .with_environment(ctx.main_env())
        .with_url(format!("{BASE}tv/index.html"))
        .with_background_color(INK)
        .with_initialization_script(SHIM)
        .with_https_scheme(true)
        .with_asynchronous_custom_protocol("snug".into(), move |_, req, responder| {
            let path = req.uri().path().trim_start_matches('/');
            if path == "tv/proxy" {
                if req.method() != "GET" {
                    return responder.respond(reply(405, "text/plain", Vec::new()));
                }
                let (q, ua) = (req.uri().query().unwrap_or("").to_string(), ua2.read().unwrap().clone());
                // ponytail: a thread per request, like WebView's pool on Android; a pool if it ever matters.
                std::thread::spawn(move || {
                    let r = net::proxy(&q, &ua);
                    responder.respond(reply(r.status, &r.mime, r.body));
                });
                return;
            }
            responder.respond(serve(&req));
        })
        .with_ipc_handler(move |m: Request<String>| {
            let _ = ipc.send_event(UserEvent::Ipc(m.into_body()));
        })
        .with_navigation_handler(|url| url.starts_with(BASE))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_devtools(debug)
        .with_browser_accelerator_keys(debug) // no F5, Ctrl+P, Alt+Left on a TV; F12 stays for --debug
        .build(&window)
        .unwrap_or_else(|e| fatal(&format!("Snug couldn't start its web view (Microsoft Edge WebView2): {e}")));
    *ua.write().unwrap() = user_agent(&ui);
    let _ = ui.focus();

    let mut player = Player::new(ctx, crate::stats::Stats::load(crate::data_dir().join("stats.json")), mute);
    if flag("--clearstats") {
        player.clear_stats();
    }
    std::thread::spawn({
        let proxy = proxy.clone();
        move || pad(proxy)
    });

    let mut app = App {
        window,
        ui,
        player,
        proxy,
        ok_armed: false,
        ok_held: false,
        hold_at: None,
        back_down: false,
        exit_on_up: false,
        pad_held: Vec::new(),
        stopped: false,
        was_open: false,
    };
    let mut next_tick = Instant::now();
    event_loop.run(move |event, _, flow| {
        match event {
            Event::UserEvent(UserEvent::Ipc(m)) => app.ipc(&m),
            Event::UserEvent(UserEvent::View(ViewEvent::Focused(_))) => {
                let _ = app.ui.focus(); // embed views hand focus back: the UI keeps the keyboard
            }
            Event::UserEvent(UserEvent::View(ViewEvent::Mouse { msg, .. })) => app.mouse(&msg),
            Event::UserEvent(UserEvent::View(ev)) => app.player.on_view(&app.window, ev),
            // gilrs sees the pads whatever has the foreground; on Android only the app in front got the remote's keys.
            Event::UserEvent(UserEvent::Pad { down, .. }) if down && !app.foreground() => {}
            Event::UserEvent(UserEvent::Pad { key, down }) => {
                let repeat = down && app.pad_held.contains(&key);
                app.pad_held.retain(|k| *k != key);
                if down {
                    app.pad_held.push(key);
                }
                app.key(key, down, repeat, true);
            }
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => app.resized(),
            Event::WindowEvent { event: WindowEvent::Focused(true), .. } => {
                let _ = app.ui.focus();
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                app.player.close();
                keep_awake(false);
                *flow = ControlFlow::Exit;
                return;
            }
            Event::MainEventsCleared => {
                let now = Instant::now();
                if now >= next_tick {
                    app.player.tick(&app.window);
                    next_tick = now + TICK;
                }
                if app.hold_at.is_some_and(|t| now >= t) {
                    app.hold_at = None;
                    app.ok_held = true;
                    app.js("app.key('hold')");
                }
                // After every player call: its UI JS, and whether the page's keys are the player's.
                for js in app.player.take_ui_js() {
                    app.js(&js);
                }
                let open = app.player.is_open();
                if open != app.was_open {
                    app.was_open = open;
                    app.js(&format!("window.__snugPlayer={open}"));
                }
                *flow = ControlFlow::WaitUntil(app.hold_at.map_or(next_tick, |t| t.min(next_tick)));
            }
            _ => {}
        }
    });
}

impl App {
    fn js(&self, js: &str) {
        let _ = self.ui.evaluate_script(js);
    }

    fn foreground(&self) -> bool {
        use tao::platform::windows::WindowExtWindows;
        let fg = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        fg.0 as isize == self.window.hwnd()
    }

    fn toggle_fullscreen(&self) {
        let full = self.window.fullscreen().is_some();
        // tao keeps a decorated window's frame insets in borderless fullscreen (the page came up 16x39 px short), so
        // the frame goes while fullscreen.
        self.window.set_decorations(full);
        self.window.set_fullscreen((!full).then_some(Fullscreen::Borderless(None)));
    }

    /// The mouse over the player page (web::NO_POINTER). A double click is fullscreen and the back button is Back, as
    /// in any Windows player; the rest is the player's.
    fn mouse(&mut self, m: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(m) else { return };
        match v["m"].as_str().unwrap_or("") {
            "dbl" => self.toggle_fullscreen(),
            "back" => {
                self.player.key(&self.window, Key::Back, false);
            }
            k => self.player.mouse(&self.window, k, v["row"].as_i64().unwrap_or(-1), v["dy"].as_f64().unwrap_or(0.0)),
        }
    }

    fn ipc(&mut self, m: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(m) else { return };
        let s = |i: usize| v["play"][i].as_str().unwrap_or("").to_string();
        if v["play"].is_array() {
            self.player.play(&self.window, &s(0), &s(1), &s(2));
        } else if let Some(r) = v["back"].as_str() {
            // app.key('back')'s answer: not true at the top level leaves the app (moveTaskToBack), on Back's release.
            if r != "true" {
                if self.back_down {
                    self.exit_on_up = true;
                } else {
                    self.window.set_minimized(true);
                }
            }
        } else if let Some(name) = v["key"].as_str() {
            let (down, repeat) = (v["down"].as_bool().unwrap_or(false), v["repeat"].as_bool().unwrap_or(false));
            if name == "F11" {
                if down && !repeat {
                    self.toggle_fullscreen();
                }
                return;
            }
            let k = match name {
                "ArrowUp" => Key::Up,
                "ArrowDown" => Key::Down,
                "ArrowLeft" => Key::Left,
                "ArrowRight" => Key::Right,
                "Enter" => Key::Ok,
                "Escape" | "Backspace" => Key::Back,
                " " | "MediaPlayPause" => Key::PlayPause,
                _ => return,
            };
            self.key(k, down, repeat, false);
        }
    }

    /// MainActivity.dispatchKeyEvent's UI part. pad: from a gamepad, whose arrows the page doesn't see by itself.
    fn key(&mut self, k: Key, down: bool, repeat: bool, pad: bool) {
        if self.player.is_open() {
            if k == Key::Ok {
                self.ok_armed = false;
                self.hold_at = None;
            }
            if k == Key::Back {
                if !down {
                    self.player.key(&self.window, k, false); // Back on release, as on Android
                }
            } else if down {
                self.player.key(&self.window, k, repeat);
            }
            return;
        }
        match k {
            // The UI page never marks held keys as repeats on Android, so OK's tap and hold are told apart here.
            Key::Ok => {
                if down && !repeat {
                    self.ok_armed = true;
                    self.ok_held = false;
                    self.hold_at = Some(Instant::now() + HOLD);
                } else if !down && self.ok_armed {
                    self.ok_armed = false;
                    self.hold_at = None;
                    if !self.ok_held {
                        self.js("app.key('ok')");
                    }
                }
            }
            // Leaving waits for Back's release, so whatever is behind doesn't get it.
            Key::Back => {
                if down && !repeat {
                    self.back_down = true;
                    self.exit_on_up = false;
                    let p = self.proxy.clone();
                    let _ = self.ui.evaluate_script_with_callback("app.key('back')", move |r| {
                        let _ = p.send_event(UserEvent::Ipc(serde_json::json!({ "back": r }).to_string()));
                    });
                }
                if !down {
                    self.back_down = false;
                    if self.exit_on_up {
                        self.window.set_minimized(true);
                    }
                    self.exit_on_up = false;
                }
            }
            Key::PlayPause => {
                if down {
                    self.player.key(&self.window, k, repeat);
                }
            }
            // Keyboard arrows went to app.js directly; the pad's become the same KeyboardEvents (it listens on document).
            _ if pad => {
                let name = match k {
                    Key::Up => "ArrowUp",
                    Key::Down => "ArrowDown",
                    Key::Left => "ArrowLeft",
                    _ => "ArrowRight",
                };
                let ty = if down { "keydown" } else { "keyup" };
                self.js(&format!("document.dispatchEvent(new KeyboardEvent('{ty}',{{key:'{name}',code:'{name}',bubbles:true,cancelable:true}}))"));
            }
            _ => {}
        }
    }

    /// Minimized = Android's onStop, restored = onStart + onResume. tao has no minimize event; Resized comes with both.
    fn resized(&mut self) {
        let min = self.window.is_minimized();
        if min && !self.stopped {
            self.stopped = true;
            self.js("window.app&&app.visible(false)"); // first, so the player closing doesn't start a health round
            self.player.set_stopped(true);
        } else if !min && self.stopped {
            self.stopped = false;
            self.player.set_stopped(false);
            self.js("window.app&&app.visible(true)");
        }
        if !min {
            self.player.resize(&self.window);
        }
    }
}

/// /tv/<path> and /player/<path> from net::asset; anything else 404.
fn serve(req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let mut path = req.uri().path().trim_start_matches('/');
    if path == "tv/" || path == "tv" {
        path = "tv/index.html";
    }
    match (path.starts_with("tv/") || path.starts_with("player/")).then(|| net::asset(path)).flatten() {
        Some((body, mime)) => reply(200, mime, body),
        None => reply(404, "text/plain", Vec::new()),
    }
}

fn reply(status: u16, mime: &str, body: impl Into<Cow<'static, [u8]>>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .body(body.into())
        .unwrap()
}

fn user_agent(ui: &WebView) -> String {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings2;
    use windows::core::{Interface, PWSTR};
    unsafe {
        let Ok(s) = ui.webview().Settings().and_then(|s| s.cast::<ICoreWebView2Settings2>()) else { return String::new() };
        let mut p = PWSTR::null();
        if s.UserAgent(&mut p).is_err() {
            return String::new();
        }
        webview2_com::take_pwstr(p)
    }
}

/// Gamepad -> remote keys. Arrows from the d-pad and the left stick repeat while held, like a remote's.
fn pad(proxy: EventLoopProxy<UserEvent>) {
    use gilrs::{Axis, Button, EventType};
    let mut g = match gilrs::Gilrs::new() {
        Ok(g) => g,
        Err(e) => return log(&format!("gamepad: {e}")),
    };
    const ARROWS: [Key; 4] = [Key::Up, Key::Down, Key::Left, Key::Right];
    const DEAD: f32 = 0.5;
    let (mut dpad, mut stick, mut held) = ([false; 4], [false; 4], [None::<Instant>; 4]); // held: next repeat
    let send = |key, down| {
        let _ = proxy.send_event(UserEvent::Pad { key, down });
    };
    loop {
        if let Some(ev) = g.next_event_blocking(Some(Duration::from_millis(30))) {
            match ev.event {
                EventType::ButtonPressed(b, _) | EventType::ButtonReleased(b, _) => {
                    let down = matches!(ev.event, EventType::ButtonPressed(..));
                    match b {
                        Button::DPadUp => dpad[0] = down,
                        Button::DPadDown => dpad[1] = down,
                        Button::DPadLeft => dpad[2] = down,
                        Button::DPadRight => dpad[3] = down,
                        Button::South => send(Key::Ok, down),
                        Button::East => send(Key::Back, down),
                        Button::Start => send(Key::PlayPause, down),
                        _ => {}
                    }
                }
                // Some pads report the d-pad as an axis. Stick Y is up-positive.
                EventType::AxisChanged(a @ (Axis::LeftStickX | Axis::DPadX), v, _) => {
                    let s = if a == Axis::DPadX { &mut dpad } else { &mut stick };
                    (s[2], s[3]) = (v < -DEAD, v > DEAD);
                }
                EventType::AxisChanged(a @ (Axis::LeftStickY | Axis::DPadY), v, _) => {
                    let s = if a == Axis::DPadY { &mut dpad } else { &mut stick };
                    (s[0], s[1]) = (v > DEAD, v < -DEAD);
                }
                EventType::Connected => log(&format!("gamepad {}", g.gamepad(ev.id).name())),
                EventType::Disconnected => (dpad, stick) = ([false; 4], [false; 4]),
                _ => {}
            }
        }
        let now = Instant::now();
        for i in 0..4 {
            match (dpad[i] || stick[i], held[i]) {
                (true, None) => {
                    send(ARROWS[i], true);
                    held[i] = Some(now + Duration::from_millis(400));
                }
                (true, Some(t)) if now >= t => {
                    send(ARROWS[i], true);
                    held[i] = Some(now + Duration::from_millis(150));
                }
                (false, Some(_)) => {
                    send(ARROWS[i], false);
                    held[i] = None;
                }
                _ => {}
            }
        }
    }
}
