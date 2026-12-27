package com.mohasan.lemon

import android.content.Context
import android.util.LruCache
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.BufferedReader
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.InputStreamReader
import java.io.RandomAccessFile
import java.util.zip.GZIPInputStream

/**
 * A light ad blocker: EasyList, EasyPrivacy, uBlock Origin and AdGuard lists boiled down to what a
 * phone can check fast in shouldInterceptRequest:
 *  - network rules on hosts (`||host^`, with `@@` exceptions and `$document` site exceptions) and
 *    on host + path prefix (`||host/path`), kept as sorted 64-bit hashes (about 1 MB for 100k rules);
 *  - per-site element hiding (`site.com##selector`), indexed by site and read from disk on demand;
 *  - `$popup` rules: tabs a page opens to these hosts are closed.
 * Rules that need more (regexes, wildcards, `domain=`, redirects, scriptlets) are skipped.
 * The app ships the lists (assets/filters.txt.gz, refreshed by CI); Settings › Ad blocking ›
 * Update lists downloads fresh ones (through the proxy), and they refresh weekly on their own.
 */
object AdBlock {
    private const val TAG = "AdBlock"
    private const val MAGIC = 0x4C4D4E32

    val LISTS = listOf(
        "https://ublockorigin.github.io/uAssets/thirdparties/easylist.txt",
        "https://ublockorigin.github.io/uAssets/thirdparties/easyprivacy.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2024.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2025.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2026.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/privacy.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/badware.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/quick-fixes.txt",
        "https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/platforms/extension/ublock/filters/11.txt",
        "https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/platforms/extension/ublock/filters/19.txt",
        "https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/platforms/extension/ublock/filters/2_without_easylist.txt",
    )

    /** Element hiding that holds on every site (common ad containers). */
    val GENERIC = listOf(
        "ins.adsbygoogle", ".adsbygoogle", "[id^=\"div-gpt-ad\"]", "[id^=\"google_ads_iframe\"]", "amp-ad", "amp-embed[type=\"taboola\"]",
        "[data-ad-slot]", "[data-ad-unit-path]", ".ad-banner", ".banner-ad", ".ad-slot", ".ad-container", ".adthrive-ad",
        ".ezoic-ad", "[id^=\"taboola-\"]", ".trc_rbox_container", ".OUTBRAIN", "[id^=\"mgid_\"]", "[id^=\"ScriptRoot\"]",
        "div[id^=\"AdThrive_\"]", ".sticky-ad", ".adsbox", "iframe[src*=\"/ads/\"]",
    )

    private val PROCEDURAL = listOf(
        ":has-text(", ":-abp-", ":xpath(", ":upward(", ":matches-css", ":remove(", ":style(", ":watch-attr(",
        ":min-text-length(", ":others(", ":matches-path(", ":matches-attr(", ":matches-prop(", ":contains(", ":nth-ancestor(",
        ":-ext-", ":if(", ":if-not(", ":remove-attr(", ":remove-class(",
    )

    private val IGNORED_TYPES = setOf(
        "third-party", "3p", "script", "image", "stylesheet", "css", "subdocument", "frame", "xmlhttprequest", "xhr",
        "media", "object", "font", "ping", "websocket", "other", "important", "all", "match-case", "beacon",
    )

    private class Tables(
        val block: LongArray,
        val exc: LongArray,
        val allowSite: LongArray,
        val popup: LongArray,
        val paths: Map<Long, Array<String>>,
        val excPaths: Map<Long, Array<String>>,
        val cosHash: LongArray,
        val cosOff: IntArray,
        val cosLen: IntArray,
    )

    @Volatile private var t: Tables? = null
    private var dir: File? = null
    private val cosCache = LruCache<String, List<String>>(48)
    private val lock = Any()

    /** Shown in Settings: (network rules, hiding rules) or a status line. */
    var status by mutableStateOf("")
        private set
    var busy by mutableStateOf(false)
        private set
    val ready: Boolean get() = t != null

    fun init(ctx: Context) {
        val d = File(ctx.filesDir, "adblock").apply { mkdirs() }
        dir = d
        Thread({
            try {
                val net = File(d, "net.bin")
                if (net.exists() && load(d)) return@Thread
                compile(ctx, listOf(bundled(ctx)), d)
            } catch (e: Throwable) {
                L.e(TAG, "init failed", e)
                status = "error: ${e.message}"
            }
        }, "lemon-adblock").apply { priority = Thread.MIN_PRIORITY }.start()
    }

