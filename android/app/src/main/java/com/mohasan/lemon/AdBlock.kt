package com.mohasan.lemon

import android.content.Context
import android.os.Debug
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * Brave's adblock-rust engine (MPL-2.0) in native/, the same crate, version and features as Lemon
 * for Windows. All functions are thread-safe; a panic inside returns "allow".
 */
object Native {
    val ok: Boolean = try {
        System.loadLibrary("lemonblock")
        true
    } catch (e: Throwable) {
        L.e("AdBlock", "native engine missing for ${android.os.Build.SUPPORTED_ABIS.joinToString()}", e)
        false
    }

    @JvmStatic external fun setResources(redirects: String, scriptlets: String): Long
    /** "ok <bytes>" or "error <why>". */
    @JvmStatic external fun loadFile(path: String): String
    /** JSON {"bytes","net","cos","lists"} or {"error"}. */
    @JvmStatic external fun compileFiles(paths: Array<String>, dest: String): String
    @JvmStatic external fun unload()
    /** null = allow, "B" = block, "R" + data URL = answer with a stand-in. */
    @JvmStatic external fun check(url: String, source: String, kind: String): String?
    /** JSON {"s":[selectors], "j":"scriptlets", "g":generichide} or null. */
    @JvmStatic external fun cosmetic(url: String): String?
    /** JSON array of generic hiding selectors for these classes and ids (newline-separated) or null. */
    @JvmStatic external fun generic(url: String, classes: String, ids: String): String?
    @JvmStatic external fun memInfo(): String?
}

/**
 * Lemon's ad blocker, at parity with Lemon for Windows:
 *  - full network filtering (domain=, $third-party, wildcards, regexes, @@ exceptions, $important,
 *    $redirect stand-ins) through adblock-rust;
 *  - per-site hiding and uBO scriptlets for every frame, injected at document start (Browser.kt);
 *  - generic hiding for the classes and ids a page uses (Brave's way);
 *  - learned ad sources: a script from another site that keeps opening pop-ups is blocked on that
 *    site (network + script/frame creation in the pop-up guard), like Windows' auto_block.
 *
 * The engine is compiled from the lists in CI and shipped in the APK (assets/adblock/engine.dat);
 * it is copied to files/adblock once and memory-mapped, so its ~15 MB of rules are clean,
 * file-backed pages rather than app heap. The lists are downloaded and compiled again weekly.
 */
object AdBlock {
    private const val TAG = "AdBlock"

    /** The same lists as ci/bundle_filters.py (and Lemon for Windows' set plus EasyPrivacy). */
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

    /** GitHub copies, for networks where a list's own site fails (same as Windows). */
    private fun mirror(url: String): String? = when {
        url.startsWith("https://ublockorigin.github.io/uAssets/thirdparties/") ->
            "https://easylist.to/easylist/" + url.substringAfterLast('/')
        url.startsWith("https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/") ->
            "https://filters.adtidy.org/extension/ublock/filters/" + url.substringAfterLast('/')
        url.startsWith("https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/") ->
            "https://ublockorigin.pages.dev/" + url.substringAfter("/master/")
        else -> null
    }

    /** Shown in Settings: "network / hiding" rule counts, or a status line. */
    var status by mutableStateOf("")
        private set
    var busy by mutableStateOf(false)
        private set
    @Volatile var ready = false
        private set
    /** Rule data size and what loading it cost, for the diagnostics report. */
    @Volatile var memLine = ""
        private set

    private var dir: File? = null
    private val engineFile get() = File(dir, "engine.dat")
    private val metaFile get() = File(dir, "engine.json")

    fun init(ctx: Context) {
        val d = File(ctx.filesDir, "adblock").apply { mkdirs() }
        dir = d
        Thread({
            try {
                if (!Native.ok) {
                    status = "error: native engine missing"
                    return@Thread
                }
                // the old (0.4.0) Kotlin tables
                listOf("net.bin", "cosm.dat").forEach { File(d, it).delete() }
                val t0 = System.currentTimeMillis()
                val red = ctx.assets.open("adblock/redirects.json").bufferedReader().use { it.readText() }
                val scr = ctx.assets.open("adblock/scriptlets.json").bufferedReader().use { it.readText() }
                val n = Native.setResources(red, scr)
                L.i(TAG, "resources: $n redirects + scriptlets in ${System.currentTimeMillis() - t0} ms")
                val bundled = JSONObject(ctx.assets.open("adblock/engine.json").bufferedReader().use { it.readText() })
                val local = readMeta()
                if (!engineFile.exists() || local == null || local.optLong("built") < bundled.optLong("built")) {
                    copyBundled(ctx, bundled)
                }
                if (load()) return@Thread
                L.w(TAG, "engine unusable, using the bundled one again")
                copyBundled(ctx, bundled)
                if (load()) return@Thread
                status = "error: engine"
                updateLists(ctx)
            } catch (e: Throwable) {
                L.e(TAG, "init failed", e)
                status = "error: ${e.message}"
            }
        }, "lemon-adblock").apply { priority = Thread.MIN_PRIORITY }.start()
    }

