//! Lemon: a light browser shell for Windows 10 and 11.
//!
//! The engine is WebView2 (the Edge engine that ships with Windows), so site
//! certificates, passkeys, video DRM, Chrome extensions and security updates
//! come from Windows itself. All the saving is in how tabs are managed:
//!
//!   visible  -> normal
//!   hidden   -> after `sleep_after_secs`: memory target Low + TrySuspend
//!               (timers and scripts stop, the renderer trims its memory)
//!            -> after `discard_after_secs`, or when more than
//!               `max_live_background` hidden tabs are alive: the WebView is
//!               destroyed and only the URL and title are kept
//!   audio / split view -> never frozen or discarded
//!
//! 0.4.1: a hidden tab gets the Low memory target after `low_after_secs`
//! (before it is suspended, so the renderer still runs to trim), pinned tabs
//! stay awake when `keep_pinned_alive` is on, and startup / shutdown phases
//! are timed into lemon.log ([startup] / [shutdown]).
//!
//! Also: Brave's ad blocker, a proxy bridge that switches without restart,
//! .crx install, IDM hand-off, a local usage monitor, vertical tabs, tab
//! search and split view.

#![windows_subsystem = "windows"]

mod blocker;
mod browse;
mod crx;
mod webstore;
mod extui;
mod diag;
mod forensics;
mod keys;
mod guardui;
mod lean;
mod memguard;
mod omni;
mod perf;
mod pmem;
mod proxy;
mod recovery;
mod settab;
mod settings;
mod simpsign;
mod profiles;
mod space;
mod storage;
mod store;
mod stream;
mod tags;
mod wintabs;
mod telemetry;
mod update;
#[cfg(windows)]
mod winx;

use settings::{SavedTab, Session, Settings};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Window, WindowBuilder};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{DragDropEvent, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

const UI_HTML: &str = include_str!("ui.html");
const TICK: Duration = Duration::from_secs(5);

/// Injected in every page (top frame only). It asks for the page's cosmetic
/// rules once the DOM is ready and forwards a few browser shortcuts.
const CONTENT_JS: &str = r#"(()=>{
if (window.top !== window) return;
const send = m => { try { window.ipc.postMessage(JSON.stringify(m)); } catch (e) {} };
// Lemon's shortcuts (Settings > Keyboard shortcuts). Lemon updates the list
// in window.__lemonKeys when the user changes a shortcut.
const KEYS0 = __KEYS__;
__COMBO__
let pend = null;
const eq = (a, b) => a.toLowerCase() === b.toLowerCase();
addEventListener('keydown', e => {
  if (!e.isTrusted) return;
  if (e.key === 'Escape' && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) { pend = null; send({t:'key', k:'escape'}); return; }
  const c = __lemonCombo(e); if (!c) return;
  const K = window.__lemonKeys || KEYS0;
  const stop = () => { e.preventDefault(); e.stopPropagation(); };
  if (pend && Date.now() - pend.t < 1500) {
    const full = pend.c + ' ' + c; pend = null;
    if (K.some(b => eq(b, full))) { stop(); send({t:'key', combo:full}); }
    return;
  }
  pend = null;
  if (K.some(b => b.toLowerCase().startsWith(c.toLowerCase() + ' '))) { stop(); pend = {c, t:Date.now()}; return; }
  if (K.some(b => eq(b, c))) { stop(); send({t:'key', combo:c}); }
}, true);
// Ctrl+click or middle click on a link: a new tab, in the background unless Shift is held
const linkOf = e => { const p = e.composedPath ? e.composedPath() : [e.target]; const a = p.find(n => n && n.tagName === 'A' && n.href); return a && /^https?:/i.test(a.href) ? a : null; };
const bg = e => {
  if (!e.isTrusted) return;
  const want = (e.type === 'click' && e.button === 0 && (e.ctrlKey || e.metaKey)) || (e.type === 'auxclick' && e.button === 1);
  if (!want) return;
  const a = linkOf(e); if (!a) return;
  e.preventDefault(); e.stopImmediatePropagation();
  send({t:'openbg', url:a.href, front:!!e.shiftKey});
};
addEventListener('click', bg, true); addEventListener('auxclick', bg, true);
// pop-ups stopped inside frames are counted here
addEventListener('message', e => { const d = e.data; if (!d) return;
  if (d.__lemonPop === 1) send({t:'pop', u:String(d.u || '').slice(0, 300), r:String(d.r || ''), h:String(d.h || ''), s:String(d.s || '')});
  else if (d.__lemonPop === 2) send({t:'guard', h:String(d.h || '')});
  else if (d.__lemonPop === 3) send({t:'badsrc', u:String(d.u || ''), h:String(d.h || '')}); });
// element picker: hover shows what would be hidden, click hides it on this site
window.__lemonPick = () => {
  if (window.__lpOn) return; window.__lpOn = 1;
  const box = document.createElement('div'), tip = document.createElement('div');
  box.style.cssText = 'position:fixed;z-index:2147483647;pointer-events:none;background:rgba(199,242,78,.25);outline:2px solid #C7F24E;border-radius:4px;transition:all .06s';
  tip.style.cssText = 'position:fixed;z-index:2147483647;left:50%;top:10px;transform:translateX(-50%);background:#0E1A13;color:#EEF7E8;font:600 13px Segoe UI,sans-serif;padding:8px 14px;border-radius:99px;box-shadow:0 4px 20px rgba(0,0,0,.4);pointer-events:none';
  tip.textContent = 'Click the ad to hide it · scroll wheel: bigger / smaller · Esc: cancel';
  document.documentElement.append(box, tip);
  let cur = null, base = null, up = 0;
  const show = el => { cur = el; if (!el) { box.style.display = 'none'; return; } const r = el.getBoundingClientRect(); Object.assign(box.style, {display:'block', left:r.left + 'px', top:r.top + 'px', width:r.width + 'px', height:r.height + 'px'}); };
  const pick = (x, y) => { box.style.display = 'none'; let el = document.elementFromPoint(x, y); box.style.display = 'block'; return el; };
  const lift = () => { let el = base; for (let i = 0; i < up && el && el.parentElement && el.parentElement !== document.body; i++) el = el.parentElement; show(el); };
  const move = e => { base = pick(e.clientX, e.clientY); up = 0; lift(); };
  const wheel = e => { e.preventDefault(); up = Math.max(0, up + (e.deltaY < 0 ? 1 : -1)); lift(); };
  const ok = c => c.length < 40 && !/\d{3,}/.test(c) && /^[a-zA-Z_-][\w-]*$/.test(c);
  const part = el => { let s = el.tagName.toLowerCase(); if (el.id && ok(el.id)) return {s:'#' + CSS.escape(el.id), id:1};
    const cls = [...el.classList].filter(ok).slice(0, 3); if (cls.length) s += cls.map(c => '.' + CSS.escape(c)).join('');
    else if (el.tagName === 'IFRAME' && el.src) { try { s += '[src*="' + new URL(el.src).hostname + '"]'; } catch (e) {} }
    return {s}; };
  const selector = el => { const parts = []; for (let n = el; n && n !== document.documentElement && n !== document.body && parts.length < 5; n = n.parentElement) {
      const p = part(n); parts.unshift(p.s); const sel = parts.join(' > ');
      try { if (p.id || document.querySelectorAll(sel).length === 1) return sel; } catch (e) {} }
    return parts.join(' > '); };
  const hosts = el => { const out = new Set(); const add = u => { try { const h = new URL(u, location.href).hostname; if (h && h !== location.hostname) out.add(h); } catch (e) {} };
    for (const n of [el, ...el.querySelectorAll('iframe,a[href],img,script,video,source')].slice(0, 200)) { add(n.src || n.href || ''); }
    for (let n = el.parentElement; n; n = n.parentElement) if (n.tagName === 'A' && n.href) add(n.href);
    return [...out].slice(0, 6); };
  const done = () => { window.__lpOn = 0; removeEventListener('mousemove', move, true); removeEventListener('wheel', wheel, {capture:true}); removeEventListener('click', click, true); removeEventListener('keydown', key, true); box.remove(); tip.remove(); };
  const click = e => { e.preventDefault(); e.stopImmediatePropagation(); const el = cur; done(); if (el) { const sel = selector(el); el.style.setProperty('display', 'none', 'important'); send({t:'pick', sel, hosts:hosts(el)}); } };
  const key = e => { if (e.key === 'Escape') { e.preventDefault(); e.stopImmediatePropagation(); done(); } };
  addEventListener('mousemove', move, true); addEventListener('wheel', wheel, {capture:true, passive:false}); addEventListener('click', click, true); addEventListener('keydown', key, true);
};
// the classes and ids the page uses, for the generic hiding rules
const seenC = new Set(), seenI = new Set(); let qc = [], qi = [], timer = 0;
const add = el => {
  if (el.id && typeof el.id === 'string' && !seenI.has(el.id)) { seenI.add(el.id); qi.push(el.id); }
  const cl = el.classList; if (cl) for (const c of cl) if (!seenC.has(c)) { seenC.add(c); qc.push(c); }
};
const flush = () => { timer = 0; if (!qc.length && !qi.length) return; send({t:'cls', c:qc.splice(0, 3000), i:qi.splice(0, 3000)}); if (qc.length || qi.length) timer = setTimeout(flush, 300); };
const scan = root => { if (!root || seenC.size + seenI.size > 30000) return; add(root); if (root.querySelectorAll) root.querySelectorAll('[id],[class]').forEach(add); if (!timer) timer = setTimeout(flush, 150); };
// 0.4.1: added nodes are queued and scanned in idle time, a few hundred at a
// time, instead of one querySelectorAll per mutation; the observer stops
// once the page has shown enough names (pages that rebuild their DOM all the
// time no longer keep a core busy here).
let pendN = [], busy = false, mo = null;
const idle = typeof requestIdleCallback === 'function' ? f => requestIdleCallback(f, {timeout:1500}) : f => setTimeout(f, 300);
const drain = () => { busy = false; const list = pendN.splice(0, 300); for (const n of list) if (n.isConnected) scan(n);
  if (seenC.size + seenI.size > 30000) { if (mo) mo.disconnect(); pendN = []; return; }
  if (pendN.length) { busy = true; idle(drain); } };
mo = new MutationObserver(ms => { for (const m of ms) for (const n of m.addedNodes) if (n.nodeType === 1) pendN.push(n);
  if (pendN.length > 4000) pendN = pendN.slice(-4000);
  if (!busy && pendN.length) { busy = true; idle(drain); } });
mo.observe(document, {childList:true, subtree:true});
document.addEventListener('DOMContentLoaded', () => { send({t:'cos'}); scan(document.documentElement); }, {once:true});
})();"#;



/// The lemon in full screen: a small lemon at the top centre that splits
/// into two halves on hover, with the tabs on one side and Lemon's numbers
/// on the other. Runs in every frame but stays dormant (two listeners) until
/// Lemon is in full screen; then the frame holding the full-screen video
/// draws it inside that video's own box.
const FS_JS: &str = r##"(()=>{
if (window.__lemonFsDown) return;
// Lemon's full-screen menu. Dormant until Lemon is in full screen: then the
// frame that holds the full-screen video draws it in its own top layer, so
// it sits above the video, blurs it, and takes clicks.
let data = null, built = null, open = false, idle = 0, closeT = 0;
const up = m => { try { if (window === window.top) window.ipc.postMessage(JSON.stringify(Object.assign({t:'fsbar'}, m))); else window.top.postMessage({__lemonFsUp:1, m}, '*'); } catch (e) {} };
const down = d => { data = d; try { for (let i = 0; i < window.frames.length; i++) window.frames[i].postMessage({__lemonFsDown:1, d}, '*'); } catch (e) {} render(); };
window.__lemonFsDown = down;
addEventListener('message', e => {
  const x = e.data; if (!x || typeof x !== 'object') return;
  if (x.__lemonFsDown === 1 && e.source === window.parent) down(x.d);
  else if (x.__lemonFsUp === 1 && window === window.top && x.m && typeof x.m === 'object') up({a:String(x.m.a || ''), id:+x.m.id || 0});
});
// this frame owns the menu when it holds the innermost full-screen element,
// or, in browser full screen (F11), when it is the top page
const mine = () => { if (!data || !data.on) return false; const f = document.fullscreenElement;
  if (f) return f.tagName !== 'IFRAME' && f.tagName !== 'FRAME'; return window === window.top && data.browser; };
document.addEventListener('fullscreenchange', () => setTimeout(render, 40));

const LEMON = `<svg viewBox="0 0 34 26" class="whole"><defs>
<linearGradient id="lr" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FFF7A0"/><stop offset=".55" stop-color="#F3E23A"/><stop offset="1" stop-color="#C9B514"/></linearGradient>
<radialGradient id="lh" cx=".35" cy=".3" r=".5"><stop offset="0" stop-color="#fff" stop-opacity=".85"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></radialGradient></defs>
<path d="M3.2 13.4c-1.1-.4-1.3-1.8-.2-2.3l.9-.4C5.5 6.6 10.6 4 17 4s11.5 2.6 13.1 6.7l.9.4c1.1.5.9 1.9-.2 2.3l-.7.3C28.6 18.7 23.4 22 17 22S5.4 18.7 3.9 13.7z" fill="url(#lr)" stroke="rgba(120,100,0,.35)" stroke-width=".6"/>
<ellipse cx="13" cy="9.5" rx="7" ry="3.2" fill="url(#lh)"/>
<path d="M22.5 5.2c1.6-2.6 4.3-3.4 6.4-2.8-1 2.4-3.6 3.7-6.4 2.8z" fill="#7CCB3A" stroke="#4E9A22" stroke-width=".5"/></svg>`;
const SLICE = `<svg viewBox="0 0 26 26"><circle cx="13" cy="13" r="12" fill="#F3E23A"/><circle cx="13" cy="13" r="10.4" fill="#FFFBE0"/><circle cx="13" cy="13" r="9.2" fill="#F7EE7E"/>
<g stroke="#FFFBE0" stroke-width="1.1" stroke-linecap="round">${[0,45,90,135].map(a => `<line x1="13" y1="3.8" x2="13" y2="22.2" transform="rotate(${a} 13 13)"/>`).join('')}</g>
<circle cx="13" cy="13" r="1.6" fill="#FFFBE0"/><circle cx="10" cy="9" r="3" fill="#fff" opacity=".35"/></svg>`;
const CSS = `
:host{all:initial}
*{box-sizing:border-box}
.r{position:fixed;left:0;right:0;top:0;display:flex;justify-content:center;pointer-events:none;font:600 12px/1 "Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;color:#F4F7F2;-webkit-font-smoothing:antialiased}
.core{pointer-events:auto;position:relative;margin-top:10px;z-index:1;width:34px;height:28px;display:grid;place-items:center;cursor:pointer;transition:opacity .4s}
.r.idle .core{opacity:0}
.r:not(.open) .core{opacity:.5}.r:not(.open) .core:hover{opacity:1}
.whole{width:30px;height:23px;filter:drop-shadow(0 2px 6px rgba(0,0,0,.55));transition:transform .32s cubic-bezier(.3,1.4,.4,1),opacity .18s}
.core:hover .whole{transform:scale(1.12) rotate(-6deg)}
.half{position:absolute;top:1px;width:26px;height:26px;opacity:0;transition:transform .42s cubic-bezier(.25,1.3,.35,1),opacity .2s}
.half svg{width:26px;height:26px;filter:drop-shadow(0 2px 6px rgba(0,0,0,.5))}
.half.l{clip-path:inset(0 50% 0 0);left:4px}.half.rr{clip-path:inset(0 0 0 50%);left:4px}
.open .whole{opacity:0;transform:scale(.6)}
.open .half{opacity:1}.open .half.l{transform:translateX(-7px) rotate(-14deg)}.open .half.rr{transform:translateX(7px) rotate(14deg)}
.wing{pointer-events:auto;display:flex;align-items:center;gap:4px;top:3px;height:42px;padding:4px;border-radius:22px;
 background:linear-gradient(180deg,rgba(255,255,255,.12),rgba(255,255,255,.03));background-color:rgba(18,20,14,.38);
 backdrop-filter:blur(24px) saturate(170%);-webkit-backdrop-filter:blur(24px) saturate(170%);
 box-shadow:inset 0 1px 0 rgba(255,255,255,.28),inset 0 0 0 1px rgba(255,255,255,.08),0 10px 30px -10px rgba(0,0,0,.6);
 opacity:0;visibility:hidden;pointer-events:none;transition:opacity .2s,transform .38s cubic-bezier(.25,1.25,.35,1),visibility 0s .38s}
.wing.l{position:absolute;right:calc(50% + 24px);transform:translateX(30px) scale(.9);transform-origin:right center;max-width:calc(50vw - 40px)}
.wing.rt{position:absolute;left:calc(50% + 24px);transform:translateX(-30px) scale(.9);transform-origin:left center}
.open .wing{opacity:1;visibility:visible;pointer-events:auto;transform:none;transition:opacity .2s,transform .38s cubic-bezier(.25,1.25,.35,1),visibility 0s}
.tabs{display:flex;gap:4px;overflow-x:auto;scrollbar-width:none;min-width:0;--fl:1;--fr:1;
 -webkit-mask-image:linear-gradient(90deg,rgba(0,0,0,var(--fl)),#000 26px,#000 calc(100% - 26px),rgba(0,0,0,var(--fr)));mask-image:linear-gradient(90deg,rgba(0,0,0,var(--fl)),#000 26px,#000 calc(100% - 26px),rgba(0,0,0,var(--fr)))}
.sb{position:absolute;left:20px;right:20px;bottom:3px;height:3px;border-radius:3px;background:rgba(255,255,255,.09);opacity:0;cursor:pointer;transition:opacity .2s,height .18s,bottom .18s}
.sb::before{content:"";position:absolute;inset:-5px 0}
.wing.l.ov{align-items:flex-start}.wing.l.ov .tabs .seg{height:31px}.wing.l.ov .sb{opacity:.55}.wing.l.ov:hover .sb{opacity:1;height:4px;bottom:2.5px}
.sb i{position:absolute;top:0;bottom:0;left:0;width:30%;border-radius:3px;background:linear-gradient(90deg,#FFF7A0,#F3E23A 60%,#D9C61C);box-shadow:0 0 6px rgba(243,226,58,.45),inset 0 .5px 0 rgba(255,255,255,.7)}
.seg{flex:0 0 auto;display:flex;align-items:center;gap:7px;height:34px;max-width:168px;padding:0 13px 0 8px;border-radius:17px;cursor:pointer;color:rgba(244,247,242,.66);white-space:nowrap;overflow:hidden;
 opacity:0;transform:scale(.8);transition:opacity .22s,transform .3s cubic-bezier(.3,1.4,.4,1),background .15s,color .15s;transition-delay:calc(var(--i,0)*24ms)}
.open .seg{opacity:1;transform:none}
.seg:hover{background:rgba(255,255,255,.09);color:#F4F7F2}
.seg.on{background:rgba(243,226,58,.18);color:#FFFBE0;box-shadow:inset 0 0 0 1px rgba(243,226,58,.5)}
.seg img,.seg .fi{width:18px;height:18px;border-radius:6px;flex:0 0 auto}
.seg .fi{display:grid;place-items:center;background:rgba(255,255,255,.13);font-size:10px;font-style:normal;color:#fff}
.seg span{overflow:hidden;text-overflow:ellipsis}
.st{cursor:default;color:#F4F7F2;padding:0 12px 0 7px}.st:hover{background:none}
.st small{color:rgba(244,247,242,.6);font-size:11px;margin-left:2px}
.ring{width:22px;height:22px}.ring circle{fill:none;stroke-width:3}.ring .b{stroke:rgba(255,255,255,.14)}.ring .f{stroke:#F3E23A;stroke-linecap:round;transition:stroke-dashoffset .5s}
.btn{width:34px;padding:0;justify-content:center;color:#F4F7F2;background:rgba(255,255,255,.08)}
.btn.x{background:#F3E23A;color:#1A1A08}
.btn svg{width:16px;height:16px}
@media (prefers-reduced-motion:reduce){*{transition:none!important}}`;

function build() {
  const host = document.createElement('lemon-menu');
  host.setAttribute('popover', 'manual');
  host.style.cssText = 'all:initial;position:fixed;z-index:2147483647;inset:0 0 auto 0;margin:0;padding:0;border:0;background:transparent;overflow:visible;width:100vw;height:64px;pointer-events:none;color-scheme:dark';
  const root = host.attachShadow({mode:'closed'});
  root.innerHTML = `<style>${CSS}</style><div class="r"><div class="wing l"><div class="tabs"></div><div class="sb"><i></i></div></div>
<div class="core" title="Lemon">${LEMON}<i class="half l">${SLICE}</i><i class="half rr">${SLICE}</i></div>
<div class="wing rt"><div class="seg st" style="--i:0" title="Lemon RAM and CPU"><svg class="ring" viewBox="0 0 22 22"><circle class="b" cx="11" cy="11" r="8.5"/><circle class="f" cx="11" cy="11" r="8.5" stroke-dasharray="53.4" stroke-dashoffset="53.4" transform="rotate(-90 11 11)"/></svg><b class="ram">-</b><small class="cpu"></small></div>
<div class="seg st" style="--i:1" title="Blocked"><svg viewBox="0 0 24 24" width="17" height="17"><path d="M12 3l7.5 2.8v5.6c0 4.6-3.2 8-7.5 9.6-4.3-1.6-7.5-5-7.5-9.6V5.8z" fill="none" stroke="#F3E23A" stroke-width="2.1" stroke-linejoin="round"/></svg><b class="sh">0</b></div>
<div class="seg btn nt" style="--i:2" title="New tab"><svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/></svg></div>
<div class="seg btn x ex" style="--i:3" title="Exit full screen (Esc)"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5"/></svg></div></div></div>`;
  const r = root.querySelector('.r'), q = s => root.querySelector(s);
  const setOpen = v => { const was = open; open = v; r.classList.toggle('open', v); clearTimeout(closeT); if (v && !was) { tabsKey = ''; shownKey = ''; render(); } };
  q('.core').addEventListener('mouseenter', () => setOpen(true));
  q('.core').addEventListener('click', () => setOpen(!open));
  r.addEventListener('mouseleave', () => { clearTimeout(closeT); closeT = setTimeout(() => setOpen(false), 650); });
  r.addEventListener('mouseenter', () => clearTimeout(closeT));
  q('.ex').addEventListener('click', () => up({a:'exit'}));
  q('.nt').addEventListener('click', () => up({a:'newtab'}));
  const tb = q('.tabs'), sb = q('.sb'), th = q('.sb i'), wl = q('.wing.l');
  // a thin lemon scroll bar under the tabs, only when they do not fit
  const sync = () => {
    const max = tb.scrollWidth - tb.clientWidth, ov = max > 1;
    wl.classList.toggle('ov', ov);
    if (!ov) { tb.style.setProperty('--fl', 1); tb.style.setProperty('--fr', 1); return; }
    const W = sb.clientWidth, tw = Math.max(22, W * tb.clientWidth / tb.scrollWidth);
    th.style.width = tw + 'px'; th.style.transform = `translateX(${(W - tw) * tb.scrollLeft / max}px)`;
    tb.style.setProperty('--fl', tb.scrollLeft > 2 ? 0 : 1); tb.style.setProperty('--fr', tb.scrollLeft < max - 2 ? 0 : 1);
  };
  tb.addEventListener('scroll', sync, {passive:true});
  tb.addEventListener('wheel', e => { tb.scrollLeft += e.deltaY + e.deltaX; e.preventDefault(); }, {passive:false});
  const seek = e => { const b = sb.getBoundingClientRect(), tw = th.offsetWidth; tb.scrollLeft = (e.clientX - b.left - tw / 2) / Math.max(1, b.width - tw) * (tb.scrollWidth - tb.clientWidth); };
  sb.addEventListener('pointerdown', e => { sb.setPointerCapture(e.pointerId); seek(e); e.preventDefault(); });
  sb.addEventListener('pointermove', e => { if (sb.hasPointerCapture(e.pointerId)) seek(e); });
  // out of the way: the lemon fades out when the pointer rests
  const wake = () => { r.classList.remove('idle'); clearTimeout(idle); idle = setTimeout(() => { if (!open) r.classList.add('idle'); }, 2500); };
  addEventListener('mousemove', wake, {passive:true, capture:true});
  wake();
  return {host, r, q, setOpen, sync};
}

const mb = v => v >= 1024 ? (v / 1024).toFixed(2) + ' GB' : Math.round(v) + ' MB';
let shownKey = '', tabsKey = '';
function render() {
  if (!mine()) { shownKey = ''; tabsKey = ''; if (built) { try { built.host.hidePopover(); } catch (e) {} built.host.remove(); built.setOpen(false); } return; }
  if (!built) built = build();
  const {host, q} = built;
  const f0 = document.fullscreenElement, key = JSON.stringify([data.ram, data.cpu, data.blocked]) + (f0 ? f0.tagName + f0.className : '') + host.isConnected;
  if (key === shownKey && tabsKey === (open ? JSON.stringify(data.tabs) : tabsKey)) return;
  const placed = shownKey && host.isConnected; shownKey = key;
  // inside the full-screen element when it can hold children (players
  // full-screen a box around the video): drawn and clicked like its own
  // controls. A bare <video> cannot, so then the top layer.
  const f = document.fullscreenElement;
  const box = f && !/^(VIDEO|IFRAME|FRAME|IMG|CANVAS|EMBED|OBJECT)$/.test(f.tagName) ? f : null;
  if (box) { try { if (host.matches(':popover-open')) host.hidePopover(); } catch (e) {} if (host.parentNode !== box || host !== box.lastElementChild) box.appendChild(host); }
  else if (!placed || host.parentNode !== document.documentElement) { document.documentElement.appendChild(host); try { if (host.matches(':popover-open')) host.hidePopover(); host.showPopover(); } catch (e) {} }
  q('.ram').textContent = data.ram ? mb(data.ram) : '-';
  q('.cpu').textContent = data.cpu != null ? data.cpu + '%' : '';
  q('.f').style.strokeDashoffset = String(53.4 * (1 - Math.min(1, (data.ram || 0) / 4096)));
  q('.sh').textContent = String(data.blocked || 0);
  // the tab list is built only while the lemon is open
  if (!open) return;
  const tk = JSON.stringify(data.tabs); if (tk === tabsKey) return; tabsKey = tk;
  const tabs = data.tabs || [];
  q('.tabs').replaceChildren(...tabs.map((x, i) => { const el = document.createElement('div'); el.className = 'seg' + (x.active ? ' on' : ''); el.style.setProperty('--i', String(Math.min(12, tabs.length - 1 - i)));
    const fi = () => { const f = document.createElement('i'); f.className = 'fi'; f.textContent = (x.title || '?').trim()[0] || '?'; return f; };
    if (x.icon) { const im = document.createElement('img'); im.src = x.icon; im.onerror = () => im.replaceWith(fi()); el.appendChild(im); } else el.appendChild(fi());
    const sp = document.createElement('span'); sp.textContent = x.title || 'New tab'; el.appendChild(sp); el.title = x.title || '';
    el.addEventListener('click', () => { if (!x.active) up({a:'tab', id:x.id}); });
    return el; }));
  const act = q('.seg.on'), tb = q('.tabs');
  if (act) tb.scrollLeft = Math.max(0, act.offsetLeft - tb.offsetLeft - (tb.clientWidth - act.offsetWidth) / 2);
  requestAnimationFrame(built.sync);
}
if (window === window.top) setTimeout(() => up({a:'ready'}), 0);
})()"##;


/// Runs at document start in every frame, before the page's own scripts.
/// A new window or tab may only open right after a real click on a link or
/// a button of the site; pop-unders (a click anywhere on the page or on the
/// player opening an ad site), blank windows filled in later, links clicked
/// by scripts and invisible full-page ad links are stopped. `__OFF__` is
/// replaced with the sites where the guard stays out.
const POPUP_JS: &str = r#"(()=>{
try { if (window.__lpg) return; Object.defineProperty(window, '__lpg', {value:1}); } catch (e) { return; }
const OFF = __OFF__;
const BADMAP = __BAD__;
const site = h => { h = String(h || '').toLowerCase().replace(/^www\./, ''); const p = h.split('.'); if (p.length <= 2 || /^\d+$/.test(p[p.length - 1])) return h;
  const sl = p[p.length - 2]; return (sl.length <= 3 && ['co','com','net','org','ac','gov','edu','or','ne','go'].includes(sl)) ? p.slice(-3).join('.') : p.slice(-2).join('.'); };
let topHost = location.hostname;
try { const a = location.ancestorOrigins; if (a && a.length) topHost = new URL(a[a.length - 1]).hostname; } catch (e) {}
const TOP = site(topHost), HERE = site(location.hostname);
if (OFF.some(s => site(s) === TOP)) return;
// 0.4.1: never touch captcha and bot-check frames (Cloudflare Turnstile,
// hCaptcha, reCAPTCHA). They test that the browser's own functions are
// untouched; a patched window.open or Function.toString can make them run
// their checks again and again.
if (/(^|\.)(challenges\.cloudflare\.com|hcaptcha\.com|recaptcha\.net|arkoselabs\.com|funcaptcha\.com)$/.test(location.hostname)
  || (/(^|\.)google\.com$/.test(location.hostname) && location.pathname.startsWith('/recaptcha'))) return;
const SIGNIN = /(^|\.)(google\.com|youtube\.com|facebook\.com|apple\.com|microsoftonline\.com|live\.com|microsoft\.com|github\.com|twitter\.com|x\.com|discord\.com|paypal\.com|stripe\.com|telegram\.org|t\.me|linkedin\.com|whatsapp\.com|reddit\.com|pinterest\.com)$/;
const mine = h => { const s = site(h); return s === HERE || s === TOP; };
const httpish = u => u.protocol === 'http:' || u.protocol === 'https:';
let last = {t:0, a:null, b:false, el:null, x:0, y:0};
const cover = el => { try { const cs = getComputedStyle(el); if (+cs.opacity < 0.15 || cs.visibility === 'hidden') return true;
  const r = el.getBoundingClientRect(), vw = innerWidth, vh = innerHeight;
  const w = Math.max(0, Math.min(r.right, vw) - Math.max(r.left, 0)), h = Math.max(0, Math.min(r.bottom, vh) - Math.max(r.top, 0));
  return w * h > 0.5 * vw * vh; } catch (e) { return false; } };
// which script asked: the first address in the call stack (for diagnostics)
const caller = () => { try { for (const l of String(new Error().stack || '').split('\n').slice(2)) { const m = l.match(/(https?:\/\/[^\s)]+?):\d+:\d+/); if (m) return m[1].slice(0, 200); } } catch (e) {} return ''; };
const report = (u, r) => { try { (window.top || window).postMessage({__lemonPop:1, u:String(u), r:r || '', h:location.hostname, s:caller()}, '*'); } catch (e) {} };
try { (window.top || window).postMessage({__lemonPop:2, h:location.hostname}, '*'); } catch (e) {}
// An invisible layer over a player that opens an ad on every click is made
// click-through, and the click goes on to what is under it (play, seek...).
// Overridden functions still look native to the page's own checks.
const natives = new WeakMap(), fts = Function.prototype.toString;
const mask = (fn, orig) => { try { natives.set(fn, fts.call(orig)); } catch (e) {} return fn; };
Function.prototype.toString = mask(function () { return natives.has(this) ? natives.get(this) : fts.call(this); }, fts);
// Only an empty, see-through layer is made click-through. A player, its
// poster or its controls never are (that stopped videos in 0.3.1).
const emptyLayer = el => { try {
  if (!el || el === document.body || el === document.documentElement) return false;
  if (el.closest('video,audio,canvas') || el.querySelector('video,audio,canvas,img,svg,picture,button,input')) return false;
  if ((el.innerText || '').trim().length > 0) return false;
  const cs = getComputedStyle(el);
  const clearBg = cs.backgroundImage === 'none' && (/rgba\(.*,\s*0\)$/.test(cs.backgroundColor) || cs.backgroundColor === 'transparent');
  return +cs.opacity < 0.15 || clearBg; } catch (e) { return false; } };
// a stand-in window for blocked pop-ups: scripts that use what window.open
// returned keep running, so the player's own click handler finishes (uBO does the same)
const decoy = () => { const noop = () => {}; const loc = {href:'about:blank', assign:noop, replace:noop, reload:noop, toString:() => 'about:blank'};
  const d = {closed:false, opener:null, name:'', document:document.implementation.createHTMLDocument(''), location:loc,
    close() { this.closed = true; }, focus:noop, blur:noop, postMessage:noop, moveTo:noop, resizeTo:noop, addEventListener:noop, removeEventListener:noop};
  d.window = d; d.self = d; return d; };
let passing = false;
const passThrough = (el, x, y) => {
  if (passing || !emptyLayer(el)) return;
  passing = true; setTimeout(() => { passing = false; }, 0);
  try { el.style.setProperty('pointer-events', 'none', 'important'); } catch (e) { return; }
  const under = document.elementFromPoint(x, y);
  if (under && under !== el) { for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click'])
    try { under.dispatchEvent(new (t.startsWith('pointer') ? PointerEvent : MouseEvent)(t, {bubbles:true, cancelable:true, composed:true, clientX:x, clientY:y, view:window})); } catch (e) {} }
};
const BTN = 'button,[role=button],input[type=submit],input[type=button],input[type=image],summary,label';
const mark = (el, path) => { const a = path.find(n => n && n.tagName === 'A' && n.href) || null;
  const b = !!path.find(n => n && n.nodeType === 1 && n.matches && n.matches(BTN)); last = {t:Date.now(), a, b, el, x:last.x, y:last.y}; };
addEventListener('pointerdown', e => { if (e.isTrusted) { const p = e.composedPath ? e.composedPath() : [e.target]; mark(p[0], p); last.x = e.clientX; last.y = e.clientY; } }, true);
addEventListener('keydown', e => { if (e.isTrusted && (e.key === 'Enter' || e.key === ' ')) { const el = document.activeElement; if (el) { const p = []; for (let n = el; n; n = n.parentElement) p.push(n); mark(el, p); } } }, true);
const judge = url => {
  let u; try { u = new URL(url === undefined || url === null || url === '' ? 'about:blank' : String(url), location.href); } catch (e) { return false; }
  if (Date.now() - last.t > 1200) return false;
  if (!httpish(u)) return false;
  const s = site(u.hostname);
  if (last.a) { let ah = ''; try { ah = new URL(last.a.href, location.href).hostname; } catch (e) {}
    if (site(ah) === s && (mine(u.hostname) || !cover(last.a))) return true; }
  if (mine(u.hostname)) return !!(last.a || last.b) && !cover(last.el);
  return SIGNIN.test(u.hostname) && !!(last.a || last.b);
};
const realOpen = window.open;
const guarded = function (url) {
  if (judge(url)) { last.t = 0; return realOpen.apply(window, arguments); }
  const recent = Date.now() - last.t < 1200;
  report(url || 'about:blank', !recent ? 'no click' : (last.el && cover(last.el) && !last.a && !last.b) ? 'click on an invisible layer' : 'click opened another site');
  if (recent && last.el && !last.a && !last.b && cover(last.el)) passThrough(last.el, last.x, last.y);
  return decoy(); };
