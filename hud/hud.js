// Snug's player overlay: the start cover, the caption and the stream drawer, which were native Android views over the
// player WebView (MainActivity.buildCaption, StreamDrawer.java). Here a child window can't be transparent over another,
// so they are DOM injected at document start into the embed page: a hostile, ad-laden page we don't control.
// hud.rs prepends `const __snugFonts={sans,cond}` (base64 TTFs); the harness gives url(...) sources instead.
// Sizes: Android drew in dp on a 960 dp wide screen, so 9.6 dp = 1vw and every size below is dp / 9.6.
(() => {
  // The HUD belongs to the player's own document; document-start scripts also run in every iframe.
  if (window.top !== window || window.__snugHud) return;

  // Ad scripts patch DOM methods; take ours before any page script runs.
  const P = Node.prototype, E = Element.prototype, H = HTMLElement.prototype;
  const append = P.appendChild, attach = E.attachShadow, setAttr = E.setAttribute, matches = E.matches;
  const show = H.showPopover, hide = H.hidePopover, atob_ = window.atob, FontFace_ = window.FontFace;

  const INK = '#141b2d', PLATE = '#f4f6fa', HAZE = '#b4bdce', INK2 = '#4f5a70', BAD = '#ff8077', BAD_ON_PLATE = '#b3261e';
  const TILE = 'rgba(244,246,250,.1)', TILE_ON_PLATE = 'rgba(20,27,45,.1)';   // 10% Floodlight on Ink, 10% Ink on the plate
  const EASE = 'cubic-bezier(.2,.7,.2,1)', EASE_IN = 'cubic-bezier(.4,0,1,1)';  // StreamDrawer.EASE / EASE_IN

  const CSS = `
*{box-sizing:border-box;margin:0;padding:0}
.root{position:fixed;inset:0;overflow:hidden;font-family:SnugSans,sans-serif;font-weight:600;color:${PLATE};
  -webkit-font-smoothing:antialiased;user-select:none}
/* Shown at once while a stream starts; fades out over 250 ms once it plays (MainActivity). */
.cover{position:absolute;inset:0;opacity:0;visibility:hidden;transition:opacity 250ms ${EASE},visibility 0s 250ms}
.cover.on{opacity:1;visibility:visible;transition:none}
/* The lower third: in 200 ms rising 1vw, out 160 ms; turned around mid-way by the transition itself. */
.cap{position:absolute;left:4.792vw;bottom:4.375vw;display:flex;background:${INK};border-radius:.604vw;overflow:hidden;
  opacity:0;transform:translateY(1vw);visibility:hidden;
  transition:opacity 160ms ${EASE_IN},transform 160ms ${EASE_IN},visibility 0s 160ms}
.cap.on{opacity:1;transform:none;visibility:visible;transition:opacity 200ms ${EASE},transform 200ms ${EASE}}
.tabs{width:.802vw;display:flex;flex-direction:column;flex:none}
.tabs>i{flex:1}
.text{padding:.9375vw 1.604vw 1.042vw 1.302vw}
.head,.body{max-width:52.08vw}   /* a long title wraps before it reaches the drawer */
.head{font-weight:700;font-size:1.802vw;line-height:1.2}
.body{font-size:1.5vw;line-height:calc(1.2em + .208vw);padding-top:.208vw;color:${HAZE};white-space:pre-line}
/* The drawer: in 200 ms from 5vw right, out 160 ms. */
.drawer{position:absolute;top:0;right:0;bottom:0;width:38vw;background:${INK};
  padding:4.375vw 2.8125vw 3.958vw 1.979vw;overflow-y:auto;scrollbar-width:none;
  opacity:0;transform:translateX(5vw);visibility:hidden;
  transition:opacity 160ms ${EASE_IN},transform 160ms ${EASE_IN},visibility 0s 160ms}
.drawer.on{opacity:1;transform:none;visibility:visible;transition:opacity 200ms ${EASE},transform 200ms ${EASE}}
.rows{position:relative}
.row{position:relative;margin-bottom:.302vw}
.plate{position:absolute;inset:0;background:${PLATE};border-radius:.604vw;opacity:0;transform:scale(.96);
  transition:opacity 120ms ${EASE},transform 120ms ${EASE}}
.sel>.plate{opacity:1;transform:none;transition-duration:140ms}
.nofade .plate{transition:none}
.in{position:relative;display:flex;align-items:center;padding:.969vw 1vw}
.n{flex:none;width:3.396vw;height:3.396vw;border-radius:.5vw;display:flex;align-items:center;justify-content:center;
  font:800 2.1875vw/1 SnugCond,sans-serif}
.lines{flex:1;min-width:0;margin-left:1.302vw}
.l1{display:flex;align-items:center}
.name,.tag,.nums{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;line-height:1.2}
.name{flex:1;min-width:0;font-weight:700;font-size:1.646vw}
.tag{flex:none;max-width:16.667vw;padding-left:1vw;font-size:1.5vw}   /* fits "Same feed as stream 12" whole */
.nums{font-size:1.5vw;padding-top:.156vw;min-height:calc(1.2em + .156vw)}   /* kept when empty: every row has two lines */
.b{font-weight:700}
@media (prefers-reduced-motion:reduce){*{transition:none!important}}`;

  // One host in a closed shadow root: page CSS can't reach inside, and the inline !important style beats any page rule
  // aimed at the host itself (the embed's poll hides iframe,... with !important).
  const host = document.createElement('snug-hud');
  setAttr.call(host, 'popover', 'manual');
  setAttr.call(host, 'inert', '');                       // never focusable, never hit
  setAttr.call(host, 'style', 'all:initial!important;display:block!important;position:fixed!important;inset:0!important;' +
    'width:100vw!important;height:100vh!important;margin:0!important;padding:0!important;border:0!important;' +
    'background:transparent!important;overflow:visible!important;pointer-events:none!important;' +
    'visibility:visible!important;opacity:1!important;transform:none!important;clip-path:none!important;' +
    'z-index:2147483647!important');
  const shadow = attach.call(host, { mode: 'closed' });
  const el = (tag, cls, parent) => { const e = document.createElement(tag); if (cls) e.className = cls; if (parent) append.call(parent, e); return e; };
  append.call(shadow, el('style')).textContent = CSS;
  const root = el('div', 'root', shadow);
  const cover = el('div', 'cover', root);
  const cap = el('div', 'cap', root), tabs = el('div', 'tabs', cap), tabA = el('i', '', tabs), tabB = el('i', '', tabs);
  const text = el('div', 'text', cap), head = el('div', 'head', text), body = el('div', 'body', text);
  const drawer = el('div', 'drawer', root), rowsEl = el('div', 'rows', drawer);

  // The top layer sits over everything the page can do with z-index, including its video pinned at 2147483647. A
  // fullscreen element or a popover the page opens later lands above us, so we leave and re-enter the top layer then.
  let front = false;
  function ensure() {
    const de = document.documentElement;
    if (!de) return;                                     // before <html>: the observer calls again when it exists
    if (host.parentNode !== de) { append.call(de, host); front = false; }
    try {
      if (front && matches.call(host, ':popover-open')) return;
      if (matches.call(host, ':popover-open')) hide.call(host);
      show.call(host);
      front = true;
    } catch (e) { front = false; }
  }
  new MutationObserver(() => { if (host.parentNode !== document.documentElement) ensure(); })
    .observe(document, { childList: true, subtree: true });   // O(1) per batch, so a busy page costs next to nothing
  for (const t of ['fullscreenchange', 'webkitfullscreenchange'])
    window.addEventListener(t, () => { front = false; ensure(); }, true);
  // The page hid it (our own hide-then-show in ensure() is open again by the time this fires).
  host.addEventListener('toggle', e => { if (e.newState === 'closed' && !matches.call(host, ':popover-open')) { front = false; ensure(); } });
  document.addEventListener('DOMContentLoaded', () => { front = false; ensure(); }, true);
  ensure();

  // Fonts as FontFace objects: @font-face doesn't apply inside a shadow root, document.fonts does. Decoded on the first
  // render, since a Spare page may never show anything.
  let faces;
  function fonts() {
    if (!faces) {
      const F = typeof __snugFonts === 'object' ? __snugFonts : {};
      const src = s => /^url\(/.test(s) ? s : Uint8Array.from(atob_(s), c => c.charCodeAt(0)).buffer;
      faces = [['SnugSans', F.sans], ['SnugCond', F.cond]].filter(f => f[1])
        .map(([name, s]) => new FontFace_(name, src(s), { weight: '100 900' }));
      faces.forEach(f => f.load().catch(() => {}));
    }
    for (const f of faces) if (!document.fonts.has(f)) document.fonts.add(f);   // a page can clear document.fonts
  }

  const ON = 'on';
  function toggle(e, on) {
    if (on === e.classList.contains(ON)) return;
    if (on) void e.offsetWidth;                          // a style flush first, so the in-transition runs from the out state
    e.classList.toggle(ON, on);
  }

  // Called every second with the same state: everything below compares with the last state and touches only what
  // changed, so nothing restarts.
  let last = {}, rowEls = [], drawerKey = '';
  function render(s) {
    ensure();
    fonts();
    const room = (s.room || []).map((c, i) => c || ['#4a1a28', '#1e1626'][i]);   // claret when the host sends none
    const bg = `linear-gradient(to right,${room[0]},${room[0]},${room[1]})`;
    if (bg !== last.bg) cover.style.background = last.bg = bg;
    toggle(cover, !!s.cover);

    const t = s.tabs ? s.tabs.join() : '';
    if (t !== last.tabs) {
      last.tabs = t;
      tabs.style.display = s.tabs ? '' : 'none';
      if (s.tabs) { tabA.style.background = s.tabs[0]; tabB.style.background = s.tabs[1]; }
    }
    if (s.caption) {                                     // None keeps the old text for the fade-out
      if (head.textContent !== s.caption.head) head.textContent = s.caption.head;
      if (body.textContent !== s.caption.body) body.textContent = s.caption.body;
    }
    toggle(cap, !!s.caption);

    const d = s.drawer;
    if (!d) { toggle(drawer, false); drawerKey = ''; return; }
    const key = JSON.stringify(d);
    if (key === drawerKey) return;
    const fresh = !drawer.classList.contains(ON);        // a fresh list: the plate placed without a fade (StreamDrawer.open)
    const lastSel = fresh ? -1 : last.sel;
    drawerKey = key;
    if (rowEls.length !== d.rows.length) {
      rowsEl.textContent = '';
      rowEls = d.rows.map(() => {
        const r = el('div', 'row', rowsEl);
        el('div', 'plate', r);
        const inn = el('div', 'in', r), n = el('div', 'n', inn), lines = el('div', 'lines', inn), l1 = el('div', 'l1', lines);
        return { r, n, name: el('div', 'name', l1), tag: el('div', 'tag', l1), nums: el('div', 'nums', lines) };
      });
    }
    drawer.classList.toggle('nofade', fresh);
    d.rows.forEach((row, i) => bind(rowEls[i], row, i, i === d.playing, i === d.sel));
    toggle(drawer, true);
    if (fresh) { void drawer.offsetWidth; drawer.classList.remove('nofade'); }
    last.sel = d.sel;
    if (d.sel !== lastSel && rowEls[d.sel]) scrollTo(d.sel, fresh);
  }

  // StreamDrawer.Row.bind, colour for colour.
  function bind(e, s, i, playing, focused) {
    e.r.classList.toggle('sel', focused);
    e.n.textContent = i + 1;
    e.n.style.background = playing ? (focused ? INK : PLATE) : focused ? TILE_ON_PLATE : TILE;
    e.n.style.color = playing !== focused ? INK : PLATE;
    e.name.textContent = s.label;
    e.name.style.color = focused ? INK : PLATE;
    // With no numbers yet, the tag takes the empty second line and the name keeps the whole first.
    const below = !s.numbers, t = below ? e.nums : e.tag;
    e.tag.textContent = below ? '' : s.tag;
    e.tag.style.display = below || !s.tag ? 'none' : '';
    e.nums.textContent = below ? s.tag : s.numbers;
    e.nums.classList.remove('b');
    e.nums.style.color = focused ? INK2 : HAZE;
    t.classList.toggle('b', playing);
    t.style.color = s.bad ? (focused ? BAD_ON_PLATE : BAD) : focused ? INK2 : playing ? PLATE : HAZE;
  }

  // Only when the row, with one row of context each side, isn't already in view: a list that nearly fits shouldn't
  // shift on every move.
  function scrollTo(sel, fresh) {
    const r = rowEls[sel].r, n = rowEls.length, cs = getComputedStyle(drawer);
    const lo = sel === 0 ? 0 : r.offsetTop - r.offsetHeight, hi = sel === n - 1 ? r.offsetTop + r.offsetHeight : r.offsetTop + 2 * r.offsetHeight;
    const y = drawer.scrollTop, view = drawer.clientHeight - parseFloat(cs.paddingTop) - parseFloat(cs.paddingBottom);
    const behavior = fresh ? 'instant' : 'smooth';
    if (lo < y) drawer.scrollTo({ top: lo, behavior });
    else if (hi > y + view) drawer.scrollTo({ top: hi - view, behavior });
  }

  // Windows: which drawer row is under the mouse (web.rs's pointer forwarder asks). -1: off the drawer, or it's shut;
  // -2: on the drawer between rows.
  function hit(x, y) {
    if (!drawer.classList.contains(ON)) return -1;
    const d = drawer.getBoundingClientRect();
    if (x < d.left || x > d.right || y < d.top || y > d.bottom) return -1;
    const i = rowEls.findIndex(e => { const r = e.r.getBoundingClientRect(); return y >= r.top && y <= r.bottom; });
    return i < 0 ? -2 : i;
  }

  Object.defineProperty(window, '__snugHud', { value: Object.freeze({ render, hit }), configurable: false, writable: false });
})();
