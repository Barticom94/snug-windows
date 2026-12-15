//! The UI's assets (served at https://snug.localhost/tv/... and /player/...), the /tv/proxy GET, and the embed
//! views' deny-list. Ports MainActivity.proxy, local, denied, DENY, DENY_PATHS, mime.

/// assets/ of the Android project, shared and unchanged.
pub static ASSETS: include_dir::Dir<'static> = include_dir::include_dir!("$CARGO_MANIFEST_DIR/../Streamed TV/assets");

pub struct Reply {
    pub status: u16,
    pub mime: String,
    pub body: Vec<u8>,
}

/// An asset by its path under assets/ ("tv/index.html", "player/probe.js"): bytes and MIME type.
pub fn asset(path: &str) -> Option<(&'static [u8], &'static str)> {
    let _ = path;
    todo!()
}

/// /tv/proxy?u=URL&ref=REFERER. query: the part after '?'. Blocking; run it off the UI thread.
pub fn proxy(query: &str, user_agent: &str) -> Reply {
    let _ = (query, user_agent);
    todo!()
}

/// localhost and private/loopback/link-local IP literals.
pub fn local(host: &str) -> bool {
    let _ = host;
    todo!()
}

/// Ad frames, ad scripts and trackers (MainActivity.denied).
pub fn denied(url: &str) -> bool {
    let _ = url;
    todo!()
}