    /** The lists shipped in the APK. The build tools unpack assets/filters.txt.gz to filters.txt. */
    private fun bundled(ctx: Context): java.io.InputStream = try {
        ctx.assets.open("filters.txt")
    } catch (_: java.io.FileNotFoundException) {
        GZIPInputStream(ctx.assets.open("filters.txt.gz"))
    }

    /** Downloads the lists again and rebuilds the tables. Runs on the caller's (background) thread. */
    fun updateLists(ctx: Context): Boolean {
        val d = dir ?: return false
        if (busy) return false
        busy = true
        try {
            val tmp = File(ctx.cacheDir, "lists").apply { mkdirs() }
            val got = ArrayList<File>()
            for ((i, url) in LISTS.withIndex()) {
                val f = File(tmp, "l$i.txt")
                try {
                    Net.download(url, f)
                    got.add(f)
                } catch (e: Throwable) {
                    L.w(TAG, "list failed: $url: ${e.message}")
                }
            }
            if (got.size < 3) {
                status = "update failed (${got.size}/${LISTS.size} lists)"
                return false
            }
            compile(ctx, got.map { it.inputStream() }, d)
            got.forEach { it.delete() }
            LemonApp.settings.listsUpdated.value = System.currentTimeMillis()
            L.i(TAG, "lists updated: ${got.size}/${LISTS.size}")
            return true
        } catch (e: Throwable) {
            L.e(TAG, "update failed", e)
            status = "update failed: ${e.message}"
            return false
        } finally {
            busy = false
        }
    }

    // ---------------------------------------------------------------- hashing / sites

    fun hash(s: String, from: Int = 0): Long {
        var h = -0x340d631b7bdddcdbL // FNV-1a 64 offset basis
        for (i in from until s.length) {
            h = h xor s[i].code.toLong()
            h *= 0x100000001b3L
        }
        return h
    }

    private val SLD = setOf("co", "com", "net", "org", "ac", "gov", "edu", "or", "ne", "go")

    /** "www.news.bbc.co.uk" -> "bbc.co.uk" (the same rule as the Windows pop-up guard). */
    fun site(host: String): String {
        val h = host.lowercase().removePrefix("www.")
        val p = h.split('.')
        if (p.size <= 2 || p.last().all { it.isDigit() }) return h
        val sl = p[p.size - 2]
        return if (sl.length <= 3 && sl in SLD) p.takeLast(3).joinToString(".") else p.takeLast(2).joinToString(".")
    }

    private inline fun suffixes(host: String, f: (Int) -> Boolean): Boolean {
        var i = 0
        while (true) {
            if (f(i)) return true
            val n = host.indexOf('.', i)
            if (n < 0) return false
            i = n + 1
        }
    }

    // ---------------------------------------------------------------- matching

    /** True when a sub-resource at [host]/[path] should be blocked on a page of [topHost]. */
    fun shouldBlock(host: String, path: String, topHost: String): Boolean {
        val tb = t ?: return false
        if (host.isEmpty()) return false
        if (topHost.isNotEmpty()) {
            if (site(host) == site(topHost)) return false
            if (suffixes(topHost) { tb.allowSite.binarySearch(hash(topHost, it)) >= 0 }) return false
        }
        if (suffixes(host) { i ->
                val h = hash(host, i)
                tb.exc.binarySearch(h) >= 0 || (tb.excPaths[h]?.any { path.startsWith(it) } == true)
            }) return false
        return suffixes(host) { i ->
            val h = hash(host, i)
            tb.block.binarySearch(h) >= 0 || (tb.paths[h]?.any { path.startsWith(it) } == true)
        }
    }

    /** True when a page-opened tab to [host] is a known pop-up ad (or an ad host at all). */
    fun isPopupHost(host: String): Boolean {
        val tb = t ?: return false
        return suffixes(host) { i -> val h = hash(host, i); tb.popup.binarySearch(h) >= 0 || tb.block.binarySearch(h) >= 0 }
    }

