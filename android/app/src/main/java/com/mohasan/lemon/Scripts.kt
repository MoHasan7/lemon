package com.mohasan.lemon

import android.content.Context
import org.json.JSONArray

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

    /** The pop-up guard from Lemon for Windows, off on [off] sites. */
    fun popupGuard(off: Set<String>): String = popupTemplate.replace("__OFF__", JSONArray(off.toList()).toString())

    /**
     * Element hiding: asks Lemon for the selectors of this frame's site and adds them as one
     * constructed style sheet (each rule on its own, so one bad selector cannot void the rest).
     */
    const val COSMETIC = """(()=>{
try { if (window.__lcs || !window.__lemon || !location.hostname) return; Object.defineProperty(window, '__lcs', {value:1}); } catch (e) { return; }
const apply = list => {
  try { const s = new CSSStyleSheet(); for (const x of list) { try { s.insertRule(x + '{display:none!important}', s.cssRules.length); } catch (e) {} }
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, s]; }
  catch (e) { try { const st = document.createElement('style'); st.textContent = list.map(x => x + '{display:none!important}').join('\n'); (document.head || document.documentElement).appendChild(st); } catch (e2) {} }
};
window.__lemon.addEventListener('message', ev => { let d; try { d = JSON.parse(ev.data); } catch (e) { return; } if (d && d.t === 'css' && d.s && d.s.length) apply(d.s); });
window.__lemon.postMessage(JSON.stringify({t:'css', h:location.hostname}));
})();"""

    /** Mutes or unmutes every audio/video element, including ones added later. */
    fun mute(on: Boolean) = """(()=>{window.__lemonMuted=$on;const f=()=>document.querySelectorAll('video,audio').forEach(e=>{try{e.muted=window.__lemonMuted}catch(x){}});f();
if(!window.__lemonMuteObs){window.__lemonMuteObs=new MutationObserver(()=>{if(window.__lemonMuted)f()});window.__lemonMuteObs.observe(document,{childList:true,subtree:true});}})();"""
}