mask(guarded, realOpen);
const patch = w => { try { if (w && w.open !== guarded) Object.defineProperty(w, 'open', {get() { return guarded; }, set(v) {}, configurable:false}); } catch (e) {} };
patch(window);
// Ad sources the user blocked or Lemon learned: their scripts and frames are
// not created at all, inside any frame (this also removes the ads they draw
// over the player, and stops them pulling the player out of full screen).
// the newest list wins: Lemon adds one to open tabs when it learns a source
const curBad = () => { const m = window.__lemonBadMap || BADMAP; return [...(m[TOP] || []), ...(m['*'] || [])]; };
const isBad = (h, B) => B.some(d => h === d || h.endsWith('.' + d));
const badHost = u => { const B = curBad(); if (!B.length) return false; try { return isBad(new URL(String(u), location.href).hostname.replace(/^www\./, ''), B); } catch (e) { return false; } };
// was this call made by a blocked script (anywhere in the call stack)?
// 0.4.1: cheap first: the running <script> tag; the call stack (slow) only
// for callbacks, and at most 150 times a second per frame, so a player that
// inserts nodes all the time does not pay for a stack trace on each one.
// Within one task (a loop that inserts many nodes) the answer is kept.
let budT = 0, budN = 0, memo = null;
const badCaller = () => { if (memo !== null) return memo; const B = curBad(); if (!B.length) return false;
  const cs = document.currentScript; if (cs && cs.src) { try { return isBad(new URL(cs.src, location.href).hostname.replace(/^www\./, ''), B); } catch (e) {} }
  const t = Date.now(); if (t - budT > 1000) { budT = t; budN = 0; } if (++budN > 150) return false;
  let r = false;
  try { for (const m of String(new Error().stack || '').matchAll(/https?:\/\/([^\/\s):]+)/g)) if (isBad(m[1].replace(/^www\./, ''), B)) { r = true; break; } } catch (e) {}
  memo = r; queueMicrotask(() => { memo = null; }); return r; };
const noteBad = u => { try { (window.top || window).postMessage({__lemonPop:3, u:String(u).slice(0, 300), h:location.hostname}, '*'); } catch (e) {} };
for (const [C, prop] of [[HTMLScriptElement, 'src'], [HTMLIFrameElement, 'src']]) {
  const d = Object.getOwnPropertyDescriptor(C.prototype, prop); if (!d || !d.set) continue;
  const set = function (v) { if (badHost(v)) { noteBad(v); return; } return d.set.call(this, v); };
  Object.defineProperty(C.prototype, prop, {configurable:true, enumerable:d.enumerable, get:d.get, set:mask(set, d.set)});
}
// Whatever a blocked script still manages to run (loaded before Lemon knew
// it) cannot put anything on the page: its banners and "Free VPN" cards
// are simply not inserted.
for (const [P, name] of [[Node.prototype, 'appendChild'], [Node.prototype, 'insertBefore'], [Element.prototype, 'append'], [Element.prototype, 'prepend'], [Element.prototype, 'insertAdjacentElement'], [Element.prototype, 'after'], [Element.prototype, 'before']]) {
  const orig = P[name]; if (typeof orig !== 'function') continue;
  P[name] = mask(function () { const a0 = name === 'insertAdjacentElement' ? arguments[1] : arguments[0]; if (a0 && (a0.nodeType === 1 || a0.nodeType === 11) && badCaller()) { noteBad('dom:' + name); return name === 'appendChild' || name === 'insertBefore' ? arguments[0] : (name === 'insertAdjacentElement' ? null : undefined); } return orig.apply(this, arguments); }, orig);
}
{ const sa = Element.prototype.setAttribute;
  Element.prototype.setAttribute = mask(function (n, v) { if ((this instanceof HTMLScriptElement || this instanceof HTMLIFrameElement) && String(n).toLowerCase() === 'src' && badHost(v)) { noteBad(v); return; } return sa.call(this, n, v); }, sa); }
// frames added by script get the guard at once, so frames[0].open() is covered too
const patchFrames = n => { try { if (!n || n.nodeType !== 1) return;
  if (n.tagName === 'IFRAME' || n.tagName === 'FRAME') { patch(n.contentWindow); return; }
  if (!n.firstElementChild) return; const l = n.getElementsByTagName('iframe');
  for (let i = 0; i < l.length; i++) { try { patch(l[i].contentWindow); } catch (e) {} } } catch (e) {} };
// (frames[n].open right after adding a frame is caught by the engine-level check)
new MutationObserver(ms => { for (const m of ms) for (const n of m.addedNodes) patchFrames(n); }).observe(document, {childList:true, subtree:true});
for (const prop of ['contentWindow', 'contentDocument']) {
  const d = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, prop);
  if (d && d.get) { const g = function () { const v = d.get.call(this); try { patch(prop === 'contentWindow' ? v : v && v.defaultView); } catch (e) {} return v; };
    Object.defineProperty(HTMLIFrameElement.prototype, prop, {configurable:true, enumerable:d.enumerable, get:mask(g, d.get)}); }
}
const crossLink = a => { try { if (a.hasAttribute('download')) return null; const u = new URL(a.href, location.href); return httpish(u) && !mine(u.hostname) ? u : null; } catch (e) { return null; } };
const newWin = a => { const t = (a.target || '').toLowerCase(); return !!t && t !== '_self' && t !== '_top' && t !== '_parent'; };
addEventListener('click', e => {
  const p = e.composedPath ? e.composedPath() : [e.target];
  const a = p.find(n => n && n.tagName === 'A' && n.href); if (!a) return;
  const u = crossLink(a); if (!u) return;
  if (e.isTrusted ? cover(a) : newWin(a)) { e.preventDefault(); e.stopImmediatePropagation(); report(u.href, e.isTrusted ? 'invisible full-page link' : 'link clicked by a script');
    if (e.isTrusted) passThrough(a, e.clientX, e.clientY); }
}, true);
const aclick = HTMLAnchorElement.prototype.click;
HTMLAnchorElement.prototype.click = mask(function () { if (!this.isConnected || (newWin(this) && Date.now() - last.t > 1200)) { const u = crossLink(this); if (u) { report(u.href, 'link clicked by a script'); return; } } return aclick.call(this); }, aclick);
const disp = EventTarget.prototype.dispatchEvent;
EventTarget.prototype.dispatchEvent = mask(function (ev) { try { if (ev && ev.type === 'click' && this instanceof HTMLAnchorElement && !this.isConnected) { const u = crossLink(this); if (u) { report(u.href, 'link clicked by a script'); return false; } } } catch (e) {} return disp.call(this, ev); }, disp);
const fsubmit = HTMLFormElement.prototype.submit;
HTMLFormElement.prototype.submit = mask(function () { try { if (newWin(this) && Date.now() - last.t > 1200) { const u = new URL(this.action || location.href, location.href); if (httpish(u) && !mine(u.hostname)) { report(u.href, 'form sent to another site'); return; } } } catch (e) {} return fsubmit.call(this); }, fsubmit);
})();"#;

/// 0.4.10: inside an extension's toolbar popup. 0.4.11: its messages go
/// to the host on their own channel (UserEvent::PopupMsg), never as chrome
/// commands; 0.4.10 sent "popupSize" through the chrome's handler, which
/// closes the popup for every command it does not know, so the popup closed
/// the moment its page drew (Bitwarden: "opens and closes at once").
/// Also: Chrome's popup is not a tab; WebView2 runs it as one, so
/// chrome.tabs.query({active, currentWindow}) answered the popup itself.
/// The shim answers with the page tab the user was on (matched by address),
/// and tabs.getCurrent() gives undefined as in Chrome's popup.
const EXT_POPUP_JS: &str = r#"(()=>{if(location.protocol!=='chrome-extension:')return;
const A=__LEMON_ACTIVE__;
const send=o=>{try{window.chrome.webview.postMessage(JSON.stringify(o))}catch(e){}};
const t0=performance.now();
addEventListener('keydown',e=>{if(e.key==='Escape'&&!e.defaultPrevented)send({cmd:'closePopup',why:'esc'})});
window.close=()=>send({cmd:'closePopup',why:'window.close'});
let last='';const size=()=>{const d=document.documentElement,b=document.body;if(!b)return;
const w=Math.ceil(Math.max(b.scrollWidth,d.scrollWidth,b.offsetWidth,b.getBoundingClientRect().width)),h=Math.ceil(Math.max(b.scrollHeight,d.scrollHeight,b.offsetHeight,b.getBoundingClientRect().height));
const k=w+'x'+h;if(k!==last&&w>8&&h>8){last=k;send({cmd:'popupSize',w,h})}};
addEventListener('DOMContentLoaded',()=>{send({cmd:'popupReady',ms:Math.round(performance.now()-t0)});size();try{const r=new ResizeObserver(()=>requestAnimationFrame(size));r.observe(document.body);r.observe(document.documentElement)}catch(e){}});
addEventListener('load',size);let bt=0;
addEventListener('blur',()=>{clearTimeout(bt);bt=setTimeout(()=>{if(!document.hasFocus())send({cmd:'popupBlur'})},200)});
addEventListener('focus',()=>clearTimeout(bt));
try{const c=window.chrome,T=c&&c.tabs;if(T&&T.query&&A&&A.url){
 const oq=T.query.bind(T),og=T.getCurrent&&T.getCurrent.bind(T);
 const all=()=>new Promise(r=>{try{const x=oq({},v=>r(v||[]));if(x&&x.then)x.then(r,()=>r([]))}catch(e){r([])}});
 const me=new Promise(r=>{try{if(!og)return r(undefined);const x=og(t=>r(t&&t.id));if(x&&x.then)x.then(t=>r(t&&t.id),()=>r(undefined))}catch(e){r(undefined)}});
 const wantsActive=q=>q&&q.active===true&&!('url' in q)&&!('index' in q)&&!('windowId' in q&&q.windowId>=0);
 const pick=async q=>{const [l,m]=await Promise.all([all(),me]);const o=l.filter(t=>t.id!==m&&!/^chrome-extension:/.test(t.url||t.pendingUrl||''));
  let f=o.filter(t=>(t.url||t.pendingUrl)===A.url);if(!f.length)f=o.filter(t=>t.active);if(!f.length)return null;
  return [Object.assign({},f[0],{active:true,highlighted:true,selected:true})]};
 T.query=function(q,cb){const p=(async()=>{if(wantsActive(q)){const r=await pick(q);if(r)return r}return new Promise((res,rej)=>{try{const x=oq(q,v=>res(v));if(x&&x.then)x.then(res,rej)}catch(e){rej(e)}})})();
  if(typeof cb==='function'){p.then(v=>cb(v),()=>cb([]));return}return p};
 if(og)T.getCurrent=function(cb){if(typeof cb==='function'){setTimeout(()=>cb(undefined),0);return}return Promise.resolve(undefined)};
}}catch(e){}
})()"#;

#[derive(Debug)]
enum UserEvent {
    /// 0.4.5: commit level changed: (level, available, limit) bytes
    Commit(u8, u64, u64),
    /// 0.4.9: the memory guard acted or warns (memguard.rs)
    Guard(memguard::Ev),
    /// 0.4.9: engine processes for the guard: (pid, kind 0 browser 1 page
    /// 2 gpu 3 other, main-frame urls, a frame url for the log)
    GuardProcs(Vec<(u32, u8, Vec<String>, String)>),
    Ui(String),
    Content(u64, String),
    Title(u64, String),
    Load(u64, String, bool),
    /// (opener tab, url, bring to front)
    OpenTab(u64, String, bool),
    PopBlocked(String),
    /// a context-menu entry on a link: (tab, entry, url)
    LinkMenu(u64, String, String),
    Favicon(u64, String),
    /// page-text search result: (query number, tab, snippet or empty)
    TextHit(u64, u64, String),
    /// a tab a page opened became an ad: (tab, url)
    AdTab(u64, String),
    /// (tab, code, url, info) for the diagnostics log from engine callbacks
    Diag(u64, &'static str, String, String),
    AdblockReady(Vec<u8>),
    /// (pid, is_renderer, main-frame urls) for every engine process
    /// 0.4.13: (pid, kind 0 browser/1 page/2 gpu/3 other, main-frame urls, label)
    Procs(Vec<(u32, u8, Vec<String>, String)>),
    ExtAdded(Result<(String, String), String>, String),
    ExtList(Vec<(String, String, bool)>),
    /// 0.4.11: a message from an extension's toolbar popup (its own channel)
    PopupMsg(String),
    /// 0.4.10: Chrome Web Store install worker (download, unpack)
    Ext(webstore::Ev),
    /// 0.4.10: the engine started a .crx download in a tab: (tab, uri, mime)
    CrxSeen(u64, String, String),
    Dropped(Vec<PathBuf>),
    Toast(String),
    /// a page entered or left HTML full screen: (tab, on)
    PageFs(u64, bool),
    /// a tab's own page metrics from the engine: (tab, Performance.getMetrics json)
    TabPerf(u64, String),
    /// do something a moment later
    Later(&'static str),
    /// a tab's back/forward history changed
    Nav(u64),
    Update(update::Msg),
    /// the cached ad-block engine from the loader thread: (engine and stale,
    /// lists changed, ms)
    EngineLoaded(Box<Opaque<Option<(adblock::Engine, bool)>>>, bool, u64),
    /// history and usage samples from the loader thread
    DataLoaded(Box<Opaque<(store::History, telemetry::Store)>>, u64),
    /// performance report: engine processes with their frames
    PerfProcs(Vec<perf::ProcRow>),
    /// performance report: (tab, json of the page's frames)
    PerfTab(u64, String),
    /// 0.4.2: the hang watchdog's ping
    Ping,
    /// 0.4.2: a tab's page has content (DOMContentLoaded): it may be shown
    Painted(u64),
    /// 0.4.2: an engine process failed: (view id, 0 = the chrome; kind,
    /// reason, exit code, process description, origins of its frames)
    ProcFailed(u64, i32, i32, i32, String, String),
    /// 0.4.2: a download event for the log, and a toast when there is one
    Download(u64, String, Option<String>),
    /// 0.4.6: a streamed export's writer or mover thread reports
    Zs(stream::Ev),
    /// 0.4.3: a download started, moved on or changed state
    #[cfg(windows)]
    Dl(winx::DlMsg),
    /// 0.4.3: a tab's zoom changed: (tab, factor)
    Zoom(u64, f64),
    /// 0.4.3: site permissions (origin, kind, state); None = not supported
    Perms(Option<Vec<(String, i32, i32)>>),
    /// 0.4.3: browsing data cleared (ok)
    Cleared(bool),
    /// 0.4.3: a link or file handed over by another Lemon start
    OpenExternal(String),
    /// 0.4.4: free space (level, json, log line) from the checker thread
    Space(u8, serde_json::Value, String),
    /// 0.4.4: Settings › Storage sizes, or (freed bytes) after Clear cache
    Storage(serde_json::Value),
    CacheMeasured(u64, bool),
}

/// Carries a value without Debug through UserEvent.
pub struct Opaque<T>(pub T);
impl<T> std::fmt::Debug for Opaque<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("..")
    }
}

#[derive(PartialEq, Clone, Copy)]
enum TabState {
    Live,
    Frozen,
    Discarded,
}

struct Tab {
    id: u64,
    url: String,
    title: String,
    pinned: bool,
    loading: bool,
    view: Option<WebView>,
    frozen: bool,
    hidden_since: Instant,
    /// shared with the request filter so it knows the page a request comes from
    page_url: Rc<RefCell<String>>,
    favicon: String,
    hooks: Rc<TabHooks>,
    /// the memory target is Low (hidden a while); back to Normal when shown
    low: bool,
    /// TrySuspend refused (page busy, media...): next try not before this
    suspend_retry: Option<Instant>,
    /// 0.4.8: unix ms the tab was last in front (opened, selected or left)
    seen: u64,
    /// 0.4.8: the user's #tags
    tags: Vec<String>,
}

/// Shared with the tab's engine callbacks.
#[derive(Default)]
pub struct TabHooks {
    /// unix ms until which this tab (opened by a page) is watched: if it
    /// turns into an ad in that time it is closed
    pub watch_until: Cell<u64>,
    /// unix ms of the last pop-up this tab was allowed to open
    pub last_popup: Cell<u64>,
    /// (url, user initiated, source frame url) of new-window requests, read
    /// by wry's handler which runs a moment later
    pub pending_new: RefCell<Vec<(String, bool, String)>>,
    /// result of the last TrySuspend: 0 waiting / none, 1 suspended, -1 refused
    pub suspend: Cell<i8>,
    /// 0.4.2: the page has drawn something, so its view may be shown (until
    /// then it waits off screen, instead of a white rectangle)
    pub painted: Cell<bool>,
    /// 0.4.2: renderer failures of this tab: (count in the last minute, unix ms of the first)
    pub crashes: Cell<(u32, u64)>,
    /// 0.4.2: RENDER_PROCESS_UNRESPONSIVE events in a row
    pub unresponsive: Cell<u32>,
    /// 0.4.9: the memory guard ended this hidden tab's page: the view is
    /// kept (closing it while the engine is starved blocked the window's
    /// thread) and loads again when the tab is picked
    pub dead: Cell<bool>,
    /// 0.4.9: the last session ended out of memory on this tab's site: it
    /// is not loaded until the user asks (no crash loop at start)
    pub hold: Cell<bool>,
    /// 0.4.9: ms since start when this tab's view was built (startup log)
    pub built: Cell<u64>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Tab {
    fn state(&self) -> TabState {
        if self.hooks.dead.get() || self.hooks.hold.get() {
            return TabState::Discarded;
        }
        match (&self.view, self.frozen) {
            (None, _) => TabState::Discarded,
            (Some(_), true) => TabState::Frozen,
            _ => TabState::Live,
        }
    }
}

struct App {
    /// 0.4.4: started after an engine crash or with the disk critically low:
    /// window shown early, first page built after the chrome is ready
    recovering: bool,
    chrome_ready: bool,
    /// 0.4.4: free space level (0 fine, 1 low, 2 critical) and its details
    space_level: u8,
    space_json: serde_json::Value,
    /// the highest level a toast was shown for (reset when it gets better)
    space_warned: u8,
    /// 0.4.5: commit level from lean.rs (0 fine .. 3 critical)
    commit_level: u8,
    /// 0.4.5: the lean-mode toast was shown this session
    commit_warned: bool,
    last_space_check: Instant,
    /// engine cache size before "Clear cache"
    cache_before: Option<u64>,
    window: Window,
    ui: WebView,
    #[cfg(windows)]
    env: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
    _ctx: WebContext,
    proxy: EventLoopProxy<UserEvent>,
    tabs: Vec<Tab>,
    active: usize,
    /// right-hand tab in split view
    split: Option<u64>,
    last_active: Option<u64>,
    next_id: u64,
    settings: Settings,
    engine: Rc<RefCell<Option<adblock::Engine>>>,
    adblock_on: Rc<blocker::Gate>,
    idm_on: Rc<Cell<bool>>,
    blocked: Rc<Cell<u64>>,
    /// None in a second window: the first window's bridge serves both
    bridge: Option<proxy::Bridge>,
    bridge_port: u16,
    overlay: bool,
    popup: Option<WebView>,
    /// 0.4.10: extension popup's right edge and top (logical px)
    popup_at: (f64, f64),
    /// 0.4.11: which extension, opened when, its last size (logical px)
    popup_id: String,
    popup_since: Instant,
    popup_size: (f64, f64),
    /// 0.4.11: the last time a popup was closed and for whom (a second
    /// click on its button closes it instead of opening it again)
    popup_closed: (String, Instant),
    /// 0.4.11: floating panels drawn by the chrome page above the pages
    /// (logical px rects); empty = none
    float_rects: Vec<(f64, f64, f64, f64)>,
    /// the chrome view is raised above the pages and clipped to a region
    float_raised: bool,
    /// 0.4.13: width of the docked side panel (0 = none) and its side
    dock_w: f64,
    dock_left: bool,
    /// open/close animation of a floating panel: the region follows the
    /// panel's scale (start, from, ms)
    float_anim: Option<(Instant, (f64, f64, f64, f64), u64)>,
    extensions: Vec<crx::ExtInfo>,
    store: telemetry::Store,
    #[cfg(windows)]
    cpu: telemetry::proc::CpuMeter,
    /// 0.4.13: last sample's per-process rows (Task Manager's Memory column)
    proc_rows: Vec<telemetry::ProcRow>,
    /// 0.4.13: commit (private bytes) of the same processes, MB
    commit_mb: f64,
    /// 0.4.14: layout() re-entrancy guard
    in_layout: bool,
    layout_again: bool,
    layout_nest_logged: bool,
    last_sample: Instant,
    monitor_range: u64,
    monitor_open: bool,
    dirty: bool,
    last_content_key: Instant,
    /// the usage card under the toolbar is open; its height pushes pages down
    stats_open: bool,
    stats_h: f64,
    /// measuring how much a just-closed tab gave back
    freed: Option<FreedProbe>,

    // ---- 0.3.0
    profile: store::Profile,
    /// the profile has a password and it has not been typed yet
    locked: bool,
    /// tabs waiting for the profile to be unlocked
    pending: Option<Session>,
    /// bookmarks and history were unlocked in this window
    private_open: bool,
    bad_tries: u32,
    try_after: Instant,
    bookmarks: store::Bookmarks,
    history: store::History,
    /// another window of this profile owns the proxy bridge
    secondary: bool,
    /// lets windows opened from here skip the password
    token: String,
    /// main window closed while other windows of the profile were open
    closing: bool,
    /// bottom of the chrome as the UI measured it (page area starts here)
    chrome_y: f64,
    settings_mtime: Option<std::time::SystemTime>,
    last_pop_toast: Instant,
    /// where the next background tab from the same opener goes
    bg_run: Option<(u64, usize)>,
    external_apply: bool,
    diag: Rc<diag::Diag>,
    /// "mica" or "blur": the Windows 10 blur shows windows behind Lemon
    material: &'static str,
    /// third-party hosts inside the element picked last (offered for blocking)
    pick_hosts: Vec<String>,
    /// 0.4.7: "Who's using Lemon?" is shown; the session waits in `pending`
    picking: bool,
    /// 0.4.8: this profile's tagged pages (read the first time they are needed)
    tagged: Option<tags::TagStore>,
    tags_dirty: bool,
    /// 0.4.8: unix ms until which the password-locked Tagged section stays open
    tags_open_until: u64,
    /// 0.4.8: what this window last wrote for the other windows' tab search
    wintabs_sig: u64,
    wintabs_due: Cell<bool>,
    /// 0.4.7: when the Settings tab was asked for (for its [settings] line)
    settab_t0: Option<(Instant, bool)>,
    diag_open: bool,
    /// the tab being opened now was asked for by a page
    opening_popup: bool,
    learn_counts: std::collections::HashMap<String, u32>,
    /// full screen: Some(true) for a video's own full screen, Some(false) for F11
    fs: Option<bool>,
    fs_exit_at: Option<Instant>,
    fs_last: RefCell<String>,
    /// the right page of a split being closed stays over its half until the
    /// left page has painted there: (tab, its rect)
    split_closing: Option<(u64, Rect)>,
    /// per tab: (main-thread task seconds, timestamp seconds, JS heap MB, CPU %)
    perf: std::collections::HashMap<u64, (f64, f64, f64, f64)>,
    perf_on: std::collections::HashSet<u64>,

    // ---- 0.4.0
    /// recently closed tabs, newest last: (url, title, icon, index)
    closed: Vec<settings::ClosedTab>,
    /// the tab menu: a small page drawn above the tabs' pages
    menu: Option<WebView>,
    menu_seq: u64,
    menu_open: bool,
    menu_used: Instant,
    /// sites muted from the tab menu (this session)
    muted_sites: std::collections::HashSet<String>,
    upd: Option<update::Release>,
    upd_file: Option<PathBuf>,
    upd_busy: bool,
    upd_memo: update::Memo,
    just_updated: bool,

    // ---- 0.4.1
    /// the cached ad-block engine is still being read: tab pages wait
    engine_wait: bool,
    /// the window has been shown (after the chrome's first paint)
    shown: bool,
    /// history and usage samples arrived from the loader thread
    data_loaded: bool,
    last_hist_save: Instant,
    /// the Chromium switches the engine started with (for the report)
    engine_args: String,
    /// 0.4.10: the engine was started with extensions on (attempt 0)
    ext_engine: bool,
    /// 0.4.10: store / .crx installs in progress, by extension id
    ext_jobs: std::collections::HashMap<String, extui::ExtJob>,
    /// 0.4.10: the install dialog shows this job
    ext_ask: Option<String>,
    perf_run: Option<perf::Run>,
    /// address-bar suggestions: a small page drawn under the address bar
    omni: Option<WebView>,
    omni_open: bool,
    omni_used: Instant,
    omni_seq: u64,
    omni_rows_now: Vec<omni::Row>,
    first_load_logged: bool,
    close_t0: Option<Instant>,
    // ---- 0.4.2
    win_build: u32,
    /// the cached ad-block engine is in (or failed): pages may load
    engine_done: bool,
    /// the window is shown with the chrome drawn: pages may be created
    ui_ready: bool,
    /// chrome page liveness: last ping sent / last pong received
    ui_ping: Instant,
    ui_pong: Instant,
    ui_hang_logged: bool,
    ui_reloads: u32,
    last_power_check: Instant,
    gpu_fails: Vec<Instant>,
    /// the finished performance report waiting for Copy / Save:
    /// (file name, text without titles, text with titles)
    perf_preview: Option<(String, String, String)>,
    // ---- 0.4.3
    downloads: Vec<browse::Dl>,
    /// 0.4.6: page-built exports being streamed to disk
    streams: Vec<stream::Stream>,
    /// 0.4.9: commit free when the last export started (for the 3 s probe)
    zs_free_at_start: u64,
    /// 0.4.9: the memory banner is up
    mem_banner: bool,
    /// 0.4.9: the visible page was last asked to trim
    last_trim: Option<Instant>,
    /// 0.4.9: when the window's thread last asked for a process map
    last_guard_query: Instant,
    /// 0.4.9: commit has been fine since (dead views are closed then)
    calm_since: Option<Instant>,
    /// 0.4.9: blocked-request count in the last tick's state push
    tick_blocked: u64,
    /// 0.4.9: the running clear is Lemon's own cache-cap clear (no toast)
    cache_auto_clear: bool,
    /// zoom Lemon itself just set on a tab (its echo is not a user choice)
    zoom_expect: std::collections::HashMap<u64, f64>,
    /// the site whose zoom a tab's view has now
    zoom_site: std::collections::HashMap<u64, String>,
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(t0) = self.close_t0 {
            phase("shutdown", "process ending", t0.elapsed().as_millis() as u64);
        }
    }
}

struct FreedProbe {
    /// total MB in the last sample before the close
    before_mb: f64,
    /// what the closed tab was charged with in that sample
    est_mb: f64,
    title: String,
    at: Instant,
    queried: bool,
}

fn idm_path() -> Option<PathBuf> {
    [
        r"C:\Program Files (x86)\Internet Download Manager\IDMan.exe",
        r"C:\Program Files\Internet Download Manager\IDMan.exe",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static PHASES: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());

/// Milliseconds since Lemon started.
pub fn since_start() -> u64 {
    T0.get().map(|t| t.elapsed().as_millis() as u64).unwrap_or(0)
}

/// One timed step of starting (ms since the process began) or closing (ms
/// since the X was pressed): written to lemon.log as "[startup] name 123 ms"
/// and kept for the performance report.
pub fn phase(kind: &str, name: &str, ms: u64) {
    log(&format!("[{kind}] {name} {ms} ms"));
    if let Ok(mut p) = PHASES.lock() {
        if p.len() < 200 {
            p.push((format!("{kind}: {name}"), ms));
        }
    }
}

pub fn phases() -> Vec<(String, u64)> {
    PHASES.lock().map(|p| p.clone()).unwrap_or_default()
}

/// Append a line to lemon.log in the profile's data folder (kept small).
/// 0.4.9: lines go to a writer thread. Opening and appending to the log
/// on the window's thread while the disk was 97% busy and Windows was
/// paging (his low-memory moments) added to the 8-24 s hangs; now the
/// caller only formats the line. Lemon flushes before it ends, and the
/// crash filter writes synchronously (log_sync).
pub fn log(line: &str) {
    let text = format!("[{}] {}", telemetry::now(), forensics::scrub(line));
    if !logq::start() {
        logq::write(&[text]);
        return;
    }
    logq::push(text);
}

/// Write a line now, with everything still queued (crash filter, exits).
pub fn log_sync(line: &str) {
    let text = format!("[{}] {}", telemetry::now(), forensics::scrub(line));
    let mut lines = logq::take(50);
    lines.push(text);
    logq::write(&lines);
}

/// Wait (at most `ms`) until queued log lines are on disk.
pub fn log_flush(ms: u64) {
    logq::flush(ms);
}

mod logq {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};
    static Q: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static CV: Condvar = Condvar::new();
    static STARTED: AtomicBool = AtomicBool::new(false);
    static OK: AtomicBool = AtomicBool::new(false);
    static BUSY: AtomicUsize = AtomicUsize::new(0);

    /// The writer thread runs (started on first use).
    pub fn start() -> bool {
        if !STARTED.swap(true, Ordering::AcqRel) {
            let ok = std::thread::Builder::new()
                .name("lemon-log".into())
                .spawn(|| loop {
                    let batch = {
                        let Ok(mut q) = Q.lock() else { return };
                        while q.is_empty() {
                            q = match CV.wait(q) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        BUSY.store(1, Ordering::Release);
                        std::mem::take(&mut *q)
                    };
                    write(&batch);
                    BUSY.store(0, Ordering::Release);
                })
                .is_ok();
            OK.store(ok, Ordering::Release);
        }
        OK.load(Ordering::Acquire)
    }

    pub fn push(line: String) {
        if let Ok(mut q) = Q.lock() {
            if q.len() < 4000 {
                q.push(line);
            }
        }
        CV.notify_one();
    }

    /// Queued lines, waiting at most `ms` for the queue's lock.
    pub fn take(ms: u64) -> Vec<String> {
        let t = std::time::Instant::now();
        loop {
            if let Ok(mut q) = Q.try_lock() {
                return std::mem::take(&mut *q);
            }
            if t.elapsed().as_millis() as u64 >= ms {
                return vec![];
            }
            std::thread::yield_now();
        }
    }

    pub fn flush(ms: u64) {
        let t = std::time::Instant::now();
        while t.elapsed().as_millis() < ms as u128 {
            let empty = Q.try_lock().map(|q| q.is_empty()).unwrap_or(false);
            if empty && BUSY.load(Ordering::Acquire) == 0 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub fn write(lines: &[String]) {
        use std::io::Write;
        if lines.is_empty() {
            return;
        }
        let path = crate::settings::data_dir().join("lemon.log");
        if std::fs::metadata(&path).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
            let _ = std::fs::remove_file(&path);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let mut buf = String::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
            for l in lines {
                buf.push_str(l);
                buf.push('\n');
            }
            let _ = f.write_all(buf.as_bytes());
        }
    }
}

/// A visible error instead of the window just vanishing.
fn fatal(msg: &str) {
    // 0.4.14: written at once (the async writer may never get to run)
    log_sync(&format!("FATAL: {msg}"));
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text = windows_core::HSTRING::from(format!(
            "لیمو نتوانست ادامه دهد. جزئیات در فایل lemon.log است.\nLemon could not continue.\n\n{msg}\n\nlemon.log:\n{}",
            settings::data_dir().display()
        ));
        MessageBoxW(None, &text, windows_core::w!("Lemon"), MB_OK | MB_ICONERROR);
    }
}

/// 0.4.14: the message a crashed Lemon leaves (shown by a new process).
fn crash_message(code: &str, place: &str) {
    let what = match code {
        "0xC00000FD" => "stack overflow / سرریز پشته",
        "0xC0000005" => "access violation / دسترسی نامعتبر به حافظه",
        "0xC0000409" => "Lemon stopped itself (fast fail) / توقف اضطراری",
        _ => "native crash / خطای داخلی",
    };
    log_sync(&format!("[crash] message shown for {code} ({what}) at {place}"));
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND};
        let text = windows_core::HSTRING::from(format!(
            "لیمو بسته شد ({code}).\nلطفاً فایل lemon.log را بفرستید:\n{dir}\n\nLemon closed unexpectedly: {what}\n{code} at {place}\nPlease send lemon.log from:\n{dir}",
            dir = settings::data_dir().display()
        ));
        MessageBoxW(None, &text, windows_core::w!("Lemon"), MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
    }
    #[cfg(not(windows))]
    let _ = (what, place);
}

/// Logs native crashes (access violations and the like) with their code,
/// so a silent close leaves a trace in lemon.log.
///
/// 0.4.9: his 0.4.7 log had "NATIVE CRASH code=0xE0000008 at
/// 0x7FF8E9965369" three times, always with Windows' commit nearly gone.
/// This filter only sees exceptions of lemon.exe's own process, so the
/// failure was inside lemon.exe. 0xE0000008 is Chromium's out-of-memory
/// exception code (base::win::kOomExceptionCode, raised by
/// base::TerminateBecauseOutOfMemory through RaiseException), and the same
/// address every time, in the 0x7FF8... range where Windows maps its system
/// DLLs, is the return address inside KERNELBASE!RaiseException (the
/// well-known "RaiseException+0x69"), not the code that failed. Lemon's own
/// Rust allocations abort differently (0xC0000409), so the raiser is the
/// WebView2 runtime code that runs inside the host process
/// (EmbeddedBrowserWebView.dll from the runtime folder, a Chromium build
/// with its own allocator), failing a commit while the page's processes
/// had drained Windows' commit. Now the filter names the modules on the
/// failing thread's stack (file names and offsets only), gives the
/// emergency reserve back, notes the suspect host, and for 0xE0000008 starts
/// a new Lemon (lean engine, that tab asleep) before this one ends, instead
/// of leaving the user with a vanished window.
#[cfg(windows)]
mod win_crash {
    use windows::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, RtlCaptureStackBackTrace, SetUnhandledExceptionFilter,
    };
    use std::sync::atomic::{AtomicBool, Ordering};

    static IN_FILTER: AtomicBool = AtomicBool::new(false);

    /// "file.dll+0x1234" for an address (no folders: they hold user names).
    pub fn module_of(addr: usize) -> String {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW};
        // FROM_ADDRESS | UNCHANGED_REFCOUNT
        const FLAGS: u32 = 0x4 | 0x2;
        unsafe {
            let mut m = HMODULE::default();
            if addr == 0 || GetModuleHandleExW(FLAGS, windows_core::PCWSTR(addr as *const u16), &mut m).is_err() {
                return format!("?+0x{addr:X}");
            }
            let mut buf = [0u16; 300];
            let n = GetModuleFileNameW(Some(m), &mut buf) as usize;
            let full = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
            let name = full.rsplit(['\\', '/']).next().unwrap_or("?").to_string();
            format!("{name}+0x{:X}", addr.wrapping_sub(m.0 as usize))
        }
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        unsafe {
            if IN_FILTER.swap(true, Ordering::AcqRel) {
                return 0;
            }
            let (code, addr) = info
                .as_ref()
                .and_then(|i| i.ExceptionRecord.as_ref())
                .map(|r| (r.ExceptionCode.0 as u32, r.ExceptionAddress as usize))
                .unwrap_or((0, 0));
            let oom = code == 0xE000_0008;
            // first give the emergency reserve back: the lines below need
            // a little memory, and so does the new Lemon
            let freed = crate::memguard::release_ballast();
            let mut frames = [std::ptr::null_mut(); 40];
            let n = RtlCaptureStackBackTrace(0, &mut frames, None) as usize;
            let mut stack: Vec<String> = vec![];
            let mut culprit = String::new();
            for f in frames.iter().take(n) {
                let m = module_of(*f as usize);
                let name = m.split('+').next().unwrap_or("").to_ascii_lowercase();
                // skip this filter and Windows' exception dispatch
                if name == "lemon.exe" && stack.is_empty() && culprit.is_empty() {
                    continue;
                }
                if culprit.is_empty() && !matches!(name.as_str(), "kernelbase.dll" | "ntdll.dll" | "kernel32.dll" | "lemon.exe") {
                    culprit = m.split('+').next().unwrap_or("").to_string();
                }
                if stack.len() < 14 && stack.last() != Some(&m) {
                    stack.push(m);
                }
            }
            let (free, _) = crate::lean::commit_now();
            crate::log_sync(&format!(
                "NATIVE CRASH code=0x{code:08X} at 0x{addr:X} = {}; commit free {} MB; stack: {}",
                module_of(addr),
                if free == u64::MAX { 0 } else { free / 1_048_576 },
                stack.join(" < ")
            ));
            if !oom {
                // 0.4.14: no silent close. A small new lemon.exe shows a
                // Persian/English message with the code and where the log
                // is. Started from a fresh thread: after a stack overflow
                // (0xC00000FD, 0.4.13) this thread has almost no stack left.
                let code_s = format!("0x{code:08X}");
                let place = module_of(addr);
                let t = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || {
                    if let Ok(exe) = std::env::current_exe() {
                        let _ = std::process::Command::new(exe)
                            .arg("--crashed")
                            .arg(code_s)
                            .arg(place)
                            .arg("--profile")
                            .arg(crate::settings::profile_id())
                            .spawn();
                    }
                    crate::log_flush(500);
                });
                if let Ok(t) = t {
                    let _ = t.join();
                }
                return 1; // EXCEPTION_EXECUTE_HANDLER: end now; the message is shown by the new process
            }
            let host = crate::memguard::suspect_host();
            crate::log_sync(&format!(
                "[memory] lemon.exe ran out of memory inside {} (WebView2 code running in Lemon's own process; Chromium out-of-memory exception); emergency reserve given back: {} MB; busiest page: {}",
                if culprit.is_empty() { "an engine component" } else { culprit.as_str() },
                freed / 1_048_576,
                if host.is_empty() { "?" } else { host.as_str() }
            ));
            crate::memguard::write_marker("lemon", &host);
            // a new Lemon, unless this one is itself a restart that failed
            // within a minute
            let again = std::env::args().any(|a| a == "--after-crash") && crate::since_start() < 60_000;
            if !again {
                if let Ok(exe) = std::env::current_exe() {
                    let ok = std::process::Command::new(exe)
                        .arg("--lean")
                        .arg("--after-crash")
                        .arg(std::process::id().to_string())
                        .arg("--profile")
                        .arg(crate::settings::profile_id())
                        .spawn()
                        .is_ok();
                    crate::log_sync(if ok { "[memory] started a new Lemon (lean engine, that tab asleep)" } else { "[memory] could not start a new Lemon" });
                }
            }
            1 // EXCEPTION_EXECUTE_HANDLER: end now (no Windows error dialog)
        }
    }
    pub fn install() {
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
    }
}

