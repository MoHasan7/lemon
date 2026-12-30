// Lemon 0.4.10: installs from the Chrome Web Store, like Vivaldi and Brave.
// Runs at document start in the top frame of every tab and stops at once on
// any other site. The store decides that a browser can install when
// chrome.management and chrome.webstorePrivate.beginInstallWithManifest3
// exist; it then calls beginInstallWithManifest3({id, manifest,
// localizedName, iconUrl}, cb) and, after "" (accepted), completeInstall(id,
// cb) and reads chrome.runtime/extension.lastError for "Download error: …".
// WebView2 brings Edge's own webstorePrivate, but its download goes to a
// placeholder address (Edge strips Google's update server), so nothing gets
// installed. Here both objects are Lemon's: Lemon asks you (its own dialog,
// with what the extension may not do in this engine), downloads the .crx
// from Google, unpacks it and loads it into this profile.
(() => {
  if (location.hostname !== 'chromewebstore.google.com' || window.top !== window) return;
  if (window.__lemonCws) return;
  const wv = window.chrome && window.chrome.webview;
  if (!wv || typeof wv.postMessage !== 'function') return;
  const post = wv.postMessage.bind(wv);
  const VERSION = '__VER__';
  let seq = 0;
  const waiting = new Map();
  let list = null; // [{id, name, enabled}] from Lemon
  const listWaiters = [];
  const installedL = new Set(), uninstalledL = new Set();
  let lastError;
  const ask = (op, data) => new Promise(res => {
    const s = ++seq;
    waiting.set(s, res);
    post(JSON.stringify(Object.assign({ t: 'cws', op, seq: s }, data || {})));
  });
  const withError = (msg, fn) => { lastError = msg ? { message: String(msg) } : undefined; try { fn(); } finally { lastError = undefined; } };
  const call = (cb, ...a) => { if (typeof cb === 'function') { try { cb(...a); } catch (e) { setTimeout(() => { throw e; }); } } };
  const getList = () => list ? Promise.resolve(list) : new Promise(r => { listWaiters.push(r); setTimeout(() => r(list || []), 700); });
  const fire = (set, arg) => { for (const f of set) { try { f(arg); } catch (e) {} } };
  const ev = set => ({ addListener: f => set.add(f), removeListener: f => set.delete(f), hasListener: f => set.has(f), hasListeners: () => set.size > 0 });
  const info = e => ({ id: e.id, name: e.name, shortName: e.name, enabled: !!e.enabled, version: e.version || '', type: 'extension', installType: 'normal', mayDisable: true, isApp: false, offlineEnabled: false, description: '', optionsUrl: '', permissions: [], hostPermissions: [], icons: [] });
  window.__lemonCws = {
    reply(s, v) { const r = waiting.get(s); if (r) { waiting.delete(s); r(v); } },
    // changed = true after an install/removal in Lemon: tell the page
    list(l, changed) {
      const before = new Set((list || []).map(e => e.id));
      list = Array.isArray(l) ? l : [];
      const now = new Set(list.map(e => e.id));
      while (listWaiters.length) listWaiters.shift()(list);
      if (!changed) return;
      for (const e of list) if (!before.has(e.id)) fire(installedL, info(e));
      for (const id of before) if (!now.has(id)) fire(uninstalledL, id);
    },
  };
  const wsp = {
    beginInstallWithManifest3(details, cb) {
      const d = details || {};
      const p = ask('begin', { id: String(d.id || ''), manifest: String(d.manifest || ''), name: String(d.localizedName || ''), icon: String(d.iconUrl || '') })
        .then(r => { withError(r && r.err, () => call(cb, (r && r.result) || '')); return (r && r.result) || ''; });
      return typeof cb === 'function' ? undefined : p;
    },
    completeInstall(id, cb) {
      const p = ask('complete', { id: String(id || '') }).then(r => {
        withError(r && r.err, () => call(cb));
        if (r && r.err) throw new Error(r.err);
      });
      if (typeof cb === 'function') { p.catch(() => {}); return undefined; }
      return p;
    },
    getExtensionStatus(id, manifest, cb) {
      if (typeof manifest === 'function') { cb = manifest; manifest = null; }
      const p = getList().then(l => { const e = l.find(x => x.id === id); const s = e ? (e.enabled ? 'enabled' : 'disabled') : 'installable'; call(cb, s); return s; });
      return typeof cb === 'function' ? undefined : p;
    },
    isInIncognitoMode(cb) { call(cb, false); return Promise.resolve(false); },
    getFullChromeVersion(cb) { const v = { version_number: VERSION, app_name: 'Lemon' }; call(cb, v); return Promise.resolve(v); },
    getReferrerChain(cb) { call(cb, ''); return Promise.resolve(''); },
    shouldShowEnterprisePromotionBanner(cb) { call(cb, false); return Promise.resolve(false); },
    logEnterprisePromoShown() {},
    onEnterprisePromoClick() {},
    getBrowserLogin(cb) { const v = { login: '' }; call(cb, v); return Promise.resolve(v); },
    getStoreLogin(cb) { call(cb, ''); return Promise.resolve(''); },
    setStoreLogin(l, cb) { call(cb); return Promise.resolve(); },
    getWebGLStatus(cb) { call(cb, 'webgl_allowed'); return Promise.resolve('webgl_allowed'); },
    getIsLauncherEnabled(cb) { call(cb, false); return Promise.resolve(false); },
    isPendingCustodianApproval(id, cb) { call(cb, false); return Promise.resolve(false); },
    getMV2DeprecationStatus(cb) { call(cb, 'inactive'); return Promise.resolve('inactive'); },
  };
  const mgmt = {
    getAll(cb) { const p = getList().then(l => { const v = l.map(info); call(cb, v); return v; }); return typeof cb === 'function' ? undefined : p; },
    get(id, cb) { const p = getList().then(l => { const e = l.find(x => x.id === id); withError(e ? '' : 'Failed to find extension with id ' + id, () => call(cb, e && info(e))); return e && info(e); }); return typeof cb === 'function' ? undefined : p; },
    setEnabled(id, on, cb) { const p = ask('enable', { id: String(id), on: !!on }).then(r => withError(r && r.err, () => call(cb))); return typeof cb === 'function' ? undefined : p; },
    uninstall(id, opts, cb) {
      if (typeof opts === 'function') { cb = opts; opts = {}; }
      const p = ask('remove', { id: String(id) }).then(r => withError(r && r.err, () => call(cb)));
      return typeof cb === 'function' ? undefined : p;
    },
    onInstalled: ev(installedL), onUninstalled: ev(uninstalledL), onEnabled: ev(new Set()), onDisabled: ev(new Set()),
  };
  // the store reads the error of the last call from these
  const errHolder = { get lastError() { return lastError; } };
  const ext = { get lastError() { return lastError; } };
  const runtime = window.chrome.runtime;
  const put = (obj, k, v) => { try { Object.defineProperty(obj, k, { value: v, configurable: true, writable: true, enumerable: true }); return obj[k] === v; } catch (e) { return false; } };
  let ok = put(window.chrome, 'webstorePrivate', wsp) && put(window.chrome, 'management', mgmt) && put(window.chrome, 'extension', ext);
  if (runtime) { try { Object.defineProperty(runtime, 'lastError', { get: () => lastError, configurable: true }); } catch (e) {} }
  else put(window.chrome, 'runtime', errHolder);
  if (!ok) {
    // the engine's objects could not be replaced: put a stand-in for
    // window.chrome in front (chrome.webview stays the engine's)
    try {
      const real = window.chrome;
      const over = { webstorePrivate: wsp, management: mgmt, extension: ext };
      const px = new Proxy(real, { get: (t, k) => (k in over ? over[k] : (k === 'runtime' ? (t.runtime || errHolder) : Reflect.get(t, k))) });
      Object.defineProperty(window, 'chrome', { value: px, configurable: true, writable: true });
      ok = window.chrome.webstorePrivate === wsp;
    } catch (e) {}
  }
  // the store's "Switch to Chrome to install extensions" banner (its own
  // tracking id 276336) is wrong here: Add to Chrome works in Lemon
  const css = () => { try { const st = document.createElement('style'); st.textContent = '[jscontroller="o2G9me"]:has([jslog^="276336"]){display:none!important}'; (document.head || document.documentElement).appendChild(st); } catch (e) {} };
  if (document.readyState === 'loading') addEventListener('DOMContentLoaded', css, { once: true }); else css();
  post(JSON.stringify({ t: 'cws', op: 'hello', seq: 0, ok }));
})();
