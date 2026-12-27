#!/usr/bin/env python3
"""Downloads Lemon's ad-block lists and writes the lines the app can use to a gzip asset.

The app parses the same ABP/uBO syntax itself (AdBlock.kt), so this only drops what it would skip
anyway (comments, generic hiding, regex and wildcard rules) to keep the APK small.
Usage: bundle_filters.py OUT.gz
"""
import gzip, re, sys, time, urllib.request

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

def useful(line):
    if not line or line[0] in "![":
        return False
    i = line.find("##")
    if i >= 0:
        return i > 0 and line[i - 1] != "@" and not line[i + 2:].startswith(("+js", "^"))
    return line.startswith("||") or line.startswith("@@||")

def main():
    out = sys.argv[1]
    kept, ok = [], 0
    for url, mirror in LISTS:
        text = get(url) or (get(mirror) if mirror else None)
        if text is None:
            print(f"::warning::list not downloaded: {url}")
            continue
        ok += 1
        n = 0
        for raw in text.splitlines():
            line = raw.strip()
            if useful(line):
                kept.append(line); n += 1
        print(f"{url}: {n} lines")
    if ok < 3:
        sys.exit(f"only {ok} lists downloaded")
    seen, uniq = set(), []
    for l in kept:
        if l not in seen:
            seen.add(l); uniq.append(l)
    data = ("! Lemon bundled filters " + time.strftime("%Y-%m-%d") + "\n" + "\n".join(uniq) + "\n").encode()
    with gzip.open(out, "wb", compresslevel=9) as f:
        f.write(data)
    print(f"{len(uniq)} lines from {ok}/{len(LISTS)} lists -> {out}")

main()
