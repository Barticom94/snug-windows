//! The UI's assets (served at https://snug.localhost/tv/... and /player/...), the /tv/proxy GET, and the embed
//! views' deny-list. Ports MainActivity.proxy, local, denied, DENY, DENY_PATHS, mime.

use std::io::Read;
use std::time::Duration;

/// assets/ of the Android project, shared and unchanged.
pub static ASSETS: include_dir::Dir<'static> = include_dir::include_dir!("$CARGO_MANIFEST_DIR/../Streamed TV/assets");

/// Ad frames, ad scripts and trackers. Video segments come from disguised hosts (tiktokcdn...), so an allow-list
/// would break playback: deny instead. The P2P engine stays: the JW bundle won't start without it.
const DENY: &[&str] = &[
    "onepyrincehyarey.org", "usrpubtrk.com", "usrpubtrck.com", "cdn-lab.shop", "llvpn.com", "histats.com",
    "bufvrxymutjwx.online", "fw.hubeamily.com", "zq.trovesleepit.com",
    // TimStreams' popunder loader and the ad scripts it pulls (its video still plays at 1080p50 without them)
    "reliedhounder.com", "visariomedia.com", "yttbzswwik.com", "mlamhrqoghhw.com", "d13k7prax1yi04.cloudfront.net", "adsco.re", "connatix.com",
    "wdhziayrxpffw.site",                                   // DamiTV's player ads
    "intellipopup.com", "zcpajilbszv.com", "oeqwtcfk.com",  // RacingLap's push-ad widgets
    "zvzpopazdasxh.website", "ctmszsvqizdlf.site", "bzkchnsbbmagz.site", // Strims24's rotating popunder hosts
];
/// Ad loaders served from the player's own host, so a host rule can't catch them: Strims24's Adcash popunder (it
/// laid a click-trap over the picture) and DamiTV's. Both players play without them.
const DENY_PATHS: &[(&str, &str)] = &[("iplayer24.me", "/runtime.js"), ("90minutes.pro", "/js/xk7m9p2.js")];

pub struct Reply {
    pub status: u16,
    pub mime: String,
    pub body: Vec<u8>,
}

fn mime(p: &str) -> &'static str {
    match p.rsplit_once('.').map(|(_, e)| e) {
        Some("html") => "text/html",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        Some("ttf") => "font/ttf",
        Some("json") => "application/json",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

/// An asset by its path under assets/ ("tv/index.html", "player/probe.js"): bytes and MIME type.
pub fn asset(path: &str) -> Option<(&'static [u8], &'static str)> {
    // include_dir can't leave assets/, but an odd path (.., \, //, absolute) is never one the UI asks for
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.split('/').any(|s| s.is_empty() || s == "." || s == "..") {
        return None;
    }
    ASSETS.get_file(path).map(|f| (f.contents(), mime(path)))
}

fn empty(status: u16) -> Reply {
    Reply { status, mime: "text/plain".into(), body: Vec::new() }
}

/// /tv/proxy?u=URL&ref=REFERER: a GET the UI can't make itself, for sites that send no CORS header, refuse a
/// foreign Origin (Strims24) or want a Referer. The reply has the site's status and body (8 MB at most) and no
/// Origin is sent. Only the UI webview reaches it, and never a local address. query: the part after '?'.
/// Blocking; run it off the UI thread.
pub fn proxy(query: &str, user_agent: &str) -> Reply {
    let (mut target, mut referer) = (None, None);
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match &*k {
            "u" if target.is_none() => target = Some(v.into_owned()),
            "ref" if referer.is_none() => referer = Some(v.into_owned()),
            _ => {}
        }
    }
    let Some(mut url) = target.and_then(|t| url::Url::parse(&t).ok()).filter(allowed) else { return empty(400) };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_per_read(Some(Duration::from_secs(12)))
        .http_status_as_error(false)
        .max_redirects(0) // followed below, so every hop gets the local() check
        .build()
        .into();
    // Android's HttpURLConnection followed same-scheme redirects and the proxy 502'd the rest; we follow any, safely.
    for _ in 0..=5 {
        let mut req = agent.get(url.as_str()).header("User-Agent", user_agent);
        if let Some(r) = referer.as_deref().filter(|r| !r.is_empty()) {
            req = req.header("Referer", r);
            // A Referer on the target's own origin is a page's own fetch: say so, as a browser would (DaddyLiveHD's
            // player/tvN.json is 403 without Sec-Fetch-Site: same-origin since Dec 2026).
            if url::Url::parse(r).is_ok_and(|r| r.origin() == url.origin()) {
                req = req.header("Sec-Fetch-Site", "same-origin");
            }
        }
        let mut res = match req.call() {
            Ok(r) => r,
            Err(_) => return empty(504),
        };
        let code = res.status().as_u16();
        if (300..400).contains(&code) {
            let next = res.headers().get("location").and_then(|l| l.to_str().ok()).and_then(|l| url.join(l).ok());
            match next.filter(allowed) {
                Some(n) => { url = n; continue; }
                None => return empty(502), // a redirect we won't follow (no Location, a local host, another scheme)
            }
        }
        let mime = res.headers().get("content-type").and_then(|t| t.to_str().ok())
            .map_or("application/octet-stream", |t| t.split(';').next().unwrap_or("").trim()).to_string();
        let mut body = Vec::new();
        // ureq undoes the gzip it asked for; reading one byte past 8 MB tells an oversized body apart
        match res.body_mut().as_reader().take((8 << 20) + 1).read_to_end(&mut body) {
            Ok(_) if body.len() > 8 << 20 => return empty(413),
            Ok(_) => return Reply { status: code, mime, body },
            Err(_) => return empty(504),
        }
    }
    empty(502) // too many redirects
}

