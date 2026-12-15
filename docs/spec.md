# Snug for Windows: spec

A Windows build of Snug, the Android TV live-sport app in `E:\Streamed TV` (memory: project_streamed_tv). Same app, same rules, driven by keyboard or gamepad from the sofa.

## What is shared and what is ported

- **Shared, unchanged:** `E:\Streamed TV\assets` (the UI `tv/`, its providers, rank.js, fonts, and `player/metric.js`, `sps.js`, `probe.js`). `net::ASSETS` embeds it at build time with include_dir, so a provider fix on Android reaches Windows on the next build. Never fork or edit these files from this repo.
- **Ported to Rust:** all of the Java in `E:\Streamed TV\src\local\adam\streamedtv\` (MainActivity, StreamOrder, StreamDrawer). Behaviour, timings and Adam's rules carry over one for one; comments that explain why carry over too. Where Windows forces a change, say so in a comment.

## Architecture

- tao window, borderless fullscreen on start (F11 toggles; `--windowed` starts in a 1280x720 window for tests).
- The UI page in a wry webview from the custom protocol `snug` with https scheme: `https://snug.localhost/tv/index.html`. common.js routes proxied GETs to `/tv/proxy` because the path starts with `/tv/`, and the protocol handler answers it with net::proxy on a worker thread (asynchronous custom protocol). Data folder `%LOCALAPPDATA%\Snug\web` (favourites live in its localStorage).
- `window.TV.play(title, streams, colors)` is a shim injected at document start that posts to the host over `window.ipc`.
- Embed views (web.rs) are more wry child webviews; WebView2 COM (webview2-com, via wry's WebViewExtWindows controller) adds what wry lacks: WebResourceRequested, NewWindowRequested, ScriptDialogOpening, ProcessFailed, NavigationStarting/ContentLoading, GotFocus, document-start scripts, NavigateWithWebResourceRequest (for the Referer), IsMuted.
- Android injected PDF_FIX and HOLD by fetching the embed page itself; WebView2 has document-start scripts, so we use those and the page loads normally.
- Probe and scan pages must never start media: they live in a second WebView2 environment with `--autoplay-policy=user-gesture-required` (own data folder `%LOCALAPPDATA%\Snug\probe`), Android's setMediaPlaybackRequiresUserGesture(true).
- The caption, the start cover and the stream drawer were native Android views over the player. A child HWND can't be transparent over another, so they become a DOM overlay (hud/hud.js) injected at document start into Player and Spare pages and shown in the top layer (popover), with Snug's look from DESIGN.md and StreamDrawer.java. player.rs renders it with hud::render_js.
- Every WebView2 call runs on the event-loop thread. Callbacks post `UserEvent`s through the EventLoopProxy; player.rs reacts to them.

## Keys

| Remote | Keyboard | Gamepad |
|---|---|---|
| D-pad | arrows | d-pad, left stick |
| OK (hold 500 ms = hold) | Enter | A / Cross |
| Back | Esc, Backspace | B / Circle |
| Play/pause | Space, media Play/Pause | Start / Options |

- In the lists, arrows go to app.js as keydown (it handles them); OK, hold OK and Back go through the host as Android did (`app.key('ok' | 'hold' | 'back')`). Back answered false at the top level minimizes the window (Android left the app).
- While the player is open every key is the player's (player::Player::key).
- The UI webview keeps keyboard focus at all times, even under the player; embed views hand it back.

## Lifecycle

- Minimized = Android's onStop: `app.visible(false)`, then the player closes. Restored = `app.visible(true)`.
- Keep the display awake while a stream plays (SetThreadExecutionState).
- Flags: `--mute` (every embed view muted, POLL's MUTE true: always use it in tests), `--clearstats`, `--windowed`, `--debug` (WebView2 remote debugging on port 9333 for CDP checks).
- Data: `%LOCALAPPDATA%\Snug\` holds stats.json (same JSON as Android's "stats" preference), snug.log (Android's logcat lines), and the WebView2 data folders.

## Testing rules on Adam's PC

- Always `--mute --windowed`. Kill only the snug.exe processes you started (by PID), never other WebView2 or Edge processes.
- Live sites change: when a check needs a live stream, say which one played and at what numbers.
