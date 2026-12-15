//! The embed views: WebView2 child webviews (wry, plus raw WebView2 COM through webview2-com for what wry doesn't
//! expose) that open a stream's embed page. Ports MainActivity.embedView and its WebViewClient/WebChromeClient.
//!
//! Every embed view, whatever its role:
//! - denies net::denied URLs (403), and any main-frame request whose host isn't in WebCtx's embed hosts
//!   (WebResourceRequested; Android's shouldInterceptRequest + shouldOverrideUrlLoading);
//! - runs PDF_FIX at document start in the top frame (Android had to fetch the page itself to get it in first);
//! - answers window.open with a sink: window.open must return a non-null window (the embed's sandbox test), but the
//!   sink loads nothing, shows nothing and is destroyed 2 s later;
//! - cancels alert/confirm/prompt, confirms beforeunload;
//! - never keeps keyboard focus: on GotFocus it sends ViewEvent::Focused so app.rs hands focus back to the UI;
//! - reports navigation commits (ViewEvent::Committed, Android's onPageStarted) and renderer deaths (ViewEvent::Gone);
//! - logs (crate::log) each new host it sees that isn't an embed host, as Android's "host x" lines.
//!
//! By role:
//! - Player: full window, on top of the UI webview; autoplay allowed; HOLD is not injected; hud::script() injected.
//! - Spare: 1x1 at (0,0) under the UI webview, still "visible" (a hidden WebView2 throttles timers and media);
//!   autoplay allowed; HOLD + hud::script() injected; captures the first .m3u8 request it makes.
//! - Probe, Scan: 1x1 under the UI; media can't start without a user gesture (a second WebView2 environment with
//!   --autoplay-policy=user-gesture-required and its own data folder); captures the first .m3u8.
//! Player and Spare share the main environment with the UI webview (data folder %LOCALAPPDATA%\Snug\web).
//!
//! For app.rs: build the UI webview in the main environment, before the first embed view, so it sits under the
//! Player and over the 1x1 views:
//! `WebViewBuilder::new().with_environment(ctx.main_env())` (wry::WebViewBuilderExtWindows). With an environment
//! given, wry ignores with_autoplay / additional browser args / WebContext's data folder: they are set here.
//!
//! For hud.rs: document-start scripts run in every frame in WebView2, so each is wrapped in
//! `if(window.top===window){...}`: the script runs inside a block (its top-level let/const/function are block-scoped;
//! put what must be global on window).
//!
//! Windows differences from Android:
//! - The main-frame host check is NavigationStarting's cancel (it sees every top-level navigation, redirects
//!   included, before its request). WebResourceRequested can't tell a main-frame document from an iframe's.
//! - clear_origin (Android's WebStorage.deleteOrigin) is CDP Storage.clearDataForOrigin, which needs a webview: it
//!   runs in both environments (the probe has its own storage) on the next view made in each, before it loads.

use crate::UserEvent;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use tao::event_loop::EventLoopProxy;
use tao::platform::windows::WindowExtWindows;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, IStream};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BOTTOM, HWND_TOP, KillTimer, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{NewWindowResponse, Rect, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

pub type ViewId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Player,
    Spare,
    Probe,
    Scan,
}

#[derive(Debug)]
pub enum ViewEvent {
    /// A main-frame navigation committed (the new page replaced the old one).
    Committed(ViewId),
    /// The renderer died. crashed: a crash (true), not a low-memory kill or a normal exit.
    Gone { id: ViewId, crashed: bool },
    /// The answer to eval(js, tag): the script's result, JSON-decoded when it was a JS string (Android's unquote), else
    /// the raw JSON text ("null" for undefined).
    Eval { id: ViewId, tag: u64, result: String },
    /// Windows: the mouse over a Player page (NO_POINTER's JSON: {m: move|click|dbl|menu|wheel|back, row, dy}).
    Mouse { id: ViewId, msg: String },
    /// The view took keyboard focus; hand it back to the UI.
    Focused(ViewId),
}

/// The embed hand-off on Android: "the embed treats a PDF <object> that fails to load as proof of a sandboxed iframe".
pub const PDF_FIX: &str = "addEventListener('error',e=>{const t=e.target;if(!(t instanceof HTMLObjectElement)||!/^data:application\\/pdf/i.test(t.getAttribute('data')||''))return;e.stopImmediatePropagation();t.dispatchEvent(new Event('load'))},true)";

