package com.mohasan.lemon

import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URL

/**
 * Lemon's own downloads (filter lists, updates, files while the proxy is on) go through the same
 * proxy as the pages, so they work where GitHub is only reachable over the VPN.
 */
object Net {
    const val UA = "Lemon-Android"

    fun proxy(): Proxy {
        val s = LemonApp.settings
        if (!s.proxyOn.value) return Proxy.NO_PROXY
        val addr = InetSocketAddress.createUnresolved(s.proxyHost.value.trim(), s.proxyPort.value)
        return Proxy(if (s.proxyType.value == "http") Proxy.Type.HTTP else Proxy.Type.SOCKS, addr)
    }

    fun open(url: String, headers: Map<String, String> = emptyMap(), timeoutMs: Int = 20_000): HttpURLConnection {
        var u = URL(url)
        repeat(6) {
            val c = u.openConnection(proxy()) as HttpURLConnection
            c.connectTimeout = timeoutMs
            c.readTimeout = timeoutMs
            c.instanceFollowRedirects = false
            c.setRequestProperty("User-Agent", UA)
            headers.forEach { (k, v) -> c.setRequestProperty(k, v) }
            val code = c.responseCode
            if (code in 300..399) {
                val loc = c.getHeaderField("Location") ?: throw IOException("redirect without Location")
                c.disconnect()
                u = URL(u, loc)
                return@repeat
            }
            if (code !in 200..299) {
                c.disconnect()
                throw IOException("HTTP $code for ${u.host}")
            }
            return c
        }
        throw IOException("too many redirects")
    }

    fun text(url: String, headers: Map<String, String> = emptyMap()): String =
        open(url, headers).let { c -> try { c.inputStream.bufferedReader().readText() } finally { c.disconnect() } }

    /** Downloads [url] to [dest], calling [progress] with (bytes so far, total or -1). */
    fun download(url: String, dest: File, headers: Map<String, String> = emptyMap(), progress: (Long, Long) -> Unit = { _, _ -> }) {
        val c = open(url, headers, 30_000)
        try {
            val total = c.contentLengthLong
            var done = 0L
            var lastTick = 0L
            dest.parentFile?.mkdirs()
            c.inputStream.use { inp ->
                dest.outputStream().use { out ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        if (Thread.currentThread().isInterrupted) throw InterruptedException()
                        val n = inp.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        done += n
                        val now = System.currentTimeMillis()
                        if (now - lastTick > 150) {
                            lastTick = now
                            progress(done, total)
                        }
                    }
                }
            }
            progress(done, total)
        } finally {
            c.disconnect()
        }
    }
}
