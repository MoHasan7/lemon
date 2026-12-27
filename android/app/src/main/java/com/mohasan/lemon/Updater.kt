package com.mohasan.lemon

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.MessageDigest

/**
 * In-app updates from GitHub Releases of MoHasan7/lemon. Android releases are tagged android-v<ver>
 * and are never marked Latest (that is the Windows release), so Lemon lists the releases and takes
 * the newest android-v* one. Each carries lemon-android-update.json with the APKs' sizes and sha256.
 */
object Updater {
    private const val TAG = "Update"
    const val MANIFEST = "lemon-android-update.json"

    data class Info(
        val version: String,
        val code: Int,
        val tag: String,
        val notes: String,
        val apkName: String,
        val url: String,
        val size: Long,
        val sha256: String,
        val page: String,
    )

    sealed interface S {
        data object Idle : S
        data object Checking : S
        data object UpToDate : S
        data class Available(val info: Info) : S
        data class Downloading(val info: Info, val done: Long, val total: Long) : S
        data class Installing(val info: Info, val msg: String) : S
        data class Failed(val msg: String) : S
    }

    var state by mutableStateOf<S>(S.Idle)
        private set
    /** The dialog is open (a manual check, or an automatic one that found something). */
    var dialog by mutableStateOf(false)

    private val main = Handler(Looper.getMainLooper())
    private fun set(s: S) = main.post { state = s }

    fun maybeAutoCheck(ctx: Context) {
        val s = LemonApp.settings
        if (!s.autoUpdate.value) return
        if (System.currentTimeMillis() - s.lastUpdateCheck.value < 20 * 3600_000L) return
        check(ctx, manual = false)
    }

    fun check(ctx: Context, manual: Boolean) {
        if (state is S.Checking || state is S.Downloading || state is S.Installing) {
            if (manual) dialog = true
            return
        }
        state = S.Checking
        if (manual) dialog = true
        Thread({
            try {
                val info = latest()
                LemonApp.settings.lastUpdateCheck.value = System.currentTimeMillis()
                val mine = BuildConfig.VERSION_CODE
                if (info == null || info.code <= mine) {
                    L.i(TAG, "up to date ($mine; newest ${info?.code})")
                    set(S.UpToDate)
                } else {
                    L.i(TAG, "update ${info.version} (${info.code}) available, ${info.size} bytes")
                    set(S.Available(info))
                    if (!manual && LemonApp.settings.skippedVersion.value != info.code) main.post { dialog = true }
                }
            } catch (e: Throwable) {
                L.w(TAG, "check failed: ${e.message}")
                set(S.Failed(e.message ?: e.javaClass.simpleName))
            }
        }, "lemon-update").start()
    }

    private fun latest(): Info? {
        val repo = BuildConfig.UPDATE_REPO
        val list = JSONArray(Net.text("https://api.github.com/repos/$repo/releases?per_page=30", mapOf("Accept" to "application/vnd.github+json")))
        var best: Info? = null
        val abi64 = Build.SUPPORTED_ABIS.contains("arm64-v8a")
        for (i in 0 until list.length()) {
            val r = list.getJSONObject(i)
            val tag = r.optString("tag_name")
            if (!tag.startsWith("android-v") || r.optBoolean("draft") || r.optBoolean("prerelease")) continue
            val assets = r.optJSONArray("assets") ?: continue
            var manUrl: String? = null
            for (k in 0 until assets.length()) {
                val a = assets.getJSONObject(k)
                if (a.optString("name") == MANIFEST) manUrl = a.optString("browser_download_url")
            }
            if (manUrl == null) continue
            val m = JSONObject(Net.text(manUrl))
            val code = m.optInt("versionCode")
            if (best != null && code <= best.code) continue
            val apks = m.optJSONArray("apks") ?: continue
            var pick: JSONObject? = null
            for (k in 0 until apks.length()) {
                val a = apks.getJSONObject(k)
                if (abi64 && a.optString("abi") == "arm64-v8a") pick = a
                if (pick == null && a.optString("abi") == "universal") pick = a
            }
            if (pick == null) continue
            best = Info(
                version = m.optString("version"),
                code = code,
                tag = tag,
                notes = r.optString("body").ifBlank { m.optString("notes") },
                apkName = pick.optString("name"),
                url = pick.optString("url"),
                size = pick.optLong("size"),
                sha256 = pick.optString("sha256").lowercase(),
                page = r.optString("html_url"),
            )
            // Releases come newest first; the first android one with a manifest is normally it,
            // but keep looking a little in case of a re-published older tag.
            if (i > 5) break
        }
        return best
    }

