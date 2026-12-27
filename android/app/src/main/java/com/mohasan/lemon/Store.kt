package com.mohasan.lemon

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.mutableStateListOf
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

data class Bookmark(val url: String, val title: String, val time: Long)
data class Visit(val url: String, val title: String, val time: Long)

/** Bookmarks and history as small JSON files in the app's private folder, written in the background. */
class Store(ctx: Context) {
    private val dir = File(ctx.filesDir, "store").apply { mkdirs() }
    private val io = Executors.newSingleThreadExecutor { r -> Thread(r, "lemon-store").apply { isDaemon = true } }
    private val main = Handler(Looper.getMainLooper())

    val bookmarks = mutableStateListOf<Bookmark>()
    val history = mutableStateListOf<Visit>()

    init {
        read("bookmarks.json")?.let { a ->
            for (i in 0 until a.length()) a.optJSONObject(i)?.let { bookmarks.add(Bookmark(it.optString("u"), it.optString("t"), it.optLong("d"))) }
        }
        read("history.json")?.let { a ->
            for (i in 0 until a.length()) a.optJSONObject(i)?.let { history.add(Visit(it.optString("u"), it.optString("t"), it.optLong("d"))) }
        }
    }

    private fun read(name: String): JSONArray? = try {
        File(dir, name).takeIf { it.exists() }?.readText()?.let { JSONArray(it) }
    } catch (e: Throwable) {
        L.w("Store", "$name unreadable: ${e.message}")
        null
    }

    private val pending = HashSet<String>()

    private fun save(name: String, build: () -> JSONArray) {
        if (!pending.add(name)) return
        main.postDelayed({
            pending.remove(name)
            val text = build().toString()
            io.execute {
                try {
                    val tmp = File(dir, "$name.tmp")
                    tmp.writeText(text)
                    tmp.renameTo(File(dir, name))
                } catch (e: Throwable) {
                    L.w("Store", "save $name failed: ${e.message}")
                }
            }
        }, 800)
    }

    private fun saveBookmarks() = save("bookmarks.json") {
        JSONArray().apply { bookmarks.forEach { put(JSONObject().put("u", it.url).put("t", it.title).put("d", it.time)) } }
    }

    private fun saveHistory() = save("history.json") {
        JSONArray().apply { history.forEach { put(JSONObject().put("u", it.url).put("t", it.title).put("d", it.time)) } }
    }

    fun isBookmarked(url: String) = bookmarks.any { it.url == url }

    fun toggleBookmark(url: String, title: String): Boolean {
        val i = bookmarks.indexOfFirst { it.url == url }
        return if (i >= 0) {
            bookmarks.removeAt(i)
            saveBookmarks()
            false
        } else {
            bookmarks.add(0, Bookmark(url, title.ifBlank { url }, System.currentTimeMillis()))
            saveBookmarks()
            true
        }
    }

    fun removeBookmark(b: Bookmark) {
        bookmarks.remove(b)
        saveBookmarks()
    }

    fun addVisit(url: String, title: String) {
        if (!url.startsWith("http")) return
        val now = System.currentTimeMillis()
        val first = history.firstOrNull()
        if (first != null && first.url == url) {
            history[0] = first.copy(title = title.ifBlank { first.title }, time = now)
        } else {
            history.add(0, Visit(url, title, now))
            if (history.size > 3000) history.removeRange(3000, history.size)
        }
        saveHistory()
    }

    fun updateTitle(url: String, title: String) {
        val first = history.firstOrNull() ?: return
        if (first.url == url && title.isNotBlank() && first.title != title) {
            history[0] = first.copy(title = title)
            saveHistory()
        }
    }

    fun removeVisit(v: Visit) {
        history.remove(v)
        saveHistory()
    }

    fun clearHistory() {
        history.clear()
        saveHistory()
    }

    /** Address-bar suggestions: bookmarks first, then history, matching url or title. */
    fun suggest(q: String, max: Int = 6): List<Pair<String, String>> {
        val s = q.trim().lowercase()
        if (s.isEmpty()) return emptyList()
        val out = LinkedHashMap<String, String>()
        for (b in bookmarks) if (b.url.lowercase().contains(s) || b.title.lowercase().contains(s)) { out.putIfAbsent(b.url, b.title); if (out.size >= max) break }
        if (out.size < max) for (v in history) {
            if (v.url.lowercase().contains(s) || v.title.lowercase().contains(s)) { out.putIfAbsent(v.url, v.title); if (out.size >= max) break }
        }
        return out.entries.map { it.key to it.value }
    }

    // ------------------------------------------------------------ session (open tabs)

    fun saveSession(json: String) {
        io.execute {
            try {
                File(dir, "session.json.tmp").apply { writeText(json) }.renameTo(File(dir, "session.json"))
            } catch (_: Throwable) {
            }
        }
    }

    fun loadSession(): JSONObject? = try {
        File(dir, "session.json").takeIf { it.exists() }?.readText()?.let { JSONObject(it) }
    } catch (_: Throwable) {
        null
    }
}