/// A WebView2 Fixed Version runtime in a "webview2" folder next to
/// lemon.exe is used instead of the one installed in Windows. The path is
/// found from lemon.exe itself, so the whole Lemon folder can move to any
/// drive. Without the folder Lemon uses the installed runtime as before.
fn use_bundled_runtime() {
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("webview2"))) else { return };
    let has = |d: &std::path::Path| d.join("msedgewebview2.exe").is_file();
    let found = if has(&dir) {
        Some(dir.clone())
    } else {
        std::fs::read_dir(&dir).ok().and_then(|rd| {
            rd.flatten().map(|e| e.path()).filter(|p| has(p)).max()
        })
    };
    match found {
        Some(f) => {
            // SAFETY: called at start-up before any other thread reads the environment
            unsafe { std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", &f) };
            log(&format!("using WebView2 from {}", f.display()));
        }
        None if dir.exists() => log(&format!("{} has no msedgewebview2.exe; using the installed WebView2", dir.display())),
        None => {}
    }
}

fn main() {
    let _ = T0.set(Instant::now());
    #[cfg(windows)]
    win_crash::install();
    std::panic::set_hook(Box::new(|info| {
        fatal(&format!("Lemon stopped: {info}"));
    }));
    // lemon.exe [--profile ID] [--new-window URL] [--unlock TOKEN]
    let argv: Vec<String> = std::env::args().collect();
    let arg = |name: &str| argv.iter().position(|a| a == name).and_then(|i| argv.get(i + 1)).cloned();
    // 0.4.4: the data folder first (portable: next to lemon.exe), with a
    // pending or first-start move, before anything is read or logged
    storage::init(&argv);
    let profiles = store::load_profiles();
    // 0.4.7: without --profile, the profile set as default starts (and takes
    // links from other apps); before, always the first in the list
    let pprefs = store::profile_prefs();
    let default_id = store::default_profile_id(&profiles, &pprefs);
    let given = arg("--profile").and_then(|id| profiles.iter().find(|p| p.id == id).cloned());
    // the picker only for a plain start: no profile, link, window or restart
    let picking = given.is_none()
        && pprefs.picker_on(profiles.len())
        && browse::external_arg(&argv).is_none()
        && !argv.iter().any(|a| matches!(a.as_str(), "--new-window" | "--after-update" | "--after-crash" | "--lean" | "--move-data"));
    let profile = given
        .or_else(|| profiles.iter().find(|p| p.id == default_id).cloned())
        .unwrap_or_else(|| profiles[0].clone());
    settings::set_profile(&profile.id);
    // 0.4.14: lemon.exe --crashed <code> <where>: started by the crash
    // filter of a Lemon that just ended; only shows why, then ends
    if let Some(code) = arg("--crashed") {
        let place = argv.iter().position(|a| a == "--crashed").and_then(|i| argv.get(i + 2)).cloned().unwrap_or_default();
        crash_message(&code, &place);
        return;
    }
    // 0.4.12: "Sign in for SimpMusic" (--simpmusic-signin / lemon://simpmusic-signin)
    // is its own small process: own window, own temporary engine profile, own
    // proxy bridge. Nothing below (session, single-instance hand-off) runs.
    if let Some(pairing) = simpsign::invocation(&argv) {
        use_bundled_runtime();
        simpsign::run(pairing, Settings::load());
        log_flush(1500);
        return;
    }
    log(&format!("start v{} profile {}", env!("CARGO_PKG_VERSION"), profile.id));
    // 0.4.12: lemon:// for this user, so SimpMusic can find lemon.exe (background, reg.exe)
    #[cfg(windows)]
    let _ = std::thread::Builder::new().name("lemon-protocol".into()).spawn(simpsign::register_protocol);
    storage::flush_early();
    phase("startup", "profiles read", since_start());
    // 0.4.4: free disk on the system drive (page file) and the data drive,
    // and free commit, at every start
    let space0 = storage::space();
    log(&format!("[startup] {}", space0.summary()));
    let recovering = argv.iter().any(|a| a == "--after-crash") || space0.level() >= 2;
    // 0.4.2: the wait for the previous Lemon (after an update or an engine
    // crash) is its own step. In 0.4.1 it sat inside "settings and session
    // read" (1093 ms in the first report, 800 ms of it a fixed sleep) and
    // was logged into the default profile's lemon.log.
    let t_wait = Instant::now();
    let just_updated = update::after_update(&argv);
    if argv.iter().any(|a| a == "--after-update" || a == "--after-crash") {
        phase("startup", &format!("waited for the previous Lemon to end ({} ms)", t_wait.elapsed().as_millis()), since_start());
    }
    use_bundled_runtime();
    let t_read = Instant::now();
    let size_of = |n: &str| std::fs::metadata(settings::data_dir().join(n)).map(|m| m.len()).unwrap_or(0);
    let settings = Settings::load();
    let session = Session::load();
    // 0.4.13: how old the restored session is and what wrote it last
    if session.saved_ms > 0 {
        log(&format!(
            "[session] {} tabs to restore, written {} s before this start ({})",
            session.tabs.len(),
            now_ms().saturating_sub(session.saved_ms) / 1000,
            if session.saved_why.is_empty() { "?" } else { session.saved_why.as_str() }
        ));
    }
    let new_window_url = arg("--new-window");
    phase(
        "startup",
        &format!(
            "settings and session read ({} ms; settings {} KB, session {} KB, {} tabs)",
            t_read.elapsed().as_millis(),
            size_of("settings.json") / 1024,
            size_of("session.json") / 1024,
            session.tabs.len()
        ),
        since_start(),
    );
    let win_build = forensics::windows_build();

    // A profile that is already open: join it as another window, with its
    // engine switches and its proxy bridge.
    let joined = store::read_live_instance();
    // 0.4.3: a link or file from another app (Lemon as the default browser)
    // goes to the running Lemon of this profile as a new tab
    let external = browse::external_arg(&argv);
    if let (Some(url), Some(inst)) = (&external, &joined) {
        if arg("--new-window").is_none() && browse::send_to_running(url) {
            #[cfg(windows)]
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(inst.pid);
            }
            log("handed a link to the running Lemon");
            return;
        }
    }
    let secondary = joined.is_some();
    let (bridge, bridge_port) = match &joined {
        Some(i) => (None, i.port),
        // the proxy bridge has to exist before the engine starts
        None => match proxy::Bridge::start(settings.proxy.clone()) {
            Ok(b) => {
                let port = b.port;
                (Some(b), port)
            }
            Err(e) => {
                fatal(&format!("Could not start the proxy bridge: {e}"));
                return;
            }
        },
    };
    let unlocked_by_token = joined
        .as_ref()
        .is_some_and(|i| !i.token.is_empty() && arg("--unlock").as_deref() == Some(i.token.as_str()));
    let token = joined.as_ref().map(|i| i.token.clone()).unwrap_or_else(|| store::random_hex(16));

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // 0.4.3: the cached ad-block engine is read while the window and the
    // engine start (before: after the chrome view), so the first page view
    // can be built right after the chrome view instead of after the window
    // shows (first tab at 3606 ms in his 0.4.2 report, 870 ms after the window)
    let (engine_tx, engine_rx) = std::sync::mpsc::channel::<(Option<(adblock::Engine, bool)>, bool, u64)>();
    {
        let lists = settings.filter_lists.clone();
        let _ = std::thread::Builder::new().stack_size(64 * 1024 * 1024).spawn(move || {
            let t = Instant::now();
            // also rebuild when a list failed last time (0.3.1 lost EasyList to a
            // certificate problem)
            let lists_changed = blocker::lists_changed(&lists) || blocker::last_status().lists.iter().any(|l| !l.ok);
            let cached = blocker::load_cached();
            let _ = engine_tx.send((cached, lists_changed, t.elapsed().as_millis() as u64));
        });
    }

    let title = if profile.id == "default" { "Lemon".to_string() } else { format!("Lemon - {}", profile.name) };
    let window = WindowBuilder::new()
        .with_title(title)
        // 0.4.1: the window appears only once the chrome has drawn itself
        // (see "ready"), not as an empty frame while the engine starts
        .with_visible(false)
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(560.0, 360.0))
        // 0.4.2: on Windows 10 the chrome is opaque anyway (html.mat-blur),
        // so the window is no longer transparent and gets no DWM blur
        .with_transparent(win_build == 0 || win_build >= 22000)
        .with_theme(Some(tao::window::Theme::Dark))
        .with_window_icon(
            tao::window::Icon::from_rgba(include_bytes!("../assets/icon64.rgba").to_vec(), 64, 64).ok(),
        )
        .build(&event_loop)
        .expect("window");
    let material = apply_material(&window, &settings, win_build);
    phase("startup", &format!("window created (hidden; material {material}, Windows build {win_build})"), since_start());
    // 0.4.4: after an engine crash (or with the disk/commit critically low)
    // the window shows at once, in the theme colour, titled "recovering".
    // In his 0.4.3 log the restart after the out-of-memory crash took 40 s
    // with the window hidden: engine 9.2 s, then the first tab's view built
    // before the event loop ran, so "chrome ready" waited ~30 s and the
    // window only appeared from the fallback timer.
    if recovering {
        window.set_background_color(Some(theme_solid(&settings.theme)));
        window.set_title("Lemon · recovering… · در حال بازیابی…");
        window.set_visible(true);
        phase("startup", "window shown early (recovering)", since_start());
    }
    let t_env = Instant::now();

    // ---- the chrome is one transparent WebView under the page views
    let folder = |attempt: u32| {
        settings::data_dir().join(if attempt == 0 { "profile".to_string() } else { format!("profile{attempt}") })
    };
    let first_attempt = joined.as_ref().map(|i| i.attempt.min(2)).unwrap_or(0);
    let mut ctx = WebContext::new(Some(folder(first_attempt)));
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    let full_args = joined.as_ref().map(|i| i.args.clone()).unwrap_or_else(|| settings.browser_args(bridge_port));
    let safe_args = format!("--proxy-server=socks5://127.0.0.1:{bridge_port}");
    // Try the full setup first. Older WebView2 runtimes (common on Windows 10
    // machines that do not get Edge updates) fail when extensions are
    // switched on, so retry without them, then with no extra flags at all.
    // A second window repeats exactly what the first one ended up with.
    let mut ui = None;
    let mut used = (0u32, String::new());
    let last_attempt = if secondary { first_attempt } else { 2 };
    for attempt in first_attempt..=last_attempt {
        let p = proxy.clone();
        let p_drop = proxy.clone();
        let ui_builder = WebViewBuilder::new_with_web_context(&mut ctx)
            .with_html(ui_html())
            .with_transparent(material == "mica")
            .with_background_color(theme_solid(&settings.theme))
            .with_devtools(cfg!(debug_assertions))
            .with_bounds(rect(0.0, 0.0, size.width, size.height))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            // .crx files and extension folders dropped on the chrome
            .with_drag_drop_handler(move |ev| {
                if let DragDropEvent::Drop { paths, .. } = ev {
                    let _ = p_drop.send_event(UserEvent::Dropped(paths));
                }
                true
            })
            .with_ipc_handler(move |req| {
                let _ = p.send_event(UserEvent::Ui(req.body().clone()));
            });
        #[cfg(windows)]
        let ui_builder = {
            use wry::WebViewBuilderExtWindows;
            let b = ui_builder
                .with_browser_accelerator_keys(false)
                .with_default_context_menus(false);
            let b = if attempt < 2 {
                b.with_additional_browser_args(full_args.clone())
            } else {
                b.with_additional_browser_args(safe_args.clone())
            };
            // 0.4.10: extensions are loaded by win::sync_extensions after the
            // start (wry's extensions_path re-added every folder at each start,
            // which switched disabled extensions back on)
            if attempt == 0 {
                b.with_browser_extensions_enabled(true)
            } else {
                b
            }
        };
        match ui_builder.build_as_child(&window) {
            Ok(v) => {
                log(&format!("engine started (attempt {attempt})"));
                phase(
                    "startup",
                    &format!("WebView2 engine + chrome view created ({} ms)", t_env.elapsed().as_millis()),
                    since_start(),
                );
                #[cfg(windows)]
                let _ = win::frame_infos_safe();
                ui = Some(v);
                used = (attempt, if attempt < 2 { full_args.clone() } else { safe_args.clone() });
                break;
            }
            Err(e) => {
                log(&format!("engine start failed (attempt {attempt}): {e}"));
                // a different extensions setting needs a fresh profile folder
                ctx = WebContext::new(Some(folder(attempt + 1)));
            }
        }
    }
    let Some(ui) = ui else {
        if secondary {
            fatal("Could not open another window of this profile. Close Lemon and open it again.");
            return;
        }
        fatal(
            "Microsoft Edge WebView2 Runtime is missing or too old.\n\n\
             Install the Evergreen Runtime from\n\
             https://developer.microsoft.com/microsoft-edge/webview2/\n\
             then open Lemon again.",
        );
        #[cfg(windows)]
        let _ = std::process::Command::new("explorer")
            .arg("https://developer.microsoft.com/microsoft-edge/webview2/")
            .spawn();
        return;
    };

    #[cfg(windows)]
    let env = {
        use wry::WebViewExtWindows;
        ui.environment()
    };
    if secondary {
        store::register_window();
    } else {
        store::write_instance(&store::Instance {
            pid: std::process::id(),
            port: bridge_port,
            token: token.clone(),
            args: used.1.clone(),
            attempt: used.0,
        });
    }

    // ---- ad blocker. 0.4.1: the cached engine (several MB) is read and
    // decoded on a worker thread; before this it ran on the window's thread
    // and held up the first paint. The first page waits for it (at most 2.5 s)
    // so it is still blocked from its first request.
    let engine: Rc<RefCell<Option<adblock::Engine>>> = Rc::new(RefCell::new(None));
    // history and the usage monitor's 24 h of samples are read off the
    // window's thread as well
    {
        let p = proxy.clone();
        std::thread::spawn(move || {
            let t = Instant::now();
            let h = store::History::load();
            let st = telemetry::Store::load();
            let _ = p.send_event(UserEvent::DataLoaded(Box::new(Opaque((h, st))), t.elapsed().as_millis() as u64));
        });
    }

    let adblock_on = Rc::new(blocker::Gate::new(
        settings.adblock,
        &settings.adblock_allow,
        settings.block_popups,
        &settings.popup_allow,
    ));
    let locked = profile.has_password() && !unlocked_by_token;
    let idm_on = Rc::new(Cell::new(settings.idm));
    let mut app = App {
        window,
        ui,
        #[cfg(windows)]
        env,
        _ctx: ctx,
        proxy,
        tabs: Vec::new(),
        active: 0,
        split: None,
        last_active: None,
        next_id: 1,
        settings,
        engine,
        adblock_on,
        idm_on,
        blocked: Rc::new(Cell::new(0)),
        bridge,
        bridge_port,
        overlay: false,
        popup: None,
        popup_at: (0.0, 0.0),
        popup_id: String::new(),
        popup_since: Instant::now(),
        popup_size: (380.0, 520.0),
        popup_closed: (String::new(), Instant::now()),
        float_rects: Vec::new(),
        float_raised: false,
        dock_w: 0.0,
        dock_left: false,
        float_anim: None,
        extensions: crx::load_registry(),
        store: telemetry::Store { samples: vec![] },
        #[cfg(windows)]
        cpu: Default::default(),
        proc_rows: vec![],
        commit_mb: 0.0,
        in_layout: false,
        layout_again: false,
        layout_nest_logged: false,
        last_sample: Instant::now(),
        monitor_range: 3600,
        monitor_open: false,
        dirty: false,
        last_content_key: Instant::now() - Duration::from_secs(5),
        stats_open: false,
        stats_h: 0.0,
        freed: None,
        private_open: !profile.lock_private || unlocked_by_token,
        profile,
        locked,
        pending: None,
        bad_tries: 0,
        try_after: Instant::now(),
        bookmarks: {
            let t = Instant::now();
            let b = store::Bookmarks::load();
            phase("startup", &format!("bookmarks read ({} ms)", t.elapsed().as_millis()), since_start());
            b
        },
        history: store::History::default(),
        secondary,
        token,
        closing: false,
        chrome_y: 0.0,
        settings_mtime: std::fs::metadata(settings::data_dir().join("settings.json")).and_then(|m| m.modified()).ok(),
        last_pop_toast: Instant::now() - Duration::from_secs(60),
        bg_run: None,
        external_apply: false,
        diag: Rc::new(diag::Diag::new()),
        material,
        pick_hosts: vec![],
        tagged: None,
        tags_dirty: false,
        tags_open_until: 0,
        wintabs_sig: 0,
        wintabs_due: Cell::new(false),
        picking: picking && !secondary,
        settab_t0: None,
        diag_open: false,
        opening_popup: false,
        learn_counts: std::collections::HashMap::new(),
        fs: None,
        fs_exit_at: None,
        fs_last: RefCell::new(String::new()),
        split_closing: None,
        perf: Default::default(),
        perf_on: Default::default(),
        closed: vec![],
        menu: None,
        menu_seq: 0,
        menu_open: false,
        menu_used: Instant::now(),
        muted_sites: Default::default(),
        upd: None,
        upd_file: None,
        upd_busy: false,
        upd_memo: update::Memo::load(),
        just_updated,
        engine_wait: true,
        shown: false,
        data_loaded: false,
        last_hist_save: Instant::now(),
        engine_args: String::new(),
        ext_engine: false,
        ext_jobs: std::collections::HashMap::new(),
        ext_ask: None,
        perf_run: None,
        omni: None,
        omni_open: false,
        omni_used: Instant::now(),
        omni_seq: 0,
        omni_rows_now: vec![],
        first_load_logged: false,
        close_t0: None,
        win_build,
        engine_done: false,
        ui_ready: false,
        ui_ping: Instant::now(),
        ui_pong: Instant::now(),
        ui_hang_logged: false,
        ui_reloads: 0,
        last_power_check: Instant::now(),
        gpu_fails: vec![],
        perf_preview: None,
        downloads: browse::load_downloads(),
        streams: Vec::new(),
        zs_free_at_start: 0,
        mem_banner: false,
        last_trim: None,
        last_guard_query: Instant::now() - Duration::from_secs(60),
        calm_since: None,
        tick_blocked: 0,
        cache_auto_clear: false,
        zoom_expect: Default::default(),
        zoom_site: Default::default(),
        recovering,
        chrome_ready: false,
        space_level: space0.level(),
        space_json: space0.json(),
        space_warned: 0,
        commit_level: 0,
        commit_warned: false,
        last_space_check: Instant::now(),
        cache_before: None,
    };
    if recovering {
        app.shown = true;
    }
    #[cfg(windows)]
    win::attach_process_failed(&app.ui, 0, app.proxy.clone());
    forensics::LAST_PONG.store(since_start().max(1), Ordering::Relaxed);
    forensics::start_watchdog(app.proxy.clone());
    // 0.4.9: the memory guard (replaces the 0.4.5 watcher): per-process
    // limits, fast commit polling, hidden pages ended off this thread
    memguard::configure(&app.settings);
    #[cfg(windows)]
    memguard::set_browser_pid(win::browser_pid(&app.ui));
    memguard::start(app.proxy.clone());
    app.adblock_on.set_custom_all(&app.settings.custom_hide, &app.settings.custom_block, &app.settings.auto_block);
    *app.diag.engine.borrow_mut() = "loading the cached engine".into();
    app.engine_args = used.1.clone();
    app.ext_engine = used.0 == 0;
    app.later("engine_wait", 2500);
    app.later("show", 3000);

    // ---- restore the session lazily: only the active tab gets a renderer.
    // A second window starts with just the page it was opened for.
    let session = if secondary {
        Session::default()
    } else if app.settings.startup == "home" {
        Session { closed: session.closed, ..Default::default() }
    } else {
        session
    };
    let first = new_window_url.or_else(|| secondary.then(|| app.settings.home_url.clone()));
    let session = match first {
        Some(url) if secondary => Session {
            tabs: vec![SavedTab { url, ..Default::default() }],
            active: 0,
            ..Default::default()
        },
        _ => session,
    };
    if app.locked || app.picking {
        app.pending = Some(session);
        if app.picking {
            log("[profiles] picker shown at start");
        }
    } else {
        app.restore(session);
    }
    if !secondary {
        if let Some(url) = external {
            app.open_external(url);
        }
        browse::watch_inbox(app.proxy.clone());
    }
    #[cfg(windows)]
    {
        winx::set_autofill(&app.ui, app.settings.password_autosave, app.settings.autofill);
        winx::seed_ids(app.downloads.iter().map(|d| d.id).max().unwrap_or(0) + 1);
        winx::set_fa(app.ui_fa());
    }
    app.dl_apply_folder();
    // the engine cache (usually read in ~30 ms while the engine started)
    let waited = since_start();
    match engine_rx.recv_timeout(Duration::from_millis(2500u64.saturating_sub(waited).max(50))) {
        Ok((cached, changed, ms)) => app.on_engine_loaded(cached, changed, ms),
        Err(_) => {
            let p = app.proxy.clone();
            std::thread::spawn(move || {
                if let Ok((cached, changed, ms)) = engine_rx.recv() {
                    let _ = p.send_event(UserEvent::EngineLoaded(Box::new(Opaque(cached)), changed, ms));
                }
            });
        }
    }
    app.layout();
    app.sync_extensions();
    // 0.4.11: extension updates (only the first window of a profile)
    if !secondary {
        app.later("ext_update", 90_000);
    }
    if !app.recovering {
        app.auto_update_check();
    }
    storage::set_report_dir(&app.settings.download_dir);
    // 0.4.4: the cache limit is checked off the window's thread; a cache
    // past twice its limit is deleted at the next start
    if !secondary {
        let limit = app.settings.cache_mb;
        let p = app.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(20));
            let (size, parts) = storage::check_cache_limit(limit);
            let over = limit > 0 && size > limit as u64 * 1_048_576;
            log(&format!(
                "[storage] engine cache {} MB (limit {} MB){}{}",
                size / 1_048_576,
                limit,
                if parts.is_empty() { String::new() } else { format!(": {parts}") },
                if over { " -> over the cap: moved aside at the next start" } else { "" }
            ));
            // 0.4.9: far over the cap: the HTTP cache is also cleared now
            // through the engine (asynchronous, only when memory is fine)
            if limit > 0 && size > limit as u64 * 1_048_576 * 3 / 2 {
                let _ = p.send_event(UserEvent::Later("cache_over"));
            }
        });
    }

    // 0.4.9: the tick has its own deadline. Before, every event set the
    // wait to "now + 5 s", and the hang watchdog's ping (every 2 s since
    // 0.4.2) and the commit watcher kept pushing it back, so tick() almost
    // never ran: no tab sleeping or discarding (the lean 90 s discard
    // included), no periodic session save, no chrome liveness check.
    let mut next_tick = Instant::now() + TICK;
    event_loop.run(move |event, _, control_flow| {
        let now = Instant::now();
        if now >= next_tick {
            next_tick = now + TICK;
            if app.tick() {
                log_flush(300);
                *control_flow = ControlFlow::Exit;
                return;
            }
        }
        *control_flow = ControlFlow::WaitUntil(next_tick);
        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {}
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    if app.on_close() {
                        log_flush(300);
                        *control_flow = ControlFlow::Exit;
                    }
                }
                WindowEvent::Focused(true) => app.wintabs_focus_check(),
                WindowEvent::Resized(size) => {
                    app.omni_hide();
                    if size.width == 0 || size.height == 0 {
                        app.on_minimized();
                    } else {
                        app.layout();
                        app.note_resized();
                    }
                }
                WindowEvent::ScaleFactorChanged { .. } => app.layout(),
                _ => {}
            },
            Event::UserEvent(ev) => app.on_user_event(ev),
            _ => {}
        }
    });
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(x, y).into(),
        size: LogicalSize::new(w.max(1.0), h.max(1.0)).into(),
    }
}

/// Windows 11: Mica (drawn by the compositor, almost free).
/// Windows 10: DWM blur behind. Acrylic is skipped on 10 because it lags
/// while the window is dragged.
/// The window material. 0.4.2: Windows 10 gets none ("solid"): its chrome
/// was already drawn opaque over the DWM blur since 0.3.1, so the blur was
/// work for the GPU that never showed. Windows 11 keeps Mica, and with
/// glass_auto turns it off on battery or battery saver.
fn apply_material(window: &Window, s: &Settings, win_build: u32) -> &'static str {
    #[cfg(windows)]
    {
        let dark = !s.theme.ends_with("light");
        let win11 = win_build == 0 || win_build >= 22000;
        let (battery, saver) = forensics::power();
        let want_glass = win11 && !(s.glass_auto && (battery || saver));
        if want_glass && window_vibrancy::apply_mica(window, Some(dark)).is_ok() {
            return "mica";
        }
        let _ = window_vibrancy::clear_mica(window);
        "solid"
    }
    #[cfg(not(windows))]
    {
        let _ = (window, s, win_build);
        "mica"
    }
}

/// 0.4.8: a page view's canvas once its page has drawn: white, like
/// Chrome's and Edge's default page background (what shows wherever a page
/// sets no background of its own). Sites with a dark mode still get it
/// through prefers-color-scheme, which follows Windows as in Chrome.
pub const PAGE_CANVAS: (u8, u8, u8, u8) = (255, 255, 255, 255);

/// The theme's solid colour (ui.html --solid): what a page view shows
/// before its page draws, instead of WebView2's default white.
pub fn theme_solid(theme: &str) -> (u8, u8, u8, u8) {
    match theme {
        "mojito-light" => (0xF1, 0xF8, 0xEC, 255),
        "noir" => (0x0B, 0x0B, 0x12, 255),
        "glass-dark" => (0x1C, 0x1C, 0x26, 255),
        "glass-light" => (0xEE, 0xF0, 0xF6, 255),
        "royal" => (0x09, 0x0C, 0x1A, 255),
        "mojito" => (0x0E, 0x1A, 0x13, 255),
        _ => (0x0B, 0x0B, 0x12, 255),
    }
}

fn ui_html() -> String {
    UI_HTML.replace("/*__COMBO_JS__*/", keys::COMBO_JS)
}

/// Turn what was typed in the address bar into a URL. Script and file
/// schemes are refused so nothing typed there can run code.
fn to_url(input: &str, search: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    for bad in ["javascript:", "vbscript:", "data:", "file:"] {
        if lower.starts_with(bad) {
            return None;
        }
    }
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("about:")
    {
        return Some(s.to_string());
    }
    // 0.4.7: Lemon's own pages (lemon://settings, lemon://settings/downloads)
    if lower.starts_with("lemon://") || lower.starts_with("edge://settings") || lower.starts_with("chrome://settings") {
        return Some(settab::canonical(&lower));
    }
    let looks_like_host = !s.contains(' ')
        && (s.contains('.') || lower.starts_with("localhost"))
        && !s.ends_with('.');
    if looks_like_host {
        return Some(format!("https://{s}"));
    }
    Some(search.replace("%s", &percent_encode(s)))
}