/// A spare page plays muted at speed 0 until the swap clears window.__stvHold.
pub const HOLD: &str = "window.__stvHold=1;(()=>{const p=HTMLMediaElement.prototype.play;HTMLMediaElement.prototype.play=function(){if(window.__stvHold){this.muted=true;this.playbackRate=0}return p.call(this)}})()";

/// wry's own default switches (it drops them when given an environment) plus our autoplay rule.
const ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

/// Windows only. A mouse resting on the window wakes the embed's own control bar (CDN Live TV's names its site,
/// 15 Dec) and its tooltips, so the page never gets the pointer: every pointer event stops at the window in the
/// capture phase, ahead of the page's own listeners. (CSS pointer-events can't do it: POLL's ad-link check needs
/// elementFromPoint's hit test.) The mouse is ours instead: moves, clicks, right clicks, the wheel and the back
/// button go to the host as ViewEvent::Mouse, with the drawer row under the pointer (hud.js hit), and player.rs
/// turns them into the remote's keys. The cursor shows while the mouse moves and hides after 3 s, as video players do.
/// Moves and the back button are read from pointer events: cancelling pointerdown suppresses the mouse events after
/// it. A single click waits 250 ms off the drawer, so a double click (fullscreen) doesn't also pause.
pub const NO_POINTER: &str = r#"(()=>{const post=m=>{try{window.ipc.postMessage(JSON.stringify(m))}catch(e){}};
const css=document.createElement('style');css.textContent='*{cursor:none!important}';
let hideT=0,clickT=0,moveAt=0,moveRow=-9,wheelSum=0,wheelAt=0;
const hide=()=>{const p=document.head||document.documentElement;if(p&&!css.isConnected)p.appendChild(css)};
const show=()=>{css.remove();clearTimeout(hideT);hideT=setTimeout(hide,3000)};
document.addEventListener('DOMContentLoaded',hide);
const hit=e=>window.__snugHud&&__snugHud.hit?__snugHud.hit(e.clientX,e.clientY):-1;
const on=e=>{e.stopImmediatePropagation();if(e.cancelable)e.preventDefault();const t=e.type;
if(t==='pointermove'){if(!e.movementX&&!e.movementY)return;show();const r=hit(e),n=Date.now();if(r!==moveRow||n-moveAt>500){moveAt=n;moveRow=r;post({m:'move',row:r})}}
else if(t==='click'&&e.button===0){const r=hit(e);clearTimeout(clickT);clickT=setTimeout(()=>post({m:'click',row:r}),r===-1?250:0)}
else if(t==='dblclick'&&e.button===0){if(hit(e)===-1){clearTimeout(clickT);post({m:'dbl'})}}
else if(t==='contextmenu')post({m:'menu',row:hit(e)});
else if(t==='wheel'){show();wheelSum+=e.deltaY;const n=Date.now();if(Math.abs(wheelSum)>=50&&n-wheelAt>=60){wheelAt=n;post({m:'wheel',dy:wheelSum});wheelSum=0}}
else if(t==='pointerup'&&e.button===3)post({m:'back'})};
for(const t of ['pointermove','pointerover','pointerenter','pointerdown','pointerup','mousemove','mouseover','mouseenter','mousedown','mouseup','click','dblclick','auxclick','contextmenu','wheel'])addEventListener(t,on,{capture:true,passive:false})})()"#;

/// Shared by every embed view: the two environments, the match's embed hosts, the event loop, the test mute.
pub struct WebCtx {
    pub hosts: Arc<RwLock<HashSet<String>>>,
    pub proxy: EventLoopProxy<UserEvent>,
    pub mute: bool,
    main: ICoreWebView2Environment,
    /// Made on the first Probe/Scan view: a second browser process only once something needs it.
    probe: Option<ICoreWebView2Environment>,
    /// Origins clear_origin still has to clear, per environment: [main, probe].
    pending: RefCell<[Vec<String>; 2]>,
    /// Hosts already logged (Android's seenHosts).
    seen: Rc<RefCell<HashSet<String>>>,
}

