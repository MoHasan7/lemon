package com.mohasan.lemon

import android.app.DownloadManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.util.Base64
import android.webkit.CookieManager
import android.webkit.URLUtil
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.FileProvider
import java.io.File
import java.io.OutputStream

class DownloadItem(val id: Long, val name: String, val url: String, val mime: String) {
    var done by mutableLongStateOf(0L)
    var total by mutableLongStateOf(-1L)
    /** running | done | failed | system (handed to Android's download manager) */
    var state by mutableStateOf("running")
    var error by mutableStateOf("")
    var uri: Uri? = null
    var thread: Thread? = null
}

/**
 * Downloads. With the proxy off, Android's download manager takes them (survives Lemon closing).
 * With the proxy on, Lemon downloads them itself through the proxy (the system downloader would
 * go around it), into Downloads.
 */
object Downloads {
    val items = mutableStateListOf<DownloadItem>()
    private val main = Handler(Looper.getMainLooper())
    private var next = 1L

    fun start(ctx: Context, url: String, userAgent: String?, contentDisposition: String?, mime: String?, referer: String?): String? {
        val type = mime?.takeIf { it.isNotBlank() } ?: "application/octet-stream"
        if (url.startsWith("blob:")) return ctx.getString(R.string.download_blob)
        val name = URLUtil.guessFileName(url, contentDisposition, type).ifBlank { "download" }
        val item = DownloadItem(next++, name, url, type)
        items.add(0, item)
        L.i("Download", "start $name from ${hostOf(url)} (proxy ${LemonApp.settings.proxyOn.value})")
        if (url.startsWith("data:")) {
            Thread {
                try {
                    val comma = url.indexOf(',')
                    val meta = url.substring(5, comma)
                    val bytes = if (meta.endsWith(";base64")) Base64.decode(url.substring(comma + 1), Base64.DEFAULT) else Uri.decode(url.substring(comma + 1)).toByteArray()
                    val (out, uri) = openOutput(ctx, name, type)
                    out.use { it.write(bytes) }
                    finish(ctx, item, uri, bytes.size.toLong())
                } catch (e: Throwable) {
                    fail(item, e)
                }
            }.start()
            return null
        }
        val cookies = CookieManager.getInstance().getCookie(url)
        if (!LemonApp.settings.proxyOn.value) {
            try {
                val r = DownloadManager.Request(Uri.parse(url))
                    .setMimeType(type)
                    .setTitle(name)
                    .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                    .setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name)
                if (cookies != null) r.addRequestHeader("Cookie", cookies)
                if (userAgent != null) r.addRequestHeader("User-Agent", userAgent)
                if (referer != null) r.addRequestHeader("Referer", referer)
                (ctx.getSystemService(Context.DOWNLOAD_SERVICE) as DownloadManager).enqueue(r)
                item.state = "system"
                return ctx.getString(R.string.download_started, name)
            } catch (e: Throwable) {
                L.w("Download", "download manager refused, downloading in Lemon: ${e.message}")
            }
        }
        val headers = HashMap<String, String>()
        if (cookies != null) headers["Cookie"] = cookies
        if (userAgent != null) headers["User-Agent"] = userAgent
        if (referer != null) headers["Referer"] = referer
        item.thread = Thread({
            val tmp = File(ctx.cacheDir, "dl/${item.id}.part")
            try {
                Net.download(url, tmp, headers) { d, t -> main.post { item.done = d; item.total = t } }
                val (out, uri) = openOutput(ctx, name, type)
                out.use { o -> tmp.inputStream().use { it.copyTo(o, 256 * 1024) } }
                finish(ctx, item, uri, tmp.length())
            } catch (e: Throwable) {
                fail(item, e)
            } finally {
                tmp.delete()
            }
        }, "lemon-dl").apply { start() }
        return ctx.getString(R.string.download_started, name)
    }

    fun cancel(item: DownloadItem) {
        item.thread?.interrupt()
        items.remove(item)
    }

    private fun finish(ctx: Context, item: DownloadItem, uri: Uri, size: Long) {
        if (Build.VERSION.SDK_INT >= 29 && uri.scheme == "content") {
            runCatching { ctx.contentResolver.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null) }
        }
        main.post {
            item.uri = uri
            item.done = size
            item.total = size
            item.state = "done"
        }
        L.i("Download", "done ${item.name} ($size bytes)")
    }

    private fun fail(item: DownloadItem, e: Throwable) {
        L.w("Download", "failed ${item.name}: ${e.message}")
        main.post {
            item.state = "failed"
            item.error = e.message ?: e.javaClass.simpleName
        }
    }

    private fun openOutput(ctx: Context, name: String, mime: String): Pair<OutputStream, Uri> {
        if (Build.VERSION.SDK_INT >= 29) {
            val v = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, name)
                put(MediaStore.Downloads.MIME_TYPE, mime)
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val uri = ctx.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v) ?: error("cannot create $name in Downloads")
            return (ctx.contentResolver.openOutputStream(uri) ?: error("cannot write $name")) to uri
        }
        val dir = ctx.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: File(ctx.filesDir, "downloads")
        dir.mkdirs()
        var f = File(dir, name)
        var n = 1
        while (f.exists()) f = File(dir, "${name.substringBeforeLast('.')} ($n).${name.substringAfterLast('.', "bin")}").also { n++ }
        return f.outputStream() to FileProvider.getUriForFile(ctx, "${ctx.packageName}.files", f)
    }

    fun open(ctx: Context, item: DownloadItem) {
        val uri = item.uri ?: return
        try {
            ctx.startActivity(
                Intent(Intent.ACTION_VIEW).setDataAndType(uri, item.mime)
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            )
        } catch (e: Throwable) {
            L.w("Download", "no app opens ${item.mime}")
        }
    }

    fun openSystemList(ctx: Context) {
        runCatching { ctx.startActivity(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
    }
}