/// Why a new window is stopped, or None to open it as a tab.
fn popup_verdict(
    gate: &blocker::Gate,
    engine: &RefCell<Option<adblock::Engine>>,
    url: &str,
    page: &str,
    user: bool,
    frame: &str,
) -> Option<&'static str> {
    if !gate.popups_for(page) {
        return None;
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Some("POP_BLANK");
    }
    if gate.user_blocked(url, page) {
        return Some("POP_USER");
    }
    // like Chrome's own pop-up blocker: no click, no window
    if !user {
        return Some("POP_NOGESTURE");
    }
    let listed = engine.borrow().as_ref().is_some_and(|e| {
        ["popup", "document", "subdocument"].iter().any(|k| blocker::should_block(e, url, page, k))
    });
    if listed {
        return Some("POP_LIST");
    }
    // A frame of another site (an ad, or a video player like DoodStream)
    // may open its own site ("Watch on YouTube") or the page's, nothing else.
    if !frame.is_empty() {
        let (fs, ps, us) = (blocker::site_key(frame), blocker::site_key(page), blocker::site_key(url));
        let same = |a: &str, b: &str| a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}"));
        if !same(&fs, &ps) && !same(&us, &fs) && !same(&us, &ps) {
            return Some("POP_3P_FRAME");
        }
    }
    None
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl App {
    fn later(&self, what: &'static str, ms: u64) {
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let _ = p.send_event(UserEvent::Later(what));
        });
    }

    fn on_later(&mut self, what: &'static str) {
        if what == "unsplit" && self.split_closing.take().is_some() {
            self.layout();
        }
        if what == "engine_wait" && self.engine_wait {
            log("adblock: cache still loading after 2.5 s; opening pages anyway");
            self.end_engine_wait();
        }
        if what.starts_with("tags_") {
            self.tags_on_later(what);
        }
        if what == "float_tick" {
            if let Some((t0, _, ms)) = self.float_anim {
                if t0.elapsed().as_millis() as u64 >= ms {
                    self.float_anim = None;
                }
                self.apply_float();
            }
        }
        // 0.4.11: extension updates once a day (first look 90 s after start)
        if what == "ext_update" {
            if self.settings.ext_auto_update && self.ext_engine && now_ms().saturating_sub(self.settings.ext_update_at) > 20 * 3600 * 1000 {
                self.ext_check_updates(false);
            }
            self.later("ext_update", 6 * 3600 * 1000);
        }
        if what == "wintabs" {
            self.wintabs_write();
        }
        if what == "show_now" {
            self.show_window("chrome ready");
        }
        // 0.4.2: the first page is created only after the window is on
        // screen with its chrome drawn (0.4.1 built it first, which held the
        // window back ~600 ms and showed its white surface)
        if what == "open_pages" {
            self.ui_ready = true;
            self.maybe_open_pages();
        }
        if what == "paint_fallback" {
            let mut changed = false;
            for t in &self.tabs {
                if t.view.is_some() && !t.hooks.painted.get() {
                    t.hooks.painted.set(true);
                    if let Some(v) = &t.view {
                        let _ = v.set_background_color(PAGE_CANVAS);
                    }
                    changed = true;
                }
            }
            if changed {
                self.layout();
            }
        }
        if what == "gpu_kick" {
            self.gpu_kick();
        }
        if what == "open_pages_recover" {
            self.ui_ready = true;
            self.end_engine_wait();
        }
        if what == "space_now" {
            self.check_space(true);
        }
        if what == "recover_done" && self.recovering {
            self.end_recovering();
        }
        if what == "show" {
            self.show_window("fallback timer (chrome did not report ready)");
        }
        if what == "omni_gc" && !self.omni_open && self.omni_used.elapsed() >= Duration::from_secs(55) {
            self.omni = None;
        }
        if what == "perf" {
            self.perf_step();
        }
        if what == "cache_over" {
            self.cache_over();
        }
        if what == "zs_probe" {
            self.zs_probe();
        }
        if what == "trim_back" {
            self.trim_back();
        }
        if what == "guard_query" {
            self.guard_query_now();
        }
        if what == "zs_sweep" {
            self.zs_sweep();
        }
        // the tab menu's page is kept for a quick second use, then freed
        if what == "menu_gc" && !self.menu_open && self.menu_used.elapsed() >= Duration::from_secs(55) {
            self.menu = None;
        }
    }

    /// Chrome's own per-page numbers (Performance.getMetrics): main-thread
    /// busy time and JS heap. They work on every WebView2 runtime.
    fn on_tab_perf(&mut self, id: u64, json: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return };
        let get = |n: &str| {
            v["metrics"].as_array().and_then(|a| a.iter().find(|m| m["name"] == n)).and_then(|m| m["value"].as_f64())
        };
        // 0.4.2: page-level numbers for the performance report
        if let Some(r) = self.perf_run.as_mut() {
            let mut m = serde_json::Map::new();
            for k in ["Nodes", "Frames", "Documents", "JSHeapUsedSize", "JSHeapTotalSize", "JSEventListeners", "LayoutCount", "RecalcStyleCount"] {
                if let Some(x) = get(k) {
                    m.insert(k.into(), serde_json::json!(x));
                }
            }
            r.tab_metrics.insert(id, serde_json::Value::Object(m));
        }
        let (Some(task), Some(ts)) = (get("TaskDuration"), get("Timestamp")) else { return };
        let heap = get("JSHeapTotalSize").unwrap_or(0.0) / 1_048_576.0;
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
        let cpu = match self.perf.get(&id) {
            Some(&(t0, s0, _, _)) if ts > s0 && task >= t0 => ((task - t0) / (ts - s0) * 100.0 / cores).clamp(0.0, 100.0),
            _ => 0.0,
        };
        self.perf.insert(id, (task, ts, heap, cpu));
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_id(&self) -> Option<u64> {
        self.tabs.get(self.active).map(|t| t.id)
    }

    fn logical_size(&self) -> (f64, f64) {
        let size = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
        (size.width, size.height)
    }

    /// Where pages are drawn; must match the chrome's CSS in ui.html.
    fn content_area(&self) -> (f64, f64, f64, f64) {
        let (w, h) = self.logical_size();
        if self.fs.is_some() {
            return (0.0, 0.0, w, h);
        }
        let compact = self.settings.compact;
        let (x, y) = if self.settings.tab_layout == "vertical" {
            (8.0 + 244.0 + 8.0, if compact { 44.0 } else { 52.0 })
        } else {
            (0.0, if compact { 72.0 } else { 92.0 })
        };
        // The UI reports where its chrome ends (toolbar, bookmarks bar and
        // the open usage card); the fixed numbers are only the first guess.
        let y = if self.chrome_y > 20.0 {
            self.chrome_y.min(h - 40.0)
        } else {
            y + if self.stats_open { self.stats_h.clamp(0.0, 400.0) } else { 0.0 }
        };
        // 0.4.13: a docked side panel (Downloads, Settings, extension
        // dialog) takes its width from the page area while no full-window
        // panel covers the pages
        let mut x = x;
        let mut cw = (w - x).max(1.0);
        if self.dock_w > 0.0 && !self.overlay {
            let d = self.dock_w.min(cw - 200.0).max(0.0);
            cw -= d;
            if self.dock_left {
                x += d;
            }
        }
        (x, y, cw.max(1.0), (h - y).max(1.0))
    }

    /// (left, right) rects; right only in split view
    fn content_rects(&self) -> (Rect, Option<Rect>) {
        let (x, y, w, h) = self.content_area();
        if self.split.is_some() && self.fs.is_none() {
            let half = (w - 6.0) / 2.0;
            (rect(x, y, half, h), Some(rect(x + half + 6.0, y, half, h)))
        } else {
            (rect(x, y, w, h), None)
        }
    }

    fn layout(&mut self) {
        // 0.4.14: re-entrancy guard. A WebView2 call below (put_Bounds,
        // put_IsVisible) can pump window messages, and anything that ends
        // in layout() again while this one runs (0.4.13: apply_float) must
        // not nest: it is remembered and done once after this pass.
        if self.in_layout {
            self.layout_again = true;
            if !self.layout_nest_logged {
                self.layout_nest_logged = true;
                log("[layout] nested layout request ignored (done once after the current pass)");
            }
            return;
        }
        self.in_layout = true;
        for _ in 0..3 {
            self.layout_again = false;
            self.layout_pass();
            if !self.layout_again {
                break;
            }
        }
        self.in_layout = false;
    }

    fn layout_pass(&mut self) {
        let (w, h) = self.logical_size();
        let _ = self.ui.set_bounds(rect(0.0, 0.0, w, h));
        let (left, right) = self.content_rects();
        let split_idx = self.split.and_then(|id| self.index_of(id));
        let closing = self.split_closing.filter(|(id, _)| self.index_of(*id).is_some_and(|i| i != self.active));
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if let Some(v) = &t.view {
                let mut r = if Some(i) == split_idx { right.unwrap_or(left) } else { left };
                let mut visible = i == self.active || (Some(i) == split_idx && self.fs.is_none());
                if let Some((cid, cr)) = closing {
                    if cid == t.id {
                        r = cr;
                        visible = true;
                    }
                }
                // While a panel (tab search, settings...) covers the page, the
                // page moves off screen instead of being hidden: a hidden page
                // drops its picture and shows black for a moment when it comes
                // back; a moved one comes back already painted.
                // 0.4.2: a page that has not drawn yet waits off screen too
                // (visible to the engine, so it renders at full speed), so the
                // window never shows WebView2's empty white surface
                if (self.overlay || !t.hooks.painted.get()) && visible {
                    if let wry::dpi::Position::Logical(p) = r.position {
                        r.position = LogicalPosition::new(p.x - 40000.0, p.y).into();
                    }
                }
                let _ = v.set_bounds(r);
                let _ = v.set_visible(visible);
                // a shown page always runs at the Normal memory target
                if visible && (t.low || t.frozen) {
                    #[cfg(windows)]
                    if t.frozen {
                        win::thaw(v);
                    } else {
                        let _ = win::set_low(v, false);
                    }
                    t.low = false;
                    t.frozen = false;
                }
            }
        }
        if self.popup.is_some() {
            let (w, h) = self.popup_size;
            self.place_ext_popup(w, h);
        }
        self.apply_float();
    }

    // ---------------------------------------------------------------- tabs

    fn build_view(&self, id: u64, url: &str, page_url: Rc<RefCell<String>>, hooks: Rc<TabHooks>) -> Option<WebView> {
        // 0.4.7: lemon:// pages (Settings) are drawn by the chrome itself
        if settab::is_internal(url) {
            return None;
        }
        let hooks_new = hooks.clone();
        let diag_new = self.diag.clone();
        let p_ipc = self.proxy.clone();
        let p_title = self.proxy.clone();
        let p_load = self.proxy.clone();
        let p_new = self.proxy.clone();
        let p_dl = self.proxy.clone();
        let engine_popup = self.engine.clone();
        let adblock_on = self.adblock_on.clone();
        let idm_on = self.idm_on.clone();
        let popup_src = page_url.clone();
        #[cfg(windows)]
        let page_url_nav = page_url.clone();
        let guard = (self.settings.adblock && self.settings.block_popups && !self.adblock_on.paused())
            .then(|| {
                POPUP_JS
                    .replace("__OFF__", &self.adblock_on.guard_off_json())
                    .replace("__BAD__", &self.adblock_on.blocked_hosts_json())
            });
        hooks.painted.set(false);
        let mut bounds = self.content_rects().0;
        if let wry::dpi::Position::Logical(p) = bounds.position {
            bounds.position = LogicalPosition::new(p.x - 40000.0, p.y).into();
        }
        // 0.4.2: the theme's colour, not white, before the page draws
        let builder = WebViewBuilder::new()
            .with_background_color(theme_solid(&self.settings.theme))
            // 0.4.3: F12 / Ctrl+Shift+I and "Inspect" (setting), and the
            // engine's own zoom keys (Ctrl +/-/0, Ctrl+wheel); Lemon
            // remembers the zoom per site from ZoomFactorChanged
            .with_devtools(self.settings.devtools)
            .with_hotkeys_zoom(true)
            .with_url(url)
            .with_bounds(bounds)
            .with_initialization_script(
                &CONTENT_JS
                    .replace("__KEYS__", &keys::page_json(&self.settings.hotkeys))
                    .replace("__COMBO__", keys::COMBO_JS),
            )
            .with_initialization_script_for_main_only(FS_JS, false);
        let builder = match guard {
            Some(js) => builder.with_initialization_script_for_main_only(js, false),
            None => builder,
        };
        // 0.4.10: Chrome Web Store installs go through Lemon (webstore.js)
        let builder = if self.ext_engine { builder.with_initialization_script_for_main_only(webstore::script(), true) } else { builder };
        // 0.4.6: big zip exports streamed to disk on the listed sites (stream.js)
        let builder = match stream::script(&self.settings) {
            Some(js) => builder.with_initialization_script_for_main_only(js, true),
            None => builder,
        };
        let builder = builder
            .with_ipc_handler(move |req| {
                let _ = p_ipc.send_event(UserEvent::Content(id, req.body().clone()));
            })
            .with_document_title_changed_handler(move |title| {
                let _ = p_title.send_event(UserEvent::Title(id, title));
            })
            .with_on_page_load_handler(move |ev, url| {
                let done = matches!(ev, PageLoadEvent::Finished);
                let _ = p_load.send_event(UserEvent::Load(id, url, done));
            })
            // 0.4.2: downloads are handled in win::attach_downloads (logged,
            // IDM started off the window's thread, the engine's own download
            // bubble kept; wry's handler hid it with SetHandled)
            // window.open / target=_blank. The engine's own event (see
            // win::attach_extras) already told us whether a real click caused
            // it and which frame asked; wry calls this a moment later.
            .with_new_window_req_handler(move |url, _features| {
                let src = popup_src.borrow().clone();
                let info = {
                    let mut p = hooks_new.pending_new.borrow_mut();
                    let i = p.iter().position(|(u, _, _)| *u == url);
                    let r = i.map(|i| p.remove(i));
                    p.clear();
                    r
                };
                let (user, frame) = info.map(|(_, u, f)| (u, f)).unwrap_or((true, String::new()));
                let verdict = popup_verdict(&adblock_on, &engine_popup, &url, &src, user, &frame);
                match verdict {
                    Some(code) => {
                        diag_new.ev(id, code, &url, &format!("from {}", if frame.is_empty() { &src } else { &frame }));
                        let _ = p_new.send_event(UserEvent::PopBlocked(url));
                    }
                    None => {
                        diag_new.ev(id, "POP_ALLOW", &url, &format!("click={user} from {}", if frame.is_empty() { &src } else { &frame }));
                        hooks_new.last_popup.set(now_ms());
                        let _ = p_new.send_event(UserEvent::OpenTab(id, url, true));
                    }
                }
                NewWindowResponse::Deny
            });
        #[cfg(windows)]
        let builder = {
            use wry::WebViewBuilderExtWindows;
            builder.with_environment(self.env.clone())
        };
        let view = builder.build_as_child(&self.window).ok()?;
        #[cfg(windows)]
        win::attach_blocker(
            &view,
            id,
            self.engine.clone(),
            page_url,
            self.adblock_on.clone(),
            self.blocked.clone(),
            self.diag.clone(),
        );
        #[cfg(windows)]
        win::attach_process_failed(&view, id, self.proxy.clone());
        #[cfg(windows)]
        winx::attach_downloads(&view, id, p_dl, idm_on);
        #[cfg(windows)]
        winx::attach_zoom(&view, id, self.proxy.clone());
        #[cfg(not(windows))]
        let _ = (p_dl, idm_on);
        #[cfg(windows)]
        win::attach_extras(&view, id, self.proxy.clone(), self.engine.clone(), self.adblock_on.clone(), page_url_nav, hooks);
        #[cfg(not(windows))]
        let _ = hooks;
        // never wait more than 2.5 s for the first paint
        self.later("paint_fallback", 2500);
        #[cfg(not(windows))]
        let _ = page_url;
        Some(view)
    }

    fn open_tab(&mut self, url: String, activate: bool) {
        self.open_tab_at(url, activate, activate, None);
    }

    /// `load`: start loading now even when it opens in the background.
    /// `opener`: tabs opened from one page line up after it, like Chrome.
    fn open_tab_at(&mut self, url: String, activate: bool, load: bool, opener: Option<u64>) {
        if self.locked || self.picking {
            return;
        }
        // 0.4.7: one Settings tab per window: focus the one that is open
        let internal = settab::is_internal(&url);
        if internal {
            if let Some(i) = self.settings_tab_index() {
                self.tabs[i].url = url.clone();
                *self.tabs[i].page_url.borrow_mut() = url;
                if activate {
                    self.select(i);
                } else {
                    self.push_state();
                }
                return;
            }
        }
        let id = self.alloc_id();
        let page_url = Rc::new(RefCell::new(url.clone()));
        let mut insert_at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        if let (false, Some(op)) = (activate, opener) {
            match self.bg_run {
                Some((o, n)) if o == op && self.active_id() == Some(op) => {
                    insert_at = (self.active + 1 + n).min(self.tabs.len());
                    self.bg_run = Some((op, n + 1));
                }
                _ => self.bg_run = Some((op, 1)),
            }
        } else {
            self.bg_run = None;
        }
        let hooks = Rc::new(TabHooks::default());
        // tabs a page opened (not the user's own new tab) are watched for a
        // few seconds: pop-unders often open a harmless address first and
        // redirect to the ad from there
        if self.opening_popup {
            hooks.watch_until.set(now_ms() + 15_000);
        }
        // the first second of a start: the page waits for the ad-block engine
        let load = load && !self.engine_wait;
        let view = if load { self.build_view(id, &url, page_url.clone(), hooks.clone()) } else { None };
        if let Some(v) = &view {
            let _ = v.set_visible(false);
        }
        self.tabs.insert(
            insert_at,
            Tab {
                id,
                url: url.clone(),
                title: String::new(),
                pinned: false,
                loading: load && !internal,
                view,
                frozen: false,
                hidden_since: Instant::now(),
                page_url,
                favicon: String::new(),
                hooks,
                low: false,
                suspend_retry: None,
                seen: now_ms(),
                tags: vec![],
            },
        );
        if insert_at <= self.active && self.tabs.len() > 1 && !activate {
            self.active += 1;
        }
        if activate {
            self.active_shift_fix(insert_at);
            self.select(insert_at);
        } else {
            self.push_state();
        }
        self.dirty = true;
    }

    /// keep `active` pointing at the same tab after an insert before it
    fn active_shift_fix(&mut self, inserted_at: usize) {
        if inserted_at <= self.active && self.tabs.len() > 1 {
            self.active += 1;
        }
    }

    fn ensure_view(&mut self, idx: usize) {
        // 0.4.7: a Settings tab never gets an engine view
        if settab::is_internal(&self.tabs[idx].url) {
            self.tabs[idx].loading = false;
            return;
        }
        // 0.4.9: the last session ran out of memory on this site: wait for
        // the user's click (the chrome shows a note with Reload)
        if self.tabs[idx].hooks.hold.get() {
            self.tabs[idx].loading = false;
            return;
        }
        // 0.4.9: the guard ended this page while it was hidden: the same
        // view loads it again (the engine starts a new renderer for it)
        if self.tabs[idx].hooks.dead.get() {
            let t = &mut self.tabs[idx];
            t.hooks.dead.set(false);
            memguard::forget_killed(t.id);
            if let Some(v) = &t.view {
                let url = t.url.clone();
                let _ = v.load_url(&url);
                t.loading = true;
                t.frozen = false;
                t.low = false;
                log(&format!("[memory] tab #{} loads again (its page had been ended for memory)", t.id));
            }
        }
        // the ad-block engine is still being read (first second of a start)
        if self.engine_wait && self.tabs[idx].view.is_none() {
            self.tabs[idx].loading = true;
            return;
        }
        if self.tabs[idx].view.is_none() {
            let (id, url, pu, hk) = {
                let t = &self.tabs[idx];
                (t.id, t.url.clone(), t.page_url.clone(), t.hooks.clone())
            };
            let view = self.build_view(id, &url, pu, hk);
            self.tabs[idx].hooks.built.set(since_start());
            self.zoom_site.remove(&id);
            self.zoom_expect.remove(&id);
            let t = &mut self.tabs[idx];
            t.view = view;
            t.loading = true;
        }
        let t = &mut self.tabs[idx];
        if let Some(v) = &t.view {
            if t.frozen {
                #[cfg(windows)]
                win::thaw(v);
                t.frozen = false;
                t.low = false;
            } else if t.low {
                #[cfg(windows)]
                {
                    let _ = win::set_low(v, false);
                }
                t.low = false;
            }
            t.suspend_retry = None;
        }
    }

    fn select(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.close_popup();
        let now = Instant::now();
        // clicking the right-hand tab of a split just focuses it
        if self.split == Some(self.tabs[idx].id) {
            self.ensure_view(idx);
            if let Some(v) = &self.tabs[idx].view {
                let _ = v.focus();
            }
            self.push_state();
            return;
        }
        if idx != self.active {
            if let Some(prev) = self.tabs.get_mut(self.active) {
                prev.hidden_since = now;
                prev.seen = now_ms();
                self.last_active = Some(prev.id);
            }
        }
        self.active = idx;
        self.tabs[idx].seen = now_ms();
        // 0.4.9: the guard must not end the page that is coming on screen
        memguard::tab_shown(self.tabs[idx].id);
        memguard::set_active_host(&forensics::host(&self.tabs[idx].url));
        if settab::is_internal(&self.tabs[idx].url) {
            self.split = None;
        }
        self.ensure_view(idx);
        if let Some(r) = self.split.and_then(|id| self.index_of(id)) {
            self.ensure_view(r);
        }
        self.layout();
        if let Some(v) = &self.tabs[idx].view {
            let _ = v.focus();
        }
        self.dirty = true;
        self.push_state();
    }

    fn close(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let id = self.tabs[idx].id;
        if self.split == Some(id) || self.active == idx {
            self.split = None;
        }
        // remember the totals so the next sample can say what came back
        if self.tabs[idx].view.is_some() {
            if let Some(last) = self.store.samples.last() {
                if telemetry::now().saturating_sub(last.t) <= 90 {
                    let est = last.tabs.iter().find(|t| t.id == id).map(|t| t.mb).unwrap_or(0.0);
                    self.freed = Some(FreedProbe {
                        before_mb: last.total_mb,
                        est_mb: est,
                        title: self.tabs[idx].title.clone(),
                        at: Instant::now(),
                        queried: false,
                    });
                }
            }
        }
        self.remember_closed(idx);
        self.tabs.remove(idx); // dropping the WebView frees its renderer
        self.diag.forget_tab(id);
        if self.tabs.is_empty() {
            self.active = 0;
            let home = self.settings.home_url.clone();
            self.open_tab(home, true);
            self.save_session_why("close");
            self.dirty = false;
            return;
        }
        let next = if idx < self.active {
            self.active - 1
        } else {
            self.active.min(self.tabs.len() - 1)
        };
        self.active = usize::MAX;
        self.select(next);
        // 0.4.13: the close is on disk now, not at the next tick
        self.save_session_why("close");
        self.dirty = false;
    }

    fn toggle_split(&mut self) {
        if let Some(rid) = self.split.take() {
            let (_, right) = {
                self.split = Some(rid);
                let r = self.content_rects();
                self.split = None;
                r
            };
            if let (Some(rr), Some(i)) = (right, self.index_of(rid)) {
                if i != self.active {
                    #[cfg(windows)]
                    if let Some(v) = &self.tabs[i].view {
                        win::raise(v);
                    }
                    self.split_closing = Some((rid, rr));
                    self.later("unsplit", 220);
                }
            }
            self.layout();
            self.push_state();
            return;
        }
        if self.tabs.get(self.active).is_some_and(|t| settab::is_internal(&t.url)) {
            self.toast("Settings can't be shown in split view");
            return;
        }
        let active_id = self.active_id();
        let ok = |s: &Self, id: u64| s.index_of(id).is_some_and(|i| !settab::is_internal(&s.tabs[i].url));
        let partner = self
            .last_active
            .filter(|id| Some(*id) != active_id && ok(self, *id))
            .or_else(|| self.tabs.iter().filter(|t| !settab::is_internal(&t.url)).map(|t| t.id).find(|id| Some(*id) != active_id));
        match partner {
            Some(id) => {
                self.split = Some(id);
                if let Some(i) = self.index_of(id) {
                    self.ensure_view(i);
                }
                self.layout();
                self.push_state();
            }
            None => {
                // only one tab: open the home page on the right
                let home = self.settings.home_url.clone();
                let keep = self.active;
                self.open_tab(home, false);
                let new_id = self.tabs[keep + 1].id;
                self.split = Some(new_id);
                self.ensure_view(keep + 1);
                self.layout();
                self.push_state();
            }
        }
    }

    fn on_minimized(&mut self) {
        self.omni_hide();
        #[cfg(windows)]
        for t in self.tabs.iter_mut() {
            if let Some(v) = &t.view {
                let _ = win::set_low(v, true);
                t.low = true;
            }
        }
    }

    /// The sleeping policy, plus the monitor. Runs every few seconds.
    /// Returns true when this process should end.
    fn tick(&mut self) -> bool {
        let now = Instant::now();
        // main window already closed: stay only while other windows of
        // this profile still use the proxy bridge
        if self.closing {
            if store::other_windows() == 0 {
                return true;
            }
            self.apply_external_settings();
            return false;
        }
        self.apply_external_settings();
        forensics::set_snapshot(self.snapshot());
        self.check_chrome_alive();
        // 0.4.9: views of pages the guard ended are closed once memory is fine
        forensics::set_detail("closing ended page views");
        let mut changed = self.guard_calm_tick();
        forensics::set_detail("");
        let gcfg = memguard::cfg();
        let gfree = memguard::FREE.load(Ordering::Relaxed);
        // while memory is short no view is closed on this thread: the guard
        // ends hidden pages' processes instead (see free_memory)
        let pressure = self.settings.mem_guard && cfg!(windows) && (self.commit_level >= 1 || gfree < gcfg.discard);
        let mut kill: Vec<u64> = vec![];
        if self.settings.mem_guard && self.last_guard_query.elapsed() >= Duration::from_secs(if pressure { 10 } else { 30 }) {
            self.guard_query_now();
        }
        // 0.4.4: free disk and commit every 3 minutes (off this thread)
        if now.duration_since(self.last_space_check) >= Duration::from_secs(180) {
            self.check_space(false);
        }
        if self.settings.glass_auto && (self.win_build == 0 || self.win_build >= 22000) {
            self.check_power();
        }
        // 0.4.1: every 30 s instead of every 5 s (each save reads, merges
        // and rewrites the whole file)
        if self.data_loaded && now.duration_since(self.last_hist_save) >= Duration::from_secs(30) {
            self.last_hist_save = now;
            self.history.save();
        }
        let s = self.settings.clone();
        let sleep_after = Duration::from_secs(s.sleep_after_secs.max(5));
        let mut discard_after = Duration::from_secs(s.discard_after_secs.max(30));
        // 0.4.5: lean mode (commit below 2 GB): hidden tabs are discarded
        // after 90 s and at most one stays alive in the background
        let mut s = s;
        if self.commit_level >= 1 && s.lean_auto {
            discard_after = discard_after.min(Duration::from_secs(90));
            s.max_live_background = s.max_live_background.min(1);
        }
        let split_idx = self.split.and_then(|id| self.index_of(id));

        let low_after = Duration::from_secs(s.low_after_secs.max(3));
        // 0.4.3: a hidden tab of the same site as a visible one may share its
        // renderer process (same-site process reuse; always with "one process
        // per site"). Memory target Low and TrySuspend act on that process, so
        // they are not used on it while its site is on screen, and never on a
        // tab that is downloading.
        let visible_sites: Vec<String> = [Some(self.active), split_idx]
            .into_iter()
            .flatten()
            .filter_map(|i| self.tabs.get(i))
            .map(|t| blocker::site_key(&t.url))
            .filter(|k| !k.is_empty())
            .collect();
        let downloading = self.tabs_downloading();
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i == self.active || Some(i) == split_idx {
                continue;
            }
            if t.hooks.dead.get() || t.hooks.hold.get() {
                continue;
            }
            if downloading.contains(&t.id) || visible_sites.contains(&blocker::site_key(&t.url)) {
                t.hidden_since = now;
                #[cfg(windows)]
                if let Some(v) = &t.view {
                    if t.frozen {
                        win::thaw(v);
                        t.frozen = false;
                    }
                    if t.low {
                        let _ = win::set_low(v, false);
                        t.low = false;
                    }
                }
                continue;
            }
            let Some(v) = &t.view else { continue };
            // what the last TrySuspend answered
            match t.hooks.suspend.replace(0) {
                -1 => {
                    t.frozen = false;
                    t.suspend_retry = Some(now + Duration::from_secs(60));
                    log(&format!("sleep: tab {i} refused to suspend (busy page or media); retry in 60 s"));
                }
                _ => {}
            }
            #[cfg(windows)]
            if win::playing_audio(v) {
                t.hidden_since = now; // treat audible tabs as just used
                if t.low {
                    let _ = win::set_low(v, false);
                    t.low = false;
                }
                continue;
            }
            let hidden = now.duration_since(t.hidden_since);
            // 0.4.1: pinned tabs (chat, music) stay awake when the setting is on
            let protected = t.pinned && s.keep_pinned_alive;
            if protected {
                continue;
            }
            if hidden >= discard_after {
                if pressure {
                    kill.push(t.id);
                    continue;
                }
                log(&format!("discard: tab {i}"));
                forensics::set_detail("closing a page view");
                t.view = None;
                t.frozen = false;
                t.low = false;
                changed = true;
                continue;
            }
            // first the Low memory target (the renderer still runs and can
            // trim), later the suspend
            if !t.low && hidden >= low_after {
                #[cfg(windows)]
                {
                    let _ = win::set_low(v, true);
                }
                t.low = true;
            }
            if !t.frozen && hidden >= sleep_after && t.suspend_retry.is_none_or(|r| now >= r) {
                changed = true;
                log(&format!("sleep: tab {i}"));
                #[cfg(windows)]
                win::freeze(v, t.hooks.clone());
                t.frozen = true;
                t.low = true;
            }
        }

        // keep at most N hidden tabs alive: discard the ones hidden longest
        let mut live: Vec<(usize, Instant)> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                *i != self.active
                    && Some(*i) != split_idx
                    && t.view.is_some()
                    && !t.hooks.dead.get()
                    && !(t.pinned && s.keep_pinned_alive)
            })
            .map(|(i, t)| (i, t.hidden_since))
            .collect();
        if live.len() > s.max_live_background {
            live.sort_by_key(|(_, since)| *since);
            let extra = live.len() - s.max_live_background;
            for (i, _) in live.into_iter().take(extra) {
                #[cfg(windows)]
                if self.tabs[i].view.as_ref().is_some_and(win::playing_audio) {
                    continue;
                }
                if pressure {
                    kill.push(self.tabs[i].id);
                    continue;
                }
                forensics::set_detail("closing a page view");
                self.tabs[i].view = None;
                self.tabs[i].frozen = false;
                changed = true;
            }
        }
        if !kill.is_empty() {
            let known = memguard::known_tabs();
            kill.retain(|id| known.contains(id) && !self.zs_tab_busy(*id));
            if !kill.is_empty() {
                memguard::request_kill(kill);
            }
        }
        forensics::set_detail("");

        // sample every 30 s normally, every 5 s while the usage card is open,
        // and once ~2 s after a tab closes to measure what it gave back
        let every = if self.stats_open { 5 } else { s.telemetry_every.max(10) };
        let probe_due = self
            .freed
            .as_ref()
            .is_some_and(|p| !p.queried && now.duration_since(p.at) >= Duration::from_secs(2));
        if probe_due
            || ((s.telemetry || self.stats_open)
                && now.duration_since(self.last_sample) >= Duration::from_secs(every).saturating_sub(Duration::from_millis(300)))
        {
            self.last_sample = now;
            if let Some(p) = self.freed.as_mut() {
                if now.duration_since(p.at) >= Duration::from_secs(2) {
                    p.queried = true;
                }
            }
            #[cfg(windows)]
            {
                win::query_processes(&self.env, self.proxy.clone());
                self.last_guard_query = Instant::now();
                // 0.4.1: the DevTools Performance domain (instrumentation in
                // every page) only where per-process frames are unavailable
                // 0.4.3: and only while the usage card or the monitor is open
                // (0.4.2 enabled the Performance domain in every live page
                // every 30 s, also during AI Studio's zip export)
                let live: Vec<u64> = if win::frame_infos_safe() || !(self.stats_open || self.monitor_open) {
                    vec![]
                } else {
                    self.tabs.iter().filter(|t| t.view.is_some() && !t.frozen).map(|t| t.id).collect()
                };
                for t in self.tabs.iter().filter(|t| live.contains(&t.id)) {
                    let first = self.perf_on.insert(t.id);
                    win::page_metrics(t.view.as_ref().unwrap(), t.id, first, self.proxy.clone());
                }
                self.perf_on.retain(|id| live.contains(id));
                self.perf.retain(|id, _| live.contains(id));
            }
        }
        if self.freed.as_ref().is_some_and(|p| now.duration_since(p.at) > Duration::from_secs(30)) {
            self.freed = None;
        }

        if self.dirty {
            self.save_session();
            self.dirty = false;
            changed = true;
        }
        // 0.4.9: now that the tick really runs every 5 s, the full state goes
        // to the chrome only when something it shows changed
        let blocked = self.blocked.get();
        if changed || blocked != self.tick_blocked || self.stats_open || self.monitor_open {
            self.tick_blocked = blocked;
            self.push_state();
        }
        false
    }

    /// Turn a process list into one monitor sample.
    /// 0.4.13: memory = each process's private working set, the number in
    /// Task Manager's "Memory" column (pmem.rs); before it was private
    /// bytes (commit), which counted lemon.exe's untouched 128 MB emergency
    /// reserve and paged-out memory: his card said 1.35 GB while Task
    /// Manager showed 1,139.5 MB. The total is lemon.exe + every engine
    /// process under it, exactly Task Manager's "Lemon browser (N)" group,
    /// and the per-process rows sum to it.
    fn on_procs(&mut self, procs: Vec<(u32, u8, Vec<String>, String)>) {
        #[cfg(windows)]
        {
            use telemetry::{host_of, Sample, TabSample};
            let me = std::process::id();
            let snap = pmem::snapshot();
            let extra: Vec<u32> = procs.iter().map(|p| p.0).collect();
            let group = pmem::group(&snap, me, &extra);
            let mut total_mb = 0.0;
            let mut total_cpu = 0.0;
            let mut commit_mb = 0.0;
            let mut shared_mb = 0.0;
            let split_idx = self.split.and_then(|id| self.index_of(id));
            let mut per_tab: Vec<(f64, f64)> = vec![(0.0, 0.0); self.tabs.len()];
            let pids: Vec<u32> = group.iter().map(|p| p.pid).collect();
            let mut rows: Vec<telemetry::ProcRow> = vec![];
            for g in &group {
                let mb = g.ws_private as f64 / pmem::MB;
                let cpu = self.cpu.percent(g.pid, g.cpu);
                total_mb += mb;
                total_cpu += cpu;
                commit_mb += g.commit as f64 / pmem::MB;
                let info = procs.iter().find(|p| p.0 == g.pid);
                let kind = if g.pid == me { 9 } else { info.map(|p| p.1).unwrap_or(3) };
                let urls: Vec<String> = info.map(|p| p.2.clone()).unwrap_or_default();
                let label = info.map(|p| p.3.clone()).unwrap_or_default();
                // tabs whose page is in this renderer share it equally
                let hosts: Vec<String> = urls.iter().map(|u| host_of(u)).collect();
                let owners: Vec<usize> = if kind == 1 {
                    self.tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| t.view.is_some() && hosts.contains(&host_of(&t.url)))
                        .map(|(i, _)| i)
                        .collect()
                } else {
                    vec![]
                };
                if owners.is_empty() {
                    shared_mb += mb;
                } else {
                    let n = owners.len() as f64;
                    for i in &owners {
                        per_tab[*i].0 += mb / n;
                        per_tab[*i].1 += cpu / n;
                    }
                }
                let what = match kind {
                    9 => "lemon".to_string(),
                    0 => "engine".to_string(),
                    2 => "gpu".to_string(),
                    1 if !urls.is_empty() => "page".to_string(),
                    1 if !label.is_empty() => "frame".to_string(),
                    1 => "page".to_string(),
                    _ => "helper".to_string(),
                };
                let host = if label.is_empty() { String::new() } else { forensics::host(&label) };
                rows.push(telemetry::ProcRow { kind: what, host, mb: (mb * 10.0).round() / 10.0, commit_mb: (g.commit as f64 / pmem::MB * 10.0).round() / 10.0, cpu, tab: !owners.is_empty() });
            }
            self.cpu.forget_except(&pids);
            rows.sort_by(|a, b| b.mb.total_cmp(&a.mb));
            self.proc_rows = rows;
            self.commit_mb = commit_mb;

            // Runtimes that cannot say which page lives in which process: the
            // page processes' memory is shared out by each page's own JS heap,
            // and each page's CPU is its own main-thread time.
            if per_tab.iter().all(|p| p.0 == 0.0) {
                let pool: f64 = group
                    .iter()
                    .filter(|g| procs.iter().any(|p| p.0 == g.pid && p.1 == 1))
                    .map(|g| g.ws_private as f64 / pmem::MB)
                    .sum();
                let heaps: Vec<f64> = self.tabs.iter().map(|t| self.perf.get(&t.id).map(|p| p.2).unwrap_or(0.0)).collect();
                let hsum: f64 = heaps.iter().sum();
                if hsum > 0.0 && pool > 0.0 {
                    for (i, h) in heaps.iter().enumerate() {
                        per_tab[i].0 = pool * h / hsum;
                    }
                    shared_mb = (shared_mb - pool).max(0.0);
                }
                for (i, t) in self.tabs.iter().enumerate() {
                    if let Some(p) = self.perf.get(&t.id) {
                        per_tab[i].1 = p.3;
                    }
                }
            }

            let tabs: Vec<TabSample> = self
                .tabs
                .iter()
                .enumerate()
                .map(|(i, t)| TabSample {
                    id: t.id,
                    title: t.title.clone(),
                    host: host_of(&t.url),
                    state: if i == self.active || Some(i) == split_idx {
                        "active".into()
                    } else {
                        match t.state() {
                            TabState::Live => "live",
                            TabState::Frozen => "frozen",
                            TabState::Discarded => "discarded",
                        }
                        .into()
                    },
                    mb: (per_tab[i].0 * 10.0).round() / 10.0,
                    cpu: (per_tab[i].1 * 10.0).round() / 10.0,
                    audio: t.view.as_ref().is_some_and(win::playing_audio),
                    pinned: t.pinned,
                })
                .collect();
            self.store.push(Sample {
                t: telemetry::now(),
                total_mb: (total_mb * 10.0).round() / 10.0,
                total_cpu: (total_cpu * 10.0).round() / 10.0,
                tabs_open: self.tabs.len(),
                tabs_live: self.tabs.iter().filter(|t| t.view.is_some()).count(),
                shared_mb: (shared_mb * 10.0).round() / 10.0,
                tabs,
            });
            if self.monitor_open {
                self.push_monitor();
            }
            self.push_live();
            if let Some(p) = self.freed.take_if(|p| p.queried) {
                let after = self.store.samples.last().map(|s| s.total_mb).unwrap_or(p.before_mb);
                let mb = (p.before_mb - after).max(0.0);
                let pct = if p.before_mb > 0.0 { mb / p.before_mb * 100.0 } else { 0.0 };
                let msg = serde_json::json!({
                    "mb": mb.round(),
                    "pct": (pct * 10.0).round() / 10.0,
                    "est": p.est_mb.round(),
                    "title": p.title,
                });
                let _ = self.ui.evaluate_script(&format!("window.__freed&&window.__freed({msg})"));
            }
        }
        #[cfg(not(windows))]
        let _ = procs;
    }

    /// The latest sample for the usage card: totals, the heaviest tabs and a
    /// short history for its sparkline.
    fn push_live(&self) {
        let Some(last) = self.store.samples.last() else { return };
        #[cfg(windows)]
        let per_tab = win::frame_infos_safe() || last.tabs.iter().any(|t| t.mb > 0.0);
        #[cfg(not(windows))]
        let per_tab = false;
        let mut tabs: Vec<_> = last
            .tabs
            .iter()
            .filter(|t| t.mb > 0.0 && self.index_of(t.id).is_some())
            .collect();
        tabs.sort_by(|a, b| b.mb.total_cmp(&a.mb));
        let total = last.total_mb.max(1.0);
        let top: Vec<_> = tabs
            .iter()
            .take(3)
            .map(|t| serde_json::json!({
                "id": t.id, "title": t.title, "host": t.host, "mb": t.mb.round(),
                "cpu": t.cpu, "pct": (t.mb / total * 1000.0).round() / 10.0,
                "audio": t.audio, "state": t.state,
            }))
            .collect();
        let hist: Vec<_> = self
            .store
            .samples
            .iter()
            .rev()
            .take(24)
            .rev()
            .map(|s| serde_json::json!([s.total_mb.round(), s.total_cpu]))
            .collect();
        let live = serde_json::json!({
            "t": last.t,
            "total_mb": last.total_mb.round(),
            "total_cpu": last.total_cpu,
            "shared_mb": last.shared_mb.round(),
            // 0.4.13: every process of Lemon's Task Manager group (rows sum
            // to total_mb) and the commit of the same processes
            "procs": self.proc_rows.iter().map(|r| serde_json::json!({"k": r.kind, "h": r.host, "mb": r.mb.round(), "c": r.commit_mb.round(), "cpu": r.cpu, "tab": r.tab})).collect::<Vec<_>>(),
            "commit_mb": self.commit_mb.round(),
            "tabs_open": self.tabs.len(),
            "tabs_live": self.tabs.iter().filter(|t| t.view.is_some()).count(),
            "per_tab": per_tab,
            "top": top,
            "hist": hist,
        });
        let _ = self.ui.evaluate_script(&format!("window.__live&&window.__live({live})"));
        self.fs_sync();
    }

    fn push_monitor(&self) {
        let m = self.store.summary(self.monitor_range);
        let _ = self.ui.evaluate_script(&format!("window.__monitor&&window.__monitor({m})"));
    }

    fn toast(&self, text: &str) {
        if let Ok(t) = serde_json::to_string(text) {
            let _ = self.ui.evaluate_script(&format!("window.__toast&&window.__toast({t})"));
        }
    }

    // ---------------------------------------------------------- extensions

    fn refresh_extensions(&self) {
        #[cfg(windows)]
        win::list_extensions(&self.ui, self.proxy.clone());
    }

    /// 0.4.10: at start, make the engine match Lemon's list: add what it
    /// lost (data folder moved), switch off what was off; then list.
    fn sync_extensions(&mut self) {
        if extui::fix_moved_folders(&mut self.extensions) {
            crx::save_registry(&self.extensions);
            log("[ext] extension folders followed the moved data folder");
        }
        #[cfg(windows)]
        {
            let want: Vec<(String, String, bool)> = self.extensions.iter().map(|e| (e.id.clone(), e.folder.clone(), e.enabled)).collect();
            if self.ext_engine {
                win::sync_extensions(&self.ui, want, self.proxy.clone());
            }
        }
    }

    fn install_paths(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            let is_crx = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("crx") || e.eq_ignore_ascii_case("zip"));
            let folder = if is_crx {
                crx::unpack_crx(&p)
            } else if p.is_dir() {
                crx::import_folder(&p)
            } else {
                continue;
            };
            match folder {
                Ok(folder) => {
                    #[cfg(windows)]
                    win::add_extension(&self.ui, &folder, self.proxy.clone());
                }
                Err(e) => self.toast(&format!("Could not install: {e}")),
            }
        }
    }

    fn ext_by_id(&self, id: &str) -> Option<&crx::ExtInfo> {
        self.extensions.iter().find(|e| e.id == id)
    }

    fn close_popup(&mut self) {
        self.close_popup_why("chrome");
    }

    fn close_popup_why(&mut self, why: &str) {
        if self.popup.take().is_some() {
            log(&format!("[ext] toolbar popup closed ({why}) after {} ms", self.popup_since.elapsed().as_millis()));
            self.popup_closed = (self.popup_id.clone(), Instant::now());
        }
    }

    /// The extension's toolbar popup (action.default_popup) in a small view
    /// under its button. WebView2 has no popup host of its own; the page
    /// runs like Chrome's popup in a tab context (window.close() and Esc
    /// close it, it sizes itself to its content up to 800 x 600 like Chrome,
    /// and clicking outside closes it).
    fn open_ext_popup(&mut self, id: &str, anchor_x: Option<f64>) {
        let Some(e) = self.ext_by_id(id) else { return };
        if e.popup.is_empty() {
            return;
        }
        if !e.enabled {
            self.toast(if self.ui_fa() { "این افزونه خاموش است" } else { "This extension is off" });
            return;
        }
        let url = format!("chrome-extension://{}/{}", e.id, e.popup.trim_start_matches('/'));
        // a second click on the same button closes it (also when the click
        // itself already closed it a moment ago)
        if self.popup.is_some() && self.popup_id == id {
            self.close_popup_why("button clicked again");
            return;
        }
        if self.popup.is_none() && self.popup_closed.0 == id && self.popup_closed.1.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.close_popup_why("another extension");
        let (x, y, w, _) = self.content_area();
        let right = anchor_x.map(|a| a.clamp(x + 200.0, x + w)).unwrap_or(x + w - 16.0);
        self.popup_at = (right, y + 4.0);
        self.popup_size = (380.0, 520.0);
        // the page tab the user is on, for the tabs.query shim
        let active = self.tabs.get(self.active).map(|t| t.page_url.borrow().clone()).unwrap_or_default();
        let active = if active.starts_with("http") { serde_json::json!({ "url": active }) } else { serde_json::Value::Null };
        let p = self.proxy.clone();
        let b = WebViewBuilder::new()
            .with_url(url)
            .with_bounds(rect((right - 380.0).max(x), y + 4.0, 380.0, 520.0))
            .with_initialization_script(&EXT_POPUP_JS.replace("__LEMON_ACTIVE__", &active.to_string()))
            .with_ipc_handler(move |req| {
                let _ = p.send_event(UserEvent::PopupMsg(req.body().clone()));
            });
        #[cfg(windows)]
        let b = {
            use wry::WebViewBuilderExtWindows;
            b.with_environment(self.env.clone())
        };
        self.popup = b.build_as_child(&self.window).ok();
        self.popup_id = id.to_string();
        self.popup_since = Instant::now();
        if let Some(v) = &self.popup {
            #[cfg(windows)]
            win::raise(v);
            let _ = v.focus();
            log("[ext] toolbar popup opened");
        } else {
            log("[ext] toolbar popup: the engine could not create its view");
        }
    }

    /// 0.4.11: messages from the popup page itself. Only these four: the
    /// popup cannot run chrome commands.
    fn on_popup_msg(&mut self, msg: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(msg) else { return };
        if self.popup.is_none() {
            return;
        }
        match v["cmd"].as_str().unwrap_or("") {
            "float" => self.on_float(&v),
            "popupReady" => {
                log(&format!("[ext] toolbar popup page ready ({} ms after open)", self.popup_since.elapsed().as_millis()));
                // the click that opened it may have taken the focus back
                if let Some(p) = &self.popup {
                    let _ = p.focus();
                }
            }
            "closePopup" => {
                let why = match v["why"].as_str() {
                    Some("esc") => "Esc",
                    Some("window.close") => "the extension closed it",
                    _ => "popup",
                };
                self.close_popup_why(why);
            }
            "popupBlur" => {
                // focus juggling while it opens is not a click outside
                if self.popup_since.elapsed() < Duration::from_millis(700) {
                    return;
                }
                // another program in front (Windows Hello, a file dialog):
                // keep it; a click back in Lemon closes it
                #[cfg(windows)]
                if !win::lemon_in_front() {
                    return;
                }
                self.close_popup_why("clicked outside");
            }
            _ => {}
        }
    }

    fn size_ext_popup(&mut self, w: f64, h: f64) {
        if self.popup.is_none() || w < 1.0 || h < 1.0 {
            return;
        }
        self.popup_size = (w, h);
        self.place_ext_popup(w, h);
    }

    fn place_ext_popup(&self, w: f64, h: f64) {
        let Some(v) = &self.popup else { return };
        let (x, y, cw, ch) = self.content_area();
        let w = w.clamp(160.0, 800.0).min(cw);
        let h = h.clamp(60.0, 600.0).min(ch - 8.0);
        let (right, top) = self.popup_at;
        let left = (right - w).max(x).min(x + cw - w);
        let _ = v.set_bounds(rect(left, top.max(y), w, h));
    }

    /// 0.4.11: floating panels (Downloads, Settings, the extension dialog).
    /// The chrome page draws them; while one floats, the chrome view goes
    /// above the pages, clipped (SetWindowRgn) to the toolbar plus the
    /// panels, so the pages around them stay visible and take clicks. No
    /// extra WebView. With no float, or with a full-window panel, the chrome
    /// goes back under the pages, unclipped.
    fn apply_float(&mut self) {
        // 0.4.13: no more raising + SetWindowRgn (the clip did not hold
        // over the engine's GPU-drawn views on his Windows 10 laptop: the
        // chrome covered the page and took its clicks). A docked panel just
        // makes the page area narrower; undo a raise left from before.
        #[cfg(windows)]
        if self.float_raised {
            win::set_region(&self.ui, None, self.window.scale_factor());
            win::lower(&self.ui);
        }
        self.float_raised = false;
        // 0.4.14: no self.layout() here. layout() ends by calling
        // apply_float(), so 0.4.13's call back into layout() recursed
        // forever on the first layout at start: thousands of nested
        // put_Bounds calls (the 8 s "[hang]"), then a stack overflow inside
        // EmbeddedBrowserWebView.dll (0xC00000FD) and Lemon closed. Callers
        // that change the dock width call layout() themselves (on_float).
    }

    /// 0.4.11: extension shortcuts follow the installed extensions; pages
    /// get the new list of keys to pass on
    fn sync_ext_keys(&self) {
        let fa = self.ui_fa();
        let list: Vec<(String, String, String)> = self
            .extensions
            .iter()
            .filter(|e| e.enabled && !e.popup.is_empty())
            .map(|e| {
                let label = if fa { format!("{}: باز کردن پنجرهٔ افزونه", e.name) } else { format!("{}: open the extension", e.name) };
                (format!("ext:{}", e.id), label, crx::action_key(&e.folder))
            })
            .collect();
        if keys::set_ext_actions(list) {
            let js = format!("window.__lemonKeys={}", keys::page_json(&self.settings.hotkeys));
            for t in &self.tabs {
                if let Some(v) = &t.view {
                    #[cfg(windows)]
                    win::add_doc_script(v, &js);
                    let _ = v.evaluate_script(&js);
                }
            }
        }
    }

    fn on_float(&mut self, v: &serde_json::Value) {
        let dock = v["dock"].as_f64().filter(|d| d.is_finite()).unwrap_or(0.0).clamp(0.0, 2000.0);
        let was = self.dock_w > 0.0;
        self.dock_w = if dock >= 200.0 { dock } else { 0.0 };
        self.dock_left = v["side"].as_str() == Some("left");
        self.float_rects.clear();
        self.float_anim = None;
        if was != (self.dock_w > 0.0) {
            log(&format!("[panel] {} {}", v["name"].as_str().unwrap_or("panel"), if self.dock_w > 0.0 { "docked beside the page" } else { "closed" }));
        }
        // the page area changed: layout() places the pages and then calls
        // apply_float() once
        self.layout();
    }

    // -------------------------------------------------------------- events

    fn on_user_event(&mut self, ev: UserEvent) {
        forensics::set_current(recovery::ev_name(&ev));
        match ev {
            UserEvent::Commit(level, free, limit) => self.on_commit(level, free, limit),
            UserEvent::Guard(e) => self.on_guard(e),
            UserEvent::GuardProcs(p) => self.on_guard_procs(p),
            UserEvent::Ping => {
                forensics::LAST_PONG.store(since_start().max(1), Ordering::Relaxed);
            }
            UserEvent::Painted(id) => self.on_painted(id),
            UserEvent::ProcFailed(id, kind, reason, exit, desc, frames) => self.on_proc_failed(id, kind, reason, exit, &desc, &frames),
            UserEvent::Download(_id, text, toast) => {
                forensics::event("download", &text);
                if let Some(t) = toast {
                    self.toast(&t);
                }
            }
            #[cfg(windows)]
            UserEvent::Dl(m) => self.on_dl(m),
            UserEvent::Zs(e) => self.on_zs_ev(e),
            UserEvent::Zoom(id, z) => self.on_zoom(id, z),
            UserEvent::Perms(list) => {
                let v = match list {
                    Some(l) => serde_json::json!(l.iter().map(|(o, k, st)| serde_json::json!({"origin": o, "kind": k, "state": st})).collect::<Vec<_>>()),
                    None => serde_json::Value::Null,
                };
                let _ = self.ui.evaluate_script(&format!("window.__perms&&window.__perms({v})"));
            }
            UserEvent::Cleared(ok) => {
                if self.cache_auto_clear {
                    self.cache_auto_clear = false;
                    log(&format!("[storage] cache cap: HTTP cache cleared through the engine ({})", if ok { "ok" } else { "failed" }));
                } else if !self.cache_cleared() {
                    self.toast(if ok { "Browsing data cleared" } else { "Some data could not be cleared" })
                }
            }
            UserEvent::OpenExternal(url) => self.open_external(url),
            UserEvent::Space(level, json, line) => self.on_space(level, json, line),
            UserEvent::Storage(v) => self.on_storage_event(v),
            UserEvent::CacheMeasured(b, before) => self.on_cache_measured(b, before),
            UserEvent::Ui(msg) => self.on_ui(&msg),
            UserEvent::PopupMsg(msg) => self.on_popup_msg(&msg),
            UserEvent::Content(id, msg) => self.on_content(id, &msg),
            UserEvent::Title(id, title) => {
                if let Some(i) = self.index_of(id) {
                    let url = self.tabs[i].url.clone();
                    self.history.set_title(&url, &title);
                    self.tabs[i].title = title;
                    self.tags_on_page(i, true);
                    self.dirty = true;
                    self.push_state();
                }
            }
            UserEvent::Load(id, url, done) => {
                if done {
                    self.on_painted(id);
                }
                if let Some(i) = self.index_of(id) {
                    let t = &mut self.tabs[i];
                    t.loading = !done;
                    t.hooks.unresponsive.set(0);
                    if !url.is_empty() && !url.starts_with("data:") {
                        if t.url != url {
                            t.favicon.clear();
                        }
                        t.url = url.clone();
                        *t.page_url.borrow_mut() = url.clone();
                    }
                    if done {
                        let title = t.title.clone();
                        self.history.touch(&url, &title);
                    } else if !url.is_empty() {
                        // committed (ContentLoading): this is the visit
                        let title = t.title.clone();
                        self.history.record(&url, &title);
                        // 0.4.8: a tagged tab keeps its pages under its tags
                        self.tags_on_page(i, false);
                    }
                    if done && !self.first_load_logged {
                        self.first_load_logged = true;
                        phase("startup", "first page finished loading", since_start());
                    }
                    #[cfg(windows)]
                    if let Some(v) = &self.tabs[i].view {
                        let m = !self.muted_sites.is_empty() && self.muted_sites.contains(&blocker::site_key(&url));
                        win::set_muted(v, m);
                    }
                    self.dirty = true;
                    self.push_state();
                }
                if let Some(i) = self.index_of(id) {
                    self.apply_site_zoom(i);
                }
            }
            UserEvent::OpenTab(opener, url, front) => {
                if front {
                    self.opening_popup = true;
                    self.open_tab(url, true);
                    self.opening_popup = false;
                    let _ = opener;
                } else {
                    let sw = self.settings.switch_to_new_tabs;
                    self.open_tab_at(url, sw, true, Some(opener));
                }
            }
            UserEvent::PopBlocked(url) => self.pop_blocked(&url),
            UserEvent::LinkMenu(opener, what, url) => match what.as_str() {
                "tab" => self.open_tab_at(url, false, true, Some(opener)),
                "front" => self.open_tab(url, true),
                "window" => self.spawn_window(Some(url)),
                "imgtab" => self.open_tab_at(url, false, true, Some(opener)),
                "search" => {
                    let q: String = url.chars().take(300).collect();
                    let u = self.settings.search_url.replace("%s", &percent_encode(q.trim()));
                    self.open_tab_at(u, true, true, Some(opener));
                }
                "bookmark" => {
                    self.bookmarks.add(store::BAR, &url, &url, false);
                    self.bookmarks.save();
                    self.push_bookmarks();
                    self.toast("Link saved to the bookmarks bar");
                }
                _ => {}
            },
            UserEvent::Favicon(id, uri) => {
                if let Some(i) = self.index_of(id) {
                    if uri.starts_with("http") || uri.starts_with("data:image") {
                        self.tabs[i].favicon = uri;
                        self.push_state();
                    }
                }
            }
            UserEvent::TextHit(seq, id, snip) => {
                let m = serde_json::json!({ "seq": seq, "id": id, "snip": snip });
                let _ = self.ui.evaluate_script(&format!("window.__textHit&&window.__textHit({m})"));
            }
            UserEvent::AdblockReady(bytes) => {
                if let Some(e) = blocker::from_serialized(&bytes) {
                    *self.engine.borrow_mut() = Some(e);
                    log("adblock: active");
                    let st = blocker::last_status();
                    *self.diag.engine.borrow_mut() = format!(
                        "fresh compile ({} KB, {}/{} lists ok)",
                        bytes.len() / 1024,
                        st.lists.iter().filter(|l| l.ok).count(),
                        st.lists.len()
                    );
                    self.toast("Ad blocker updated with the new lists");
                }
            }
            UserEvent::AdTab(id, url) => {
                if let Some(i) = self.index_of(id) {
                    self.diag.ev(id, "TAB_AD_CLOSED", &url, "");
                    if let Some(o) = self.last_active {
                        self.diag.ev(o, "TAB_AD_CLOSED", &url, "a tab this page opened turned into this ad");
                    }
                    self.blocked.set(self.blocked.get() + 1);
                    let was_active = i == self.active;
                    let back = self.last_active;
                    self.close(i);
                    if was_active {
                        if let Some(b) = back.and_then(|o| self.index_of(o)) {
                            self.select(b);
                        }
                    }
                    self.pop_toast();
                }
            }
            UserEvent::Diag(id, code, url, info) => self.diag.ev(id, code, &url, &info),
            UserEvent::Procs(p) => self.on_procs(p),
            UserEvent::Dropped(paths) => self.install_paths(paths),
            UserEvent::Ext(webstore::Ev::Updates(manual, res)) => self.on_ext_updates(manual, res),
            UserEvent::Ext(e) => self.on_ext_ev(e),
            UserEvent::CrxSeen(tab, uri, mime) => self.on_crx_seen(tab, uri, mime),
            UserEvent::ExtAdded(res, folder) => {
                let handled = self.ext_added_for_job(&folder, &res);
                if !handled { match res {
                    Ok((id, name)) => {
                        let path = std::path::Path::new(&folder);
                        let (popup, options) = crx::manifest_pages(path);
                        let (version, icon, warnings) = crx::manifest_extras(path);
                        let name = crx::display_name(path, &name);
                        self.extensions.retain(|e| e.id != id && e.folder != folder);
                        let n_warn = warnings.len();
                        self.extensions.push(crx::ExtInfo {
                            id,
                            name: name.clone(),
                            folder,
                            popup,
                            options,
                            enabled: true,
                            version,
                            store: false,
                            icon,
                            warnings,
                        });
                        crx::save_registry(&self.extensions);
                        log(&format!("[ext] extension added from a file or folder ({n_warn} warnings)"));
                        self.toast(&format!("Installed {name}"));
                        self.ext_push_store(true);
                        self.push_state();
                    }
                    Err(e) => {
                        log(&format!("[ext] the engine refused a dropped extension: {}", forensics::scrub(&e)));
                        self.toast(&format!("Could not install: {e}"))
                    }
                } }
            }
            UserEvent::ExtList(list) => {
                // the engine is the truth for id, name and on/off; our
                // registry adds the folder and the popup page
                let mut out = Vec::new();
                for (id, name, enabled) in list {
                    let mut e = self.ext_by_id(&id).cloned().unwrap_or_default();
                    if e.folder.is_empty() {
                        // loaded from the folder at start: find it by name
                        if let Ok(rd) = std::fs::read_dir(crx::ext_dir()) {
                            for d in rd.flatten() {
                                let txt = std::fs::read_to_string(d.path().join("manifest.json"))
                                    .unwrap_or_default();
                                if txt.contains(&format!("\"{name}\"")) {
                                    e.folder = d.path().to_string_lossy().to_string();
                                }
                            }
                        }
                    }
                    let path = std::path::Path::new(&e.folder);
                    let (popup, options) = crx::manifest_pages(path);
                    let (version, icon, warnings) = crx::manifest_extras(path);
                    let name = if e.folder.is_empty() { name } else { crx::display_name(path, &name) };
                    out.push(crx::ExtInfo { id, name, enabled, popup, options, folder: e.folder, version, store: e.store, icon, warnings });
                }
                self.extensions = out;
                crx::save_registry(&self.extensions);
                self.ext_push_store(false);
                self.push_state();
            }
            UserEvent::Toast(t) => self.toast(&t),
            UserEvent::PageFs(id, on) => self.on_page_fs(id, on),
            UserEvent::TabPerf(id, json) => self.on_tab_perf(id, &json),
            UserEvent::Later(what) => self.on_later(what),
            UserEvent::Nav(id) => {
                // pages that change their address without loading (YouTube,
                // most video sites' players) still count as visits
                if let Some(i) = self.index_of(id) {
                    let now_url = self.tabs[i].view.as_ref().and_then(|v| v.url().ok()).unwrap_or_default();
                    if now_url.starts_with("http") && now_url != self.tabs[i].url {
                        let title = self.tabs[i].title.clone();
                        self.tabs[i].url = now_url.clone();
                        *self.tabs[i].page_url.borrow_mut() = now_url.clone();
                        self.history.record(&now_url, &title);
                        self.dirty = true;
                    }
                }
                if self.active_id() == Some(id) {
                    self.push_state();
                }
            }
            UserEvent::Update(m) => self.on_update(m),
            UserEvent::EngineLoaded(cached, lists_changed, ms) => self.on_engine_loaded(cached.0, lists_changed, ms),
            UserEvent::DataLoaded(data, ms) => {
                let (h, st) = data.0;
                // pages visited in the first moments are kept on top of the file's
                let early = std::mem::take(&mut self.history.items);
                self.history = h;
                for v in early {
                    self.history.record(&v.url, &v.title);
                }
                let mut st = st;
                st.samples.append(&mut self.store.samples);
                self.store = st;
                self.data_loaded = true;
                phase("startup", &format!("history + usage samples read ({ms} ms on a worker)"), since_start());
            }
            UserEvent::PerfProcs(rows) => self.on_perf_procs(rows),
            UserEvent::PerfTab(id, json) => {
                if let Some(r) = self.perf_run.as_mut() {
                    r.tab_frames.insert(id, json);
                }
            }
        }
    }

    fn on_engine_loaded(&mut self, cached: Option<(adblock::Engine, bool)>, lists_changed: bool, ms: u64) {
        let (needs_build, note) = match cached {
            Some((e, stale)) => {
                if self.engine.borrow().is_none() {
                    *self.engine.borrow_mut() = Some(e);
                }
                let st = blocker::last_status();
                (
                    stale || lists_changed,
                    format!(
                        "cache loaded in {ms} ms ({} KB, built {} s ago, {}/{} lists ok){}",
                        st.engine_kb,
                        telemetry::now().saturating_sub(st.at),
                        st.lists.iter().filter(|l| l.ok).count(),
                        st.lists.len(),
                        if stale || lists_changed { "; rebuilding with the current lists" } else { "" }
                    ),
                )
            }
            None => (true, "no cache yet; downloading and compiling the lists".to_string()),
        };
        *self.diag.engine.borrow_mut() = note;
        phase("startup", &format!("ad-block engine ready ({ms} ms on a worker)"), since_start());
        self.engine_done = true;
        if needs_build && !self.secondary {
            let lists = self.settings.filter_lists.clone();
            let p = self.proxy.clone();
            let port = self.bridge_port;
            // compiling big filter lists recurses deeply: give the worker a big stack
            let _ = std::thread::Builder::new().stack_size(64 * 1024 * 1024).spawn(move || {
                log("adblock: downloading lists");
                if let Some(bytes) = blocker::build_serialized(&lists, port) {
                    log(&format!("adblock: compiled {} KB", bytes.len() / 1024));
                    let _ = p.send_event(UserEvent::AdblockReady(bytes));
                }
            });
        }
        self.maybe_open_pages();
    }

    /// Pages are built once the ad-block engine is in and the window is on
    /// screen (the "engine_wait" timer forces it after 2.5 s).
    fn maybe_open_pages(&mut self) {
        // 0.4.3: no longer waits for the window to be shown: the first page
        // view is built off screen right after the chrome view (it is shown
        // at DOMContentLoaded), so its renderer starts while the chrome draws
        if self.engine_wait && self.engine_done {
            self.end_engine_wait();
        }
    }

    /// Tab pages may be created now: build the visible ones.
    fn end_engine_wait(&mut self) {
        if !self.engine_wait {
            return;
        }
        // 0.4.4: while recovering, no page view is built before the chrome
        // has drawn (building one blocks this thread while the engine is slow)
        if self.recovering && !self.chrome_ready {
            return;
        }
        self.engine_wait = false;
        if self.tabs.is_empty() || self.locked {
            return;
        }
        let a = self.active.min(self.tabs.len() - 1);
        self.ensure_view(a);
        if let Some(r) = self.split.and_then(|id| self.index_of(id)) {
            self.ensure_view(r);
        }
        self.layout();
        if let Some(v) = &self.tabs[a].view {
            let _ = v.focus();
        }
        phase("startup", "first tab page created", since_start());
        self.push_state();
    }

    fn on_ui(&mut self, msg: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(msg) else { return };
        // 0.4.2: the chrome page's liveness answer (see check_chrome_alive)
        if v["cmd"] == "pong" {
            if self.ui_hang_logged {
                forensics::event("hang", &format!("chrome page answers again after {} s", self.ui_pong.elapsed().as_secs()));
                self.ui_hang_logged = false;
            }
            self.ui_pong = Instant::now();
            return;
        }
        let id = v["id"].as_u64();
        let cmd = v["cmd"].as_str().unwrap_or("");
        // 0.4.9: the hang report names the chrome command being handled
        forensics::set_detail(cmd);
        if !matches!(cmd, "ready" | "settings" | "extPopup" | "monitor" | "stats" | "chromeH" | "float" | "extMenu" | "menuClose") {
            self.close_popup();
        }
        if !matches!(cmd, "ready" | "stats" | "chromeH" | "tabMenu" | "menuClose" | "tabAct") {
            self.hide_menu();
        }
        if self.locked && !matches!(cmd, "ready" | "unlock" | "chromeH" | "overlay" | "profiles" | "profilePick" | "settingsOpened") {
            return;
        }
        if !cmd.starts_with("omni") && !matches!(cmd, "ready" | "stats" | "chromeH" | "perfState") {
            self.omni_hide();
        }
        if self.on_omni(cmd, &v) || self.on_perf_cmd(cmd, &v) {
            return;
        }
        if self.on_ui_settab(cmd, &v) || self.on_ui_profiles(cmd, &v) || self.on_ui_tags(cmd, &v) || self.on_ui_wintabs(cmd, &v) {
            return;
        }
        if self.on_ui_storage(cmd, &v) || self.on_ui_v43(cmd, &v) || self.on_ui_v4(cmd, &v) {
            return;
        }
        if self.on_ui_v3(cmd, &v) {
            return;
        }
        match cmd {
            "ready" => {
                self.push_state();
                self.push_bookmarks();
                // the chrome has its state: show the window now, already drawn
                phase("startup", "chrome ready", since_start());
                self.later("show_now", 30);
                self.chrome_ready = true;
                if self.recovering {
                    // the chrome shows "recovering" first; then the pages
                    self.later("open_pages_recover", 150);
                }
                if let Some(note) = storage::take_moved_note() {
                    self.toast(&note);
                }
                if self.space_level > 0 {
                    self.later("space_now", 1500);
                }
                if self.just_updated {
                    self.just_updated = false;
                    self.toast(&format!("Lemon is up to date: v{}", update::CURRENT));
                }
                if self.upd.is_some() {
                    self.push_update("available", serde_json::json!({}));
                }
            }
            "newTab" => {
                let home = self.settings.home_url.clone();
                self.open_tab(home, true);
                let _ = self.ui.focus();
                let _ = self.ui.evaluate_script("window.__focusUrl()");
            }
            "navigateNew" => {
                if let Some(url) = to_url(v["url"].as_str().unwrap_or(""), &self.settings.search_url)
                {
                    self.open_tab(url, true);
                }
            }
            "selectTab" => {
                if let Some(i) = id.and_then(|id| self.index_of(id)) {
                    self.select(i)
                }
            }
            "closeTab" => {
                if let Some(i) = id.and_then(|id| self.index_of(id)) {
                    self.close(i)
                }
            }
            "closeActive" => self.close(self.active),
            "cycle" => self.cycle(v["dir"].as_i64().unwrap_or(1)),
            "split" => self.toggle_split(),
            "pin" => {
                if let Some(i) = id.and_then(|id| self.index_of(id)) {
                    self.tabs[i].pinned = !self.tabs[i].pinned;
                    self.dirty = true;
                    self.push_state();
                }
            }
            "navigate" => {
                if let Some(url) = to_url(v["url"].as_str().unwrap_or(""), &self.settings.search_url)
                {
                    self.navigate_active(&url);
                }
            }
            "back" => self.nav_active(true),
            "forward" => self.nav_active(false),
            "reload" => self.reload_active(),
            "overlay" => {
                self.overlay = v["on"].as_bool().unwrap_or(false);
                self.monitor_open = v["name"].as_str() == Some("monitor");
                if v["name"].as_str() == Some("ext") {
                    self.refresh_extensions();
                }
                self.layout();
                if v["float"].as_bool() == Some(true) {
                    // 0.4.11: a floating panel keeps the keyboard (its search box)
                    let _ = self.ui.focus();
                } else if !self.overlay {
                    if let Some(Some(v)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) {
                        let _ = v.focus();
                    }
                }
            }
            "monitor" => {
                self.monitor_range = v["range"].as_u64().unwrap_or(3600).clamp(600, 86400);
                self.push_monitor();
            }
            "exportReport" => {
                let extra = serde_json::json!({
                    "settings": self.settings,
                    "tabs_open": self.tabs.len(),
                    "extensions": self.extensions.iter().map(|e| &e.name).collect::<Vec<_>>(),
                    "proxy_connections": self.bridge.as_ref().map(|b| b.stats.conns.load(Ordering::Relaxed)),
                    "proxy_failures": self.bridge.as_ref().map(|b| b.stats.failures.load(Ordering::Relaxed)),
                    "ads_blocked": self.blocked.get(),
                });
                match telemetry::export(&self.store, extra) {
                    Some(path) => {
                        self.toast(&format!("Saved {}", path.display()));
                        #[cfg(windows)]
                        let _ = crate::winx::show_in_folder(&path.display().to_string());
                    }
                    None => self.toast("Could not write the report"),
                }
            }
            "extPopup" => {
                if let Some(id) = v["id"].as_str() {
                    let id = id.to_string();
                    self.open_ext_popup(&id, v["x"].as_f64());
                }
            }
            "popupSize" => self.size_ext_popup(v["w"].as_f64().unwrap_or(0.0), v["h"].as_f64().unwrap_or(0.0)),
            "extAsk" => self.ext_answer(v["ok"].as_bool().unwrap_or(false)),
            "extStorePage" => {
                if let Some(id) = v["id"].as_str().filter(|i| webstore::valid_id(i)) {
                    self.open_tab(webstore::detail_url(id), true);
                }
            }
            "openStore" => {
                self.open_tab("https://chromewebstore.google.com/category/extensions".into(), true);
            }
            "closePopup" => self.close_popup_why("chrome"),
            "extOptions" => {
                let url = v["id"]
                    .as_str()
                    .and_then(|id| self.ext_by_id(id))
                    .filter(|e| !e.options.is_empty())
                    .map(|e| format!("chrome-extension://{}/{}", e.id, e.options.trim_start_matches('/')));
                if let Some(url) = url {
                    self.open_tab(url, true);
                }
            }
            "extEnable" => {
                #[cfg(windows)]
                if let Some(id) = v["id"].as_str() {
                    win::extension_action(&self.ui, id, Some(v["on"].as_bool().unwrap_or(true)), self.proxy.clone());
                }
            }
            "extRemove" => {
                if let Some(id) = v["id"].as_str() {
                    let id = id.to_string();
                    self.remove_extension(&id);
                    self.ext_push_store(true);
                }
            }
            "settings" => self.patch_settings(&v["patch"]),
            // usage card under the toolbar opened, closed or changed height
            "stats" => {
                let open = v["open"].as_bool().unwrap_or(false);
                let h = v["h"].as_f64().unwrap_or(0.0);
                let was = self.stats_open;
                self.stats_open = open;
                self.stats_h = if open { h } else { 0.0 };
                self.layout();
                if open && !was {
                    self.push_live();
                    // a fresh reading right away instead of waiting up to 30 s
                    self.last_sample = Instant::now();
                    #[cfg(windows)]
                    win::query_processes(&self.env, self.proxy.clone());
                }
            }
            // ad blocker on/off for the current tab's site
            "adblockSite" => {
                let Some(t) = self.tabs.get(self.active) else { return };
                let key = blocker::site_key(&t.page_url.borrow());
                if key.is_empty() {
                    return;
                }
                let allow = !v["block"].as_bool().unwrap_or(true);
                let mut list = self.settings.adblock_allow.clone();
                list.retain(|h| blocker::site_key(h) != key);
                if allow {
                    list.push(key);
                }
                self.patch_settings(&serde_json::json!({ "adblock_allow": list }));
                self.push_state();
            }
            // pause everywhere: minutes, 0 = resume, -1 = until Lemon restarts
            "adblockPause" => {
                let mins = v["mins"].as_i64().unwrap_or(0);
                let until = match mins {
                    0 => 0,
                    m if m < 0 => u64::MAX,
                    m => telemetry::now() + m as u64 * 60,
                };
                self.adblock_on.paused_until.set(until);
                self.rebuild_active();
                self.push_state();
            }
            _ => {}
        }
    }

    fn on_content(&mut self, id: u64, msg: &str) {
        let Some(i) = self.index_of(id) else { return };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(msg) else { return };
        match v["t"].as_str().unwrap_or("") {
            // 0.4.10: the Chrome Web Store page (webstore.js)
            "cws" => self.on_cws(id, &v),
            // page asks for its cosmetic rules; we use the URL we track,
            // never one the page claims
            "cos" => {
                let url = self.tabs[i].page_url.borrow().clone();
                if !(self.settings.cosmetic_filtering && self.adblock_on.applies_to(&url)) {
                    return;
                }
                let js = self
                    .engine
                    .borrow()
                    .as_ref()
                    .and_then(|e| blocker::cosmetic_script(e, &url));
                let custom = self.adblock_on.custom_css(&url);
                if let Some(view) = &self.tabs[i].view {
                    if let Some(js) = js {
                        let _ = view.evaluate_script(&js);
                    }
                    if !custom.is_empty() {
                        let css: Vec<String> = custom.iter().map(|s| format!("{s}{{display:none!important}}")).collect();
                        if let Ok(c) = serde_json::to_string(&css) {
                            let _ = view.evaluate_script(&format!(
                                "(()=>{{const st=document.createElement('style');(document.head||document.documentElement).appendChild(st);for(const r of {c}){{try{{st.sheet.insertRule(r,st.sheet.cssRules.length)}}catch(e){{}}}}}})()"
                            ));
                        }
                    }
                }
            }
            // classes and ids seen on the page -> generic hiding rules
            "cls" => {
                let url = self.tabs[i].page_url.borrow().clone();
                if !(self.settings.cosmetic_filtering && self.adblock_on.applies_to(&url)) {
                    return;
                }
                let list = |k: &str| -> Vec<String> {
                    v[k].as_array()
                        .map(|a| a.iter().filter_map(|x| x.as_str()).take(3000).map(String::from).collect())
                        .unwrap_or_default()
                };
                let js = self
                    .engine
                    .borrow()
                    .as_ref()
                    .and_then(|e| blocker::generic_css(e, &url, &list("c"), &list("i")));
                if let (Some((js, n)), Some(view)) = (js, &self.tabs[i].view) {
                    let _ = view.evaluate_script(&js);
                    self.diag.ev(id, "COSMETIC", &url, &format!("generic class/id rules: {n}"));
                }
            }
            // Ctrl+click / middle click on a link
            "openbg" => {
                let Some(url) = v["url"].as_str().filter(|u| u.starts_with("http://") || u.starts_with("https://")) else { return };
                if self.last_content_key.elapsed() < Duration::from_millis(250) {
                    return;
                }
                self.last_content_key = Instant::now();
                let front = v["front"].as_bool() == Some(true) || self.settings.switch_to_new_tabs;
                self.open_tab_at(url.to_string(), front, true, Some(id));
            }
            "pop" => {
                let u = v["u"].as_str().unwrap_or("").to_string();
                let src = v["s"].as_str().unwrap_or("");
                let why = format!(
                    "{} in {}{}",
                    v["r"].as_str().unwrap_or("?"),
                    v["h"].as_str().unwrap_or("?"),
                    if src.is_empty() { String::new() } else { format!(" · script {}", src.chars().take(200).collect::<String>()) }
                );
                self.diag.ev(id, "POP_GUARD", &u, &why);
                self.pop_blocked(&u);
                self.learn_ad_source(id, i, src, v["h"].as_str().unwrap_or(""));
            }
            "fsbar" => self.on_fsbar(&v),
            "zs" => self.on_zs(id, &v),
            "badsrc" => {
                let u = v["u"].as_str().unwrap_or("").to_string();
                let h = v["h"].as_str().unwrap_or("").to_string();
                self.diag.ev(id, "SRC_BLOCKED", &u, &format!("script or frame not created, in {h}"));
            }
            "guard" => {
                let h = v["h"].as_str().unwrap_or("").chars().take(200).collect::<String>();
                self.diag.ev(id, "GUARD_FRAME", &h, "");
            }
            // element picker result
            "pick" => {
                let sel = v["sel"].as_str().unwrap_or("").trim().to_string();
                let url = self.tabs[i].page_url.borrow().clone();
                let site = blocker::site_key(&url);
                if sel.is_empty() || sel.len() > 600 || site.is_empty() {
                    return;
                }
                let mut list = self.settings.custom_hide.clone();
                let line = format!("{site}##{sel}");
                if !list.contains(&line) {
                    list.push(line);
                }
                self.patch_settings(&serde_json::json!({ "custom_hide": list }));
                self.adblock_on.set_custom_all(&self.settings.custom_hide, &self.settings.custom_block, &self.settings.auto_block);
                if let Ok(css) = serde_json::to_string(&format!("{sel}{{display:none!important}}")) {
                    if let Some(view) = &self.tabs[i].view {
                        let _ = view.evaluate_script(&format!(
                            "(()=>{{const s=document.createElement('style');s.textContent={css};(document.head||document.documentElement).appendChild(s)}})()"
                        ));
                    }
                }
                self.diag.ev(id, "PICK", &url, &sel);
                self.pick_hosts = v["hosts"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str()).map(blocker::site_key).filter(|h| !h.is_empty() && *h != site).take(6).collect())
                    .unwrap_or_default();
                self.pick_hosts.dedup();
                self.push_state();
                if self.pick_hosts.is_empty() {
                    self.toast("Hidden on this site. Undo it in the shield panel");
                } else {
                    let _ = self.ui.focus();
                    let _ = self.ui.evaluate_script("window.__open('shield')");
                }
            }
            // shortcuts: only from a visible tab, and rate-limited so a page
            // cannot spam tabs open or closed
            "key" => {
                let visible = i == self.active || self.split == Some(id);
                if !visible {
                    return;
                }
                if v["k"].as_str() == Some("escape") {
                    self.close_popup();
                    self.hide_menu();
                    return;
                }
                let combo = v["combo"].as_str().unwrap_or("").chars().take(60).collect::<String>();
                let Some(action) = keys::lookup(&self.settings.hotkeys, &combo) else { return };
                let gap = if matches!(action.as_str(), "next_tab" | "prev_tab") { 90 } else { 200 };
                if self.last_content_key.elapsed() < Duration::from_millis(gap) {
                    return;
                }
                self.last_content_key = Instant::now();
                self.run_action(&action);
            }
            _ => {}
        }
    }

    fn cycle(&mut self, dir: i64) {
        let n = self.tabs.len() as i64;
        if n > 1 {
            let next = ((self.active as i64 + dir).rem_euclid(n)) as usize;
            self.select(next);
        }
    }

    fn navigate_active(&mut self, url: &str) {
        if settab::is_internal(url) {
            self.navigate_internal(url);
            return;
        }
        let idx = self.active;
        if let Some(t) = self.tabs.get_mut(idx) {
            t.url = url.to_string();
            *t.page_url.borrow_mut() = url.to_string();
        }
        match self.tabs.get(idx).and_then(|t| t.view.as_ref()) {
            Some(v) => {
                let _ = v.load_url(url);
                let _ = v.focus();
            }
            None => {
                self.active = usize::MAX;
                self.select(idx);
            }
        }
        self.dirty = true;
    }

    fn reload_active(&self) {
        if let Some(Some(v)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) {
            let _ = v.reload();
        }
    }

    fn patch_settings(&mut self, patch: &serde_json::Value) {
        let prev = self.settings.clone();
        self.patch_settings_inner(patch);
        self.after_settings_v43(&prev);
        // 0.4.9: guard lines, limits and reserve apply at once
        memguard::configure(&self.settings);
    }

    fn patch_settings_inner(&mut self, patch: &serde_json::Value) {
        let Ok(mut current) = serde_json::to_value(&self.settings) else { return };
        if let (Some(obj), Some(p)) = (current.as_object_mut(), patch.as_object()) {
            for (k, v) in p {
                if obj.contains_key(k) {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }
        if let Ok(mut new) = serde_json::from_value::<Settings>(current) {
            // New tabs open the chosen engine's page. Before 0.2.5 only the
            // address-bar search changed and new tabs kept opening DuckDuckGo,
            // which looked like the setting was ignored.
            if new.search_url != self.settings.search_url && patch.get("home_url").is_none() {
                let was_engine_home = settings::engine_home(&self.settings.search_url)
                    .is_some_and(|h| h == self.settings.home_url)
                    || settings::ENGINE_HOMES.iter().any(|(_, h)| *h == self.settings.home_url);
                if was_engine_home {
                    if let Some(h) = settings::engine_home(&new.search_url) {
                        new.home_url = h.to_string();
                    }
                }
            }
            let look_changed = new.theme != self.settings.theme || new.glass_auto != self.settings.glass_auto;
            let layout_changed =
                new.compact != self.settings.compact || new.tab_layout != self.settings.tab_layout;
            let proxy_changed = new.proxy != self.settings.proxy;
            let engine_changed = new.search_url != self.settings.search_url;
            let keys_changed = new.hotkeys != self.settings.hotkeys;
            let guard_changed = new.block_popups != self.settings.block_popups
                || new.popup_allow != self.settings.popup_allow
                || new.adblock_allow != self.settings.adblock_allow
                || new.adblock != self.settings.adblock;
            self.settings = new;
            storage::set_report_dir(&self.settings.download_dir);
            // settings that came from another window are already on disk;
            // writing them back would make the two windows reload each other
            if !self.external_apply {
                self.settings.save();
            }
            if engine_changed {
                let name = settings::engine_name(&self.settings.search_url);
                self.toast(&format!("Search engine: {name}. New tabs open it too"));
                // reopen a blank start page with the new engine
                let home = self.settings.home_url.clone();
                if let Some(t) = self.tabs.get(self.active) {
                    let on_start = settings::ENGINE_HOMES.iter().any(|(_, h)| t.url.trim_end_matches('/') == h.trim_end_matches('/'));
                    if on_start && t.url.trim_end_matches('/') != home.trim_end_matches('/') {
                        self.navigate_active(&home);
                    }
                }
            }
            self.adblock_on.on.set(self.settings.adblock);
            *self.adblock_on.allow.borrow_mut() =
                self.settings.adblock_allow.iter().map(|h| blocker::site_key(h)).collect();
            self.idm_on.set(self.settings.idm);
            if proxy_changed {
                if let Some(b) = &self.bridge {
                    b.set(self.settings.proxy.clone());
                }
            }
            self.adblock_on.popups.set(self.settings.block_popups);
            *self.adblock_on.popup_allow.borrow_mut() =
                self.settings.popup_allow.iter().map(|h| blocker::site_key(h)).collect();
            if guard_changed {
                self.rebuild_active();
            }
            if keys_changed {
                let js = format!("window.__lemonKeys={}", keys::page_json(&self.settings.hotkeys));
                for t in &self.tabs {
                    if let Some(v) = &t.view {
                        #[cfg(windows)]
                        win::add_doc_script(v, &js);
                        let _ = v.evaluate_script(&js);
                    }
                }
            }
            self.settings_mtime = std::fs::metadata(settings::data_dir().join("settings.json"))
                .and_then(|m| m.modified())
                .ok();
            if look_changed {
                let m = apply_material(&self.window, &self.settings, self.win_build);
                self.set_material(m);
                let bg = theme_solid(&self.settings.theme);
                // 0.4.8: only views still waiting for their first paint;
                // a drawn page keeps the white canvas pages expect
                for t in &self.tabs {
                    if let Some(v) = t.view.as_ref().filter(|_| !t.hooks.painted.get()) {
                        let _ = v.set_background_color(bg);
                    }
                }
            }
            if layout_changed {
                self.layout();
            }
        }
    }

    fn push_state(&self) {
        self.fs_sync();
        self.sync_ext_keys();
        self.wintabs_soon();
        let split_idx = self.split.and_then(|id| self.index_of(id));
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                #[cfg(windows)]
                let audio = t.view.as_ref().is_some_and(win::playing_audio);
                #[cfg(not(windows))]
                let audio = false;
                serde_json::json!({
                    "id": t.id,
                    "title": t.title,
                    "url": t.url,
                    "pinned": t.pinned,
                    "loading": t.loading && t.view.is_some(),
                    "active": i == self.active,
                    "split": Some(i) == split_idx,
                    "audio": audio,
                    "icon": t.favicon,
                    "seen": if i == self.active { 0 } else { t.seen },
                    "hold": t.hooks.hold.get(),
                    "tags": t.tags,
                    "muted": !self.muted_sites.is_empty() && self.muted_sites.contains(&blocker::site_key(&t.url)),
                    "state": match t.state() {
                        _ if settab::is_internal(&t.url) => "live",
                        TabState::Live => "live",
                        TabState::Frozen => "frozen",
                        TabState::Discarded => "discarded",
                    },
                })
            })
            .collect();
        let st0 = proxy::Stats::default();
        let st = self.bridge.as_ref().map(|b| &*b.stats).unwrap_or(&st0);
        let state = serde_json::json!({
            "tabs": tabs,
            "settings": self.settings,
            "blocked": self.blocked.get(),
            "adblock": {
                "site": self.tabs.get(self.active).map(|t| blocker::site_key(&t.page_url.borrow())).unwrap_or_default(),
                "site_on": self.tabs.get(self.active).is_some_and(|t| {
                    !self.adblock_on.allow.borrow().contains(&blocker::site_key(&t.page_url.borrow()))
                }),
                "paused_until": match self.adblock_on.paused_until.get() {
                    u64::MAX => -1i64,
                    0 => 0,
                    u => if u > telemetry::now() { u as i64 } else { 0 },
                },
                "now": telemetry::now(),
            },
            "split": self.split.is_some(),
            "nav": self.nav_state(),
            "closed_n": self.closed.len(),
            "closed": self.closed.iter().enumerate().rev().take(25).map(|(i, c)| serde_json::json!({"i": i, "url": c.url, "title": c.title, "icon": if c.icon.len() < 4096 { c.icon.as_str() } else { "" }, "at": c.at, "tags": c.tags})).collect::<Vec<_>>(),
            "now": now_ms(),
            "pid": std::process::id(),
            "zoom": self.tabs.get(self.active).map(|t| self.zoom_for(&t.url)).unwrap_or(1.0),
            "fa": self.ui_fa(),
            "recovering": self.recovering,
            "disk": self.space_json,
            "data_dir": storage::root().display().to_string(),
            "dl_dir": self.dl_default_dir(),
            "dl_win": browse::windows_downloads(),
            "version": update::CURRENT,
            "install_kind": update::kind(),
            "keys": keys::ui_json(&self.settings.hotkeys),
            "update_last": self.upd_memo.last_check,
            "update_new": self.upd.as_ref().filter(|r| r.version != self.upd_memo.skip).map(|r| r.version.clone()),
            // the picker comes first; the password after a profile is picked
            "locked": self.locked && !self.picking,
            "picking": self.picking,
            "profile": {
                "id": self.profile.id,
                "name": self.profile.name,
                "color": self.profile.color,
                "has_pw": self.profile.has_password(),
                "lock_private": self.profile.lock_private,
                "private_open": self.private_open,
                "secondary": self.secondary,
                "initials": self.profile.initials,
                "font": self.profile.font,
                "fg": self.profile.fg,
                "image": self.profile.image,
            },
            "material": self.material,
            "pick_hosts": self.pick_hosts,
            "auto_rules": self.settings.auto_block,
            "custom_rules": self.tabs.get(self.active).map(|t| {
                let site = blocker::site_key(&t.page_url.borrow());
                self.settings.custom_hide.iter().chain(self.settings.custom_block.iter()).chain(self.settings.auto_block.iter())
                    .filter(|l| l.starts_with(&format!("{site}##")) || l.starts_with(&format!("{site}|")) || l.starts_with("*|"))
                    .cloned().collect::<Vec<_>>()
            }).unwrap_or_default(),
            "bm_on": self.tabs.get(self.active).is_some_and(|t| self.bookmarks.find_url(&t.url).is_some()),
            "popups_site_on": self.tabs.get(self.active).is_some_and(|t| {
                !self.adblock_on.popup_allow.borrow().contains(&blocker::site_key(&t.page_url.borrow()))
            }),
            "extensions": self.extensions,
            // 0.4.11: per extension: side panel page, popup shortcut
            "ext_more": self.extensions.iter().map(|e| (e.id.clone(), serde_json::json!({
                "side": !crx::side_panel_cached(&e.folder).is_empty(),
            }))).collect::<serde_json::Map<String, serde_json::Value>>(),
            "idm_found": idm_path().is_some(),
            "bridge": {
                "port": self.bridge_port,
                "conns": st.conns.load(Ordering::Relaxed),
                "down": st.down.load(Ordering::Relaxed),
                "up": st.up.load(Ordering::Relaxed),
                "failures": st.failures.load(Ordering::Relaxed),
            },
        });
        let _ = self
            .ui
            .evaluate_script(&format!("window.__state&&window.__state({state})"));
        // 0.4.9: the guard's view of which tabs are on screen / protected
        self.guard_sync();
    }

    fn save_session(&self) {
        self.save_session_why("tick");
    }

    /// 0.4.13: written at once on every tab close (and the other places
    /// that call save_session), with the reason, so a restart always sees
    /// the tabs as they were. Before, a close was only marked dirty and
    /// written by the 5 s tick or at a clean shutdown; ending Lemon any
    /// other way (Task Manager while it hung, a Windows shutdown, a crash of
    /// lemon.exe, a failed rename on a busy disk) brought closed tabs back.
    fn save_session_why(&self, why: &str) {
        // a second window must not overwrite the main window's tabs, and a
        // locked window has none to save
        if self.secondary || self.locked || self.closing || self.picking {
            return;
        }
        let tabs = self
            .tabs
            .iter()
            .map(|t| SavedTab {
                url: t.url.clone(),
                title: t.title.clone(),
                pinned: t.pinned,
                icon: if t.favicon.len() < 2048 { t.favicon.clone() } else { String::new() },
                seen: t.seen,
                tags: t.tags.clone(),
            })
            .collect();
        let closed: Vec<settings::ClosedTab> = self.closed.iter().map(|c| settings::ClosedTab { icon: if c.icon.len() < 2048 { c.icon.clone() } else { String::new() }, ..c.clone() }).collect();
        settings::session_of(tabs, self.active, &closed, why, now_ms()).save();
    }
}

