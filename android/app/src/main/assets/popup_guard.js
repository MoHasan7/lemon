// Lemon pop-up guard, the same script as Lemon for Windows (src/main.rs POPUP_JS); only how it reports
// differs (window.__lemon instead of postMessage to the top frame). __OFF__: sites where it is off;
// __BAD__: ad sources the user blocked or Lemon learned, by site.
(()=>{
try { if (window.__lpg) return; Object.defineProperty(window, '__lpg', {value:1}); } catch (e) { return; }
const OFF = __OFF__;
const BADMAP = __BAD__;
const site = h => { h = String(h || '').toLowerCase().replace(/^www\./, ''); const p = h.split('.'); if (p.length <= 2 || /^\d+$/.test(p[p.length - 1])) return h;
  const sl = p[p.length - 2]; return (sl.length <= 3 && ['co','com','net','org','ac','gov','edu','or','ne','go'].includes(sl)) ? p.slice(-3).join('.') : p.slice(-2).join('.'); };
let topHost = location.hostname;
try { const a = location.ancestorOrigins; if (a && a.length) topHost = new URL(a[a.length - 1]).hostname; } catch (e) {}
const TOP = site(topHost), HERE = site(location.hostname);
if (OFF.some(s => site(s) === TOP)) return;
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
const report = (u, r) => { try { if (window.__lemon) window.__lemon.postMessage(JSON.stringify({t:'pop', u:String(u).slice(0, 300), r:r || '', h:location.hostname, s:caller()})); } catch (e) {} };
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
const badCaller = () => { const B = curBad(); if (!B.length) return false; try {
  for (const m of String(new Error().stack || '').matchAll(/https?:\/\/([^\/\s):]+)/g)) if (isBad(m[1].replace(/^www\./, ''), B)) return true; } catch (e) {} return false; };
const noteBad = u => { try { if (window.__lemon) window.__lemon.postMessage(JSON.stringify({t:'badsrc', u:String(u).slice(0, 300), h:location.hostname})); } catch (e) {} };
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
  P[name] = mask(function () { if (badCaller()) { noteBad('dom:' + name); return name === 'appendChild' || name === 'insertBefore' ? arguments[0] : (name === 'insertAdjacentElement' ? null : undefined); } return orig.apply(this, arguments); }, orig);
}
{ const sa = Element.prototype.setAttribute;
  Element.prototype.setAttribute = mask(function (n, v) { if ((this instanceof HTMLScriptElement || this instanceof HTMLIFrameElement) && String(n).toLowerCase() === 'src' && badHost(v)) { noteBad(v); return; } return sa.call(this, n, v); }, sa); }
// frames added by script get the guard at once, so frames[0].open() is covered too
const patchFrames = n => { try { if (!n || n.nodeType !== 1) return; const list = n.tagName === 'IFRAME' || n.tagName === 'FRAME' ? [n] : n.querySelectorAll ? n.querySelectorAll('iframe,frame') : [];
  for (const f of list) { try { patch(f.contentWindow); } catch (e) {} } } catch (e) {} };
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
})();