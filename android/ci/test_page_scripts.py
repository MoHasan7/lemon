"""Runs Lemon for Android's page scripts (popup_guard.js, Scripts.COSMETIC, Scripts.hostScript)
in headless Chromium against the real compiled engine, with a stand-in for WebView's __lemon
message channel and for per-origin document-start scripts.
Usage: test_page_scripts.py BUILD_ENGINE ENGINE.dat"""
import json, os, re, subprocess, sys
from playwright.sync_api import sync_playwright

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
B = sys.argv[1]  # native/target/release/build_engine
E = sys.argv[2]  # the compiled engine.dat
kt = open(f"{ROOT}/app/src/main/java/com/mohasan/lemon/Scripts.kt").read()
COSMETIC = re.search(r'const val COSMETIC = """(.*?)"""', kt, re.S).group(1)
guard = open(f"{ROOT}/app/src/main/assets/popup_guard.js").read()

def q(*a):
    return subprocess.run([B, "--query", E, *a], capture_output=True, text=True).stdout.strip()

def host_script(c):  # Python copy of Scripts.hostScript
    sel, js, gh = c.get("s", []), c.get("j", ""), c.get("g", False)
    css = json.dumps([s + "{display:none!important}" for s in sel])
    sb = "(function(){try{if(window.__lhs)return;Object.defineProperty(window,'__lhs',{value:1})}catch(e){return}"
    if gh: sb += "try{Object.defineProperty(window,'__lgh',{value:1})}catch(e){}"
    if sel:
        sb += "const C=" + css + ";"
        sb += "const add=()=>{try{const st=document.createElement('style');st.setAttribute('data-lemon','');(document.head||document.documentElement).appendChild(st);"
        sb += "for(const r of C){try{st.sheet.insertRule(r,st.sheet.cssRules.length)}catch(e){}}}catch(e){}};"
        sb += "if(document.documentElement)add();else document.addEventListener('readystatechange',add,{once:true});"
    if js:
        sb += "try{Object.defineProperty(window,'__lsl',{value:1})}catch(e){}\n"
        sb += "try{(function(){const scriptletGlobals={};\n" + js + "\n})();}catch(e){}\n"
    return sb + "})();"

TOP = "https://www.foxnews.com/"
PLAYER = "https://player.test/embed"
host = {}
for origin, url in [("https://www.foxnews.com", TOP), ("https://player.test", PLAYER)]:
    c = q("cosmetic", url)
    host[origin] = host_script(json.loads(c)) if c != "null" else ""

shim = """(()=>{ if (!/^https?:/.test(location.protocol)) return; const ls = []; window.__lemonMsgs = [];
window.__lemon = { addEventListener(t, f) { ls.push(f); }, postMessage(s) { window.__lemonMsgs.push(JSON.parse(s)); window.lemonPost(s); } };
window.__lemonReply = s => ls.forEach(f => f({data: s})); })();"""
per_origin = "(()=>{const H=" + json.dumps(host) + ";const s=H[location.origin];if(s)(0,eval)(s);})();"
BAD = json.dumps({"foxnews.com": ["ads.bad"]})
pg = guard.replace("__OFF__", "[]").replace("__BAD__", BAD)

TOP_HTML = """<!doctype html><html><head><script src="https://ads.bad/ad.js"></script></head><body>
<div id="t1" class="ad-slot">ad slot</div><amp-ad id="t2">amp</amp-ad><p id="t3" class="story">story</p>
<iframe id="f" src="https://player.test/embed"></iframe>
<script>window.pageOpen = window.open('https://popads.example/x'); window.pageOpenType = typeof window.pageOpen + ' ' + (window.pageOpen === null);</script>
</body></html>"""
PLAYER_HTML = """<!doctype html><html><body><div id="p1" class="sponsored-post">sp</div><div id="p2" class="video">video</div>
<script>setTimeout(()=>{const d=document.createElement('div');d.id='p3';d.className='ad-slot';document.body.appendChild(d);},300)</script></body></html>"""
AD_JS = """window.adRan = 1; try { const f = document.createElement('iframe'); f.src = 'https://ads.bad/frame'; document.documentElement.appendChild(f); window.adFrame = !!f.parentNode; } catch (e) { window.adErr = String(e); }"""