// ------------------------------------------------------------------ 0.3.0
// windows, profiles, bookmarks, history, pop-ups, tab search
impl App {
    fn restore(&mut self, session: Session) {
        if self.closed.is_empty() && !session.closed.is_empty() {
            self.closed = session.closed.clone();
        }
        if session.tabs.is_empty() {
            let home = self.settings.home_url.clone();
            self.open_tab(home, true);
            return;
        }
        for t in &session.tabs {
            let id = self.alloc_id();
            self.tabs.push(Tab {
                id,
                url: t.url.clone(),
                title: t.title.clone(),
                pinned: t.pinned,
                loading: false,
                view: None,
                frozen: false,
                hidden_since: Instant::now(),
                page_url: Rc::new(RefCell::new(t.url.clone())),
                favicon: t.icon.clone(),
                hooks: Rc::default(),
                low: false,
                suspend_retry: None,
                seen: t.seen,
                tags: t.tags.clone(),
            });
        }
        let idx = session.active.min(self.tabs.len() - 1);
        self.active = usize::MAX;
        // 0.4.9: a session that ended out of memory on the active tab's
        // site restores that tab asleep (before select would build it)
        self.active = idx;
        self.apply_oom_marker();
        self.active = usize::MAX;
        self.select(idx);
        if settab::is_internal(&self.tabs[idx].url) {
            log("[startup] the restored active tab is Settings: no page is loaded until another tab is picked");
        }
    }