    private fun readMeta(): JSONObject? = try {
        JSONObject(metaFile.readText())
    } catch (_: Throwable) {
        null
    }

    private fun copyBundled(ctx: Context, meta: JSONObject) {
        val tmp = File(dir, "engine.dat.tmp")
        ctx.assets.open("adblock/engine.dat").use { i ->
            java.io.FileOutputStream(tmp).use { o ->
                i.copyTo(o, 1 shl 16)
                // on disk before it is mapped: clean pages the system can drop instead of dirty ones
                runCatching { o.fd.sync() }
            }
        }
        // rename, never overwrite: a mapped engine keeps reading its own (old) file
        tmp.renameTo(engineFile)
        metaFile.writeText(meta.toString())
        LemonApp.settings.listsUpdated.value = meta.optLong("built") * 1000
        L.i(TAG, "bundled engine installed (${engineFile.length() shr 10} KB, lists of ${java.util.Date(meta.optLong("built") * 1000)})")
    }

    private fun mem(): JSONObject = try {
        JSONObject(Native.memInfo() ?: "{}")
    } catch (_: Throwable) {
        JSONObject()
    }

    private fun mb(kb: Long) = String.format(java.util.Locale.US, "%.1f MB", kb / 1024.0)

    private fun load(): Boolean {
        val m0 = mem()
        val heap0 = Debug.getNativeHeapAllocatedSize()
        val t0 = System.currentTimeMillis()
        val r = Native.loadFile(engineFile.path)
        val ms = System.currentTimeMillis() - t0
        if (!r.startsWith("ok")) {
            L.w(TAG, "engine load failed: $r")
            return false
        }
        val m1 = mem()
        val heap1 = Debug.getNativeHeapAllocatedSize()
        ready = true
        report(readMeta())
        memLine = "engine ${mb(engineFile.length() shr 10)} mapped in $ms ms; RSS +${mb(m1.optLong("rss_kb") - m0.optLong("rss_kb"))} " +
            "(file-backed +${mb(m1.optLong("rss_file_kb") - m0.optLong("rss_file_kb"))}, private +${mb(m1.optLong("private_dirty_kb") - m0.optLong("private_dirty_kb"))}), " +
            "native heap +${mb((heap1 - heap0) shr 10)}; process RSS ${mb(m1.optLong("rss_kb"))}"
        L.i(TAG, "$memLine; rules $status")
        return true
    }

    private fun report(meta: JSONObject?) {
        status = if (meta != null) "${meta.optInt("net")} / ${meta.optInt("cos")}" else "?"
    }

    /** Downloads the lists again and compiles a new engine. Runs on the caller's (background) thread. */
    fun updateLists(ctx: Context): Boolean {
        val d = dir ?: return false
        if (busy || !Native.ok) return false
        busy = true
        val tmp = File(ctx.cacheDir, "lists").apply { mkdirs() }
        try {
            val got = ArrayList<File>()
            for ((i, url) in LISTS.withIndex()) {
                val f = File(tmp, "l$i.txt")
                for (u in listOfNotNull(url, mirror(url))) {
                    try {
                        Net.download(u, f)
                        if (f.length() > 200) {
                            got.add(f)
                            break
                        }
                    } catch (e: Throwable) {
                        L.w(TAG, "list failed: $u: ${e.message}")
                    }
                }
            }
            if (got.size < 3) {
                status = "update failed (${got.size}/${LISTS.size} lists)"
                return false
            }
            val m0 = mem()
            val t0 = System.currentTimeMillis()
            val r = JSONObject(Native.compileFiles(got.map { it.path }.toTypedArray(), engineFile.path))
            val ms = System.currentTimeMillis() - t0
            if (r.has("error")) {
                L.w(TAG, "compile failed: ${r.optString("error")}")
                status = "update failed: ${r.optString("error")}"
                return false
            }
            val meta = JSONObject().put("adblock", "0.14.0").put("bytes", r.optLong("bytes")).put("net", r.optInt("net"))
                .put("cos", r.optInt("cos")).put("lists", r.optInt("lists")).put("built", System.currentTimeMillis() / 1000).put("on_device", true)
            metaFile.writeText(meta.toString())
            ready = true
            report(meta)
            val m1 = mem()
            memLine = "engine ${mb(r.optLong("bytes") shr 10)} compiled on device in $ms ms (peak process RSS ${mb(m1.optLong("peak_kb"))}, " +
                "was ${mb(m0.optLong("rss_kb"))}, now ${mb(m1.optLong("rss_kb"))})"
            LemonApp.settings.listsUpdated.value = System.currentTimeMillis()
            L.i(TAG, "lists updated: ${got.size}/${LISTS.size}; $memLine; rules $status")
            return true
        } catch (e: Throwable) {
            L.e(TAG, "update failed", e)
            status = "update failed: ${e.message}"
            return false
        } finally {
            tmp.listFiles()?.forEach { it.delete() }
            busy = false
        }
    }

    // ---------------------------------------------------------------- sites