    fun skip(info: Info) {
        LemonApp.settings.skippedVersion.value = info.code
        dialog = false
    }

    fun download(ctx: Context, info: Info) {
        val app = ctx.applicationContext
        set(S.Downloading(info, 0, info.size))
        Thread({
            try {
                val dir = File(app.cacheDir, "update").apply { mkdirs() }
                dir.listFiles()?.forEach { it.delete() }
                val apk = File(dir, "lemon-${info.code}.apk")
                val t0 = System.currentTimeMillis()
                Net.download(info.url, apk) { d, t -> set(S.Downloading(info, d, if (t > 0) t else info.size)) }
                L.i(TAG, "downloaded ${apk.length()} bytes in ${System.currentTimeMillis() - t0} ms")
                val sum = sha256(apk)
                if (info.sha256.isNotEmpty() && sum != info.sha256) {
                    apk.delete()
                    error("checksum mismatch (got ${sum.take(12)}…, expected ${info.sha256.take(12)}…)")
                }
                set(S.Installing(info, app.getString(R.string.update_installing)))
                install(app, info, apk)
            } catch (e: Throwable) {
                L.w(TAG, "update failed: ${e.message}", e)
                set(S.Failed(e.message ?: e.javaClass.simpleName))
            }
        }, "lemon-update-dl").start()
    }

    private fun sha256(f: File): String {
        val md = MessageDigest.getInstance("SHA-256")
        f.inputStream().use { inp ->
            val buf = ByteArray(256 * 1024)
            while (true) {
                val n = inp.read(buf)
                if (n < 0) break
                md.update(buf, 0, n)
            }
        }
        return md.digest().joinToString("") { "%02x".format(it) }
    }

    /**
     * A PackageInstaller session: on Android 12+ an app updating itself may skip the confirm
     * screen (Android still asks when it wants to). Package source OTHER keeps Android 13's
     * restricted settings out of the way. Falls back to the system installer screen.
     */
    private fun install(ctx: Context, info: Info, apk: File) {
        try {
            val pi = ctx.packageManager.packageInstaller
            val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
                setAppPackageName(ctx.packageName)
                setSize(apk.length())
                setInstallReason(PackageManager.INSTALL_REASON_USER)
                if (Build.VERSION.SDK_INT >= 31) setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
                if (Build.VERSION.SDK_INT >= 33) setPackageSource(PackageInstaller.PACKAGE_SOURCE_OTHER)
            }
            val id = pi.createSession(params)
            pi.openSession(id).use { session ->
                session.openWrite("base.apk", 0, apk.length()).use { out ->
                    apk.inputStream().use { it.copyTo(out, 256 * 1024) }
                    session.fsync(out)
                }
                val action = "${ctx.packageName}.INSTALL_STATUS.$id"
                val receiver = object : BroadcastReceiver() {
                    override fun onReceive(c: Context, intent: Intent) {
                        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
                        val msg = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE).orEmpty()
                        when (status) {
                            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                                L.i(TAG, "session #$id: Android asks to confirm")
                                @Suppress("DEPRECATION")
                                val confirm = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
                                if (confirm != null) c.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                                set(S.Installing(info, c.getString(R.string.update_confirm)))
                            }
                            PackageInstaller.STATUS_SUCCESS -> {
                                L.i(TAG, "session #$id: installed")
                                runCatching { c.unregisterReceiver(this) }
                            }
                            else -> {
                                L.w(TAG, "session #$id: status $status $msg")
                                runCatching { c.unregisterReceiver(this) }
                                if (status == PackageInstaller.STATUS_FAILURE_ABORTED) set(S.Available(info))
                                else set(S.Failed(msg.ifBlank { "install failed ($status)" }))
                            }
                        }
                    }
                }
                ContextCompat.registerReceiver(ctx, receiver, IntentFilter(action), ContextCompat.RECEIVER_NOT_EXPORTED)
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
                val pending = PendingIntent.getBroadcast(ctx, id, Intent(action).setPackage(ctx.packageName), flags)
                L.i(TAG, "session #$id: committing ${apk.length()} bytes")
                session.commit(pending.intentSender)
            }
        } catch (e: Throwable) {
            L.w(TAG, "session install failed, opening the system installer: ${e.message}")
            val uri = FileProvider.getUriForFile(ctx, "${ctx.packageName}.files", apk)
            ctx.startActivity(
                Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
            )
        }
    }
}