    /// The window's X. Returns true when the process can end now.
    /// 0.4.1: the window disappears first; saving and closing the pages
    /// happen after, out of sight (before, the pages were torn down one by
    /// one in a visible, frozen window).
    fn on_close(&mut self) -> bool {
        let t0 = Instant::now();
        self.close_t0 = Some(t0);
        let ms = |t: Instant| t.elapsed().as_millis() as u64;
        self.window.set_visible(false);
        phase("shutdown", "window hidden", ms(t0));
        self.tags_flush();
        self.tags_open_until = 0;
        if !self.locked {
            self.save_session_why("shutdown");
        }
        if self.data_loaded {
            self.history.save();
        }
        phase("shutdown", "session and history saved", ms(t0));
        if self.secondary {
            store::unregister_window();
            self.teardown();
            return true;
        }
        if store::other_windows() == 0 {
            self.teardown();
            return true;
        }
        // other windows of this profile still use our proxy bridge: hide,
        // free every page, and end once they are gone
        log("main window closed; waiting for the other windows");
        self.closing = true;
        self.tabs.clear();
        self.popup = None;
        self.window.set_visible(false);
        false
    }

    /// Close every page while the window is hidden, helper views first.
    fn teardown(&mut self) {
        let t0 = self.close_t0.unwrap_or_else(Instant::now);
        self.perf_run = None;
        self.omni = None;
        self.menu = None;
        self.popup = None;
        let n = self.tabs.iter().filter(|t| t.view.is_some()).count();
        self.tabs.clear();
        phase("shutdown", &format!("{n} tab pages closed"), t0.elapsed().as_millis() as u64);
    }

    /// Show the window once (after the chrome's first paint, or by the
    /// fallback timer).
    fn show_window(&mut self, why: &str) {
        if self.shown || self.closing {
            return;
        }
        self.shown = true;
        self.window.set_visible(true);
        self.window.set_focus();
        phase("startup", &format!("window shown ({why})"), since_start());
        // let the window paint once before the first page view is created
        self.later("open_pages", 16);
    }

    /// A new Lemon window. It is its own process that joins this profile's
    /// engine, so a crash in one window never takes the other down.
    fn spawn_window(&mut self, url: Option<String>) {
        let Ok(exe) = std::env::current_exe() else { return };
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--profile").arg(&self.profile.id);
        if let Some(u) = url {
            cmd.arg("--new-window").arg(u);
        }
        if !self.locked {
            cmd.arg("--unlock").arg(&self.token);
        }
        if cmd.spawn().is_err() {
            self.toast("Could not open a new window");
        }
    }

    fn open_profile(&mut self, id: &str) {
        if id == self.profile.id {
            self.spawn_window(None);
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        if std::process::Command::new(exe).arg("--profile").arg(id).spawn().is_err() {
            self.toast("Could not open that profile");
        }
    }

    fn pop_blocked(&mut self, url: &str) {
        self.blocked.set(self.blocked.get() + 1);
        log(&format!("pop-up blocked: {}", url.chars().take(120).collect::<String>()));
        self.pop_toast();
    }

    /// A script that keeps trying to open pop-ups from inside a frame, and is
    /// from neither that frame's site nor the page's, is an ad source: after
    /// it has been caught twice, it is blocked on this site from the next load.
    fn learn_ad_source(&mut self, tab: u64, idx: usize, script: &str, frame_host: &str) {
        if script.is_empty() || !self.settings.block_popups || !script.contains("://") {
            return;
        }
        let host = blocker::host_of(script);
        if blocker::shared_cdn(&host) {
            return;
        }
        let page = self.tabs[idx].page_url.borrow().clone();
        let site = blocker::site_key(&page);
        let ss = blocker::site_key(script);
        if host.is_empty() || site.is_empty() || ss == site || ss == blocker::site_key(frame_host) {
            return;
        }
        let line = format!("{site}|{host}");
        if self.settings.auto_block.contains(&line) {
            return;
        }
        let n = self.learn_counts.entry(line.clone()).or_insert(0);
        *n += 1;
        if *n < 2 {
            return;
        }
        let mut list = self.settings.auto_block.clone();
        list.push(line);
        if list.len() > 500 {
            list.remove(0);
        }
        self.patch_settings(&serde_json::json!({ "auto_block": list }));
        self.adblock_on.set_custom_all(&self.settings.custom_hide, &self.settings.custom_block, &self.settings.auto_block);
        self.diag.ev(tab, "LEARNED", &host, &format!("ad source for {site}: blocked from the next page load"));
        self.push_bad_map();
        self.toast(&format!("Learned an ad source ({host}). Blocked from the next page load"));
        self.push_state();
    }

    // ---------------------------------------------------------- full screen

    fn on_page_fs(&mut self, id: u64, on: bool) {
        let active = self.tabs.get(self.active).map(|t| t.id) == Some(id);
        if on {
            if active && self.fs.is_none() && self.settings.video_full_screen {
                self.enter_fs(true);
            }
        } else if self.fs == Some(true) && active {
            self.exit_fs();
        }
    }

    fn toggle_fullscreen(&mut self) {
        if self.fs.is_some() {
            self.exit_fs();
        } else {
            self.enter_fs(false);
        }
    }

    fn enter_fs(&mut self, video: bool) {
        self.close_popup();
        self.fs = Some(video);
        self.fs_last.borrow_mut().clear();
        self.window.set_fullscreen(Some(tao::window::Fullscreen::Borderless(None)));
        self.layout();
        self.fs_sync();
    }

    fn exit_fs(&mut self) {
        if self.fs.is_none() {
            return;
        }
        // the video first: leaving it after the window shrinks made the page
        // lay out twice, at the old size and then the new one
        if let Some(v) = self.tabs.get(self.active).and_then(|t| t.view.as_ref()) {
            let _ = v.evaluate_script("document.fullscreenElement&&document.exitFullscreen().catch(()=>{})");
        }
        self.fs = None;
        for t in &self.tabs {
            if let Some(v) = &t.view {
                let _ = v.evaluate_script("window.__lemonFsDown&&window.__lemonFsDown({on:false})");
            }
        }
        self.fs_exit_at = Some(Instant::now());
        self.window.set_fullscreen(None);
        self.layout();
    }

    /// The window finished resizing: how long leaving full screen took.
    fn note_resized(&mut self) {
        if let Some(t) = self.fs_exit_at.take() {
            let ms = t.elapsed().as_millis();
            let id = self.tabs.get(self.active).map(|t| t.id).unwrap_or(0);
            self.diag.ev(id, "FS_EXIT", "", &format!("window back in {ms} ms"));
        }
    }

    /// Hand the lemon its data: the frame that holds full screen shows it.
    fn fs_sync(&self) {
        if self.fs.is_none() {
            return;
        }
        let Some(view) = self.tabs.get(self.active).and_then(|t| t.view.as_ref()) else { return };
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| serde_json::json!({"id": t.id, "title": t.title, "icon": t.favicon, "active": i == self.active}))
            .collect();
        let last = self.store.samples.last();
        let data = serde_json::json!({
            "on": true,
            "browser": self.fs == Some(false),
            "tabs": tabs,
            "ram": last.map(|s| s.total_mb.round()).unwrap_or(0.0),
            "cpu": last.map(|s| s.total_cpu.round()).unwrap_or(0.0),
            "blocked": self.blocked.get(),
        });
        // only when something changed: no work for the page while you watch
        let js = format!("window.__lemonFsDown&&window.__lemonFsDown({data})");
        if *self.fs_last.borrow() != js {
            let _ = view.evaluate_script(&js);
            *self.fs_last.borrow_mut() = js;
        }
    }

