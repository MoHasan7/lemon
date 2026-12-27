package com.mohasan.lemon

import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Debug
import androidx.core.content.FileProvider
import androidx.webkit.WebViewCompat
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** Settings › Send diagnostics report: one .txt (device, settings, ad blocker, recent log) via the share sheet. */
object Diagnostics {
    fun share(ctx: Context, browser: Browser?) {
        try {
            val f = build(ctx, browser)
            val uri = FileProvider.getUriForFile(ctx, "${ctx.packageName}.files", f)
            val send = Intent(Intent.ACTION_SEND).setType("text/plain")
                .putExtra(Intent.EXTRA_STREAM, uri)
                .putExtra(Intent.EXTRA_SUBJECT, "Lemon diagnostics ${BuildConfig.VERSION_NAME}")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            ctx.startActivity(Intent.createChooser(send, ctx.getString(R.string.diag_send)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (e: Throwable) {
            L.e("Diag", "report failed", e)
        }
    }

    private fun build(ctx: Context, browser: Browser?): File {
        val s = LemonApp.settings
        val now = Date()
        val sb = StringBuilder()
        sb.appendLine("Lemon for Android diagnostics — ${SimpleDateFormat("yyyy-MM-dd HH:mm:ss Z", Locale.US).format(now)}")
        sb.appendLine("app ${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})")
        sb.appendLine("device ${Build.MANUFACTURER} ${Build.MODEL} (${Build.DEVICE}), Android ${Build.VERSION.RELEASE} / SDK ${Build.VERSION.SDK_INT}, ${Build.SUPPORTED_ABIS.joinToString()}")
        val wv = runCatching { WebViewCompat.getCurrentWebViewPackage(ctx) }.getOrNull()
        sb.appendLine("webview ${wv?.packageName} ${wv?.versionName}")
        val am = ctx.getSystemService(Context.ACTIVITY_SERVICE) as ActivityManager
        val mi = ActivityManager.MemoryInfo().also { am.getMemoryInfo(it) }
        sb.appendLine("memory: app PSS ${Debug.getPss() / 1024} MB, device avail ${mi.availMem shr 20} / ${mi.totalMem shr 20} MB, low=${mi.lowMemory}")
        sb.appendLine()
        sb.appendLine("settings: engine=${s.engine.name} newTabsFront=${s.switchToNewTabs.value} desktopDefault=${s.desktopByDefault.value}")
        sb.appendLine("proxy: on=${s.proxyOn.value} type=${s.proxyType.value} host=${s.proxyHost.value} port=${s.proxyPort.value} applied=${ProxyState.applied}")
        sb.appendLine("adblock: on=${s.adblockOn.value} popupGuard=${s.popupGuard.value} rules=${AdBlock.status} ready=${AdBlock.ready} native=${Native.ok} learned=${AdBlock.learnedCount()} offSites=${s.offSites().size} pausedUntil=${s.adblockPausedUntil.value} listsUpdated=${s.listsUpdated.value}")
        sb.appendLine("adblock memory: ${AdBlock.memLine}")
        sb.appendLine("update: auto=${s.autoUpdate.value} lastCheck=${s.lastUpdateCheck.value} state=${Updater.state}")
        if (browser != null) {
            sb.appendLine("tabs: ${browser.tabs.size} (live ${browser.tabs.count { it.webView != null }})")
            // sites only, never full addresses
            browser.tabs.forEach { t -> sb.appendLine("  - ${hostOf(t.url)} pinned=${t.pinned} blocked=${t.blocked} popups=${t.popups} desktop=${t.desktop}") }
        }
        sb.appendLine()
        sb.appendLine("---- log ----")
        for (f in L.files) runCatching { sb.append(f.readText()) }
        val dir = File(ctx.cacheDir, "diagnostics").apply { mkdirs() }
        dir.listFiles()?.forEach { it.delete() }
        val out = File(dir, "lemon-diagnostics-${SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(now)}.txt")
        // full addresses in the log are cut down to their site
        out.writeText(sb.toString().replace(Regex("(https?://[^/\\s\"']+)[^\\s\"']*"), "$1/…"))
        return out
    }
}