fn allowed(u: &url::Url) -> bool {
    matches!(u.scheme(), "http" | "https") && !local(u.host_str().unwrap_or(""))
}

/// localhost, and IP literals in private, loopback or link-local ranges (no DNS lookup: a name that resolves to one
/// gets through; ponytail: resolve and check the address if the proxy ever takes URLs from outside our own code).
pub fn local(host: &str) -> bool {
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") || host.contains(':') {
        return true;
    }
    let mut p = host.split('.');
    let (a, b) = (p.next().unwrap_or(""), p.next());
    if b.is_none() {
        return false; // the Java regex wants a dot after the first part
    }
    let b = b.unwrap();
    match a {
        "10" | "127" | "0" => true,
        "192" => b == "168",
        "169" => b == "254",
        "172" => b.parse::<u8>().is_ok_and(|n| (16..=31).contains(&n)) && b.len() == 2,
        _ => false,
    }
}

/// Ad frames, ad scripts and trackers (MainActivity.denied).
pub fn denied(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    let Some(host) = u.host_str() else { return false };
    let path = u.path();
    let under = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    path == "/ad.html"                                       // the embed's own frame of ad iframes
        || host.starts_with("ntwkbc")                        // ntwkbc21.com, ntwkbc42.com...: ad IP lookups
        || host.starts_with("adexchange") || host.starts_with("rapidadexchange") // adexchangerapid.com, adexchangeclear.com...: ad scripts
        || DENY.iter().any(|d| under(d))
        || DENY_PATHS.iter().any(|(d, p)| under(d) && path == *p)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UA: &str = "Mozilla/5.0 (Linux; Android 14; Google TV Streamer Build/UTT3.240625.001; wv) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/131.0.6778.200 Mobile Safari/537.36";

    #[test]
    fn local_hosts() {
        for h in ["", "localhost", "LocalHost", "[::1]", "::1", "10.0.0.1", "127.0.0.1", "0.0.0.0", "192.168.1.1", "169.254.1.1",
                  "172.16.0.1", "172.31.255.255", "172.20.1.1"] {
            assert!(local(h), "{h}");
        }
        for h in ["example.com", "8.8.8.8", "172.15.0.1", "172.32.0.1", "192.169.0.1", "169.253.0.1", "100.1.1.1", "11.0.0.1",
                  "1270.0.0.1", "10", "172.160.0.1", "localhost.com"] {
            assert!(!local(h), "{h}");
        }
    }

    #[test]
    fn deny_list() {
        for d in DENY {
            assert!(denied(&format!("https://{d}/x.js")), "{d}");
            assert!(denied(&format!("https://sub.{d}/x.js")), "sub.{d}");
            assert!(!denied(&format!("https://not{d}/x.js")), "not{d}");
            assert!(!denied(&format!("https://{d}.evil.com/x.js")), "{d}.evil.com");
        }
        for (d, p) in DENY_PATHS {
            assert!(denied(&format!("https://{d}{p}")));
            assert!(denied(&format!("https://cdn.{d}{p}")));
            assert!(!denied(&format!("https://{d}/other.js")));
            assert!(!denied(&format!("https://x{d}{p}")));
        }
        assert!(denied("https://anything.com/ad.html"));
        assert!(!denied("https://anything.com/x/ad.html"));
        assert!(denied("https://ntwkbc21.com/ip"));
        assert!(denied("https://adexchangerapid.com/a.js"));
        assert!(denied("https://rapidadexchange.net/a.js"));
        assert!(!denied("https://cdn.ntwkbc21.com/ip")); // prefix rules match the host's start only, as in the Java
        assert!(!denied("https://tiktokcdn.com/seg.ts"));
        assert!(!denied("not a url"));
    }

    #[test]
    fn assets_and_mime() {
        let (b, m) = asset("tv/index.html").expect("index");
        assert!(!b.is_empty());
        assert_eq!(m, "text/html");
        assert_eq!(asset("tv/providers/ppv.js").unwrap().1, "text/javascript");
        assert_eq!(asset("player/probe.js").unwrap().1, "text/javascript");
        assert_eq!(mime("a.css"), "text/css");
        assert_eq!(mime("a.svg"), "image/svg+xml");
        assert_eq!(mime("a.ttf"), "font/ttf");
        assert_eq!(mime("a.json"), "application/json");
        assert_eq!(mime("a.png"), "image/png");
        assert_eq!(mime("a.bin"), "application/octet-stream");
        for p in ["", "/tv/index.html", "tv/../tv/index.html", "tv//index.html", "tv\\index.html", "./tv/index.html", "tv/missing.js"] {
            assert!(asset(p).is_none(), "{p}");
        }
    }

    #[test]
    fn bad_requests() {
        for q in ["", "ref=https%3A%2F%2Fa.com%2F", "u=ftp%3A%2F%2Fa.com%2F", "u=file%3A%2F%2F%2Fc%3A%2Fx", "u=not%20a%20url",
                  "u=http%3A%2F%2F127.0.0.1%2F", "u=http%3A%2F%2Flocalhost%3A8080%2F", "u=http%3A%2F%2F%5B%3A%3A1%5D%2F",
                  "u=http%3A%2F%2F192.168.1.1%2F", "u=http%3A%2F%2F0x7f.1%2F"] {
            assert_eq!(proxy(q, UA).status, 400, "{q}");
        }
    }

    /// Live: the endpoints the providers fetch with proxy: true. `cargo test net:: -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_endpoints() {
        let day = {
            let d = crate::now_ms() / 86_400_000; // civil date from days since epoch (Howard Hinnant's algorithm)
            let z = d + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let (dd, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
            format!("{:04}-{m:02}-{dd:02}", yoe + era * 400 + i64::from(m <= 2))
        };
        let urls = [
            ("https://strims24.st/api/v1/football/".to_string() + &day, ""),
            ("https://strumyk.pk/api/v1/football/".to_string() + &day, ""),
            ("https://1.newsoccers.one/2/x/feed/f_1_0_2_en_1".to_string(), ""),
            ("https://racinglap.net/api/status.json".to_string(), ""),
            ("https://racinglap.net/schedule".to_string(), ""),
            ("https://vidcdn.vip/api/events".to_string(), ""),
            ("https://daddylive.mov/player/tv13.json".to_string(), "https://daddylive.mov/"),
            ("https://daddylive.mov/player/tv17.json".to_string(), ""),
            ("https://daddylive.app/player/tv17.json".to_string(), ""),
            ("https://daddylive.li/player/tv17.json".to_string(), ""),
            ("https://tim-streams.com/api/streams".to_string(), ""),
        ];
        for (u, r) in urls {
            let mut q = format!("u={}", url::form_urlencoded::byte_serialize(u.as_bytes()).collect::<String>());
            if !r.is_empty() {
                q += &format!("&ref={}", url::form_urlencoded::byte_serialize(r.as_bytes()).collect::<String>());
            }
            let t = std::time::Instant::now();
            let rep = proxy(&q, UA);
            let head: String = String::from_utf8_lossy(&rep.body[..rep.body.len().min(100)]).chars().filter(|c| !c.is_control()).collect();
            println!("{} {} {} bytes {:?} {}ms | {head}", rep.status, u, rep.body.len(), rep.mime, t.elapsed().as_millis());
        }
    }
}