impl WebCtx {
    /// Creates the main environment (%LOCALAPPDATA%\Snug\web, autoplay allowed; `--debug` on the command line adds
    /// remote debugging on port 9333). Call on the event-loop thread before any webview.
    pub fn new(proxy: EventLoopProxy<UserEvent>, mute: bool) -> WebCtx {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let mut args = format!("{ARGS} --autoplay-policy=no-user-gesture-required");
        if std::env::args().any(|a| a == "--debug") {
            args.push_str(" --remote-debugging-port=9333");
        }
        let main = environment("web", &args);
        WebCtx { hosts: Default::default(), proxy, mute, main, probe: None, pending: Default::default(), seen: Default::default() }
    }
    /// The main environment, for app.rs's UI webview (`with_environment`).
    pub fn main_env(&self) -> ICoreWebView2Environment {
        self.main.clone()
    }
    /// The open match's embed hosts (openPlayer).
    pub fn set_hosts(&self, hosts: HashSet<String>) {
        *self.hosts.write().unwrap() = hosts;
    }
    /// Drops an origin's storage in the main environment (Android's WebStorage.deleteOrigin: a cached "sandboxed"
    /// verdict lives 1 h in the embed's localStorage). Done on the next view made in each environment, before it
    /// loads anything (openPlayer closes every view first, so no live page holds the old value).
    pub fn clear_origin(&self, origin: &str) {
        for v in self.pending.borrow_mut().iter_mut() {
            v.push(origin.to_string());
        }
    }
}

/// A WebView2 environment with its own data folder under crate::data_dir().
fn environment(folder: &str, args: &str) -> ICoreWebView2Environment {
    let dir = HSTRING::from(crate::data_dir().join(folder).as_os_str());
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe { options.set_additional_browser_arguments(args.to_string()) };
    let options = ICoreWebView2EnvironmentOptions::from(options);
    let (tx, rx) = mpsc::channel();
    let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |e, env| {
        let _ = tx.send(e.and_then(|_| env.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))));
        Ok(())
    }));
    unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &dir, &options, &done) }.expect("WebView2 runtime");
    wait_with_pump(rx).expect("WebView2 environment").expect("WebView2 environment")
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub struct EmbedView {
    id: ViewId,
    role: Role,
    wv: wry::WebView,
    core: ICoreWebView2,
    m3u8: Rc<RefCell<String>>,
    /// go()'s (url, Referer) until its document request goes out.
    referer: Rc<RefCell<Option<(String, String)>>>,
    proxy: EventLoopProxy<UserEvent>,
}

