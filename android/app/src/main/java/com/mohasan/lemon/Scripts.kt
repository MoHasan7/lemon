package com.mohasan.lemon

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

/** Scripts Lemon puts into pages at document start (in every frame) or runs on demand. */
object Scripts {
    private var popupTemplate = ""

    fun init(ctx: Context) {
        popupTemplate = try {
            ctx.assets.open("popup_guard.js").bufferedReader().use { it.readText() }
        } catch (e: Throwable) {
            L.e("Scripts", "popup_guard.js missing", e)
            ""
        }
    }

    /** The pop-up guard from Lemon for Windows, off on [off] sites, with the learned ad sources [bad]. */
    fun popupGuard(off: Set<String>, bad: String): String =
        popupTemplate.replace("__OFF__", JSONArray(off.toList()).toString()).replace("__BAD__", bad)

    /**
     * One frame origin's own rules, registered for that origin only (Browser.prepareFrame) so they
     * run at document start before the page's scripts: its hiding selectors and uBO scriptlets,
     * built the same way as Windows' early_scriptlets. [c] is Native.cosmetic's JSON.
     */
    fun hostScript(c: JSONObject): String? {
        val sel = c.optJSONArray("s") ?: JSONArray()
        val js = c.optString("j")
        val gh = c.optBoolean("g")
        if (sel.length() == 0 && js.isEmpty() && !gh) return null
        val css = JSONArray()
        for (i in 0 until sel.length()) css.put(sel.optString(i) + "{display:none!important}")
        val sb = StringBuilder(256 + js.length + css.toString().length)
        sb.append("(function(){try{if(window.__lhs)return;Object.defineProperty(window,'__lhs',{value:1})}catch(e){return}")
        if (gh) sb.append("try{Object.defineProperty(window,'__lgh',{value:1})}catch(e){}")
        if (css.length() > 0) {
            // one rule per selector: a selector the engine does not understand only drops its own rule
            sb.append("const C=").append(css.toString()).append(";")
            sb.append("const add=()=>{try{const st=document.createElement('style');st.setAttribute('data-lemon','');(document.head||document.documentElement).appendChild(st);")
            sb.append("for(const r of C){try{st.sheet.insertRule(r,st.sheet.cssRules.length)}catch(e){}}}catch(e){}};")
            sb.append("if(document.documentElement)add();else document.addEventListener('readystatechange',add,{once:true});")
        }
        if (js.isNotEmpty()) {
            sb.append("try{Object.defineProperty(window,'__lsl',{value:1})}catch(e){}\n")
            sb.append("try{(function(){const scriptletGlobals={};\n").append(js).append("\n})();}catch(e){}\n")
        }
        sb.append("})();")
        return sb.toString()
    }

    /**
     * Generic element hiding, the way Brave and Lemon for Windows do it: collects the classes and
     * ids the page uses (at DOMContentLoaded, then what is added later, in batches) and asks Lemon
     * which of them the lists hide. The first message also asks for the frame's own rules in case
     * its document-start script came too late (then its scriptlets run here, if the page allows).
     * Stops after 40 batches so long-lived pages cost nothing later.
     */
    const val COSMETIC = """(()=>{
try { if (window.__lcs || !window.__lemon || !/^https?:/.test(location.protocol)) return; Object.defineProperty(window, '__lcs', {value:1}); } catch (e) { return; }
const L = window.__lemon;
let stopped = false, first = true, sent = 0, timer = 0, pend = [], whole = false;
const sheet = list => { if (!list || !list.length) return; try { const st = document.createElement('style'); st.setAttribute('data-lemon', ''); (document.head || document.documentElement).appendChild(st);
  for (const r of list) { try { st.sheet.insertRule(r + '{display:none!important}', st.sheet.cssRules.length); } catch (e) {} } } catch (e) {} };
L.addEventListener('message', ev => { let d; try { d = JSON.parse(ev.data); } catch (e) { return; } if (!d || d.t !== 'css') return;
  if (d.stop) stopped = true; sheet(d.s);
  if (d.j && !window.__lsl) { try { Object.defineProperty(window, '__lsl', {value:1}); } catch (e) {} try { (new Function('const scriptletGlobals={};\n' + d.j))(); } catch (e) {} } });
const seenC = new Set(), seenI = new Set();
const take = (root, c, i) => { const one = el => { const id = el.id; if (id && typeof id === 'string' && !seenI.has(id)) { seenI.add(id); i.push(id); }
    const cl = el.classList; if (cl) for (const x of cl) if (!seenC.has(x)) { seenC.add(x); c.push(x); } };
  if (root.nodeType === 1) one(root); if (root.querySelectorAll) for (const el of root.querySelectorAll('[class],[id]')) one(el); };
const flush = () => { timer = 0; if (stopped) { pend = []; return; } const c = [], i = [];
  if (whole) take(document, c, i); else for (const n of pend) take(n, c, i); pend = []; whole = false;
  if (!c.length && !i.length && !first) return;
  try { L.postMessage(JSON.stringify({t:'gen', u:location.href, c:c.slice(0, 3000), i:i.slice(0, 3000), sp:first && !window.__lhs})); } catch (e) {}
  first = false; if (++sent >= 40) stopped = true; };
const queue = n => { if (stopped) return; if (pend.length < 400) pend.push(n); else whole = true; if (!timer) timer = setTimeout(flush, first ? 0 : 500); };
const start = () => { queue(document); try { new MutationObserver(ms => { if (stopped) return; for (const m of ms) for (const n of m.addedNodes) if (n.nodeType === 1) queue(n); })
  .observe(document.documentElement, {childList:true, subtree:true}); } catch (e) {} };
if (window.__lgh) stopped = true;
if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, {once:true}); else start();
})();"""

    /** Mutes or unmutes every audio/video element, including ones added later. */
    fun mute(on: Boolean) = """(()=>{window.__lemonMuted=$on;const f=()=>document.querySelectorAll('video,audio').forEach(e=>{try{e.muted=window.__lemonMuted}catch(x){}});f();
if(!window.__lemonMuteObs){window.__lemonMuteObs=new MutationObserver(()=>{if(window.__lemonMuted)f()});window.__lemonMuteObs.observe(document,{childList:true,subtree:true});}})();"""
}