    fn on_fsbar(&mut self, v: &serde_json::Value) {
        if self.fs.is_none() {
            return;
        }
        match v["a"].as_str().unwrap_or("") {
            "ready" => {
                self.fs_last.borrow_mut().clear();
                self.fs_sync();
            }
            "exit" => self.exit_fs(),
            "newtab" => {
                self.exit_fs();
                self.on_ui(r#"{"cmd":"newTab"}"#);
            }
            "tab" => {
                let want = v["id"].as_u64().unwrap_or(0);
                if let Some(j) = self.index_of(want) {
                    if self.fs == Some(true) {
                        // a video's full screen belongs to its tab: carry on as F11
                        if let Some(view) = self.tabs.get(self.active).and_then(|t| t.view.as_ref()) {
                            let _ = view.evaluate_script("document.fullscreenElement&&document.exitFullscreen().catch(()=>{})");
                        }
                        self.fs = Some(false);
                    }
                    self.select(j);
                    self.layout();
                    self.fs_sync();
                }
            }
            _ => {}
        }
    }

    /// Hand the newest blocked-source list to every open tab: frames loaded
    /// from now on (F5 included) use it.
    fn push_bad_map(&self) {
        let js = format!("window.__lemonBadMap={};", self.adblock_on.blocked_hosts_json());
        for t in &self.tabs {
            if let Some(v) = &t.view {
                #[cfg(windows)]
                win::add_doc_script(v, &js);
                let _ = v.evaluate_script(&js);
            }
        }
    }

    fn pop_toast(&mut self) {
        if self.last_pop_toast.elapsed() > Duration::from_secs(8) {
            self.last_pop_toast = Instant::now();
            self.toast("Pop-up blocked. To allow this site: shield button, Block pop-ups off");
        }
    }

    /// New page view for the active tab, so a changed pop-up rule applies
    /// (the guard is part of how a view is built).
    fn rebuild_active(&mut self) {
        let idx = self.active;
        if let Some(t) = self.tabs.get_mut(idx) {
            if t.view.take().is_some() {
                t.frozen = false;
                self.active = usize::MAX;
                self.select(idx);
            }
        }
    }

    fn bookmark_active(&mut self) {
        let Some(t) = self.tabs.get(self.active) else { return };
        if !(t.url.starts_with("http://") || t.url.starts_with("https://")) {
            return;
        }
        let (url, title) = (t.url.clone(), if t.title.is_empty() { t.url.clone() } else { t.title.clone() });
        match self.bookmarks.find_url(&url) {
            Some(id) => {
                if !self.private_open {
                    let _ = self.ui.evaluate_script("window.__open('library','bookmarks')");
                    return;
                }
                self.bookmarks.delete(id);
                self.toast("Bookmark removed");
            }
            None => {
                let id = self.bookmarks.add(store::BAR, &title, &url, false);
                self.toast("Saved to the bookmarks bar");
                let _ = self.ui.evaluate_script(&format!("window.__bmAdded&&window.__bmAdded({id})"));
            }
        }
        self.bookmarks.save();
        self.push_bookmarks();
        self.push_state();
    }

    fn push_bookmarks(&self) {
        let data = if self.private_open {
            serde_json::json!({ "open": true, "nodes": self.bookmarks.nodes })
        } else {
            serde_json::json!({ "open": false, "nodes": [] })
        };
        let _ = self.ui.evaluate_script(&format!("window.__bookmarks&&window.__bookmarks({data})"));
    }

    fn push_history(&self, q: &str) {
        let data = if self.private_open {
            serde_json::json!({ "open": true, "items": self.history.search(q, 400) })
        } else {
            serde_json::json!({ "open": false, "items": [] })
        };
        let _ = self.ui.evaluate_script(&format!("window.__history&&window.__history({data})"));
    }

    /// Settings changed by another window of this profile (proxy, look).
    fn apply_external_settings(&mut self) {
        let m = std::fs::metadata(settings::data_dir().join("settings.json")).and_then(|m| m.modified()).ok();
        if m.is_none() || m == self.settings_mtime {
            return;
        }
        self.settings_mtime = m;
        let fresh = Settings::load();
        if let Ok(patch) = serde_json::to_value(&fresh) {
            self.external_apply = true;
            self.patch_settings(&patch);
            self.external_apply = false;
            self.push_state();
        }
    }

    fn save_profile(&mut self) {
        let mut list = store::load_profiles();
        if let Some(p) = list.iter_mut().find(|p| p.id == self.profile.id) {
            *p = self.profile.clone();
        } else {
            list.push(self.profile.clone());
        }
        store::save_profiles(&list);
    }

    fn push_profiles(&self) {
        let all = store::load_profiles();
        let prefs = store::profile_prefs();
        let def = store::default_profile_id(&all, &prefs);
        let list: Vec<_> = all
            .into_iter()
            .map(|p| {
                serde_json::json!({
                    "id": p.id, "name": p.name, "color": p.color,
                    "has_pw": p.has_password(), "current": p.id == self.profile.id,
                    "initials": p.initials, "font": p.font, "fg": p.fg, "image": p.image,
                    "running": p.id == self.profile.id || store::profile_running(&p.id),
                    "default": p.id == def,
                })
            })
            .collect();
        let _ = self.ui.evaluate_script(&format!(
            "window.__profiles&&window.__profiles({},{})",
            serde_json::Value::from(list),
            serde_json::json!({ "picker": prefs.picker_on(2), "picker_set": prefs.picker_set, "picking": self.picking })
        ));
    }

    /// wrong passwords: a growing wait after the third try
    fn check_pw(&mut self, pw: &str) -> bool {
        if Instant::now() < self.try_after {
            let secs = self.try_after.duration_since(Instant::now()).as_secs() + 1;
            self.toast(&format!("Wait {secs} s before trying again"));
            return false;
        }
        if self.profile.verify(pw) {
            self.bad_tries = 0;
            return true;
        }
        self.bad_tries += 1;
        if self.bad_tries >= 3 {
            self.try_after = Instant::now() + Duration::from_secs(5 * (self.bad_tries as u64 - 2).min(12));
        }
        self.toast("Wrong password");
        false
    }

    /// Commands added in 0.3.0. Returns true when handled.
    fn on_ui_v3(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        let str_of = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match cmd {
            "fullscreen" => self.toggle_fullscreen(),
            // where the chrome ends; pages start below it
            "chromeH" => {
                let y = v["y"].as_f64().unwrap_or(0.0);
                if (y - self.chrome_y).abs() >= 1.0 {
                    self.chrome_y = y;
                    self.layout();
                }
            }
            "newWindow" => self.spawn_window(v["url"].as_str().map(String::from)),
            "newTabBg" => {
                let home = self.settings.home_url.clone();
                self.open_tab_at(home, false, true, None);
            }
            "popupSite" => {
                let Some(t) = self.tabs.get(self.active) else { return true };
                let key = blocker::site_key(&t.page_url.borrow());
                if key.is_empty() {
                    return true;
                }
                let mut list = self.settings.popup_allow.clone();
                list.retain(|h| blocker::site_key(h) != key);
                if v["allow"].as_bool() == Some(true) {
                    list.push(key);
                }
                self.patch_settings(&serde_json::json!({ "popup_allow": list }));
                self.push_state();
            }
            // ---- lock
            "unlock" => {
                if !self.locked {
                    return true;
                }
                if self.check_pw(&str_of("pw")) {
                    self.locked = false;
                    self.private_open = !self.profile.lock_private;
                    let session = self.pending.take().unwrap_or_default();
                    self.restore(session);
                    self.layout();
                    self.push_bookmarks();
                } else {
                    let _ = self.ui.evaluate_script("window.__lockFail&&window.__lockFail()");
                }
                self.push_state();
            }
            "lockProfile" => {
                if !self.profile.has_password() {
                    self.toast("Set a password for this profile first");
                    return true;
                }
                self.save_session();
                self.pending = Some(Session::load());
                self.split = None;
                self.tabs.clear();
                self.popup = None;
                self.active = 0;
                self.locked = true;
                self.private_open = false;
                self.push_bookmarks();
                self.push_state();
            }
            "unlockPrivate" => {
                if self.check_pw(&str_of("pw")) {
                    self.private_open = true;
                    self.push_bookmarks();
                    self.push_history("");
                } else {
                    let _ = self.ui.evaluate_script("window.__lockFail&&window.__lockFail()");
                }
                self.push_state();
            }
            "lockPrivate" => {
                if self.profile.lock_private {
                    self.private_open = false;
                    self.push_bookmarks();
                    self.push_history("");
                    self.push_state();
                }
            }
            // ---- diagnostics
            "diagLive" => {
                self.diag_open = true;
                let id = self.active_id().unwrap_or(0);
                let mut live = self.diag.live(id);
                live["site"] = serde_json::Value::from(self.tabs.get(self.active).map(|t| blocker::site_key(&t.page_url.borrow())).unwrap_or_default());
                live["lists"] = serde_json::to_value(blocker::last_status()).unwrap_or_default();
                let _ = self.ui.evaluate_script(&format!("window.__diag&&window.__diag({live})"));
            }
            "diagClose" => self.diag_open = false,
            "diagClear" => {
                self.diag.clear();
                self.toast("Diagnostics cleared. Reload the page and repeat what went wrong");
            }
            "diagExport" => {
                let tabs: Vec<_> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| serde_json::json!({
                        "id": t.id, "url": t.url, "active": i == self.active,
                        "state": match t.state() { TabState::Live => "live", TabState::Frozen => "frozen", TabState::Discarded => "discarded" },
                    }))
                    .collect();
                let s = &self.settings;
                let env = serde_json::json!({
                    "webview2_runtime": wry::webview_version().unwrap_or_default(),
                    "os": format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
                    "material": self.material,
                    "window": if self.secondary { "second window" } else { "main window" },
                    "settings": {
                        "adblock": s.adblock, "cosmetic_filtering": s.cosmetic_filtering, "block_popups": s.block_popups,
                        "adblock_allow": s.adblock_allow, "popup_allow": s.popup_allow,
                        "custom_hide": s.custom_hide, "custom_block": s.custom_block, "auto_block": s.auto_block,
                        "low_memory": s.low_memory, "process_per_site": s.process_per_site, "lite_js": s.lite_js,
                        "disable_gpu": s.disable_gpu, "proxy_mode": s.proxy.mode, "filter_lists": s.filter_lists,
                    },
                    "paused": self.adblock_on.paused(),
                    "lists_last_compile": blocker::last_status(),
                    "extensions": self.extensions.iter().map(|e| (&e.name, e.enabled)).collect::<Vec<_>>(),
                    "blocked_total": self.blocked.get(),
                });
                match self.diag.export(env, serde_json::Value::from(tabs)) {
                    Some(path) => {
                        self.toast(&format!("Saved {}", path.display()));
                        #[cfg(windows)]
                        let _ = crate::winx::show_in_folder(&path.display().to_string());
                    }
                    None => self.toast("Could not save the report"),
                }
            }
            // ---- element picker and the user's own rules
            "pickStart" => {
                self.overlay = false;
                let _ = self.ui.evaluate_script("window.__open(null)");
                self.layout();
                if let Some(Some(v)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) {
                    let _ = v.focus();
                    let _ = v.evaluate_script("window.__lemonPick&&window.__lemonPick()");
                }
            }
            "customRemove" => {
                let line = str_of("line");
                let mut h = self.settings.custom_hide.clone();
                let mut b = self.settings.custom_block.clone();
                let mut au = self.settings.auto_block.clone();
                h.retain(|l| *l != line);
                b.retain(|l| *l != line);
                au.retain(|l| *l != line);
                self.patch_settings(&serde_json::json!({ "custom_hide": h, "custom_block": b, "auto_block": au }));
                self.adblock_on.set_custom_all(&self.settings.custom_hide, &self.settings.custom_block, &self.settings.auto_block);
                self.push_bad_map();
                self.adblock_on.set_custom_all(&self.settings.custom_hide, &self.settings.custom_block, &self.settings.auto_block);
                self.rebuild_active();
                self.push_state();
            }
            "blockHost" => {
                let host = blocker::site_key(&str_of("host"));
                let Some(t) = self.tabs.get(self.active) else { return true };
                let site = if v["all"].as_bool() == Some(true) { "*".to_string() } else { blocker::site_key(&t.page_url.borrow()) };
                if host.is_empty() || site.is_empty() {
                    return true;
                }
                let mut b = self.settings.custom_block.clone();
                let line = format!("{site}|{host}");
                if !b.contains(&line) {
                    b.push(line);
                }
                self.patch_settings(&serde_json::json!({ "custom_block": b }));
                self.adblock_on.set_custom_all(&self.settings.custom_hide, &self.settings.custom_block, &self.settings.auto_block);
                self.pick_hosts.retain(|h| *h != host);
                self.rebuild_active();
                self.toast(&format!("{host} blocked"));
                self.push_state();
            }
            "pickDone" => {
                self.pick_hosts.clear();
                self.push_state();
            }
            "profileAvatar" => {
                // two letters, or one emoji (0.4.7; an emoji with a skin tone
                // or a ZWJ sequence is several chars)
                let ini = str_of("initials");
                let ini = ini.trim();
                let emoji = ini.chars().any(|c| (c as u32) >= 0x2000 && !c.is_alphanumeric());
                self.profile.initials = ini.chars().take(if emoji { 12 } else { 2 }).collect();
                self.profile.font = str_of("font").chars().take(40).collect();
                self.profile.fg = str_of("fg").chars().take(9).collect();
                let img = str_of("image");
                if img.is_empty() || (img.starts_with("data:image/") && img.len() < 40_000) {
                    self.profile.image = img;
                } else {
                    self.toast("That picture is too big");
                }
                self.save_profile();
                self.push_profiles();
                self.push_state();
            }
            // ---- profiles
            "profiles" => self.push_profiles(),
            "profileOpen" => {
                let id = str_of("id");
                self.open_profile(&id);
            }
            "profileNew" => {
                let name = str_of("name").trim().chars().take(40).collect::<String>();
                if name.is_empty() {
                    return true;
                }
                let colors = ["#7FE3B5", "#9AD1FF", "#B892FF", "#FF8FB1", "#ECBA48", "#F5E663"];
                let mut list = store::load_profiles();
                let p = store::Profile {
                    id: store::new_profile_id(&name),
                    name,
                    color: colors[list.len() % colors.len()].into(),
                    ..Default::default()
                };
                let id = p.id.clone();
                // 0.4.8: a new profile starts with this profile's download
                // choices (folder, ask, remember) and language, so its files
                // do not fall back to Windows' Downloads on C:. Everything
                // else is fresh, as before.
                profiles::seed_new_profile(&id, &self.settings);
                list.push(p);
                store::save_profiles(&list);
                self.push_profiles();
                self.open_profile(&id);
            }
            "profileRename" => {
                let name = str_of("name").trim().chars().take(40).collect::<String>();
                if !name.is_empty() {
                    self.profile.name = name;
                    self.save_profile();
                    self.push_profiles();
                    self.push_state();
                }
            }
            "profileColor" => {
                self.profile.color = str_of("color");
                self.save_profile();
                self.push_profiles();
                self.push_state();
            }
            // set, change or remove (empty "new") this profile's password
            "profilePassword" => {
                if self.profile.has_password() && !self.check_pw(&str_of("old")) {
                    return true;
                }
                let new = str_of("new");
                if !new.is_empty() && new.chars().count() < 4 {
                    self.toast("Use at least 4 characters");
                    return true;
                }
                self.profile.set_password(&new);
                self.save_profile();
                self.private_open = true;
                self.toast(if new.is_empty() { "Password removed" } else { "Password saved" });
                let _ = self.ui.evaluate_script("window.__pwSaved&&window.__pwSaved()");
                self.push_profiles();
                self.push_state();
            }
            "profileLockPrivate" => {
                if !self.profile.has_password() {
                    self.toast("Set a password for this profile first");
                    return true;
                }
                self.profile.lock_private = v["on"].as_bool().unwrap_or(false);
                self.save_profile();
                self.push_state();
            }
            // ---- bookmarks
            "bmToggle" => self.bookmark_active(),
            "bookmarks" => {
                self.bookmarks = store::Bookmarks::load();
                self.push_bookmarks();
            }
            _ if cmd.starts_with("bm") => {
                if !self.private_open {
                    return true;
                }
                // another window may have changed them
                self.bookmarks = store::Bookmarks::load();
                let id = v["id"].as_u64().unwrap_or(0);
                match cmd {
                    "bmAdd" => {
                        let parent = v["parent"].as_u64().unwrap_or(store::BAR);
                        let folder = v["folder"].as_bool() == Some(true);
                        let mut url = str_of("url");
                        if !folder {
                            match to_url(&url, &self.settings.search_url) {
                                Some(u) if u.starts_with("http") => url = u,
                                _ => {
                                    self.toast("That address does not look right");
                                    return true;
                                }
                            }
                        }
                        let title = str_of("title");
                        let title = if title.trim().is_empty() { url.clone() } else { title };
                        self.bookmarks.add(parent, &title, &url, folder);
                    }
                    "bmAddCurrent" => {
                        if let Some(t) = self.tabs.get(self.active) {
                            if t.url.starts_with("http") {
                                let (u, ti) = (t.url.clone(), if t.title.is_empty() { t.url.clone() } else { t.title.clone() });
                                let parent = v["parent"].as_u64().unwrap_or(store::BAR);
                                self.bookmarks.add(parent, &ti, &u, false);
                            }
                        }
                    }
                    "bmEdit" => {
                        let url = str_of("url");
                        let url = to_url(&url, &self.settings.search_url).filter(|u| u.starts_with("http"));
                        self.bookmarks.edit(id, &str_of("title"), url.as_deref());
                    }
                    "bmDelete" => self.bookmarks.delete(id),
                    "bmMove" => self.bookmarks.move_to(
                        id,
                        v["parent"].as_u64().unwrap_or(store::BAR),
                        v["index"].as_u64().unwrap_or(u64::MAX) as usize,
                    ),
                    "bmImport" => match self.bookmarks.import_chromium() {
                        Ok((n, from)) => self.toast(&format!("Imported {n} bookmarks from {from}")),
                        Err(e) => self.toast(&e),
                    },
                    "bmExport" => {
                        let tagged = self.tags_export_html();
                        match self.bookmarks.export_html(&tagged) {
                            Some(path) => {
                                self.toast(&format!("Saved {}", path.display()));
                                #[cfg(windows)]
                                let _ = crate::winx::show_in_folder(&path.display().to_string());
                            }
                            None => self.toast("Could not save the file"),
                        }
                        return true;
                    }
                    "bmOpen" => {
                        let url = str_of("url");
                        if !(url.starts_with("http://") || url.starts_with("https://")) {
                            return true;
                        }
                        match v["how"].as_str().unwrap_or("here") {
                            "tab" => {
                                let front = self.settings.switch_to_new_tabs;
                                self.open_tab_at(url, front, true, None)
                            }
                            "front" => self.open_tab(url, true),
                            "window" => self.spawn_window(Some(url)),
                            _ => self.navigate_active(&url),
                        }
                        return true;
                    }
                    _ => return true,
                }
                self.bookmarks.save();
                self.push_bookmarks();
                self.push_state();
            }
            // ---- history
            "history" => self.push_history(&str_of("q")),
            "histDelete" => {
                if self.private_open {
                    let urls: Vec<String> = v["urls"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                    self.history.delete(&urls);
                    self.history.save();
                    self.push_history(&str_of("q"));
                }
            }
            "histClear" => {
                if self.private_open {
                    let secs = v["secs"].as_u64().unwrap_or(0);
                    self.history.clear_since(if secs == 0 { 0 } else { store::now().saturating_sub(secs) });
                    self.history.save();
                    self.toast("History cleared");
                    self.push_history("");
                }
            }
            // ---- tabs
            "closeTabs" => {
                let ids: Vec<u64> = v["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
                let active_id = self.active_id();
                let n = ids.len();
                let keep_active = active_id.is_some_and(|a| !ids.contains(&a));
                for i in (0..self.tabs.len()).rev() {
                    if ids.contains(&self.tabs[i].id) {
                        self.remember_closed(i);
                    }
                }
                self.tabs.retain(|t| !ids.contains(&t.id));
                if self.split.is_some_and(|s| ids.contains(&s)) {
                    self.split = None;
                }
                if self.tabs.is_empty() {
                    self.active = 0;
                    let home = self.settings.home_url.clone();
                    self.open_tab(home, true);
                } else {
                    let idx = if keep_active { active_id.and_then(|a| self.index_of(a)).unwrap_or(0) } else { self.active.min(self.tabs.len() - 1) };
                    self.active = usize::MAX;
                    self.select(idx);
                }
                self.dirty = true;
                self.toast(&format!("Closed {n} tabs"));
            }
            // look for words inside the pages of awake tabs
            "searchText" => {
                let seq = v["seq"].as_u64().unwrap_or(0);
                let q = store::norm(&str_of("q"));
                if q.trim().is_empty() {
                    return true;
                }
                let words: Vec<String> = q.split_whitespace().map(String::from).collect();
                let Ok(words_js) = serde_json::to_string(&words) else { return true };
                let ids: Vec<u64> = v["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
                let js = format!(
                    "(()=>{{const W={words_js};const n=s=>s.toLowerCase().replace(/[\\u064a\\u0649]/g,'\\u06cc').replace(/\\u0643/g,'\\u06a9').replace(/[\\u200c\\u200d]/g,'');\
const t=document.body?document.body.innerText:'';const l=n(t);if(!W.every(w=>l.includes(w)))return '';\
const i=l.indexOf(W[0]);return t.slice(Math.max(0,i-70),i+W[0].length+90).replace(/\\s+/g,' ');}})()"
                );
                for t in &self.tabs {
                    if !ids.contains(&t.id) || t.frozen {
                        continue;
                    }
                    let Some(view) = &t.view else { continue };
                    let p = self.proxy.clone();
                    let tid = t.id;
                    let _ = view.evaluate_script_with_callback(&js, move |res| {
                        let snip = serde_json::from_str::<String>(&res).unwrap_or_default();
                        let _ = p.send_event(UserEvent::TextHit(seq, tid, snip));
                    });
                }
            }
            _ => return false,
        }
        true
    }
}

// ------------------------------------------------------------ Windows glue
// ------------------------------------------------------------------ 0.4.0
// tab menu, closed tabs, back/forward state, shortcuts, updates

/// The tab menu's page. The chrome sends the entries and its theme colours;
/// this page only draws them. It lives in its own small view because the
/// chrome is drawn under the tabs' pages and a menu must cover them.
const MENU_HTML: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
*{box-sizing:border-box;margin:0;padding:0}
html,body{height:100%;overflow:hidden;background:var(--menu-bg,#16261D);color:var(--text,#EEF7E8);font:13px/1.2 var(--font,"Segoe UI",sans-serif);user-select:none;cursor:default}
#m{height:100%;padding:6px;border-radius:12px;box-shadow:inset 0 0 0 1px var(--line,rgba(255,255,255,.12)),inset 0 1px 0 var(--hi,rgba(255,255,255,.1));
  background:linear-gradient(180deg,var(--hi,rgba(255,255,255,.06)),transparent 40%)}
#m.in .it{animation:in .16s cubic-bezier(.2,.9,.3,1.2) both}
@keyframes in{from{opacity:0;transform:translateY(-3px)}}
.it{display:flex;align-items:center;gap:10px;height:30px;padding:0 10px;border-radius:8px;white-space:nowrap}
.it .ic{width:16px;height:16px;flex:0 0 auto;display:grid;place-items:center;color:var(--muted,#8FAE9A)}
.it .ic svg{width:16px;height:16px;fill:none;stroke:currentColor;stroke-width:1.7;stroke-linecap:round;stroke-linejoin:round}
.it .l{flex:1;overflow:hidden;text-overflow:ellipsis}
.it .k{color:var(--muted,#8FAE9A);font-size:11.5px;letter-spacing:.2px}
.it:not(.off):hover,.it.sel{background:var(--accent,#C7F24E);color:var(--on-accent,#0B0B12)}
.it:not(.off):hover .ic,.it:not(.off):hover .k,.it.sel .ic,.it.sel .k{color:inherit}
.it.off{opacity:.38}
.it.danger:not(.off):hover,.it.danger.sel{background:var(--berry,#E84148);color:#fff}
.sep{height:1px;margin:4px 8px;background:var(--line,rgba(255,255,255,.12))}
@media (prefers-reduced-motion:reduce){#m.in .it{animation:none}}
</style></head><body><div id="m"></div><script>
const send=m=>{try{window.ipc.postMessage(JSON.stringify(m))}catch(e){}};
let P=null,SEQ=0,sel=-1;
const esc=s=>String(s??"").replace(/[&<>"]/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c]));
const items=()=>[...document.querySelectorAll('.it:not(.off)')];
const mark=()=>items().forEach((e,i)=>e.classList.toggle('sel',i===sel));
window.__m=(p,seq)=>{P=p;SEQ=seq;sel=-1;
  document.documentElement.setAttribute('style',p.vars||'');
  const m=document.getElementById('m');
  m.innerHTML=p.items.map((it,i)=>it.sep?'<div class="sep"></div>':
    `<div class="it ${it.off?'off':''} ${it.danger?'danger':''}" data-i="${i}" style="animation-delay:${Math.min(i,14)*8}ms"><span class="ic">${it.icon||''}</span><span class="l">${esc(it.label)}</span><span class="k">${esc(it.key||'')}</span></div>`).join('');
  m.classList.remove('in');void m.offsetWidth;m.classList.add('in');
  setTimeout(()=>window.focus(),0);
};
const pick=el=>{const it=P&&P.items[+el.dataset.i];if(!it||it.off)return;send({cmd:'tabAct',act:it.act,id:P.id,seq:SEQ})};
document.addEventListener('click',e=>{const el=e.target.closest('.it');if(el)pick(el)});
document.addEventListener('contextmenu',e=>e.preventDefault());
addEventListener('blur',()=>send({cmd:'menuClose',seq:SEQ}));
addEventListener('keydown',e=>{const L=items();
  if(e.key==='Escape'){send({cmd:'menuClose',seq:SEQ,esc:true});return}
  if(e.key==='ArrowDown'){sel=(sel+1)%L.length;mark();e.preventDefault()}
  else if(e.key==='ArrowUp'){sel=(sel-1+L.length)%L.length;mark();e.preventDefault()}
  else if(e.key==='Enter'&&L[sel])pick(L[sel]);});
__INIT__
</script></body></html>"##;

impl App {
    fn remember_closed(&mut self, idx: usize) {
        let Some(t) = self.tabs.get(idx) else { return };
        if t.url.is_empty() || t.url.starts_with("about:") {
            return;
        }
        let icon = if t.favicon.len() < 4096 { t.favicon.clone() } else { String::new() };
        let seen = if idx == self.active { now_ms() } else { t.seen };
        self.closed.push(settings::ClosedTab { url: t.url.clone(), title: t.title.clone(), icon, idx, at: now_ms(), tags: t.tags.clone(), seen });
        if self.closed.len() > 25 {
            self.closed.remove(0);
        }
    }

    fn reopen_closed(&mut self) {
        let Some(settings::ClosedTab { url, title, icon, idx, tags, .. }) = self.closed.pop() else {
            self.toast("No closed tabs to reopen");
            return;
        };
        let id = self.open_at(url, idx, true);
        if let Some(i) = self.index_of(id) {
            self.tabs[i].tags = tags;
            if self.tabs[i].title.is_empty() {
                self.tabs[i].title = title;
            }
            if self.tabs[i].favicon.is_empty() {
                self.tabs[i].favicon = icon;
            }
            self.push_state();
        }
    }

    /// Open a tab at a given place in the strip; returns its id.
    fn open_at(&mut self, url: String, at: usize, activate: bool) -> u64 {
        self.bg_run = None;
        let before = self.next_id;
        self.open_tab_at(url, activate, true, None);
        if self.next_id == before {
            return 0; // locked: nothing opened
        }
        let id = self.next_id - 1;
        if let Some(from) = self.index_of(id) {
            self.move_tab(from, at.min(self.tabs.len() - 1));
        }
        id
    }

    /// Move a tab in the strip, keeping the same tab active.
    fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let active_id = self.active_id();
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        if let Some(a) = active_id.and_then(|a| self.index_of(a)) {
            self.active = a;
        }
        self.dirty = true;
        self.push_state();
    }

    fn nav_state(&self) -> serde_json::Value {
        #[cfg(windows)]
        let (b, f) = self.tabs.get(self.active).and_then(|t| t.view.as_ref()).map(win::can_go).unwrap_or((false, false));
        #[cfg(not(windows))]
        let (b, f) = (false, false);
        serde_json::json!({ "back": b, "fwd": f })
    }

    fn nav_active(&mut self, back: bool) {
        let Some(Some(v)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) else { return };
        #[cfg(windows)]
        win::go(v, back);
        #[cfg(not(windows))]
        let _ = v.evaluate_script(if back { "history.back()" } else { "history.forward()" });
    }

    /// Everything a shortcut can do (keys.rs lists them).
    fn run_action(&mut self, name: &str) {
        let ui = |app: &Self, js: &str| {
            let _ = app.ui.focus();
            let _ = app.ui.evaluate_script(js);
        };
        let active = self.active_id().unwrap_or(0);
        // 0.4.11: an extension's shortcut opens its toolbar popup
        if let Some(id) = name.strip_prefix("ext:") {
            let id = serde_json::Value::String(id.to_string());
            let _ = self.ui.evaluate_script(&format!("window.__extOpen&&window.__extOpen({id})"));
            return;
        }
        match name {
            "new_tab" => self.on_ui(r#"{"cmd":"newTab"}"#),
            "close_tab" => self.close(self.active),
            "reopen_tab" => self.reopen_closed(),
            "next_tab" => self.cycle(1),
            "prev_tab" => self.cycle(-1),
            "last_tab" => {
                let n = self.tabs.len();
                if n > 0 {
                    self.select(n - 1);
                }
            }
            n if n.starts_with("tab_") => {
                if let Some(k) = n[4..].parse::<usize>().ok().filter(|k| *k >= 1 && *k <= self.tabs.len()) {
                    self.select(k - 1);
                }
            }
            "duplicate_tab" => self.tab_act(active, "duplicate"),
            "pin_tab" => self.tab_act(active, "pin"),
            "mute_tab" => self.tab_act(active, "mute"),
            "close_other_tabs" => self.tab_act(active, "others"),
            "new_window" => self.spawn_window(None),
            "simpmusic_signin" => simpsign::spawn_from_menu(),
            "focus_address" => ui(self, "window.__focusUrl()"),
            "reload" => self.reload_active(),
            "back" => self.nav_active(true),
            "forward" => self.nav_active(false),
            "bookmark" => self.bookmark_active(),
            "bookmarks_bar" => {
                let on = !self.settings.show_bookmarks_bar;
                self.patch_settings(&serde_json::json!({ "show_bookmarks_bar": on }));
                self.push_state();
            }
            "library_bookmarks" => ui(self, "window.__open('library','bookmarks')"),
            "history" => ui(self, "window.__open('library','history')"),
            "search_tabs" => ui(self, "window.__toggleSearch&&window.__toggleSearch()"),
            "split" => self.toggle_split(),
            "fullscreen" => self.toggle_fullscreen(),
            "monitor" => ui(self, "window.__open('monitor')"),
            "settings" => ui(self, "window.__open('settings')"),
            "float_panel" => ui(self, "window.__fltToggle&&window.__fltToggle()"),
            other => self.run_action_v43(other),
        }
    }

    /// An entry of the tab menu, for the tab `id`.
    fn tab_act(&mut self, id: u64, act: &str) {
        let Some(idx) = self.index_of(id) else {
            if act == "reopen" {
                self.reopen_closed();
            }
            return;
        };
        let (url, title) = (self.tabs[idx].url.clone(), self.tabs[idx].title.clone());
        let web = url.starts_with("http://") || url.starts_with("https://");
        match act {
            "new_right" => {
                let home = self.settings.home_url.clone();
                self.open_at(home, idx + 1, true);
                let _ = self.ui.focus();
                let _ = self.ui.evaluate_script("window.__focusUrl()");
            }
            "reload" => match &self.tabs[idx].view {
                Some(v) => {
                    let _ = v.reload();
                }
                None => {
                    if idx == self.active {
                        self.ensure_view(idx);
                    }
                }
            },
            "tag" => {
                // 0.4.8: the tag editor, drawn by the chrome page
                let _ = self.ui.focus();
                let _ = self.ui.evaluate_script(&format!("window.__tagEdit&&window.__tagEdit({id})"));
            }
            "duplicate" => {
                if settab::is_internal(&url) {
                    self.select(idx);
                } else {
                    self.open_at(url, idx + 1, true);
                }
            }
            "pin" => {
                self.tabs[idx].pinned = !self.tabs[idx].pinned;
                // pinned tabs line up at the start, like Chrome
                let pinned_n = self.tabs.iter().filter(|t| t.pinned).count();
                let to = if self.tabs[idx].pinned { pinned_n - 1 } else { pinned_n };
                self.move_tab(idx, to.min(self.tabs.len() - 1));
                self.dirty = true;
                self.push_state();
            }
            "mute" => {
                let site = blocker::site_key(&url);
                if site.is_empty() {
                    return;
                }
                let on = !self.muted_sites.remove(&site);
                if on {
                    self.muted_sites.insert(site.clone());
                }
                #[cfg(windows)]
                for t in &self.tabs {
                    if let Some(v) = &t.view {
                        if blocker::site_key(&t.url) == site {
                            win::set_muted(v, on);
                        }
                    }
                }
                self.toast(&format!("{} {site}", if on { "Muted" } else { "Unmuted" }));
                self.push_state();
            }
            "close" => self.close(idx),
            "others" | "right" | "left" => {
                let ids: Vec<u64> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(i, t)| {
                        !t.pinned
                            && match act {
                                "others" => *i != idx,
                                "right" => *i > idx,
                                _ => *i < idx,
                            }
                    })
                    .map(|(_, t)| t.id)
                    .collect();
                if ids.is_empty() {
                    return;
                }
                let was_active = self.active_id();
                let msg = serde_json::json!({ "cmd": "closeTabs", "ids": ids }).to_string();
                self.on_ui(&msg);
                if was_active.is_some_and(|a| ids.contains(&a)) {
                    if let Some(i) = self.index_of(id) {
                        self.select(i);
                    }
                }
            }
            "reopen" => self.reopen_closed(),
            "copy" => {
                #[cfg(windows)]
                let ok = win::set_clipboard(&url);
                #[cfg(not(windows))]
                let ok = false;
                self.toast(if ok { "Link copied" } else { "Could not copy the link" });
            }
            "window" => {
                if web {
                    self.spawn_window(Some(url));
                    if let Some(i) = self.index_of(id) {
                        self.close(i);
                    }
                }
            }
            "bookmark" => {
                if !web {
                    return;
                }
                if self.bookmarks.find_url(&url).is_some() {
                    self.toast("Already in your bookmarks");
                    return;
                }
                let t = if title.is_empty() { url.clone() } else { title };
                self.bookmarks.add(store::BAR, &t, &url, false);
                self.bookmarks.save();
                self.push_bookmarks();
                self.toast("Saved to the bookmarks bar");
                self.push_state();
            }
            _ => {}
        }
    }

    fn show_menu(&mut self, v: &serde_json::Value) {
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let (x, y, w, h) = (f("x"), f("y"), f("w").clamp(120.0, 420.0), f("h").clamp(40.0, 800.0));
        let seq = v["seq"].as_u64().unwrap_or(0);
        let payload = v["menu"].to_string();
        self.menu_seq = seq;
        self.menu_open = true;
        self.menu_used = Instant::now();
        let r = rect(x, y, w, h);
        let init = format!("window.__m({payload},{seq})");
        if self.menu.is_none() {
            let p = self.proxy.clone();
            let bg = v["bg"].as_str().unwrap_or("#16261D").trim_start_matches('#').to_string();
            let c = |i: usize| u8::from_str_radix(bg.get(i..i + 2).unwrap_or("20"), 16).unwrap_or(32);
            let b = WebViewBuilder::new()
                .with_html(MENU_HTML.replace("__INIT__", &init))
                .with_bounds(r)
                .with_background_color((c(0), c(2), c(4), 255))
                .with_ipc_handler(move |req| {
                    let _ = p.send_event(UserEvent::Ui(req.body().clone()));
                });
            #[cfg(windows)]
            let b = {
                use wry::WebViewBuilderExtWindows;
                b.with_environment(self.env.clone()).with_default_context_menus(false).with_browser_accelerator_keys(false)
            };
            self.menu = b.build_as_child(&self.window).ok();
            if self.menu.is_none() {
                self.menu_open = false;
                log("tab menu: could not create its view");
                return;
            }
        } else if let Some(m) = &self.menu {
            let _ = m.set_bounds(r);
            let _ = m.evaluate_script(&init);
            let _ = m.set_visible(true);
        }
        if let Some(m) = &self.menu {
            #[cfg(windows)]
            {
                win::raise(m);
                win::round_corners(m, w, h, 12.0, self.window.scale_factor());
            }
            let _ = m.focus();
        }
    }

    fn hide_menu(&mut self) {
        if !self.menu_open {
            return;
        }
        self.menu_open = false;
        self.menu_used = Instant::now();
        if let Some(m) = &self.menu {
            let _ = m.set_visible(false);
        }
        self.later("menu_gc", 60_000);
    }

    fn on_ui_v4(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        match cmd {
            // 0.4.9: the out-of-memory note's Reload, the memory banner's ×
            "holdReload" => self.hold_reload(v["id"].as_u64()),
            "memBanner" => self.mem_banner = false,
            "action" => {
                if let Some(a) = v["name"].as_str() {
                    let a = a.to_string();
                    self.run_action(&a);
                }
            }
            "tabMenu" => self.show_menu(v),
            // 0.4.11: the same small menu view for an extension's button
            "extMenu" => self.show_menu(v),
            "extAct" => {
                self.hide_menu();
                let id = v["id"].as_str().unwrap_or("").to_string();
                let act = v["act"].as_str().unwrap_or("").to_string();
                self.ext_menu_act(&id, &act);
            }
            "extUpdates" => self.ext_check_updates(true),
            "menuClose" => {
                if v["seq"].as_u64() == Some(self.menu_seq) && self.menu_open {
                    self.hide_menu();
                    // closed with Esc: the keyboard goes back to the page
                    if v["esc"].as_bool() == Some(true) {
                        if let Some(Some(view)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) {
                            let _ = view.focus();
                        }
                    }
                }
            }
            "tabAct" if v["act"].as_str().is_some_and(|a| a.starts_with("ext_")) => {
                self.hide_menu();
                let id = v["id"].as_str().unwrap_or("").to_string();
                let act = v["act"].as_str().unwrap_or("").to_string();
                self.ext_menu_act(&id, &act);
            }
            "tabAct" => {
                self.hide_menu();
                let id = v["id"].as_u64().unwrap_or(0);
                let act = v["act"].as_str().unwrap_or("").to_string();
                self.tab_act(id, &act);
                if act != "new_right" && act != "tag" {
                    if let Some(Some(view)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) {
                        let _ = view.focus();
                    }
                }
            }
            "toggleMute" => {
                if let Some(id) = v["id"].as_u64() {
                    self.tab_act(id, "mute");
                }
            }
            "updateCheck" => {
                self.push_update("checking", serde_json::json!({}));
                self.start_check(true, 0);
            }
            "updateStart" => self.start_download(),
            "updateApply" => self.apply_update(),
            "updateSkip" => {
                if let Some(r) = &self.upd {
                    self.upd_memo.skip = r.version.clone();
                    self.upd_memo.save();
                    update::log(&format!("user skipped v{}", r.version));
                }
                self.push_state();
            }
            "updatePage" => {
                let page = self.upd.as_ref().map(|r| r.page.clone()).filter(|p| !p.is_empty())
                    .unwrap_or_else(|| format!("https://github.com/{}/releases/latest", update::REPO));
                self.open_tab(page, true);
            }
            "updateState" => {
                if self.upd_busy {
                    return true;
                }
                if self.upd_file.is_some() {
                    self.push_update("ready", serde_json::json!({}));
                } else if self.upd.is_some() {
                    self.push_update("available", serde_json::json!({}));
                } else {
                    self.push_update("idle", serde_json::json!({}));
                }
            }
            _ => return false,
        }
        true
    }

    // ---------------------------------------------------------- updates

    fn auto_update_check(&mut self) {
        if self.secondary || !self.settings.auto_update {
            return;
        }
        if telemetry::now().saturating_sub(self.upd_memo.last_check) < 86_400 {
            return;
        }
        self.start_check(false, 20);
    }

    fn start_check(&mut self, manual: bool, delay_secs: u64) {
        self.upd_memo.last_check = telemetry::now();
        self.upd_memo.save();
        let port = self.bridge_port;
        let p = self.proxy.clone();
        update::log(&format!("checking GitHub for a new version ({}, this is v{} {})", if manual { "asked" } else { "daily" }, update::CURRENT, update::kind()));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(delay_secs));
            let r = update::check(port);
            let _ = p.send_event(UserEvent::Update(update::Msg::Checked(r, manual)));
        });
    }

    fn start_download(&mut self) {
        if self.upd_busy {
            return;
        }
        if self.upd_file.as_ref().is_some_and(|f| f.exists()) {
            self.push_update("ready", serde_json::json!({}));
            return;
        }
        let Some(rel) = self.upd.clone() else { return };
        self.upd_busy = true;
        self.push_update("downloading", serde_json::json!({ "done": 0, "total": rel.asset().map(|a| a.size).unwrap_or(0) }));
        let port = self.bridge_port;
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let pp = p.clone();
            let r = update::download(port, &rel, &move |d, t| {
                let _ = pp.send_event(UserEvent::Update(update::Msg::Progress(d, t)));
            });
            let _ = p.send_event(UserEvent::Update(update::Msg::Downloaded(r)));
        });
    }

    fn apply_update(&mut self) {
        let Some(file) = self.upd_file.clone().filter(|f| f.exists()) else {
            self.start_download();
            return;
        };
        self.push_update("installing", serde_json::json!({}));
        // 0.4.9: unpacking and swapping files runs on a worker (his log: the
        // window's thread stuck 19 s doing it on a busy disk)
        let p = self.proxy.clone();
        let profile = self.profile.id.clone();
        std::thread::spawn(move || {
            let r = update::apply(&file, &profile);
            let _ = p.send_event(UserEvent::Update(update::Msg::Applied(r)));
        });
    }

    fn update_applied(&mut self, r: Result<(), String>) {
        match r {
            Ok(()) => {
                self.save_session();
                self.history.save();
                if self.secondary {
                    store::unregister_window();
                }
                update::log("closing for the update");
                log_flush(300);
                std::process::exit(0);
            }
            Err(e) => {
                update::log(&format!("could not install: {e}"));
                self.push_update("error", serde_json::json!({ "error": e }));
            }
        }
    }

    fn on_update(&mut self, m: update::Msg) {
        match m {
            update::Msg::Applied(r) => self.update_applied(r),
            update::Msg::Checked(Ok(rel), manual) => {
                update::log(&format!("latest release is v{} (this is v{})", rel.version, update::CURRENT));
                if update::newer(&rel.version, update::CURRENT) {
                    let skipped = rel.version == self.upd_memo.skip;
                    if self.upd.as_ref().map(|r| &r.version) != Some(&rel.version) {
                        self.upd_file = None;
                    }
                    self.upd = Some(rel);
                    if manual || !skipped {
                        self.push_update("available", serde_json::json!({ "open": manual }));
                    }
                    self.push_state();
                } else {
                    self.upd = None;
                    if manual {
                        self.push_update("none", serde_json::json!({}));
                    }
                    self.push_state();
                }
            }
            update::Msg::Checked(Err(e), manual) => {
                update::log(&format!("check failed: {e}"));
                if manual {
                    self.push_update("error", serde_json::json!({ "error": format!("Could not reach GitHub: {e}") }));
                }
            }
            update::Msg::Progress(d, t) => {
                if self.upd_busy {
                    self.push_update("downloading", serde_json::json!({ "done": d, "total": t }));
                }
            }
            update::Msg::Downloaded(r) => {
                self.upd_busy = false;
                match r {
                    Ok(path) => {
                        self.upd_file = Some(path);
                        self.push_update("ready", serde_json::json!({}));
                    }
                    Err(e) => {
                        update::log(&format!("download failed: {e}"));
                        self.push_update("error", serde_json::json!({ "error": e }));
                    }
                }
            }
        }
    }

    fn push_update(&self, state: &str, extra: serde_json::Value) {
        let mut j = serde_json::json!({
            "state": state,
            "current": update::CURRENT,
            "kind": update::kind(),
            "last": self.upd_memo.last_check,
        });
        if let Some(r) = &self.upd {
            j["version"] = r.version.clone().into();
            j["notes"] = r.notes.clone().into();
            j["page"] = r.page.clone().into();
            j["published"] = r.published.clone().into();
            j["size"] = r.asset().map(|a| a.size).unwrap_or(0).into();
            j["file"] = r.asset().map(|a| a.name.clone()).unwrap_or_default().into();
        }
        if let (Some(o), Some(e)) = (j.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                o.insert(k.clone(), v.clone());
            }
        }
        let _ = self.ui.evaluate_script(&format!("window.__update&&window.__update({j})"));
    }
}

#[cfg(windows)]
mod win {
    use super::UserEvent;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use tao::event_loop::EventLoopProxy;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{
        take_pwstr, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
        ContainsFullScreenElementChangedEventHandler, ContextMenuRequestedEventHandler,
        CustomItemSelectedEventHandler, FaviconChangedEventHandler, HistoryChangedEventHandler,
        NavigationStartingEventHandler, NewWindowRequestedEventHandler,
        BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler,
        CallDevToolsProtocolMethodCompletedHandler,
        GetProcessExtendedInfosCompletedHandler, ProfileAddBrowserExtensionCompletedHandler,
        ProfileGetBrowserExtensionsCompletedHandler, TrySuspendCompletedHandler,
        WebResourceRequestedEventHandler,
    };
    use windows_core::{BOOL, HSTRING, Interface, PWSTR, w};
    use wry::{MemoryUsageLevel, WebView, WebViewExtWindows};

    /// Stop timers and scripts and ask the renderer to drop what it can.
    pub fn add_doc_script(view: &WebView, js: &str) {
        unsafe {
            let h = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = view.webview().AddScriptToExecuteOnDocumentCreated(&HSTRING::from(js), &h);
        }
    }

    pub fn freeze(view: &WebView, hooks: Rc<crate::TabHooks>) {
        let _ = view.set_memory_usage_level(MemoryUsageLevel::Low);
        unsafe {
            if let Ok(w3) = view.webview().cast::<ICoreWebView2_3>() {
                let hk = hooks.clone();
                let handler = TrySuspendCompletedHandler::create(Box::new(move |hr, ok| {
                    hk.suspend.set(if hr.is_ok() && ok { 1 } else { -1 });
                    Ok(())
                }));
                if w3.TrySuspend(&handler).is_err() {
                    hooks.suspend.set(-1);
                }
            }
        }
    }

    /// Memory target Low (hidden a while) or back to Normal.
    pub fn set_low(view: &WebView, low: bool) -> bool {
        view.set_memory_usage_level(if low { MemoryUsageLevel::Low } else { MemoryUsageLevel::Normal }).is_ok()
    }

    /// The memory target the engine reports for a page.
    pub fn memory_level(view: &WebView) -> &'static str {
        unsafe {
            if let Ok(w19) = view.webview().cast::<ICoreWebView2_19>() {
                let mut l = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL::default();
                if w19.MemoryUsageTargetLevel(&mut l).is_ok() {
                    return if l == COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW { "low" } else { "normal" };
                }
            }
        }
        "unknown"
    }

    /// Is the page suspended by TrySuspend?
    pub fn is_suspended(view: &WebView) -> Option<bool> {
        unsafe {
            let w3 = view.webview().cast::<ICoreWebView2_3>().ok()?;
            let mut b = BOOL::default();
            w3.IsSuspended(&mut b).ok()?;
            Some(b.as_bool())
        }
    }

    /// The WebView2 browser process (root of the engine's process tree).
    pub fn browser_pid(view: &WebView) -> u32 {
        unsafe {
            let mut pid = 0u32;
            let _ = view.webview().BrowserProcessId(&mut pid);
            pid
        }
    }

    pub fn thaw(view: &WebView) {
        let _ = view.set_memory_usage_level(MemoryUsageLevel::Normal);
        unsafe {
            if let Ok(w3) = view.webview().cast::<ICoreWebView2_3>() {
                let _ = w3.Resume();
            }
        }
    }

    pub fn playing_audio(view: &WebView) -> bool {
        unsafe {
            if let Ok(w8) = view.webview().cast::<ICoreWebView2_8>() {
                let mut playing = BOOL::default();
                if w8.IsDocumentPlayingAudio(&mut playing).is_ok() {
                    return playing.as_bool();
                }
            }
        }
        false
    }

    /// (can go back, can go forward) for a tab's page
    pub fn can_go(view: &WebView) -> (bool, bool) {
        unsafe {
            let wv = view.webview();
            let (mut b, mut f) = (BOOL::default(), BOOL::default());
            let _ = wv.CanGoBack(&mut b);
            let _ = wv.CanGoForward(&mut f);
            (b.as_bool(), f.as_bool())
        }
    }

    pub fn go(view: &WebView, back: bool) {
        unsafe {
            let wv = view.webview();
            let _ = if back { wv.GoBack() } else { wv.GoForward() };
        }
    }

    pub fn set_muted(view: &WebView, muted: bool) {
        unsafe {
            if let Ok(w8) = view.webview().cast::<ICoreWebView2_8>() {
                let _ = w8.SetIsMuted(muted);
            }
        }
    }

    /// Clip a small view (the tab menu) to a rounded rectangle.
    pub fn round_corners(view: &WebView, w: f64, h: f64, r: f64, scale: f64) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
        unsafe {
            let mut hwnd = HWND::default();
            if view.controller().ParentWindow(&mut hwnd).is_ok() {
                let (pw, ph, d) = ((w * scale).round() as i32, (h * scale).round() as i32, (2.0 * r * scale).round() as i32);
                let rgn = CreateRoundRectRgn(0, 0, pw + 1, ph + 1, d, d);
                SetWindowRgn(hwnd, Some(rgn), true);
            }
        }
    }

    /// 0.4.11: clip a view (its container window) to the chrome area
    /// outside `content` plus the floating panel rects; None removes the
    /// clip. All in logical px of the window; the region is in physical px.
    pub fn set_region(view: &WebView, clip: Option<(f64, f64, (f64, f64, f64, f64), &[(f64, f64, f64, f64)])>, scale: f64) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, SetWindowRgn, RGN_DIFF, RGN_OR};
        unsafe {
            let mut hwnd = HWND::default();
            if view.controller().ParentWindow(&mut hwnd).is_err() {
                return;
            }
            let Some((w, h, (cx, cy, cw, ch), rects)) = clip else {
                SetWindowRgn(hwnd, None, true);
                return;
            };
            let px = |v: f64| (v * scale).round() as i32;
            let rgn = CreateRectRgn(0, 0, px(w), px(h));
            let content = CreateRectRgn(px(cx), px(cy), px(cx + cw), px(cy + ch));
            CombineRgn(Some(rgn), Some(rgn), Some(content), RGN_DIFF);
            let _ = DeleteObject(content.into());
            for &(x, y, rw, rh) in rects {
                let d = px(36.0);
                let r = CreateRoundRectRgn(px(x), px(y), px(x + rw) + 1, px(y + rh) + 1, d, d);
                CombineRgn(Some(rgn), Some(rgn), Some(r), RGN_OR);
                let _ = DeleteObject(r.into());
            }
            // the system owns the region from here
            SetWindowRgn(hwnd, Some(rgn), true);
        }
    }

    /// 0.4.13: memory shared between a page and lemon.exe (WebView2
    /// CreateSharedBuffer, runtime 1.0.1661+). Closed when dropped.
    pub struct SharedBuf {
        buf: ICoreWebView2SharedBuffer,
        ptr: *mut u8,
        size: usize,
    }

    impl SharedBuf {
        /// copy `n` bytes at `off` (bounds checked)
        pub fn copy_slot(&self, off: usize, n: usize) -> Vec<u8> {
            if self.ptr.is_null() || off >= self.size {
                return vec![];
            }
            let n = n.min(self.size - off);
            unsafe { std::slice::from_raw_parts(self.ptr.add(off), n).to_vec() }
        }
    }

    impl Drop for SharedBuf {
        fn drop(&mut self) {
            unsafe {
                let _ = self.buf.Close();
            }
        }
    }

    /// Make a shared buffer of `size` bytes and hand it to the page's top
    /// frame (read + write) with `extra` as its additionalData.
    pub fn shared_buffer(view: &WebView, size: u64, extra: &str) -> Option<SharedBuf> {
        unsafe {
            let wv = view.webview();
            let env = wv.cast::<ICoreWebView2_2>().ok()?.Environment().ok()?.cast::<ICoreWebView2Environment12>().ok()?;
            let wv17 = wv.cast::<ICoreWebView2_17>().ok()?;
            let buf = env.CreateSharedBuffer(size).ok()?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            buf.Buffer(&mut ptr).ok()?;
            let mut len = 0u64;
            let _ = buf.Size(&mut len);
            if ptr.is_null() || len < size {
                let _ = buf.Close();
                return None;
            }
            let extra = HSTRING::from(extra);
            if wv17.PostSharedBufferToScript(&buf, COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE, &extra).is_err() {
                let _ = buf.Close();
                return None;
            }
            Some(SharedBuf { buf, ptr, size: len as usize })
        }
    }

    /// 0.4.11: put a view under its sibling views again
    pub fn lower(view: &WebView) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
        unsafe {
            let mut h = HWND::default();
            if view.controller().ParentWindow(&mut h).is_ok() {
                let _ = SetWindowPos(h, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    /// 0.4.11: the window in front belongs to this process (or the engine's
    /// child processes draw into ours); false when another program is in
    /// front (a Windows Hello prompt, Explorer, another app)
    pub fn lemon_in_front() -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
        unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                return true;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            pid == std::process::id()
        }
    }

    /// Put text on the Windows clipboard.
    pub fn set_clipboard(text: &str) -> bool {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
        use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            if OpenClipboard(None).is_err() {
                return false;
            }
            let mut ok = false;
            if EmptyClipboard().is_ok() {
                if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
                    let p = GlobalLock(mem) as *mut u16;
                    if !p.is_null() {
                        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                        let _ = GlobalUnlock(mem);
                        // CF_UNICODETEXT; the clipboard owns the memory now
                        ok = SetClipboardData(13, Some(HANDLE(mem.0))).is_ok();
                    }
                }
            }
            let _ = CloseClipboard();
            ok
        }
    }

    /// Put a page above its sibling pages.
    pub fn raise(view: &WebView) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
        unsafe {
            let mut h = HWND::default();
            if view.controller().ParentWindow(&mut h).is_ok() {
                let _ = SetWindowPos(h, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    /// Chrome's per-page metrics for one tab, sent back as UserEvent::TabPerf.
    pub fn page_metrics(view: &WebView, id: u64, first: bool, proxy: EventLoopProxy<UserEvent>) {
        unsafe {
            let wv = view.webview();
            if first {
                let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = wv.CallDevToolsProtocolMethod(w!("Performance.enable"), w!("{}"), &h);
            }
            let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, json| {
                if hr.is_ok() {
                    let _ = proxy.send_event(UserEvent::TabPerf(id, json));
                }
                Ok(())
            }));
            let _ = wv.CallDevToolsProtocolMethod(w!("Performance.getMetrics"), w!("{}"), &h);
        }
    }

    fn pwstr<F: FnOnce(&mut PWSTR) -> windows_core::Result<()>>(f: F) -> String {
        let mut p = PWSTR::null();
        if f(&mut p).is_ok() { take_pwstr(p) } else { String::new() }
    }

    /// WebView2 runtimes before 159.0.4399 crash (access violation) inside
    /// ICoreWebView2FrameInfoCollectionIterator::GetCurrent when it is called
    /// from the GetProcessExtendedInfos callback: MicrosoftEdge/WebView2Feedback
    /// #5793, regression in 156.x, fixed in 159.0.4399.0. On those runtimes we
    /// read processes only and never touch frame infos.
    pub fn frame_infos_safe() -> bool {
        thread_local! {
            static SAFE: bool = {
                let v = wry::webview_version().unwrap_or_default();
                let n: Vec<u64> = v.split('.').map(|x| x.parse().unwrap_or(0)).collect();
                let ok = n.len() >= 3 && (n[0] > 159 || (n[0] == 159 && n[2] >= 4399));
                crate::log(&format!("WebView2 runtime {v}; per-tab attribution {}", if ok { "on" } else { "off (runtime bug #5793)" }));
                ok
            };
        }
        SAFE.with(|s| *s)
    }

    /// Every engine process with the main-frame pages it hosts.
    /// 0.4.9: also sends the memory guard's map (kind, frames) as
    /// GuardProcs; with `guard_only` the usage sample (Procs) is skipped.
    pub fn query_processes(env: &ICoreWebView2Environment, proxy: EventLoopProxy<UserEvent>) {
        query_processes_for(env, proxy, false)
    }

    pub fn query_processes_for(env: &ICoreWebView2Environment, proxy: EventLoopProxy<UserEvent>, guard_only: bool) {
        let frames_ok = frame_infos_safe();
        unsafe {
            let Ok(env13) = env.cast::<ICoreWebView2Environment13>() else { return };
            let handler = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |_hr, list| {
                let mut out = Vec::new();
                let mut gout: Vec<(u32, u8, Vec<String>, String)> = Vec::new();
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let Ok(info) = list.GetValueAtIndex(i) else { continue };
                        let Ok(p) = info.ProcessInfo() else { continue };
                        let mut pid = 0i32;
                        let _ = p.ProcessId(&mut pid);
                        let mut kind = COREWEBVIEW2_PROCESS_KIND::default();
                        let _ = p.Kind(&mut kind);
                        let renderer = kind == COREWEBVIEW2_PROCESS_KIND_RENDERER;
                        let k: u8 = if kind == COREWEBVIEW2_PROCESS_KIND_BROWSER {
                            0
                        } else if renderer {
                            1
                        } else if kind == COREWEBVIEW2_PROCESS_KIND_GPU {
                            2
                        } else {
                            3
                        };
                        let mut first_sub = String::new();
                        let mut urls = Vec::new();
                        let frames = if frames_ok && renderer {
                            info.AssociatedFrameInfos().and_then(|c| c.GetIterator()).ok()
                        } else {
                            None
                        };
                        if let Some(it) = frames {
                            let mut has = BOOL::default();
                            let _ = it.HasCurrent(&mut has);
                            let mut guard = 0;
                            while has.as_bool() && guard < 500 {
                                guard += 1;
                                if let Ok(f) = it.GetCurrent() {
                                    let main = f
                                        .cast::<ICoreWebView2FrameInfo2>()
                                        .ok()
                                        .map(|f2| {
                                            let mut k = COREWEBVIEW2_FRAME_KIND::default();
                                            let _ = f2.FrameKind(&mut k);
                                            k == COREWEBVIEW2_FRAME_KIND_MAIN_FRAME
                                        })
                                        .unwrap_or(true);
                                    if main {
                                        urls.push(pwstr(|p| f.Source(p)));
                                    } else if first_sub.is_empty() {
                                        first_sub = pwstr(|p| f.Source(p));
                                    }
                                }
                                if it.MoveNext(&mut has).is_err() {
                                    break;
                                }
                            }
                        }
                        let label = urls.first().cloned().unwrap_or(first_sub);
                        gout.push((pid as u32, k, urls.clone(), label.clone()));
                        out.push((pid as u32, k, urls, label));
                    }
                }
                let _ = proxy.send_event(UserEvent::GuardProcs(gout));
                if !guard_only {
                    let _ = proxy.send_event(UserEvent::Procs(out));
                }
                Ok(())
            }));
            let _ = env13.GetProcessExtendedInfos(&handler);
        }
    }