    /** Hiding selectors for a page on [host]: its own site rules plus the generic set. */
    fun cosmetic(host: String): List<String> {
        val h = host.lowercase()
        cosCache.get(h)?.let { return it }
        val tb = t
        val out = ArrayList<String>(GENERIC)
        val d = dir
        if (tb != null && d != null && tb.cosHash.isNotEmpty()) {
            try {
                RandomAccessFile(File(d, "cosm.dat"), "r").use { raf ->
                    suffixes(h) { i ->
                        val k = tb.cosHash.binarySearch(hash(h, i))
                        if (k >= 0) {
                            val b = ByteArray(tb.cosLen[k])
                            raf.seek(tb.cosOff[k].toLong())
                            raf.readFully(b)
                            String(b, Charsets.UTF_8).split('\n').filterTo(out) { it.isNotEmpty() }
                        }
                        false
                    }
                }
            } catch (e: Throwable) {
                L.w(TAG, "cosmetic read failed: ${e.message}")
            }
        }
        cosCache.put(h, out)
        return out
    }

    // ---------------------------------------------------------------- compile

    private class Builder {
        val block = HashSet<Long>(1 shl 17)
        val exc = HashSet<Long>()
        val allowSite = HashSet<Long>()
        val popup = HashSet<Long>()
        val paths = HashMap<Long, MutableList<String>>()
        val excPaths = HashMap<Long, MutableList<String>>()
        val cos = HashMap<String, LinkedHashSet<String>>()
    }

    private fun parse(raw: String, b: Builder) {
        val line = raw.trim()
        if (line.isEmpty() || line[0] == '!' || line[0] == '[') return
        val ci = line.indexOf("##")
        if (ci >= 0) {
            if (ci > 0 && line[ci - 1] == '@') return
            val sel = line.substring(ci + 2).trim()
            if (sel.isEmpty() || sel.startsWith("+js") || sel.startsWith("^") || sel.startsWith("+")) return
            val doms = line.substring(0, ci)
            if (doms.isEmpty()) return // generic: Lemon uses its own short GENERIC list
            if (PROCEDURAL.any { sel.contains(it) }) return
            for (d0 in doms.split(',')) {
                val d = d0.trim().lowercase()
                if (d.isEmpty() || d[0] == '~' || d.contains('*') || d.contains('/')) continue
                b.cos.getOrPut(d) { LinkedHashSet() }.add(sel)
            }
            return
        }
        if (line.contains("#@#") || line.contains("#?#") || line.contains("#$#") || line.contains("#%#") || line.contains("$$")) return
        val exception = line.startsWith("@@")
        val body = if (exception) line.substring(2) else line
        if (!body.startsWith("||")) return
        val dollar = body.indexOf('$')
        val pattern = if (dollar >= 0) body.substring(2, dollar) else body.substring(2)
        var popupOnly = false
        var hasTypes = false
        var document = false
        if (dollar >= 0) {
            for (o0 in body.substring(dollar + 1).lowercase().split(',')) {
                val o = o0.trim()
                when {
                    o.isEmpty() -> {}
                    o == "popup" -> popupOnly = true
                    o == "document" || o == "doc" -> document = true
                    o.startsWith("~") && o.substring(1) in IGNORED_TYPES && o != "~third-party" && o != "~3p" -> hasTypes = true
                    o in IGNORED_TYPES -> hasTypes = true
                    else -> return // first-party only, domain=, redirect, csp, generichide, badfilter, ...
                }
            }
        }
        var n = 0
        while (n < pattern.length) {
            val c = pattern[n]
            if (c in 'a'..'z' || c in '0'..'9' || c == '.' || c == '-' || c == '_' || c in 'A'..'Z') n++ else break
        }
        if (n == 0) return
        val host = pattern.substring(0, n).lowercase().trim('.')
        if (!host.contains('.') && !exception) return
        val rest = pattern.substring(n)
        val hostOnly = rest.isEmpty() || rest == "^" || rest == "^|" || rest == "*" || rest == "^*" || rest == "|"
        var pathPrefix: String? = null
        if (!hostOnly) {
            if (!rest.startsWith("/") && !rest.startsWith(":")) return
            if (rest.startsWith(":")) return
            val p = rest.trimEnd('^', '*', '|')
            if (p.contains('*') || p.contains('^') || p.contains('|') || p.length < 2) return
            pathPrefix = p
        }
        val h = hash(host)
        if (exception) {
            if (document && pathPrefix == null) b.allowSite.add(h)
            else if (pathPrefix != null) b.excPaths.getOrPut(h) { ArrayList() }.add(pathPrefix)
            else if (!popupOnly || hasTypes) b.exc.add(h)
            return
        }
        if (popupOnly) {
            if (pathPrefix == null) b.popup.add(h)
            if (!hasTypes) return
        }
        if (pathPrefix != null) b.paths.getOrPut(h) { ArrayList() }.add(pathPrefix) else b.block.add(h)
    }