def route(r):
    u = r.request.url
    if u.startswith(TOP): return r.fulfill(body=TOP_HTML, content_type="text/html")
    if u.startswith(PLAYER): return r.fulfill(body=PLAYER_HTML, content_type="text/html")
    if u.startswith("https://ads.bad/ad.js"): return r.fulfill(body=AD_JS, content_type="application/javascript")
    return r.fulfill(body="", content_type="text/plain")

fails = []
def ok(c, name):
    print(("PASS " if c else "FAIL ") + name)
    if not c: fails.append(name)

with sync_playwright() as p:
    br = p.chromium.launch()
    ctx = br.new_context()
    errors = []
    def post(source, s):
        d = json.loads(s)
        if d["t"] == "gen":
            sel, js = [], ""
            if d.get("sp"):
                c = q("cosmetic", d["u"])
                if c != "null": cj = json.loads(c); sel += cj["s"]; js = cj["j"]
            g = q("generic", d["u"], ",".join(d["c"]), ",".join(d["i"]))
            if g != "null": sel += json.loads(g)
            if sel or js:
                source["frame"].evaluate("s => window.__lemonReply(s)", json.dumps({"t": "css", "s": sel, "j": js, "stop": False}))
    ctx.expose_binding("lemonPost", post)
    for s in (shim, pg, COSMETIC, per_origin):
        ctx.add_init_script(s)
    ctx.route("**/*", route)
    page = ctx.new_page()
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.goto(TOP)
    page.wait_for_timeout(1500)
    vis = lambda fr, i: fr.evaluate(f"(()=>{{const e=document.getElementById('{i}');return e?getComputedStyle(e).display:'missing'}})()")
    if "admrlWpJsonP" in host["https://www.foxnews.com"]:
        ok(page.evaluate("typeof window.admrlWpJsonP === 'object'"), "foxnews set-constant scriptlet ran at document start (admrlWpJsonP = {})")
    else:
        print("SKIP foxnews set-constant rule is no longer in the lists")
    ok(page.evaluate("window.__lsl === 1 && window.__lhs === 1"), "host script ran once in the top frame")
    ok(vis(page, "t2") == "none", "per-site/misc hiding: <amp-ad> hidden")
    ok(vis(page, "t1") == "none", "generic class hiding: .ad-slot hidden in the top frame")
    ok(vis(page, "t3") != "none", "ordinary content (.story) stays visible")
    fr = page.frame(url=PLAYER)
    ok(fr is not None and vis(fr, "p1") == "none", "cross-origin player frame: .sponsored-post hidden")
    ok(fr is not None and vis(fr, "p3") == "none", "player frame: .ad-slot added later hidden (MutationObserver batch)")
    ok(fr is not None and vis(fr, "p2") != "none", "player frame: .video visible")
    ok(page.evaluate("window.adRan === 1 && window.adFrame === false"), "learned ad source (ads.bad on foxnews.com): its iframe was not created")
    msgs = page.evaluate("window.__lemonMsgs")
    ok(any(m["t"] == "badsrc" for m in msgs), "badsrc reported to Lemon")
    ok(page.evaluate("window.pageOpenType") == "object false", "window.open without a tap: blocked, page gets a decoy window (not null)")
    ok(any(m["t"] == "pop" and m["r"] == "no click" for m in msgs), "pop reported with reason 'no click'")
    ok(not [e for e in errors if "lemon" in e.lower() or "scriptlet" in e.lower()], "no page errors from Lemon's scripts: " + "; ".join(errors[:3]))
    br.close()
print(f"{len(fails)} failed")
sys.exit(1 if fails else 0)