    fn profile(view: &WebView) -> Option<ICoreWebView2Profile7> {
        unsafe { view.webview().cast::<ICoreWebView2_13>().ok()?.Profile().ok()?.cast().ok() }
    }

    pub fn add_extension(ui: &WebView, folder: &std::path::Path, proxy: EventLoopProxy<UserEvent>) {
        let Some(profile) = profile(ui) else {
            let _ = proxy.send_event(UserEvent::ExtAdded(
                Err("this WebView2 runtime has no extension support; update Edge WebView2".into()),
                String::new(),
            ));
            return;
        };
        let folder_s = folder.to_string_lossy().to_string();
        let p2 = proxy.clone();
        let f2 = folder_s.clone();
        unsafe {
            let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |hr, ext| {
                let res = match (hr, ext) {
                    (Ok(()), Some(ext)) => {
                        let id = pwstr(|p| ext.Id(p));
                        let name = pwstr(|p| ext.Name(p));
                        Ok((id, name))
                    }
                    (Err(e), _) => Err(e.message().to_string()),
                    _ => Err("the engine refused this extension".into()),
                };
                let _ = p2.send_event(UserEvent::ExtAdded(res, f2));
                Ok(())
            }));
            if let Err(e) = profile.AddBrowserExtension(&HSTRING::from(folder_s.as_str()), &handler) {
                let _ = proxy.send_event(UserEvent::ExtAdded(Err(e.message().to_string()), folder_s));
            }
        }
    }

    pub fn list_extensions(ui: &WebView, proxy: EventLoopProxy<UserEvent>) {
        let Some(profile) = profile(ui) else { return };
        unsafe {
            let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_hr, list| {
                let mut out = Vec::new();
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let Ok(e) = list.GetValueAtIndex(i) else { continue };
                        let mut on = BOOL::default();
                        let _ = e.IsEnabled(&mut on);
                        out.push((pwstr(|p| e.Id(p)), pwstr(|p| e.Name(p)), on.as_bool()));
                    }
                }
                let _ = proxy.send_event(UserEvent::ExtList(out));
                Ok(())
            }));
            let _ = profile.GetBrowserExtensions(&handler);
        }
    }

    /// 0.4.10: at start: add Lemon's extensions the engine does not have
    /// (data folder moved: the engine remembered the old path), switch off
    /// the ones that were off, then list. (id, folder, enabled)
    pub fn sync_extensions(ui: &WebView, want: Vec<(String, String, bool)>, proxy: EventLoopProxy<UserEvent>) {
        let Some(profile) = profile(ui) else { return };
        let ui_profile = profile.clone();
        unsafe {
            let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_hr, list| {
                let mut have: Vec<(String, ICoreWebView2BrowserExtension)> = vec![];
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let Ok(e) = list.GetValueAtIndex(i) else { continue };
                        have.push((pwstr(|p| e.Id(p)), e));
                    }
                }
                let pending = std::rc::Rc::new(std::cell::Cell::new(1usize));
                let relist = {
                    let profile = ui_profile.clone();
                    let proxy = proxy.clone();
                    let pending = pending.clone();
                    std::rc::Rc::new(move || {
                        pending.set(pending.get().saturating_sub(1));
                        if pending.get() > 0 {
                            return;
                        }
                        let p = proxy.clone();
                        let h = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_hr, list| {
                            let mut out = Vec::new();
                            if let Some(list) = list {
                                let mut n = 0u32;
                                list.Count(&mut n)?;
                                for i in 0..n {
                                    let Ok(e) = list.GetValueAtIndex(i) else { continue };
                                    let mut on = BOOL::default();
                                    let _ = e.IsEnabled(&mut on);
                                    out.push((pwstr(|p| e.Id(p)), pwstr(|p| e.Name(p)), on.as_bool()));
                                }
                            }
                            let _ = p.send_event(UserEvent::ExtList(out));
                            Ok(())
                        }));
                        let _ = profile.GetBrowserExtensions(&h);
                    })
                };
                let mut added = 0;
                for (id, folder, enabled) in &want {
                    if let Some((_, e)) = have.iter().find(|(h, _)| h == id) {
                        let mut on = BOOL::default();
                        let _ = e.IsEnabled(&mut on);
                        if on.as_bool() != *enabled {
                            let _ = e.Enable(*enabled, &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(()))));
                        }
                        continue;
                    }
                    if folder.is_empty() || !std::path::Path::new(folder).join("manifest.json").exists() {
                        continue;
                    }
                    pending.set(pending.get() + 1);
                    added += 1;
                    let r = relist.clone();
                    let on = *enabled;
                    let h = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |hr, ext| {
                        if let (Ok(()), Some(ext), false) = (hr, ext.as_ref(), on) {
                            let _ = ext.Enable(false, &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(()))));
                        }
                        r();
                        Ok(())
                    }));
                    if ui_profile.AddBrowserExtension(&HSTRING::from(folder.as_str()), &h).is_err() {
                        relist();
                    }
                }
                if added > 0 {
                    crate::log(&format!("[ext] {added} extension(s) loaded again from Lemon's extensions folder"));
                }
                relist();
                Ok(())
            }));
            let _ = profile.GetBrowserExtensions(&handler);
        }
    }

    /// enable: Some(on/off); None removes the extension.
    pub fn extension_action(ui: &WebView, id: &str, enable: Option<bool>, proxy: EventLoopProxy<UserEvent>) {
        let Some(profile) = profile(ui) else { return };
        let id = id.to_string();
        let ui_proxy = proxy.clone();
        unsafe {
            let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_hr, list| {
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let Ok(e) = list.GetValueAtIndex(i) else { continue };
                        if pwstr(|p| e.Id(p)) != id {
                            continue;
                        }
                        let p = ui_proxy.clone();
                        match enable {
                            Some(on) => {
                                let h = BrowserExtensionEnableCompletedHandler::create(Box::new(move |_| {
                                    let _ = p.send_event(UserEvent::Toast(
                                        if on { "Extension on" } else { "Extension off" }.into(),
                                    ));
                                    Ok(())
                                }));
                                let _ = e.Enable(on, &h);
                            }
                            None => {
                                let h = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                                    let _ = p.send_event(UserEvent::Toast("Extension removed".into()));
                                    Ok(())
                                }));
                                let _ = e.Remove(&h);
                            }
                        }
                    }
                }
                Ok(())
            }));
            let _ = profile.GetBrowserExtensions(&handler);
        }
        let _ = proxy;
    }

    /// Per-tab hooks:
    /// - new-window requests: whether a real click caused them and which
    ///   frame asked (read by wry's handler a moment later);
    /// - the site's scriptlets and hiding rules registered at document
    ///   start, for the page AND for every frame (players such as
    ///   DoodStream run their pop-unders inside their own frame);
    /// - a watch on tabs a page opened: if one turns into an ad in its first
    ///   seconds (directly or through redirects) it is closed;
    /// - tab-under: right after opening a pop-up a page may not send itself
    ///   to another site without a click;
    /// - link entries in the right-click menu and the site's icon.
    /// 0.4.2: every engine process failure seen by this view, with what the
    /// engine says about it. `id` 0 = the chrome view.
    pub fn attach_process_failed(view: &WebView, id: u64, proxy: EventLoopProxy<UserEvent>) {
        let webview = view.webview();
        unsafe {
            let h = webview2_com::ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                let _ = args.ProcessFailedKind(&mut kind);
                let (mut reason, mut exit, mut desc, mut frames) = (0i32, 0i32, String::new(), String::new());
                if let Ok(a2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                    let mut r = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                    let _ = a2.Reason(&mut r);
                    reason = r.0;
                    let _ = a2.ExitCode(&mut exit);
                    desc = pwstr(|p| a2.ProcessDescription(p));
                    // the frame list crashed runtimes before 159.0.4399 (see frame_infos_safe)
                    if frame_infos_safe() {
                        if let Ok(it) = a2.FrameInfosForFailedProcess().and_then(|c| c.GetIterator()) {
                            let mut seen: Vec<String> = vec![];
                            let mut has = BOOL::default();
                            let _ = it.HasCurrent(&mut has);
                            while has.as_bool() && seen.len() < 8 {
                                if let Ok(f) = it.GetCurrent() {
                                    let o = crate::forensics::origin(&pwstr(|p| f.Source(p)));
                                    if !o.is_empty() && !seen.contains(&o) {
                                        seen.push(o);
                                    }
                                }
                                let _ = it.MoveNext(&mut has);
                            }
                            frames = seen.join(", ");
                        }
                    }
                }
                let _ = proxy.send_event(UserEvent::ProcFailed(id, kind.0, reason, exit, desc, frames));
                Ok(())
            }));
            let mut t = 0i64;
            let _ = webview.add_ProcessFailed(&h, &mut t);
        }
    }

    pub fn attach_extras(
        view: &WebView,
        id: u64,
        proxy: EventLoopProxy<UserEvent>,
        engine: Rc<RefCell<Option<adblock::Engine>>>,
        gate: Rc<crate::blocker::Gate>,
        page_url: Rc<RefCell<String>>,
        hooks: Rc<crate::TabHooks>,
    ) {
        let webview = view.webview();
        let env = view.environment();
        unsafe {
            // ---- new windows: gesture and source frame
            let hk = hooks.clone();
            let nw = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let uri = pwstr(|p| args.Uri(p));
                let mut user = BOOL::default();
                let _ = args.IsUserInitiated(&mut user);
                let frame = args
                    .cast::<ICoreWebView2NewWindowRequestedEventArgs3>()
                    .ok()
                    .and_then(|a3| a3.OriginalSourceFrameInfo().ok())
                    .map(|f| pwstr(|p| f.Source(p)))
                    .unwrap_or_default();
                let mut p = hk.pending_new.borrow_mut();
                if p.len() > 20 {
                    p.clear();
                }
                p.push((uri, user.as_bool(), frame));
                Ok(())
            }));
            let mut token = 0i64;
            let _ = webview.add_NewWindowRequested(&nw, &mut token);

            // ---- back / forward buttons follow the tab's history
            let pnav = proxy.clone();
            let hist = HistoryChangedEventHandler::create(Box::new(move |_, _| {
                let _ = pnav.send_event(crate::UserEvent::Nav(id));
                Ok(())
            }));
            let mut th = 0i64;
            let _ = webview.add_HistoryChanged(&hist, &mut th);

            // ---- a video asked for full screen (or left it)
            let pfs = proxy.clone();
            let fsh = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(w) = sender {
                    let mut on = BOOL::default();
                    let _ = w.ContainsFullScreenElement(&mut on);
                    let _ = pfs.send_event(crate::UserEvent::PageFs(id, on.as_bool()));
                }
                Ok(())
            }));
            let mut t2 = 0i64;
            let _ = webview.add_ContainsFullScreenElementChanged(&fsh, &mut t2);

            // ---- scriptlets + hiding rules, registered once per site
            let done: Rc<RefCell<std::collections::HashSet<String>>> = Rc::default();
            // ids of the scripts registered for this tab's current page, so
            // they can be taken off again when the tab goes to another site
            // (0.4.0 kept up to 300 of them, and every one ran in every new
            // frame of the tab)
            let ids: Rc<RefCell<Vec<String>>> = Rc::default();
            let register = {
                let done = done.clone();
                let ids = ids.clone();
                let engine = engine.clone();
                let gate = gate.clone();
                let page_url = page_url.clone();
                let proxy = proxy.clone();
                Rc::new(move |sender: &ICoreWebView2, uri: &str, frame: bool| {
                    let top = if frame { page_url.borrow().clone() } else { uri.to_string() };
                    if !gate.applies_to(&top) || crate::blocker::is_challenge(uri) {
                        return;
                    }
                    let key = crate::blocker::site_key(uri);
                    if key.is_empty() || done.borrow().contains(&key) || done.borrow().len() > 300 {
                        return;
                    }
                    done.borrow_mut().insert(key.clone());
                    let custom = gate.custom_css(uri);
                    let js = engine.borrow().as_ref().and_then(|e| crate::blocker::early_scriptlets(e, uri, &custom, frame));
                    if let Some((js, script_bytes, rules)) = js {
                        let ids = ids.clone();
                        let h = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |hr, id| {
                            if hr.is_ok() && !id.is_empty() {
                                ids.borrow_mut().push(id);
                            }
                            Ok(())
                        }));
                        let _ = sender.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(js), &h);
                        let _ = proxy.send_event(UserEvent::Diag(
                            id,
                            "SCRIPTLET",
                            key,
                            format!("{} · scriptlets {script_bytes} bytes · hiding rules {rules}", if frame { "frame" } else { "page" }),
                        ));
                    }
                })
            };

            // ---- page navigations
            let p_nav = proxy.clone();
            let reg = register.clone();
            let hk = hooks.clone();
            let (engine_n, gate_n, page_n) = (engine.clone(), gate.clone(), page_url.clone());
            let (ids_n, done_n) = (ids.clone(), done.clone());
            let nav = NavigationStartingEventHandler::create(Box::new(move |sender, args| {
                let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                let uri = pwstr(|p| args.Uri(p));
                if !(uri.starts_with("http://") || uri.starts_with("https://")) {
                    return Ok(());
                }
                let from = page_n.borrow().clone();
                let mut user = BOOL::default();
                let _ = args.IsUserInitiated(&mut user);
                let user = user.as_bool();
                let cross = crate::blocker::site_key(&from) != crate::blocker::site_key(&uri);
                if gate_n.popups_for(&from) || hk.watch_until.get() > crate::now_ms() {
                    let listed = |kinds: &[&str]| {
                        engine_n.borrow().as_ref().is_some_and(|e| kinds.iter().any(|k| crate::blocker::should_block(e, &uri, &from, k)))
                    };
                    // a tab a page opened, turning into an ad (also through redirects)
                    if hk.watch_until.get() > crate::now_ms() && (listed(&["popup", "document"]) || gate_n.user_blocked(&uri, &from)) {
                        args.SetCancel(true)?;
                        hk.watch_until.set(0);
                        let _ = p_nav.send_event(UserEvent::AdTab(id, uri));
                        return Ok(());
                    }
                    if cross {
                        // tab-under: the real page went to a new tab and this one becomes the ad
                        if !user && crate::now_ms().saturating_sub(hk.last_popup.get()) < 3000 {
                            args.SetCancel(true)?;
                            let _ = p_nav.send_event(UserEvent::Diag(id, "NAV_TABUNDER", uri.clone(), from.clone()));
                            let _ = p_nav.send_event(UserEvent::PopBlocked(uri));
                            return Ok(());
                        }
                        if listed(&["document"]) || (!user && listed(&["popup"])) {
                            args.SetCancel(true)?;
                            let _ = p_nav.send_event(UserEvent::Diag(id, "NAV_AD", uri.clone(), from.clone()));
                            let _ = p_nav.send_event(UserEvent::PopBlocked(uri));
                            return Ok(());
                        }
                    }
                }
                // a new site in the tab: the old site's frames are gone, so
                // are the scripts registered for them
                if cross {
                    for sid in ids_n.borrow_mut().drain(..) {
                        let _ = sender.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(sid));
                    }
                    done_n.borrow_mut().clear();
                }
                reg(&sender, &uri, false);
                Ok(())
            }));
            let mut token = 0i64;
            let _ = webview.add_NavigationStarting(&nav, &mut token);

            // ---- frame navigations: the player's own scriptlets
            let reg = register.clone();
            let fnav = NavigationStartingEventHandler::create(Box::new(move |sender, args| {
                let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                let uri = pwstr(|p| args.Uri(p));
                if uri.starts_with("http://") || uri.starts_with("https://") {
                    reg(&sender, &uri, true);
                }
                Ok(())
            }));
            let mut token = 0i64;
            let _ = webview.add_FrameNavigationStarting(&fnav, &mut token);

            // ---- link menu
            if let (Ok(w11), Ok(env9)) = (webview.cast::<ICoreWebView2_11>(), env.cast::<ICoreWebView2Environment9>()) {
                let p = proxy.clone();
                let menu = ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let target = args.ContextMenuTarget()?;
                    let fa = crate::winx::fa();
                    let mut entries: Vec<(String, &str, String)> = vec![];
                    let mut has = BOOL::default();
                    target.HasLinkUri(&mut has)?;
                    let link = if has.as_bool() { pwstr(|x| target.LinkUri(x)) } else { String::new() };
                    let web_link = link.starts_with("http://") || link.starts_with("https://");
                    let items = args.MenuItems()?;
                    if web_link {
                        // the engine's own "Open link in new window" would come
                        // back to us as a plain new tab; ours replace it
                        let mut n = 0u32;
                        items.Count(&mut n)?;
                        for i in (0..n).rev() {
                            if let Ok(it) = items.GetValueAtIndex(i) {
                                let name = pwstr(|x| it.Name(x));
                                if name == "openLinkInNewWindow" {
                                    let _ = items.RemoveValueAtIndex(i);
                                }
                            }
                        }
                        let l = |en: &str, f: &str| if fa { f.to_string() } else { en.to_string() };
                        entries.push((l("Open link in new tab", "باز کردن پیوند در زبانهٔ جدید"), "tab", link.clone()));
                        entries.push((l("Open link in new tab and switch to it", "باز کردن پیوند در زبانهٔ جدید و رفتن به آن"), "front", link.clone()));
                        entries.push((l("Open link in new window", "باز کردن پیوند در پنجرهٔ جدید"), "window", link.clone()));
                        entries.push((l("Bookmark link", "نشانک کردن پیوند"), "bookmark", link.clone()));
                    }
                    // 0.4.3: images and selected text
                    let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
                    let _ = target.Kind(&mut kind);
                    let mut hs = BOOL::default();
                    let _ = target.HasSourceUri(&mut hs);
                    if kind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE && hs.as_bool() {
                        let src = pwstr(|x| target.SourceUri(x));
                        if src.starts_with("http://") || src.starts_with("https://") {
                            entries.push((if fa { "باز کردن تصویر در زبانهٔ جدید".into() } else { "Open image in new tab".into() }, "imgtab", src));
                        }
                    }
                    let mut hsel = BOOL::default();
                    let _ = target.HasSelection(&mut hsel);
                    if hsel.as_bool() {
                        let sel = pwstr(|x| target.SelectionText(x));
                        let sel = sel.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !sel.is_empty() {
                            let short: String = sel.chars().take(28).collect();
                            let short = if sel.chars().count() > 28 { format!("{short}…") } else { short };
                            let label = if fa { format!("جست‌وجوی «{short}» در وب") } else { format!("Search the web for \u{201c}{short}\u{201d}") };
                            entries.push((label, "search", sel));
                        }
                    }
                    if entries.is_empty() {
                        return Ok(());
                    }
                    let mut at = 0u32;
                    for (label, what, url) in entries {
                        let Ok(item) = env9.CreateContextMenuItem(
                            &HSTRING::from(label.as_str()),
                            None,
                            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
                        ) else {
                            continue;
                        };
                        let p2 = p.clone();
                        let what = what.to_string();
                        let sel = CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                            let _ = p2.send_event(UserEvent::LinkMenu(id, what.clone(), url.clone()));
                            Ok(())
                        }));
                        let mut t = 0i64;
                        let _ = item.add_CustomItemSelected(&sel, &mut t);
                        if items.InsertValueAtIndex(at, &item).is_ok() {
                            at += 1;
                        }
                    }
                    if let Ok(sep) = env9.CreateContextMenuItem(w!(""), None, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR) {
                        let _ = items.InsertValueAtIndex(at, &sep);
                    }
                    Ok(())
                }));
                let mut t = 0i64;
                let _ = w11.add_ContextMenuRequested(&menu, &mut t);
            }

            // ---- 0.4.2: the page has content: its view may be shown
            if let Ok(w2) = webview.cast::<ICoreWebView2_2>() {
                let p = proxy.clone();
                let dcl = webview2_com::DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
                    let _ = p.send_event(UserEvent::Painted(id));
                    Ok(())
                }));
                let mut t = 0i64;
                let _ = w2.add_DOMContentLoaded(&dcl, &mut t);
            }

            // ---- site icon
            if let Ok(w15) = webview.cast::<ICoreWebView2_15>() {
                let p = proxy.clone();
                let fav = FaviconChangedEventHandler::create(Box::new(move |sender, _| {
                    let Some(sender) = sender else { return Ok(()) };
                    if let Ok(w) = sender.cast::<ICoreWebView2_15>() {
                        let uri = pwstr(|x| w.FaviconUri(x));
                        let _ = p.send_event(UserEvent::Favicon(id, uri));
                    }
                    Ok(())
                }));
                let mut t = 0i64;
                let _ = w15.add_FaviconChanged(&fav, &mut t);
            }
        }
    }

    /// Network-level blocking: every request of the tab (frames and workers
    /// included where the runtime allows) is checked against Brave's engine
    /// and answered with an empty 403 when it matches. Top-level documents
    /// are never blocked, so a page cannot go blank by mistake.
    pub fn attach_blocker(
        view: &WebView,
        tab: u64,
        engine: Rc<RefCell<Option<adblock::Engine>>>,
        page_url: Rc<RefCell<String>>,
        enabled: Rc<crate::blocker::Gate>,
        blocked: Rc<Cell<u64>>,
        diag: Rc<crate::diag::Diag>,
    ) {
        let webview = view.webview();
        let env = view.environment();
        unsafe {
            let added = webview
                .cast::<ICoreWebView2_22>()
                .and_then(|w22| {
                    w22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                        w!("*"),
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                    )
                })
                .is_ok();
            if !added {
                let _ = webview
                    .AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
            }
            *diag.interceptor.borrow_mut() = if added {
                "all request sources (pages, frames, workers)".into()
            } else {
                "legacy filter: requests from frames of other sites and from workers are NOT seen (old WebView2 runtime)".into()
            };
            let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                if !enabled.applies_to(&page_url.borrow()) {
                    return Ok(());
                }
                let guard = engine.borrow();
                let Some(engine) = guard.as_ref() else { return Ok(()) };
                let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut ctx)?;
                if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                    return Ok(());
                }
                let request = args.Request()?;
                let mut uri = PWSTR::null();
                request.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                let source = page_url.borrow();
                let kind = crate::blocker::request_type(ctx.0);
                let third = {
                    let (a, b) = (crate::blocker::site_key(&uri), crate::blocker::site_key(&source));
                    (a != b && !a.ends_with(&format!(".{b}")) && !b.ends_with(&format!(".{a}"))).then_some(a)
                };
                if enabled.user_blocked(&uri, &source) {
                    let response = env.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?;
                    args.SetResponse(&response)?;
                    blocked.set(blocked.get() + 1);
                    diag.request(tab, third, kind, false);
                    diag.ev(tab, "NET_USER", &uri, kind);
                    return Ok(());
                }
                let v = crate::blocker::verdict(engine, &uri, &source, kind);
                diag.request(tab, third, kind, matches!(v, crate::blocker::Verdict::Allow));
                match v {
                    crate::blocker::Verdict::Allow => {}
                    crate::blocker::Verdict::Block => {
                        let response =
                            env.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?;
                        args.SetResponse(&response)?;
                        blocked.set(blocked.get() + 1);
                        diag.ev(tab, "NET_BLOCK", &uri, kind);
                    }
                    // a harmless stand-in keeps "disable your ad blocker" checks quiet
                    crate::blocker::Verdict::Redirect(mime, body) => {
                        use windows::Win32::UI::Shell::SHCreateMemStream;
                        let stream = SHCreateMemStream(Some(&body));
                        let headers = HSTRING::from(format!(
                            "Content-Type: {mime}\r\nAccess-Control-Allow-Origin: *"
                        ));
                        let response =
                            env.CreateWebResourceResponse(stream.as_ref(), 200, w!("OK"), &headers)?;
                        args.SetResponse(&response)?;
                        blocked.set(blocked.get() + 1);
                        diag.ev(tab, "NET_STANDIN", &uri, kind);
                    }
                }
                Ok(())
            }));
            let mut token = 0i64;
            let _ = webview.add_WebResourceRequested(&handler, &mut token);
        }
    }
}

/// 0.4.14: 0.4.13 crashed at every start because layout() called
/// apply_float() and apply_float() called layout() again (endless
/// recursion through WebView2's put_Bounds, then a stack overflow). This
/// reads this file's own source and walks the `self.method()` calls that
/// layout's pass makes: none of them may lead back to layout().
#[cfg(test)]
mod layout_cycle_tests {
    use std::collections::{HashMap, HashSet};

    fn bodies(src: &str) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let b = src.as_bytes();
        let mut i = 0;
        while let Some(p) = src[i..].find("fn ") {
            let at = i + p;
            i = at + 3;
            if at > 0 && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_') {
                continue;
            }
            let name: String = src[at + 3..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if name.is_empty() {
                continue;
            }
            let Some(open) = src[at..].find('{').map(|o| at + o) else { break };
            if src[at..open].contains(';') {
                continue; // a declaration without a body
            }
            let mut depth = 0i32;
            let mut end = open;
            for (k, ch) in src[open..].char_indices() {
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = open + k;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            // methods of App; the first definition of a name wins
            out.entry(name).or_insert_with(|| src[open..=end].to_string());
        }
        out
    }

    fn calls(body: &str) -> Vec<String> {
        // comments do not count
        let code: String = body.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
        let mut v = vec![];
        let mut rest = code.as_str();
        while let Some(p) = rest.find("self.") {
            rest = &rest[p + 5..];
            let n: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if rest[n.len()..].starts_with('(') {
                v.push(n);
            }
        }
        v
    }

    #[test]
    fn layout_never_calls_itself_again() {
        let src = include_str!("main.rs");
        let fns = bodies(src);
        assert!(fns.contains_key("layout_pass") && fns.contains_key("apply_float"));
        // every App method reachable from one layout pass
        let mut seen: HashSet<String> = HashSet::new();
        let mut todo = vec!["layout_pass".to_string()];
        while let Some(f) = todo.pop() {
            if !seen.insert(f.clone()) {
                continue;
            }
            if let Some(b) = fns.get(&f) {
                for c in calls(b) {
                    assert_ne!(c, "layout", "{f}() calls self.layout() during a layout pass (endless recursion)");
                    if fns.contains_key(&c) {
                        todo.push(c);
                    }
                }
            }
        }
        assert!(seen.contains("apply_float"));
    }
}
