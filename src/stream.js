// Lemon 0.4.6 (experimental): stream big JSZip exports to disk.
// Injected at document start in the top frame of the sites listed in
// Settings › Downloads. AI Studio's "Download app" builds the project zip
// with its bundled JSZip 3.10 (assigned to window.JSZip by JSZip's UMD
// wrapper), calls zip.generateAsync({type:"blob"}) and hands the Blob to a
// sandboxed iframe that clicks a blob: link. generateAsync keeps every zip
// chunk in an array, then joins them into one more copy, then copies that
// into a Blob: about 3x the zip in the page's memory at the peak. Here the
// same zip bytes come from zip.generateInternalStream() and go to Lemon in
// 1 MB pieces, which Lemon writes to a file at once; the page keeps one
// piece at a time. The promise then resolves with a tiny marker Blob; the
// page "downloads" it as usual, Lemon cancels that download and puts the
// real file under the name and folder chosen for it. Whenever anything is
// off (no answer, Lemon says no, disk error) the page's own generateAsync
// runs instead, exactly as without Lemon.
(() => {
  const SITES = __SITES__, ALL = __ALL__, MIN = __MIN__;
  try {
    if (window.top !== window) return;
    const h = location.hostname;
    if (!(ALL || SITES.some(s => h === s || h.endsWith('.' + s)))) return;
  } catch (e) { return; }
  // 0.4.9: 512 KB pieces, at most 2 unwritten (was 1 MB / 3): less text
  // in flight between the page, the engine and Lemon at any moment
  const CH = 1 << 19;     // bytes per message
  const WIN = 2;          // messages Lemon has not written yet, at most
  const MARK = 'application/x-lemon-stream';
  const PLACE = 'Lemon saved this export straight to disk: see Downloads (Ctrl+J) in Lemon.\r\n';
  const ipc0 = window.ipc;
  const post = m => (window.ipc || ipc0).postMessage(JSON.stringify(m));
  const waits = new Map();
  try {
    Object.defineProperty(window, '__lemonZs', {
      value: (sid, kind, seq, info) => { const f = waits.get(sid); if (f) f(kind, seq, info); },
    });
  } catch (e) { return; }
  const b64 = u8 => {
    if (typeof u8.toBase64 === 'function') return u8.toBase64();
    let s = '';
    for (let i = 0; i < u8.length; i += 0x8000) s += String.fromCharCode.apply(null, u8.subarray(i, i + 0x8000));
    return btoa(s);
  };
  // bytes the zip will hold, from the files already added (0 when unknown).
  // JSZip 3 keeps each file's data as a promise (prepareContent), already
  // settled for data given in memory, so this waits a tick, never for I/O.
  const size = d => {
    if (!d) return 0;
    if (typeof d === 'string') return d.length;
    if (typeof d.byteLength === 'number') return d.byteLength;
    if (typeof d.size === 'number') return d.size;
    if (typeof d.uncompressedSize === 'number') return d.uncompressedSize;
    return 0;
  };
  const est = z => {
    const parts = [];
    try {
      for (const k in z.files) {
        const d = z.files[k] && z.files[k]._data;
        if (d && typeof d.then === 'function') parts.push(Promise.resolve(d).then(size, () => 0));
        else parts.push(size(d));
      }
    } catch (e) {}
    const sum = Promise.all(parts).then(a => a.reduce((x, y) => x + y, 0), () => 0);
    return Promise.race([sum, new Promise(r => setTimeout(r, 500, 0))]);
  };
  let nextSid = 0;
  const run = (z, o, onUpdate, n) => new Promise((resolve, reject) => {
    const sid = Date.now().toString(36) + 'x' + (++nextSid);
    const fallback = why => { const e = new Error('lemon stream: ' + why); e.lemonFallback = true; return e; };
    let st = 0;           // 0 asking Lemon, 1 streaming, 2 all sent, 3 finished
    let s = null, buf = [], bufN = 0, seq = 0, acked = 0, paused = false, ended = false, total = 0, over = false;
    const finish = (ok, v) => {
      if (over) return;
      over = true;
      waits.delete(sid);
      clearTimeout(timer);
      buf = [];
      if (ok) resolve(v); else reject(v);
    };
    const timer = setTimeout(() => { if (st === 0) finish(false, fallback('no answer')); }, 5000);
    const flush = () => {
      if (!bufN) return;
      let u8;
      if (buf.length === 1) u8 = buf[0];
      else {
        u8 = new Uint8Array(bufN);
        let off = 0;
        for (const b of buf) { u8.set(b, off); off += b.length; }
      }
      buf = []; bufN = 0;
      seq++;
      post({ t: 'zs', op: 'data', sid, seq, d: b64(u8) });
      if (seq - acked >= WIN && s && !paused) { paused = true; s.pause(); }
    };
    const maybeEnd = () => {
      if (ended && st === 1 && acked >= seq) { st = 2; post({ t: 'zs', op: 'end', sid, seq, n: total }); }
    };
    waits.set(sid, (kind, q, info) => {
      if (over) return;
      if (kind === 'ok' && st === 0) {
        clearTimeout(timer);
        st = 1;
        try {
          s = z.generateInternalStream(Object.assign({}, o, { type: 'uint8array' }));
        } catch (e) {
          try { post({ t: 'zs', op: 'abort', sid }); } catch (x) {}
          return finish(false, fallback('no stream'));
        }
        s.on('data', (c, meta) => {
          total += c.length; buf.push(c); bufN += c.length;
          if (bufN >= CH) flush();
          if (typeof onUpdate === 'function') { try { onUpdate(meta); } catch (e) {} }
        }).on('error', e => {
          try { post({ t: 'zs', op: 'abort', sid }); } catch (x) {}
          finish(false, e);
        }).on('end', () => {
          try { flush(); } catch (e) {}
          ended = true;
          maybeEnd();
        }).resume();
      } else if (kind === 'no' && st === 0) {
        finish(false, fallback(info || 'refused'));
      } else if (kind === 'ack' && st === 1) {
        if (q > acked) acked = q;
        if (paused && seq - acked < WIN) { paused = false; s.resume(); }
        maybeEnd();
      } else if (kind === 'done' && st === 2) {
        st = 3;
        finish(true, new Blob([PLACE], { type: MARK }));
      } else if (kind === 'err') {
        try { s && s.pause(); } catch (e) {}
        finish(false, fallback(info || 'write failed'));
      } else if (kind === 'cancel') {
        try { s && s.pause(); } catch (e) {}
        finish(false, new Error('Download cancelled'));
      }
    });
    try { post({ t: 'zs', op: 'begin', sid, est: n }); } catch (e) { finish(false, fallback('no channel')); }
  });
  const patch = J => {
    try {
      const P = J && J.prototype;
      if (!P || P.__lemonZs || typeof P.generateAsync !== 'function' || typeof P.generateInternalStream !== 'function') return;
      const orig = P.generateAsync;
      Object.defineProperty(P, '__lemonZs', { value: 1 });
      P.generateAsync = function (opts, onUpdate) {
        const o = opts || {};
        if (String(o.type || '').toLowerCase() !== 'blob' || !(window.ipc || ipc0)) return orig.apply(this, arguments);
        const self = this, args = arguments;
        return est(self).then(n => {
          if (n < MIN) return orig.apply(self, args);
          return run(self, o, onUpdate, n).catch(e => {
            if (e && e.lemonFallback) return orig.apply(self, args);
            throw e;
          });
        });
      };
    } catch (e) {}
  };
  try {
    const d = Object.getOwnPropertyDescriptor(window, 'JSZip');
    if (d && 'value' in d) patch(d.value);
    else if (!d) {
      let Z;
      Object.defineProperty(window, 'JSZip', {
        configurable: true, enumerable: false,
        get() { return Z; },
        set(v) { Z = v; patch(v); },
      });
    }
  } catch (e) {}
})();