impl EmbedView {
    /// A new view on `window`, sized and stacked for its role.
    pub fn new(window: &tao::window::Window, role: Role, ctx: &mut WebCtx) -> EmbedView {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let probe = matches!(role, Role::Probe | Role::Scan);
        let env = if probe {
            ctx.probe.get_or_insert_with(|| environment("probe", &format!("{ARGS} --autoplay-policy=user-gesture-required"))).clone()
        } else {
            ctx.main.clone()
        };
        let top = |js: &str| format!("if(window.top===window){{{js}}}");
        let parent = window.hwnd();
        let mut b = WebViewBuilder::new()
            .with_environment(env.clone())
            .with_focused(false) // the remote stays ours, never JW's
            .with_background_color((0, 0, 0, 255))
            .with_bounds(Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(1, 1).into() })
            .with_new_window_req_handler(move |_, f| match sink(parent, &f.opener.environment) {
                Some(webview) => NewWindowResponse::Create { webview },
                None => NewWindowResponse::Deny,
            });
        if role == Role::Spare {
            b = b.with_initialization_script(top(HOLD));
        }
        b = b.with_initialization_script(top(PDF_FIX));
        if matches!(role, Role::Player | Role::Spare) {
            b = b.with_initialization_script(top(crate::hud::script()));
            b = b.with_initialization_script(top(NO_POINTER));
            let proxy = ctx.proxy.clone();
            b = b.with_ipc_handler(move |m| {
                let _ = proxy.send_event(UserEvent::View(ViewEvent::Mouse { id, msg: m.into_body() }));
            });
        }
        let wv = b.build_as_child(window).expect("embed webview");
        let core = wv.webview();
        let (m3u8, referer) = <(Rc<RefCell<String>>, Rc<RefCell<Option<(String, String)>>>)>::default();
        unsafe { hook(&wv.controller(), &core, &env, id, !matches!(role, Role::Player), &m3u8, &referer, ctx) }.expect("embed hooks");
        let pending = std::mem::take(&mut ctx.pending.borrow_mut()[probe as usize]);
        for origin in pending {
            clear(&core, &origin);
        }
        let mut v = EmbedView { id, role, wv, core, m3u8, referer, proxy: ctx.proxy.clone() };
        if role == Role::Player {
            v.promote(window);
        } else {
            v.z(HWND_BOTTOM); // under the UI: loaded, never seen
        }
        v
    }
    pub fn id(&self) -> ViewId {
        self.id
    }
    pub fn role(&self) -> Role {
        self.role
    }
    /// Loads url with this Referer ("" sends none). Main-frame GET.
    pub fn go(&self, url: &str, referer: &str) {
        self.m3u8.borrow_mut().clear();
        // NavigateWithWebResourceRequest drops a Referer header (tested), so it goes on in WebResourceRequested.
        *self.referer.borrow_mut() = (!referer.is_empty()).then(|| (url.to_string(), referer.to_string()));
        if let Err(e) = unsafe { self.core.Navigate(&HSTRING::from(url)) } {
            crate::log(&format!("go {url}: {e}"));
        }
    }
    /// about:blank (unloads the page).
    pub fn blank(&self) {
        let _ = unsafe { self.core.Navigate(&HSTRING::from("about:blank")) };
    }
    /// Runs js in the top frame; the result comes back as ViewEvent::Eval{id, tag, result}.
    pub fn eval(&self, js: &str, tag: u64) {
        let (proxy, id) = (self.proxy.clone(), self.id);
        let done = ExecuteScriptCompletedHandler::create(Box::new(move |_, json: String| {
            // Android's unquote: a JS string comes back as its text, anything else as JSON.
            let result = serde_json::from_str::<String>(&json).unwrap_or(json);
            let _ = proxy.send_event(UserEvent::View(ViewEvent::Eval { id, tag, result }));
            Ok(())
        }));
        let _ = unsafe { self.core.ExecuteScript(&HSTRING::from(js), &done) };
    }
    /// Runs js, no answer wanted.
    pub fn run(&self, js: &str) {
        let done = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe { self.core.ExecuteScript(&HSTRING::from(js), &done) };
    }
    /// Spare -> Player at the swap: full window, on top of the UI (hud is already in the page).
    pub fn promote(&mut self, window: &tao::window::Window) {
        self.role = Role::Player;
        self.resize(window);
        self.z(HWND_TOP);
    }
    /// Player: follow the window's new size.
    pub fn resize(&self, window: &tao::window::Window) {
        let s = window.inner_size();
        let _ = self.wv.set_bounds(Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(s.width, s.height).into() });
    }
    /// The page's current URL.
    pub fn url(&self) -> String {
        self.wv.url().unwrap_or_default()
    }
    /// The first .m3u8 this page asked for since the last go() ("" none); Spare, Probe and Scan only.
    pub fn first_m3u8(&self) -> String {
        self.m3u8.borrow().clone()
    }
    fn z(&self, after: HWND) {
        let _ = unsafe { SetWindowPos(self.wv.hwnd(), Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    }
}
// Dropping an EmbedView closes its webview at once (stops sound and data), like WebView.destroy(): wry's Drop closes
// the controller and destroys its window.

thread_local! {
    /// window.open sinks waiting for their 2 s timer.
    static SINKS: RefCell<HashMap<usize, ICoreWebView2Controller>> = RefCell::new(HashMap::new());
}

/// The WebView2 handlers wry doesn't expose.
unsafe fn hook(
    controller: &ICoreWebView2Controller,
    core: &ICoreWebView2,
    env: &ICoreWebView2Environment,
    id: ViewId,
    capture: bool,
    m3u8: &Rc<RefCell<String>>,
    referer: &Rc<RefCell<Option<(String, String)>>>,
    ctx: &WebCtx,
) -> windows::core::Result<()> {
    unsafe {
        let mut token = Default::default();
        let t = &mut token;
        if ctx.mute {
            core.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
        }
        // With dialogs ours, alerts can't show as windows that take the keys: cancel them all.
        core.Settings()?.SetAreDefaultScriptDialogsEnabled(false)?;
        core.add_ScriptDialogOpening(&ScriptDialogOpeningEventHandler::create(Box::new(dialogs)), t)?;

        // Main-frame navigations NavigationStarting cancelled: a page's own (location.href) still sends its request
        // after the cancel (tested), so it is answered 403 here.
        let cancelled = Rc::new(RefCell::new(HashSet::<String>::new()));
        let (hosts, seen, file, env2) = (ctx.hosts.clone(), ctx.seen.clone(), m3u8.clone(), env.clone());
        let (refer, cancelled2) = (referer.clone(), cancelled.clone());
        filter_all(core)?;
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let req = args.Request()?;
                let uri = uri_of(&req)?;
                if crate::net::denied(&uri) || cancelled2.borrow_mut().remove(&uri) {
                    return args.SetResponse(&blocked(&env2)?);
                }
                let go = refer.borrow().as_ref().filter(|(u, _)| *u == uri).map(|(_, r)| r.clone());
                if let Some(r) = go {
                    *refer.borrow_mut() = None;
                    req.Headers()?.SetHeader(&HSTRING::from("Referer"), &HSTRING::from(r))?;
                }
                let (host, path) = host_path(&uri);
                // The first playlist a probe page asks for is the one its player was given, whatever the player.
                if capture && path.contains(".m3u8") && file.borrow().is_empty() {
                    *file.borrow_mut() = uri.clone();
                }
                if !host.is_empty() && !hosts.read().unwrap().contains(host) && seen.borrow_mut().insert(host.to_string()) {
                    crate::log(&format!("host {host}"));
                }
                Ok(())
            })),
            t,
        )?;

        let hosts = ctx.hosts.clone();
        core.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut p = PWSTR::null();
                args.Uri(&mut p)?;
                let uri = take_pwstr(p);
                // about:blank is our own blank(); every other top-level page must be one of the match's embed hosts.
                if uri != "about:blank" && !hosts.read().unwrap().contains(host_path(&uri).0) {
                    args.SetCancel(true)?;
                    cancelled.borrow_mut().insert(uri);
                }
                Ok(())
            })),
            t,
        )?;

        let proxy = ctx.proxy.clone();
        core.add_ContentLoading(
            &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                let _ = proxy.send_event(UserEvent::View(ViewEvent::Committed(id)));
                Ok(())
            })),
            t,
        )?;

        let proxy = ctx.proxy.clone();
        core.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                args.ProcessFailedKind(&mut kind)?;
                // The page's own renderer or the whole browser; an iframe's renderer (an ad's, with site isolation) or a
                // hang isn't the page dying: Android's single renderer had no such cases.
                if kind != COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    && kind != COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                {
                    return Ok(());
                }
                let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                if let Ok(a2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                    a2.Reason(&mut reason)?;
                }
                let crashed = reason == COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED;
                let _ = proxy.send_event(UserEvent::View(ViewEvent::Gone { id, crashed }));
                Ok(())
            })),
            t,
        )?;

        let proxy = ctx.proxy.clone();
        controller.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                let _ = proxy.send_event(UserEvent::View(ViewEvent::Focused(id)));
                Ok(())
            })),
            t,
        )?;
        Ok(())
    }
}