    private val SLD = setOf("co", "com", "net", "org", "ac", "gov", "edu", "or", "ne", "go")

    /** "www.news.bbc.co.uk" -> "bbc.co.uk" (the same rule as the pop-up guard's site()). */
    fun site(host: String): String {
        val h = host.lowercase().removePrefix("www.")
        val p = h.split('.')
        if (p.size <= 2 || p.last().all { it.isDigit() }) return h
        val sl = p[p.size - 2]
        return if (sl.length <= 3 && sl in SLD) p.takeLast(3).joinToString(".") else p.takeLast(2).joinToString(".")
    }

    // ---------------------------------------------------------------- queries

    /** null = allow, "B" = block, "R<data URL>" = stand-in. [kind] is an adblock request type. */
    fun check(url: String, source: String, kind: String): String? = if (ready) Native.check(url, source, kind) else null

    /** A tab or window the page opened that goes to a listed ad (same three types as Windows' POP_LIST). */
    fun isPopupUrl(url: String, opener: String): Boolean {
        if (!ready) return false
        val src = opener.ifEmpty { url }
        return listOf("popup", "document", "subdocument").any { Native.check(url, src, it) != null }
    }

    fun cosmetic(url: String): JSONObject? = if (!ready) null else try {
        Native.cosmetic(url)?.let { JSONObject(it) }
    } catch (_: Throwable) {
        null
    }

    fun generic(url: String, classes: String, ids: String): JSONArray? = if (!ready) null else try {
        Native.generic(url, classes, ids)?.let { JSONArray(it) }
    } catch (_: Throwable) {
        null
    }

    // ---------------------------------------------------------------- learned ad sources

    /** Libraries many sites load (a player, jQuery): never learned as ad sources (same list as Windows). */
    private val SHARED_CDN = listOf(
        "cdnjs.cloudflare.com", "cdn.jsdelivr.net", "unpkg.com", "ajax.googleapis.com", "code.jquery.com",
        "gstatic.com", "googleapis.com", "challenges.cloudflare.com", "jwpcdn.com", "vjs.zencdn.net",
        "cdn.plyr.io", "ssl.p.jwpcdn.com",
    )

    private fun under(h: String, d: String) = h == d || h.endsWith(".$d")

    @Volatile private var autoCache: Pair<String, Map<String, List<String>>> = "" to emptyMap()

    /** site ("*" = everywhere) -> blocked hosts, from Settings.autoBlock ("site|host" lines). */
    private fun autoMap(): Map<String, List<String>> {
        val raw = LemonApp.settings.autoBlock.value
        val c = autoCache
        if (c.first == raw) return c.second
        val m = HashMap<String, MutableList<String>>()
        raw.lines().forEach { l ->
            val i = l.indexOf('|')
            if (i > 0) m.getOrPut(l.substring(0, i).trim()) { ArrayList() }.add(l.substring(i + 1).trim().removePrefix("www.").lowercase())
        }
        autoCache = raw to m
        return m
    }

    fun learnedCount(): Int = LemonApp.settings.autoBlock.value.lines().count { it.contains('|') }

    /** A host blocked on this page's site by a learned rule. */
    fun userBlocked(host: String, topHost: String): Boolean {
        val m = autoMap()
        if (m.isEmpty()) return false
        val h = host.removePrefix("www.")
        return (m[site(topHost)].orEmpty() + m["*"].orEmpty()).any { under(h, it) }
    }

    /** {"site": [hosts], "*": [...]} for the pop-up guard (its BADMAP). */
    fun badMapJson(): String {
        val o = JSONObject()
        autoMap().forEach { (k, v) -> o.put(k, JSONArray(v)) }
        return o.toString()
    }

    private val learnCounts = HashMap<String, Int>()

    /**
     * A script that keeps opening pop-ups from inside a frame, and is from neither that frame's
     * site nor the page's, is an ad source: after it has been caught twice it is blocked on this
     * site from the next page load (Windows' learn_ad_source). Returns the host when it was learned.
     */
    fun learn(script: String, frameHost: String, topHost: String): String? {
        val s = LemonApp.settings
        if (script.isEmpty() || !script.contains("://") || !s.popupGuard.value) return null
        val host = hostOf(script).removePrefix("www.")
        if (host.isEmpty() || SHARED_CDN.any { under(host, it) }) return null
        val page = site(topHost)
        val ss = site(host)
        if (page.isEmpty() || ss == page || ss == site(frameHost)) return null
        val line = "$page|$host"
        val cur = s.autoBlock.value.lines().filter { it.isNotBlank() }
        if (line in cur) return null
        val n = synchronized(learnCounts) { (learnCounts[line] ?: 0) + 1 }.also { synchronized(learnCounts) { learnCounts[line] = it } }
        if (n < 2) return null
        s.autoBlock.value = (cur + line).takeLast(500).joinToString("\n")
        L.i(TAG, "learned ad source $host for $page")
        return host
    }

    fun clearLearned() {
        LemonApp.settings.autoBlock.value = ""
        synchronized(learnCounts) { learnCounts.clear() }
    }
}
