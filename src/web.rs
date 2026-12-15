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

use crate::UserEvent;
use std::collections::HashSet;
use std::sync::{Arc, RwLock};
use tao::event_loop::EventLoopProxy;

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
    /// The view took keyboard focus; hand it back to the UI.
    Focused(ViewId),
}

/// The embed hand-off on Android: "the embed treats a PDF <object> that fails to load as proof of a sandboxed iframe".
pub const PDF_FIX: &str = "addEventListener('error',e=>{const t=e.target;if(!(t instanceof HTMLObjectElement)||!/^data:application\\/pdf/i.test(t.getAttribute('data')||''))return;e.stopImmediatePropagation();t.dispatchEvent(new Event('load'))},true)";

/// A spare page plays muted at speed 0 until the swap clears window.__stvHold.
pub const HOLD: &str = "window.__stvHold=1;(()=>{const p=HTMLMediaElement.prototype.play;HTMLMediaElement.prototype.play=function(){if(window.__stvHold){this.muted=true;this.playbackRate=0}return p.call(this)}})()";

/// Shared by every embed view: the two environments, the match's embed hosts, the event loop, the test mute.
pub struct WebCtx {
    pub hosts: Arc<RwLock<HashSet<String>>>,
    pub proxy: EventLoopProxy<UserEvent>,
    pub mute: bool,
    // the implementer adds the wry WebContexts / environments here
}

impl WebCtx {
    pub fn new(proxy: EventLoopProxy<UserEvent>, mute: bool) -> WebCtx {
        let _ = (proxy, mute);
        todo!()
    }
    /// The open match's embed hosts (openPlayer).
    pub fn set_hosts(&self, hosts: HashSet<String>) {
        *self.hosts.write().unwrap() = hosts;
    }
    /// Drops an origin's storage in the main environment (Android's WebStorage.deleteOrigin: a cached "sandboxed"
    /// verdict lives 1 h in the embed's localStorage).
    pub fn clear_origin(&self, origin: &str) {
        let _ = origin;
        todo!()
    }
}

pub struct EmbedView {
    // the implementer's fields (wry::WebView, the captured .m3u8, the id…)
}

impl EmbedView {
    /// A new view on `window`, sized and stacked for its role.
    pub fn new(window: &tao::window::Window, role: Role, ctx: &mut WebCtx) -> EmbedView {
        let _ = (window, role, ctx);
        todo!()
    }
    pub fn id(&self) -> ViewId {
        todo!()
    }
    pub fn role(&self) -> Role {
        todo!()
    }
    /// Loads url with this Referer ("" sends none). Main-frame GET.
    pub fn go(&self, url: &str, referer: &str) {
        let _ = (url, referer);
        todo!()
    }
    /// about:blank (unloads the page).
    pub fn blank(&self) {
        todo!()
    }
    /// Runs js in the top frame; the result comes back as ViewEvent::Eval{id, tag, result}.
    pub fn eval(&self, js: &str, tag: u64) {
        let _ = (js, tag);
        todo!()
    }
    /// Runs js, no answer wanted.
    pub fn run(&self, js: &str) {
        let _ = js;
        todo!()
    }
    /// Spare -> Player at the swap: full window, on top of the UI (hud is already in the page).
    pub fn promote(&mut self, window: &tao::window::Window) {
        let _ = window;
        todo!()
    }
    /// Player: follow the window's new size.
    pub fn resize(&self, window: &tao::window::Window) {
        let _ = window;
        todo!()
    }
    /// The page's current URL.
    pub fn url(&self) -> String {
        todo!()
    }
    /// The first .m3u8 this page asked for since the last go() ("" none); Spare, Probe and Scan only.
    pub fn first_m3u8(&self) -> String {
        todo!()
    }
}
// Dropping an EmbedView closes its webview at once (stops sound and data), like WebView.destroy().