fn dialogs(_: Option<ICoreWebView2>, args: Option<ICoreWebView2ScriptDialogOpeningEventArgs>) -> windows::core::Result<()> {
    let Some(args) = args else { return Ok(()) };
    let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
    unsafe {
        args.Kind(&mut kind)?;
        // Not accepting is cancel: alert returns, confirm false, prompt null. beforeunload is confirmed (leave).
        if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD {
            args.Accept()?;
        }
    }
    Ok(())
}

/// Every request, from every context and source (frames, workers).
unsafe fn filter_all(core: &ICoreWebView2) -> windows::core::Result<()> {
    unsafe {
        let all = HSTRING::from("*");
        match core.cast::<ICoreWebView2_22>() {
            Ok(c) => c.AddWebResourceRequestedFilterWithRequestSourceKinds(
                &all,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            ),
            Err(_) => core.AddWebResourceRequestedFilter(&all, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL),
        }
    }
}

unsafe fn uri_of(r: &ICoreWebView2WebResourceRequest) -> windows::core::Result<String> {
    let mut p = PWSTR::null();
    unsafe { r.Uri(&mut p)? };
    Ok(take_pwstr(p))
}

fn blocked(env: &ICoreWebView2Environment) -> windows::core::Result<ICoreWebView2WebResourceResponse> {
    unsafe { env.CreateWebResourceResponse(None::<&IStream>, 403, &HSTRING::from("Blocked"), &HSTRING::from("Content-Type: text/plain")) }
}