    private fun compile(ctx: Context, inputs: List<java.io.InputStream>, d: File) {
        synchronized(lock) {
            busy = true
            val t0 = System.currentTimeMillis()
            status = "…"
            val b = Builder()
            var lines = 0
            for (inp in inputs) {
                BufferedReader(InputStreamReader(inp, Charsets.UTF_8), 1 shl 16).use { r ->
                    while (true) {
                        val l = r.readLine() ?: break
                        lines++
                        parse(l, b)
                    }
                }
            }
            // cosmetic blob
            val keys = b.cos.keys.map { it to hash(it) }.sortedBy { it.second }
            val cosHash = LongArray(keys.size)
            val cosOff = IntArray(keys.size)
            val cosLen = IntArray(keys.size)
            val datTmp = File(d, "cosm.dat.tmp")
            var off = 0
            datTmp.outputStream().buffered().use { out ->
                for ((i, kv) in keys.withIndex()) {
                    val bytes = b.cos[kv.first]!!.joinToString("\n").toByteArray(Charsets.UTF_8)
                    out.write(bytes)
                    cosHash[i] = kv.second
                    cosOff[i] = off
                    cosLen[i] = bytes.size
                    off += bytes.size
                }
            }
            val tables = Tables(
                b.block.toLongArray().also { it.sort() },
                b.exc.toLongArray().also { it.sort() },
                b.allowSite.toLongArray().also { it.sort() },
                b.popup.toLongArray().also { it.sort() },
                b.paths.mapValues { it.value.toTypedArray() },
                b.excPaths.mapValues { it.value.toTypedArray() },
                cosHash, cosOff, cosLen,
            )
            val netTmp = File(d, "net.bin.tmp")
            DataOutputStream(netTmp.outputStream().buffered()).use { o ->
                o.writeInt(MAGIC)
                for (a in listOf(tables.block, tables.exc, tables.allowSite, tables.popup, tables.cosHash)) {
                    o.writeInt(a.size)
                    a.forEach { o.writeLong(it) }
                }
                for (a in listOf(tables.cosOff, tables.cosLen)) a.forEach { o.writeInt(it) }
                for (m in listOf(tables.paths, tables.excPaths)) {
                    o.writeInt(m.size)
                    for ((k, v) in m) {
                        o.writeLong(k)
                        o.writeInt(v.size)
                        v.forEach { o.writeUTF(it) }
                    }
                }
            }
            synchronized(cosCache) { cosCache.evictAll() }
            datTmp.renameTo(File(d, "cosm.dat"))
            netTmp.renameTo(File(d, "net.bin"))
            t = tables
            cosCache.evictAll()
            report(tables)
            busy = false
            L.i(TAG, "compiled $lines lines in ${System.currentTimeMillis() - t0} ms: $status")
        }
    }

    private fun load(d: File): Boolean = try {
        val t0 = System.currentTimeMillis()
        DataInputStream(File(d, "net.bin").inputStream().buffered(1 shl 16)).use { i ->
            if (i.readInt() != MAGIC) return false
            fun longs(): LongArray = LongArray(i.readInt()) { i.readLong() }
            val block = longs()
            val exc = longs()
            val allow = longs()
            val popup = longs()
            val cosHash = longs()
            val cosOff = IntArray(cosHash.size) { i.readInt() }
            val cosLen = IntArray(cosHash.size) { i.readInt() }
            fun map(): Map<Long, Array<String>> {
                val n = i.readInt()
                val m = HashMap<Long, Array<String>>(n * 2)
                repeat(n) {
                    val k = i.readLong()
                    m[k] = Array(i.readInt()) { i.readUTF() }
                }
                return m
            }
            val tables = Tables(block, exc, allow, popup, map(), map(), cosHash, cosOff, cosLen)
            t = tables
            report(tables)
        }
        L.i(TAG, "loaded in ${System.currentTimeMillis() - t0} ms: $status")
        true
    } catch (e: Throwable) {
        L.w(TAG, "cached tables unreadable, rebuilding: ${e.message}")
        false
    }

    private fun report(tb: Tables) {
        val net = tb.block.size + tb.paths.values.sumOf { it.size }
        status = "$net / ${tb.cosHash.size}"
    }
}
