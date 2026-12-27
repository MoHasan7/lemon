//! CI tool: compiles downloaded filter lists into the serialized engine the app ships.
//! Usage: build_engine OUT.dat META.json LIST...
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    // build_engine --query ENGINE.dat cosmetic URL | generic URL CLASSES IDS | check URL SOURCE TYPE
    // (comma-separated classes/ids): for script tests against the real engine
    if a.len() >= 4 && a[0] == "--query" {
        let red = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/adblock/redirects.json")).unwrap_or_default();
        let scr = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/adblock/scriptlets.json")).unwrap_or_default();
        lemonblock::set_resources(&[&red, &scr]);
        lemonblock::load_file(&a[1]).expect("load");
        let split = |x: &str| x.split(',').filter(|v| !v.is_empty()).map(String::from).collect::<Vec<_>>();
        let out = match a[2].as_str() {
            "cosmetic" => lemonblock::cosmetic(&a[3]),
            "generic" if a.len() >= 6 => lemonblock::generic(&a[3], &split(&a[4]), &split(&a[5])),
            "check" if a.len() >= 6 => Some(match lemonblock::check(&a[3], &a[4], &a[5]) {
                lemonblock::Verdict::Allow => "allow".into(),
                lemonblock::Verdict::Block => "block".into(),
                lemonblock::Verdict::Redirect(d) => format!("redirect {}", &d[..d.len().min(80)]),
            }),
            _ => None,
        };
        println!("{}", out.unwrap_or_else(|| "null".into()));
        return;
    }
    if a.len() == 2 && a[0] == "--probe" {
        let before = lemonblock::mem_info();
        lemonblock::load_file(&a[1]).expect("load");
        println!("probe: before {before}; after load {}", lemonblock::mem_info());
        return;
    }
    if a.len() < 3 {
        eprintln!("usage: build_engine OUT.dat META.json LIST...");
        std::process::exit(2);
    }
    let t0 = std::time::Instant::now();
    let mut texts = Vec::new();
    for p in &a[2..] {
        match std::fs::read_to_string(p) {
            Ok(t) if t.len() > 200 => texts.push(t),
            _ => eprintln!("skipped {p}"),
        }
    }
    if texts.len() < 3 {
        eprintln!("only {} lists", texts.len());
        std::process::exit(1);
    }
    let lists = texts.len();
    let (bytes, net, cos) = lemonblock::compile(texts);
    let tmp = format!("{}.tmp", a[0]);
    std::fs::write(&tmp, &bytes).unwrap();
    std::fs::rename(&tmp, &a[0]).unwrap();
    let size = bytes.len();
    drop(bytes);
    // load it back the way the app does (memory-mapped) and log what that costs
    let before = lemonblock::mem_info();
    let t1 = std::time::Instant::now();
    lemonblock::load_file(&a[0]).expect("engine does not load back");
    let load_ms = t1.elapsed().as_millis();
    let after = lemonblock::mem_info();
    let urls = [
        ("https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js", "script"),
        ("https://www.google-analytics.com/analytics.js", "script"),
        ("https://cdn.jsdelivr.net/npm/jquery@3/dist/jquery.min.js", "script"),
        ("https://i.imgur.com/abc.png", "image"),
        ("https://example.org/ads/banner728.gif", "image"),
        ("https://static.doubleclick.net/instream/ad_status.js", "script"),
        ("https://fonts.gstatic.com/s/roboto/v30/a.woff2", "font"),
        ("https://api.example.com/v1/items?id=4", "xmlhttprequest"),
    ];
    let t2 = std::time::Instant::now();
    let mut nb = 0;
    for i in 0..20000 {
        let (u, k) = urls[i % urls.len()];
        if !matches!(lemonblock::check(u, "https://news.example.com/", k), lemonblock::Verdict::Allow) {
            nb += 1;
        }
    }
    let per = t2.elapsed().as_nanos() / 20000;
    let t3 = std::time::Instant::now();
    let c = lemonblock::cosmetic("https://www.youtube.com/watch?v=x").unwrap_or_default();
    let cos_us = t3.elapsed().as_micros();
    let after_q = lemonblock::mem_info();
    println!("load {load_ms} ms; mem before {before}; after load {after}; after 20000 checks + cosmetic {after_q}");
    println!("check: {per} ns each ({nb} blocked of 20000); cosmetic(youtube): {} bytes in {cos_us} us", c.len());
    let probe = !matches!(
        lemonblock::check("https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js", "https://example.com/", "script"),
        lemonblock::Verdict::Allow
    );
    assert!(probe, "engine does not block adsbygoogle.js");
    let meta = serde_json::json!({
        "adblock": "0.14.0", "bytes": size, "net": net, "cos": cos, "lists": lists,
        "built": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
    });
    std::fs::File::create(&a[1]).unwrap().write_all(meta.to_string().as_bytes()).unwrap();
    println!("engine: {size} bytes, {net} network + {cos} cosmetic rules from {lists} lists in {:?}", t0.elapsed());
}
