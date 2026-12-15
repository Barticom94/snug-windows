//! A live check of the embed views against pages from a local server (127.0.0.1). Opens a small window for ~30 s.
//! `cargo test web::tests -- --ignored --nocapture --test-threads=1`
//! Needs net::denied to block "/ad.html" and hud::script() to return a string (both stubs in a lone worktree).

use super::*;
use std::future::{Future, poll_fn};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::platform::windows::EventLoopBuilderExtWindows;
use windows::core::BOOL;

type Hits = Arc<Mutex<Vec<(String, Option<String>)>>>;

const PDF_PAGE: &str = "<script>window.pageSawError=false;addEventListener('error',()=>{pageSawError=true},true)</script><body><script>
const o=document.createElement('object');o.setAttribute('data','data:application/pdf,x');window.objLoaded=false;
o.addEventListener('load',()=>objLoaded=true);document.body.appendChild(o);o.dispatchEvent(new Event('error'));window.syncLoaded=objLoaded;
fetch('/player.m3u8')</script>";
const HOLD_PAGE: &str = "<body><script>const v=document.createElement('video');document.body.append(v);v.play().catch(()=>{});
window.r=JSON.stringify([v.muted,v.playbackRate,window.__stvHold]);window.ticks=0;setInterval(()=>ticks++,50);
fetch('/a.m3u8?x=1').then(()=>fetch('/b.m3u8'))</script>";
const AV_PAGE: &str = "<body><script>const c=document.createElement('canvas');c.width=c.height=16;const g=c.getContext('2d');
setInterval(()=>{g.fillStyle='#'+(Math.random()*4096|0).toString(16).padStart(3,'0');g.fillRect(0,0,16,16)},50);
function t(muted){const v=document.createElement('video');v.muted=muted;v.srcObject=c.captureStream(10);document.body.append(v);
return v.play().then(()=>'played',e=>e.name)}
Promise.all([t(false),t(true)]).then(r=>window.res=r.join(','))</script>";

fn serve() -> (u16, Hits) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let hits: Hits = Default::default();
    let h = hits.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let h = h.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(&s);
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    return;
                }
                let path = line.split(' ').nth(1).unwrap_or("").to_string();
                let mut referer = None;
                loop {
                    let mut l = String::new();
                    if r.read_line(&mut l).unwrap_or(0) == 0 || l == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = l.split_once(':') {
                        if k.eq_ignore_ascii_case("referer") {
                            referer = Some(v.trim().to_string());
                        }
                    }
                }
                h.lock().unwrap().push((path.clone(), referer));
                let p = path.split('?').next().unwrap_or("");
                let (mime, body) = match p {
                    "/pdf.html" => ("text/html", PDF_PAGE),
                    "/hold.html" => ("text/html", HOLD_PAGE),
                    "/av.html" => ("text/html", AV_PAGE),
                    _ if p.ends_with(".html") => ("text/html", "<body>ok"),
                    _ => ("text/plain", "#EXTM3U"),
                };
                let _ = write!(
                    &s,
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    (port, hits)
}

type Evs = Rc<RefCell<Vec<ViewEvent>>>;

async fn until(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    poll_fn(|_| if f() { Poll::Ready(true) } else if Instant::now() > end { Poll::Ready(false) } else { Poll::Pending }).await
}

async fn ev(v: &EmbedView, evs: &Evs, js: &str) -> String {
    static TAG: AtomicU64 = AtomicU64::new(1);
    let tag = TAG.fetch_add(1, Ordering::Relaxed);
    v.eval(js, tag);
    let mut out = "<timeout>".to_string();
    until(5000, || {
        let mut e = evs.borrow_mut();
        match e.iter().position(|x| matches!(x, ViewEvent::Eval { tag: t, .. } if *t == tag)) {
            Some(i) => {
                if let ViewEvent::Eval { result, .. } = e.remove(i) {
                    out = result;
                }
                true
            }
            None => false,
        }
    })
    .await;
    out
}

async fn committed(evs: &Evs, id: ViewId) -> bool {
    until(5000, || {
        let mut e = evs.borrow_mut();
        let i = e.iter().position(|x| matches!(x, ViewEvent::Committed(i) if *i == id));
        i.map(|i| e.remove(i)).is_some()
    })
    .await
}

async fn sleep(ms: u64) {
    until(ms, || false).await;
}

fn hit(hits: &Hits, path: &str) -> Option<Option<String>> {
    hits.lock().unwrap().iter().find(|(p, _)| p == path).map(|(_, r)| r.clone())
}

