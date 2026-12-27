package com.mohasan.lemon

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONObject

/** Search engines, the same defaults as Lemon for Windows (DuckDuckGo first). */
data class Engine(val name: String, val search: String, val home: String)

val ENGINES = listOf(
    Engine("DuckDuckGo", "https://duckduckgo.com/?q=%s", "https://duckduckgo.com/"),
    Engine("Google", "https://www.google.com/search?q=%s", "https://www.google.com/"),
    Engine("Brave", "https://search.brave.com/search?q=%s", "https://search.brave.com/"),
    Engine("Bing", "https://www.bing.com/search?q=%s", "https://www.bing.com/"),
)

/** Settings, kept in SharedPreferences and mirrored in Compose state so the UI follows them. */
class Settings(ctx: Context) {
    private val p: SharedPreferences = ctx.getSharedPreferences("lemon", Context.MODE_PRIVATE)

    private fun bool(key: String, def: Boolean) = Pref(key, def, { p.getBoolean(key, def) }, { p.edit().putBoolean(key, it).apply() })
    private fun str(key: String, def: String) = Pref(key, def, { p.getString(key, def) ?: def }, { p.edit().putString(key, it).apply() })
    private fun int(key: String, def: Int) = Pref(key, def, { p.getInt(key, def) }, { p.edit().putInt(key, it).apply() })
    private fun long(key: String, def: Long) = Pref(key, def, { p.getLong(key, def) }, { p.edit().putLong(key, it).apply() })

    inner class Pref<T>(val key: String, val def: T, read: () -> T, private val save: (T) -> Unit) {
        private var state by mutableStateOf(read())
        var value: T
            get() = state
            set(v) {
                if (v == state) return
                state = v
                save(v)
            }
    }

    val searchUrl = str("search_url", ENGINES[0].search)
    val switchToNewTabs = bool("switch_to_new_tabs", true)
    val desktopByDefault = bool("desktop_default", false)

    val proxyOn = bool("proxy_on", false)
    val proxyType = str("proxy_type", "socks5") // socks5 | http
    val proxyHost = str("proxy_host", "127.0.0.1")
    val proxyPort = int("proxy_port", 10810)

    val adblockOn = bool("adblock_on", true)
    val popupGuard = bool("popup_guard", true)
    val adblockOff = str("adblock_off", "") // sites, one per line
    val adblockPausedUntil = long("adblock_paused_until", 0L)
    val listsUpdated = long("lists_updated", 0L)
    val autoBlock = str("auto_block", "") // learned ad sources, "site|host" per line (as auto_block on Windows)

    val autoUpdate = bool("auto_update", true)
    val lastUpdateCheck = long("last_update_check", 0L)
    val skippedVersion = int("skipped_version", 0)

    val hotkeys = str("hotkeys", "{}") // action id -> binding, only the ones the user changed
    val showUsage = bool("show_usage", true)

    val engine: Engine get() = ENGINES.firstOrNull { it.search == searchUrl.value } ?: ENGINES[0]
    val homeUrl: String get() = engine.home

    @Volatile private var offCache: Pair<String, Set<String>> = "" to emptySet()

    /** Sites where ad blocking is off (cached: this runs for every request a page makes). */
    fun offSites(): Set<String> {
        val raw = adblockOff.value
        val c = offCache
        if (c.first == raw) return c.second
        val s = raw.lines().map { it.trim() }.filter { it.isNotEmpty() }.toSet()
        offCache = raw to s
        return s
    }

    fun setSiteOff(site: String, off: Boolean) {
        val s = offSites().toMutableSet()
        if (off) s.add(site) else s.remove(site)
        adblockOff.value = s.sorted().joinToString("\n")
    }

    fun blockingActive(site: String): Boolean =
        adblockOn.value && System.currentTimeMillis() >= adblockPausedUntil.value && site !in offSites()

    fun hotkeyMap(): Map<String, String> = try {
        val o = JSONObject(hotkeys.value)
        o.keys().asSequence().associateWith { o.getString(it) }
    } catch (_: Throwable) {
        emptyMap()
    }

    fun setHotkey(id: String, binding: String?) {
        val m = hotkeyMap().toMutableMap()
        if (binding == null) m.remove(id) else m[id] = binding
        hotkeys.value = JSONObject(m as Map<*, *>).toString()
    }
}
