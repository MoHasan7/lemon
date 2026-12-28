//! Address-bar suggestions (0.4.1).
//!
//! 0.4.0 had none: the address bar was a plain text box, so a site opened
//! fifty times was never offered back. Now typing asks Lemon for
//! suggestions from history (frecency: visits weighted by how recent),
//! open tabs and bookmarks; the best site is completed inline like Chrome,
//! and the list is drawn in a small page under the address bar (the chrome
//! itself sits below the tabs' pages, so it cannot draw over them).

use crate::store::{self, Suggestion};
use crate::{log, rect, App, UserEvent};
use std::time::{Duration, Instant};
use wry::WebViewBuilder;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Row {
    /// go | search | site | history | tab | bookmark
    pub kind: &'static str,
    pub url: String,
    pub title: String,
    /// open tab to switch to
    pub tab: u64,
    /// can be removed from history with Delete
    pub del: bool,
}

pub const ROW_H: f64 = 34.0;

const OMNI_HTML: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
*{box-sizing:border-box;margin:0;padding:0}
html,body{height:100%;overflow:hidden;background:var(--menu-bg,#16261D);color:var(--text,#EEF7E8);font:13px/1.2 var(--font,"Segoe UI",sans-serif);user-select:none;cursor:default}
#m{height:100%;padding:6px;border-radius:12px;box-shadow:inset 0 0 0 1px var(--line,rgba(255,255,255,.12)),inset 0 1px 0 var(--hi,rgba(255,255,255,.1))}
.r{display:flex;align-items:center;gap:10px;height:34px;padding:0 8px 0 10px;border-radius:8px;white-space:nowrap}
.r .ic{width:16px;height:16px;flex:0 0 auto;display:grid;place-items:center;color:var(--muted,#8FAE9A)}
.r .ic svg{width:15px;height:15px;fill:none;stroke:currentColor;stroke-width:1.7;stroke-linecap:round;stroke-linejoin:round}
.r .t{flex:0 1 auto;overflow:hidden;text-overflow:ellipsis;max-width:55%}
.r .u{flex:1 1 0;min-width:0;overflow:hidden;text-overflow:ellipsis;color:var(--muted,#8FAE9A);font-size:12px}
.r .tg{font-size:11px;color:var(--muted,#8FAE9A);padding:2px 7px;border-radius:99px;box-shadow:inset 0 0 0 1px var(--line,rgba(255,255,255,.12))}
.r .x{width:22px;height:22px;border-radius:6px;display:none;place-items:center;color:var(--muted,#8FAE9A)}
.r.del:hover .x,.r.del.sel .x{display:grid}
.r .x:hover{background:rgba(0,0,0,.18)}
.r:hover{background:color-mix(in srgb,var(--accent,#C7F24E) 14%,transparent)}
.r.sel{background:var(--accent,#C7F24E);color:var(--on-accent,#0B0B12)}
.r.sel .ic,.r.sel .u,.r.sel .tg,.r.sel .x{color:inherit}
.r.sel .tg{box-shadow:inset 0 0 0 1px currentColor}
</style></head><body><div id="m"></div><script>
const send=m=>{try{window.ipc.postMessage(JSON.stringify(m))}catch(e){}};
const esc=s=>String(s??"").replace(/[&<>"]/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c]));
const I={search:'<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="m16 16 4 4"/></svg>',
 go:'<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c3 3 3 14 0 17M12 3.5c-3 3-3 14 0 17"/></svg>',
 site:'<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c3 3 3 14 0 17M12 3.5c-3 3-3 14 0 17"/></svg>',
 history:'<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/></svg>',
 tab:'<svg viewBox="0 0 24 24"><rect x="3.5" y="5.5" width="17" height="13" rx="2.5"/><path d="M3.5 9.5h17"/></svg>',
 bookmark:'<svg viewBox="0 0 24 24"><path d="m12 4 2.4 5 5.4.6-4 3.7 1.1 5.3L12 16l-4.9 2.6 1.1-5.3-4-3.7 5.4-.6z"/></svg>'};
const TAG={tab:"Switch to tab",bookmark:"Bookmark"};
let SEQ=0,sel=0;
const mark=()=>document.querySelectorAll('.r').forEach((e,i)=>e.classList.toggle('sel',i===sel));
window.__o=(p,seq)=>{SEQ=seq;sel=p.sel||0;document.documentElement.setAttribute('style',p.vars||'');
  document.getElementById('m').innerHTML=p.rows.map((r,i)=>`<div class="r ${r.del?'del':''}" data-i="${i}"><span class="ic">${I[r.kind]||I.go}</span><span class="t">${esc(r.title||r.url)}</span>${r.title&&r.kind!=='search'?`<span class="u">${esc(r.url.replace(/^https?:\/\/(www\.)?/,''))}</span>`:'<span class="u"></span>'}${TAG[r.kind]?`<span class="tg">${TAG[r.kind]}</span>`:''}${r.del?'<span class="x" title="Remove from history" data-x="1">&#x2715;</span>':''}</div>`).join('');mark()};
window.__s=i=>{sel=i;mark()};
document.addEventListener('pointerdown',e=>{const r=e.target.closest('.r');if(!r)return;e.preventDefault();
  if(e.target.closest('[data-x]'))send({cmd:'omniDel',i:+r.dataset.i,seq:SEQ,mouse:true});else send({cmd:'omniPick',i:+r.dataset.i,seq:SEQ,mid:e.button===1})});
document.addEventListener('contextmenu',e=>e.preventDefault());
__INIT__
</script></body></html>"##;

fn looks_like_url(q: &str) -> bool {
    let q = q.trim();
    !q.contains(' ') && (q.contains("://") || q.starts_with("localhost") || (q.contains('.') && !q.ends_with('.')))
}

impl App {
    /// Rows for what was typed: (inline completion, rows).
    pub(crate) fn omni_rows(&self, q: &str) -> (Option<(String, String)>, Vec<Row>) {
        let qt = q.trim();
        let mut rows: Vec<Row> = vec![];
        if qt.is_empty() {
            return (None, rows);
        }
        let private = self.private_open && !self.locked;
        let (inline, hist) = if private { self.history.suggest(qt, 12) } else { (None, vec![]) };
        let ql = store::norm(qt);
        let words: Vec<&str> = ql.split_whitespace().collect();
        let matches = |title: &str, url: &str| {
            let hay = store::norm(&format!("{title} {url}"));
            words.iter().all(|w| hay.contains(w))
        };
        // the first row is what Enter does
        let first = match &inline {
            Some((_, url)) => Row { kind: "go", url: url.clone(), title: String::new(), tab: 0, del: false },
            None if looks_like_url(qt) => {
                let url = crate::to_url(qt, &self.settings.search_url).unwrap_or_else(|| qt.to_string());
                Row { kind: "go", url, title: String::new(), tab: 0, del: false }
            }
            None => Row {
                kind: "search",
                url: crate::to_url(qt, &self.settings.search_url).unwrap_or_default(),
                title: format!("{qt} \u{2014} {}", crate::settings::engine_name(&self.settings.search_url)),
                tab: 0,
                del: false,
            },
        };
        let first_url = first.url.trim_end_matches('/').to_string();
        // a known site as the first row gets its title
        let mut first = first;
        if let Some(s) = hist.iter().find(|s| s.url.trim_end_matches('/') == first_url) {
            first.title = s.title.clone();
            first.kind = if s.kind == "site" { "site" } else { "history" };
            first.del = true;
        }
        rows.push(first);
        let mut seen: std::collections::HashSet<String> = [first_url].into_iter().collect();
        // open tabs
        for t in self.tabs.iter().filter(|t| t.url.starts_with("http")).take(200) {
            if rows.len() >= 3 {
                break;
            }
            let key = t.url.trim_end_matches('/').to_string();
            if Some(t.id) != self.active_id() && !seen.contains(&key) && matches(&t.title, &t.url) {
                seen.insert(key);
                rows.push(Row { kind: "tab", url: t.url.clone(), title: t.title.clone(), tab: t.id, del: false });
            }
        }
        // bookmarks, then history by frecency
        let mut rest: Vec<Suggestion> = vec![];
        if private {
            for n in self.bookmarks.nodes.iter().filter(|n| !n.folder && !n.url.is_empty()) {
                let b = store::norm(&store::bare(&n.url));
                if b.starts_with(&store::bare(&ql)) || matches(&n.title, &n.url) {
                    rest.push(Suggestion { kind: "bookmark", url: n.url.clone(), title: n.title.clone(), score: 1e9 });
                    if rest.len() >= 3 {
                        break;
                    }
                }
            }
        }
        rest.extend(hist);
        for s in rest {
            if rows.len() >= 8 {
                break;
            }
            let key = s.url.trim_end_matches('/').to_string();
            if seen.insert(key) {
                let del = s.kind != "bookmark";
                rows.push(Row { kind: s.kind, url: s.url, title: s.title, tab: 0, del });
            }
        }
        (inline, rows)
    }

    /// The UI typed into the address bar.
    pub(crate) fn omni_query(&mut self, v: &serde_json::Value) {
        let q = v["q"].as_str().unwrap_or("").to_string();
        let seq = v["seq"].as_u64().unwrap_or(0);
        self.omni_seq = seq;
        let (inline, rows) = self.omni_rows(&q);
        let data = serde_json::json!({
            "seq": seq,
            "q": q,
            "inline": inline.map(|(c, u)| serde_json::json!({"c": c, "url": u})),
            "rows": rows,
        });
        let _ = self.ui.evaluate_script(&format!("window.__omni&&window.__omni({data})"));
        if rows.len() <= 1 && q.trim().is_empty() {
            self.omni_hide();
            return;
        }
        self.omni_draw(v, &rows, 0);
        self.omni_rows_now = rows;
    }

    fn omni_draw(&mut self, v: &serde_json::Value, rows: &[Row], sel: usize) {
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let (x, y, w) = (f("x"), f("y"), f("w").clamp(240.0, 900.0));
        let h = 12.0 + rows.len() as f64 * ROW_H;
        let r = rect(x, y, w, h);
        let payload = serde_json::json!({"rows": rows, "sel": sel, "vars": v["vars"]});
        let init = format!("window.__o({payload},{})", self.omni_seq);
        self.omni_used = Instant::now();
        if self.omni.is_none() {
            let p = self.proxy.clone();
            let bg = v["bg"].as_str().unwrap_or("#16261D").trim_start_matches('#').to_string();
            let c = |i: usize| u8::from_str_radix(bg.get(i..i + 2).unwrap_or("20"), 16).unwrap_or(32);
            let b = WebViewBuilder::new()
                .with_html(OMNI_HTML.replace("__INIT__", &init))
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
            self.omni = b.build_as_child(&self.window).ok();
            if self.omni.is_none() {
                log("address bar: could not create the suggestion view");
                return;
            }
        } else if let Some(o) = &self.omni {
            let _ = o.set_bounds(r);
            let _ = o.evaluate_script(&init);
            let _ = o.set_visible(true);
        }
        self.omni_open = true;
        if let Some(o) = &self.omni {
            #[cfg(windows)]
            {
                crate::win::raise(o);
                crate::win::round_corners(o, w, h, 12.0, self.window.scale_factor());
            }
        }
    }

    pub(crate) fn omni_hide(&mut self) {
        if !self.omni_open {
            return;
        }
        self.omni_open = false;
        self.omni_used = Instant::now();
        if let Some(o) = &self.omni {
            let _ = o.set_visible(false);
        }
        self.later("omni_gc", 60_000);
    }

    /// Commands from the chrome and from the suggestion page.
    pub(crate) fn on_omni(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        match cmd {
            "omni" => self.omni_query(v),
            "omniSel" => {
                let i = v["i"].as_u64().unwrap_or(0);
                if let Some(o) = self.omni.as_ref().filter(|_| self.omni_open) {
                    let _ = o.evaluate_script(&format!("window.__s({i})"));
                }
            }
            "omniHide" => self.omni_hide(),
            "omniPick" => {
                let i = v["i"].as_u64().unwrap_or(0) as usize;
                let Some(row) = self.omni_rows_now.get(i).cloned() else { return true };
                self.omni_hide();
                let _ = self.ui.evaluate_script("window.__omniDone&&window.__omniDone()");
                if v["mid"].as_bool() == Some(true) && row.kind != "tab" {
                    self.open_tab(row.url, false);
                } else if row.kind == "tab" {
                    if let Some(idx) = self.index_of(row.tab) {
                        self.select(idx);
                    }
                } else {
                    self.navigate_active(&row.url);
                }
            }
            "omniDel" => {
                let i = v["i"].as_u64().unwrap_or(0) as usize;
                let Some(row) = self.omni_rows_now.get(i).cloned() else { return true };
                if !row.del {
                    return true;
                }
                if row.kind == "site" {
                    self.history.delete_host(&store::host_part(&row.url));
                } else {
                    self.history.delete(&[row.url.clone()]);
                }
                self.last_hist_save = Instant::now() - Duration::from_secs(60);
                // ask the chrome to type the same text again
                let _ = self.ui.evaluate_script("window.__omniAgain&&window.__omniAgain()");
            }
            _ => return false,
        }
        true
    }
}