#[test]
#[ignore]
fn embed_views_live() {
    // Own data folders: never the real %LOCALAPPDATA%\Snug, nor another test's.
    unsafe { std::env::set_var("LOCALAPPDATA", std::env::temp_dir().join(format!("snug-web-test-{}", std::process::id()))) };
    let mut el = EventLoopBuilder::<UserEvent>::with_user_event().with_any_thread(true).build();
    let window = Rc::new(
        tao::window::WindowBuilder::new()
            .with_title("snug web test")
            .with_inner_size(tao::dpi::PhysicalSize::new(480, 270))
            .build(&el)
            .unwrap(),
    );
    let proxy = el.create_proxy();
    let evs: Evs = Default::default();
    let results: Rc<RefCell<Vec<(String, bool, String)>>> = Default::default();
    let (port, hits) = serve();
    let base = format!("http://127.0.0.1:{port}");

    let script = {
        let (window, evs, results) = (window.clone(), evs.clone(), results.clone());
        async move {
            let check = |name: &str, ok: bool, detail: String| results.borrow_mut().push((name.into(), ok, detail));
            let w = &*window;
            let mut ctx = WebCtx::new(proxy, true);
            ctx.set_hosts(HashSet::from(["127.0.0.1".to_string()]));
            // app.rs's UI webview: same environment, full window, built before the embeds.
            let s = w.inner_size();
            let ui = WebViewBuilder::new()
                .with_environment(ctx.main_env())
                .with_bounds(Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(s.width, s.height).into() })
                .with_html("<body style='background:#4a1a28;color:#fff'>UI")
                .build_as_child(w)
                .unwrap();

            // Player: PDF_FIX, window.open, dialogs, Referer, deny, foreign main frame, eval, mute, focus.
            let p = EmbedView::new(w, Role::Player, &mut ctx);
            p.go(&format!("{base}/pdf.html"), "http://ref.example/a?b");
            check("committed", committed(&evs, p.id()).await, String::new());
            sleep(500).await;
            let r = ev(&p, &evs, "JSON.stringify([pageSawError,syncLoaded])").await;
            check("pdf_fix runs before page scripts", r == "[false,true]", r);
            let r = hit(&hits, "/pdf.html");
            check("referer sent", r == Some(Some("http://ref.example/a?b".into())), format!("{r:?}"));
            check("player captures no m3u8", p.first_m3u8().is_empty() && hit(&hits, "/player.m3u8").is_some(), p.first_m3u8());
            let r = ev(&p, &evs, &format!("window.__w=window.open('{base}/popup.html');String(window.__w!==null)")).await;
            check("window.open non-null", r == "true", r);
            let r = ev(&p, &evs, "(alert('x'),String(confirm('y'))+','+String(prompt('z')))").await;
            check("dialogs cancelled", r == "false,null", r);
            p.run("fetch('/ad.html').then(r=>window.ad=r.status,e=>window.ad=e.name)");
            sleep(800).await;
            let r = ev(&p, &evs, "String(window.ad)").await;
            check("denied -> 403", r == "403" && hit(&hits, "/ad.html").is_none(), r);
            let r = [ev(&p, &evs, "'a\"b'").await, ev(&p, &evs, "1+1").await, ev(&p, &evs, "undefined").await, ev(&p, &evs, "({a:1})").await];
            check("eval unquote", r == ["a\"b", "2", "null", "{\"a\":1}"], format!("{r:?}"));
            let mut m = BOOL(0);
            unsafe { p.core.cast::<ICoreWebView2_8>().unwrap().IsMuted(&mut m).unwrap() };
            check("muted", m.as_bool(), String::new());
            sleep(2000).await;
            let r = ev(&p, &evs, "String(window.__w.closed)").await;
            check("sink gone after 2 s, loaded nothing", r == "true" && hit(&hits, "/popup.html").is_none(), r);
            p.run(&format!("location.href='http://localhost:{port}/foreign.html'"));
            p.go(&format!("http://localhost:{port}/foreign2.html"), "");
            sleep(1000).await;
            let ok = hit(&hits, "/foreign.html").is_none() && hit(&hits, "/foreign2.html").is_none() && p.url().ends_with("/pdf.html");
            check("foreign main frame blocked", ok, format!("{} {:?}", p.url(), hits.lock().unwrap()));
            p.go(&format!("{base}/noref.html"), "");
            committed(&evs, p.id()).await;
            let r = hit(&hits, "/noref.html");
            check("no referer when empty", r == Some(None), format!("{r:?}"));
            let _ = unsafe { p.wv.controller().MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
            let id = p.id();
            let f = until(3000, || evs.borrow().iter().any(|e| matches!(e, ViewEvent::Focused(i) if *i == id))).await;
            check("focused event", f, String::new());
            let _ = ev(&p, &evs, "localStorage.k='v'").await;
            let r = [ev(&p, &evs, "true").await, ev(&p, &evs, "({a:'x'})").await, ev(&p, &evs, "'s'").await];
            check("eval true/object/string", r[0] == "true" && r[1].starts_with('{') && r[2] == "s", format!("{r:?}"));
            p.blank();
            let c = committed(&evs, p.id()).await;
            let r = ev(&p, &evs, "String(window.__hud)+' '+location.href").await;
            check("blank commits and keeps document-start scripts", c && r.starts_with("1 "), r);
            p.go(&format!("{base}/pdf.html"), "");
            committed(&evs, p.id()).await;

            // Spare: HOLD, first .m3u8, not throttled at 1x1 under the UI.
            let sp = EmbedView::new(w, Role::Spare, &mut ctx);
            sp.go(&format!("{base}/hold.html"), "");
            check("spare commits", committed(&evs, sp.id()).await, String::new());
            sleep(2000).await;
            let r = ev(&sp, &evs, "window.r").await;
            check("hold mutes and stops", r == "[true,0,1]", r);
            check("spare first m3u8", sp.first_m3u8() == format!("{base}/a.m3u8?x=1"), sp.first_m3u8());
            let r = ev(&sp, &evs, "String(ticks)").await;
            check("spare timers not throttled (~40 in 2 s)", r.parse::<u32>().unwrap_or(0) >= 25, r);
            let r = ev(&sp, &evs, "String(localStorage.k)").await;
            check("storage shared before clear", r == "v", r);
            let sc = EmbedView::new(w, Role::Scan, &mut ctx);
            sc.go(&format!("{base}/hold.html"), "");
            check("scan commits", committed(&evs, sc.id()).await, String::new());
            sleep(1000).await;
            check("scan first m3u8", sc.first_m3u8() == format!("{base}/a.m3u8?x=1"), sc.first_m3u8());
            drop(sc);

            // Autoplay: Player allowed, Probe refused.
            p.go(&format!("{base}/av.html"), "");
            let pr = EmbedView::new(w, Role::Probe, &mut ctx);
            pr.go(&format!("{base}/av.html"), "");
            check("probe commits", committed(&evs, pr.id()).await, String::new());
            sleep(2500).await;
            let a = ev(&p, &evs, "String(window.res)").await;
            let b = ev(&pr, &evs, "String(window.res)").await;
            check("player autoplays (unmuted,muted)", a == "played,played", a);
            check("probe refuses autoplay (unmuted,muted)", b.starts_with("NotAllowedError"), b);

            // promote: the spare's page, state and capture survive the swap.
            drop(p);
            let mut sp = sp;
            let (u, f) = (sp.url(), sp.first_m3u8());
            sp.promote(w);
            let r = ev(&sp, &evs, "window.r+' '+window.__hud").await;
            check("promote keeps page and m3u8", sp.url() == u && sp.first_m3u8() == f && r == "[true,0,1] 1" && sp.role() == Role::Player, r);
            // clear_origin: a new view in the main env doesn't see the old value.
            drop(sp);
            ctx.clear_origin(&base);
            let p2 = EmbedView::new(w, Role::Player, &mut ctx);
            p2.go(&format!("{base}/x.html"), "");
            committed(&evs, p2.id()).await;
            let r = ev(&p2, &evs, "String(localStorage.k)").await;
            check("clear_origin", r == "undefined", r);

            // Gone: crash the probe's renderer.
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = unsafe { pr.core.CallDevToolsProtocolMethod(&HSTRING::from("Page.crash"), &HSTRING::from("{}"), &done) };
            let id = pr.id();
            let g = until(5000, || evs.borrow().iter().any(|e| matches!(e, ViewEvent::Gone { id: i, crashed: true } if *i == id))).await;
            check("gone (crashed)", g, format!("{:?}", evs.borrow()));
            drop((pr, p2, ui));
        }
    };
    let mut script: Pin<Box<dyn Future<Output = ()>>> = Box::pin(script);
    let mut cx = Context::from_waker(Waker::noop());
    let mut done = false;
    el.run_return(|e, _, cf| {
        if let Event::UserEvent(UserEvent::View(v)) = e {
            evs.borrow_mut().push(v);
        }
        done = done || script.as_mut().poll(&mut cx).is_ready();
        *cf = if done {
            ControlFlow::Exit
        } else {
            ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(10))
        };
    });
    drop(window);
    let mut fail = 0;
    for (n, ok, d) in results.borrow().iter() {
        println!("{} {n} {d}", if *ok { "PASS" } else { "FAIL" });
        fail += !ok as u32;
    }
    assert_eq!(fail, 0);
}
