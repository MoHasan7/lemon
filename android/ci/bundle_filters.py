#!/usr/bin/env python3
"""Downloads Lemon's ad-block lists (the same set as Lemon for Windows plus EasyPrivacy) into a folder.

CI compiles them with native/ (build_engine, Brave's adblock-rust) into the serialized engine the
app ships; nothing is filtered out here, the engine understands the full syntax.
Usage: bundle_filters.py OUTDIR   (writes 00.txt, 01.txt, ... and lists.txt with their URLs)
"""
import os, sys, time, urllib.request

LISTS = [
    ("https://ublockorigin.github.io/uAssets/thirdparties/easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("https://ublockorigin.github.io/uAssets/thirdparties/easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    ("https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt", None),
    ("https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2024.txt", None),
    ("https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2025.txt", None),
    ("https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2026.txt", None),
    ("https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/privacy.txt", None),
    ("https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/badware.txt", None),
    ("https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/quick-fixes.txt", None),
    ("https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/platforms/extension/ublock/filters/11.txt", "https://filters.adtidy.org/extension/ublock/filters/11.txt"),
    ("https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/platforms/extension/ublock/filters/19.txt", "https://filters.adtidy.org/extension/ublock/filters/19.txt"),
    ("https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/platforms/extension/ublock/filters/2_without_easylist.txt", "https://filters.adtidy.org/extension/ublock/filters/2_without_easylist.txt"),
]

def get(url):
    for attempt in range(3):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "Lemon-CI"})
            with urllib.request.urlopen(req, timeout=60) as r:
                return r.read().decode("utf-8", "replace")
        except Exception as e:
            print(f"  {url}: {e}", file=sys.stderr)
            time.sleep(2 + attempt * 3)
    return None

def main():
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    ok, names = 0, []
    for i, (url, mirror) in enumerate(LISTS):
        text = get(url) or (get(mirror) if mirror else None)
        if text is None or len(text) < 200:
            print(f"::warning::list not downloaded: {url}")
            continue
        ok += 1
        name = os.path.join(out, f"{i:02d}.txt")
        open(name, "w", encoding="utf-8").write(text)
        names.append(url)
        print(f"{url}: {len(text.splitlines())} lines")
    if ok < 3:
        sys.exit(f"only {ok} lists downloaded")
    open(os.path.join(out, "lists.txt"), "w").write("\n".join(names) + "\n")
    print(f"{ok}/{len(LISTS)} lists -> {out}")

main()