/// Host (no port, like Android's Uri.getHost) and path of an absolute URL; ("", "") when it has no authority.
fn host_path(uri: &str) -> (&str, &str) {
    let Some((_, rest)) = uri.split_once("://") else { return ("", "") };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let auth = &rest[..end];
    let auth = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let host = match auth.rfind(':') {
        Some(i) if !auth.ends_with(']') => &auth[..i],
        _ => auth,
    };
    let rest = &rest[end..];
    let path = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    (host, path)
}

/// The window.open sink: "the embed calls window.open() as a sandbox test and won't play if it gets null, so every
/// pop-up gets a window that can't load anything and is destroyed 2 s later". A hidden, muted webview in the opener's
/// environment (WebView2 requires it), set as the NewWindow; WM_TIMER closes it.
fn sink(parent: isize, env: &ICoreWebView2Environment) -> Option<ICoreWebView2> {
    unsafe {
        let (tx, rx) = mpsc::channel();
        let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |e, c| {
            let _ = tx.send(e.ok().and(c));
            Ok(())
        }));
        env.CreateCoreWebView2Controller(HWND(parent as _), &done).ok()?;
        let c = wait_with_pump(rx).ok()??;
        let _ = c.SetIsVisible(false);
        let w = c.CoreWebView2().ok()?;
        let mut t = Default::default();
        let _ = w.cast::<ICoreWebView2_8>().and_then(|w| w.SetIsMuted(true));
        let _ = w.Settings().and_then(|s| s.SetAreDefaultScriptDialogsEnabled(false));
        let _ = w.add_ScriptDialogOpening(&ScriptDialogOpeningEventHandler::create(Box::new(dialogs)), &mut t);
        // No pop-ups of its own (the opener can script an about:blank sink).
        let _ = w.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, a| a.map_or(Ok(()), |a| a.SetHandled(true)))),
            &mut t,
        );
        let _ = w.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, a| a.map_or(Ok(()), |a| a.SetCancel(true)))),
            &mut t,
        );
        let _ = filter_all(&w);
        let env = env.clone();
        let _ = w.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, a| match a {
                Some(a) => a.SetResponse(&blocked(&env)?),
                None => Ok(()),
            })),
            &mut t,
        );
        let timer = SetTimer(None, 0, 2000, Some(sink_done));
        SINKS.with(|s| s.borrow_mut().insert(timer, c));
        Some(w)
    }
}

unsafe extern "system" fn sink_done(_: HWND, _: u32, timer: usize, _: u32) {
    unsafe {
        let _ = KillTimer(None, timer);
        if let Some(c) = SINKS.with(|s| s.borrow_mut().remove(&timer)) {
            let _ = c.Close();
        }
    }
}

/// CDP Storage.clearDataForOrigin, waited for so the next page can't read the old value. Cookies stay, as with
/// deleteOrigin.
fn clear(core: &ICoreWebView2, origin: &str) {
    let params = serde_json::json!({
        "origin": origin,
        "storageTypes": "local_storage,indexeddb,websql,cache_storage,service_workers,file_systems"
    });
    let (tx, rx) = mpsc::channel();
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |e, _| {
        let _ = tx.send(e);
        Ok(())
    }));
    let r = unsafe { core.CallDevToolsProtocolMethod(&HSTRING::from("Storage.clearDataForOrigin"), &HSTRING::from(params.to_string()), &done) };
    if r.is_err() || !matches!(wait_with_pump(rx), Ok(Ok(()))) {
        crate::log(&format!("clear {origin} failed"));
    }
}

#[cfg(test)]
mod tests;
