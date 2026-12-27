package com.mohasan.lemon

import android.annotation.SuppressLint
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.SslErrorHandler
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.webkit.ScriptHandler
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.net.URLEncoder
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger

fun hostOf(url: String): String = try {
    Uri.parse(url).host?.lowercase() ?: ""
} catch (_: Throwable) {
    ""
}

class Tab(val id: Long, url: String, title: String = "", pinned: Boolean = false) {
    var url by mutableStateOf(url)
    var title by mutableStateOf(title)
    var progress by mutableIntStateOf(100)
    var loading by mutableStateOf(false)
    var canBack by mutableStateOf(false)
    var canFwd by mutableStateOf(false)
    var favicon by mutableStateOf<Bitmap?>(null)
    var blocked by mutableIntStateOf(0)
    var popups by mutableIntStateOf(0)
    var pinned by mutableStateOf(pinned)
    var muted by mutableStateOf(false)
    var desktop by mutableStateOf(false)

    var webView: WebView? = null
    var openerId = 0L
    var openedByPage = false
    var createdAt = System.currentTimeMillis()
    var lastUsed = System.currentTimeMillis()
    @Volatile var topHost: String = hostOf(url)
    val blockedCount = AtomicInteger()
    @Volatile var flushQueued = false
    var scripts: List<ScriptHandler> = emptyList()

    val label: String get() = title.ifBlank { hostOf(url).removePrefix("www.").ifBlank { url } }
}

interface BrowserHost {
    fun toast(msg: String)
    fun enterFullscreen(view: View, cb: WebChromeClient.CustomViewCallback)
    fun exitFullscreen()
    fun chooseFile(cb: ValueCallback<Array<Uri>>, params: WebChromeClient.FileChooserParams): Boolean
    fun linkMenu(tab: Tab, link: String?, image: String?)
    fun download(tab: Tab, url: String, userAgent: String?, contentDisposition: String?, mime: String?, length: Long)
    fun findResult(active: Int, count: Int)
}

/** The tabs and their WebViews. One per activity; WebViews are made when a tab is first shown. */
@SuppressLint("SetJavaScriptEnabled")
class Browser(private val act: Activity, private val host: BrowserHost) {
    private val settings get() = LemonApp.settings
    private val store get() = LemonApp.store
    private val main = Handler(Looper.getMainLooper())
    private val bg = Executors.newSingleThreadExecutor { r -> Thread(r, "lemon-cosmetic").apply { isDaemon = true } }

    val tabs = mutableStateListOf<Tab>()
    var activeId by mutableLongStateOf(0L)
        private set
    val closed = mutableStateListOf<Pair<String, String>>()
    val webHost = FrameLayout(act)
    private var nextId = 1L

    val active: Tab? get() = tabs.firstOrNull { it.id == activeId }

    private val defaultUa: String = WebSettings.getDefaultUserAgent(act)
    val mobileUa: String = defaultUa.replace("; wv", "").replace(Regex("Version/\\S+ "), "")
    val desktopUa: String = run {
        val v = Regex("Chrome/([\\d.]+)").find(defaultUa)?.groupValues?.get(1) ?: "131.0.0.0"
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/$v Safari/537.36"
    }

    // --------------------------------------------------------------- tabs

    fun newTab(url: String? = null, front: Boolean = true, opener: Tab? = null, openedByPage: Boolean = false, load: Boolean = true): Tab {
        val t = Tab(nextId++, url ?: settings.homeUrl)
        t.desktop = settings.desktopByDefault.value
        if (opener != null) {
            t.openerId = opener.id
            t.openedByPage = openedByPage
        }
        val at = when {
            opener != null -> (tabs.indexOf(opener) + 1).coerceAtLeast(tabs.count { it.pinned })
            else -> tabs.size
        }
        tabs.add(at.coerceIn(0, tabs.size), t)
        if (front || tabs.size == 1) select(t, load) else if (load && url != null) ensureWebView(t, true)
        trimLive()
        saveSession()
        return t
    }

    fun select(t: Tab, load: Boolean = true) {
        val old = active
        if (old != null && old !== t) old.webView?.onPause()
        activeId = t.id
        t.lastUsed = System.currentTimeMillis()
        val wv = t.webView ?: if (load) ensureWebView(t, true) else null
        webHost.removeAllViews()
        if (wv != null) {
            (wv.parent as? ViewGroup)?.removeView(wv)
            webHost.addView(wv, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
            wv.onResume()
        }
        trimLive()
        saveSession()
    }

    fun close(t: Tab) {
        val i = tabs.indexOf(t)
        if (i < 0) return
        if (t.url.startsWith("http")) {
            closed.add(0, t.url to t.label)
            if (closed.size > 25) closed.removeAt(closed.size - 1)
        }
        tabs.removeAt(i)
        destroyView(t)
        if (tabs.isEmpty()) {
            newTab()
            return
        }
        if (t.id == activeId) {
            val opener = tabs.firstOrNull { it.id == t.openerId }
            select(opener ?: tabs[(i - 1).coerceAtLeast(0).coerceAtMost(tabs.size - 1)])
        }
        saveSession()
    }

    fun closeOthers(t: Tab) = tabs.filter { it !== t && !it.pinned }.forEach { close(it) }
    fun closeRight(t: Tab) = tabs.drop(tabs.indexOf(t) + 1).filter { !it.pinned }.forEach { close(it) }
    fun closeLeft(t: Tab) = tabs.take(tabs.indexOf(t)).filter { !it.pinned }.forEach { close(it) }
    fun closeAll() = tabs.toList().forEach { close(it) }

    fun reopenClosed() {
        val (u, _) = closed.removeFirstOrNull() ?: return
        newTab(u)
    }

    fun duplicate(t: Tab) {
        newTab(t.url, front = true, opener = t)
    }

    fun togglePin(t: Tab) {
        t.pinned = !t.pinned
        tabs.remove(t)
        val pinnedCount = tabs.count { it.pinned }
        tabs.add(if (t.pinned) pinnedCount else pinnedCount, t)
        saveSession()
    }

    fun toggleMute(t: Tab) {
        t.muted = !t.muted
        t.webView?.evaluateJavascript(Scripts.mute(t.muted), null)
    }

    fun toggleDesktop(t: Tab) {
        t.desktop = !t.desktop
        t.webView?.let { wv ->
            applyUa(t, wv)
            wv.reload()
        }
    }

    fun move(from: Int, to: Int) {
        if (from !in tabs.indices || to !in tabs.indices) return
        val t = tabs.removeAt(from)
        tabs.add(to, t)
        saveSession()
    }

    /** Keeps at most 6 pages alive; older background tabs reload when shown again. */
    private fun trimLive() {
        val live = tabs.filter { it.webView != null && it.id != activeId }.sortedBy { it.lastUsed }
        val extra = live.size - 5
        if (extra > 0) live.take(extra).forEach {
            L.i("Tabs", "freeing background tab ${it.id} (${hostOf(it.url)})")
            destroyView(it)
        }
    }

    private fun destroyView(t: Tab) {
        val wv = t.webView ?: return
        t.webView = null
        t.scripts = emptyList()
        (wv.parent as? ViewGroup)?.removeView(wv)
        try {
            wv.stopLoading()
            wv.destroy()
        } catch (_: Throwable) {
        }
    }

    // --------------------------------------------------------------- navigation

    fun toUrl(text: String): String? {
        val t = text.trim()
        if (t.isEmpty()) return null
        if (Regex("^[a-zA-Z][a-zA-Z0-9+.-]*://").containsMatchIn(t) || t.startsWith("about:") || t.startsWith("data:")) return t
        if (!t.contains(' ')) {
            val hostPart = t.substringBefore('/').substringBefore('?')
            val isIp = Regex("^\\d{1,3}(\\.\\d{1,3}){3}(:\\d+)?$").matches(hostPart) || hostPart.startsWith("localhost")
            if (isIp) return "http://$t"
            if (Regex("^[\\p{L}0-9-]+(\\.[\\p{L}0-9-]+)*\\.[\\p{L}]{2,}(:\\d+)?$").matches(hostPart)) return "https://$t"
        }
        return settings.engine.search.replace("%s", URLEncoder.encode(t, "UTF-8"))
    }

    fun go(text: String) {
        val url = toUrl(text) ?: return
        val t = active ?: newTab(url)
        t.url = url
        t.topHost = hostOf(url)
        val wv = t.webView ?: ensureWebView(t, false)
        wv.loadUrl(url)
        if (t.webView != null && webHost.indexOfChild(wv) < 0) select(t)
    }

    fun back() { active?.webView?.let { if (it.canGoBack()) it.goBack() } }
    fun forward() { active?.webView?.let { if (it.canGoForward()) it.goForward() } }
    fun reload() { active?.webView?.let { if (active?.loading == true) it.stopLoading() else it.reload() } }

    // --------------------------------------------------------------- find

    fun find(q: String) { active?.webView?.findAllAsync(q) }
    fun findNext(forward: Boolean) { active?.webView?.findNext(forward) }
    fun findClear() { active?.webView?.clearMatches() }

    // --------------------------------------------------------------- WebView

    private fun applyUa(t: Tab, wv: WebView) {
        wv.settings.userAgentString = if (t.desktop) desktopUa else mobileUa
        wv.settings.useWideViewPort = true
        wv.settings.loadWithOverviewMode = true
    }

    /** Re-installs the document-start scripts in every live page (after a pop-up guard or per-site change). */
    fun refreshScripts() {
        tabs.forEach { t -> t.webView?.let { installScripts(t, it) } }
    }

    private fun installScripts(t: Tab, wv: WebView) {
        t.scripts.forEach { runCatching { it.remove() } }
        t.scripts = emptyList()
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) return
        val list = ArrayList<ScriptHandler>()
        if (settings.popupGuard.value && settings.adblockOn.value) {
            list += WebViewCompat.addDocumentStartJavaScript(wv, Scripts.popupGuard(settings.offSites()), setOf("*"))
        }
        if (settings.adblockOn.value) list += WebViewCompat.addDocumentStartJavaScript(wv, Scripts.COSMETIC, setOf("*"))
        t.scripts = list
    }

    fun ensureWebView(t: Tab, load: Boolean): WebView {
        t.webView?.let { return it }
        val wv = WebView(act)
        wv.setBackgroundColor(0xFF0E1A13.toInt())
        wv.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            @Suppress("DEPRECATION")
            databaseEnabled = true
            setSupportZoom(true)
            builtInZoomControls = true
            displayZoomControls = false
            setSupportMultipleWindows(true)
            javaScriptCanOpenWindowsAutomatically = true
            mediaPlaybackRequiresUserGesture = true
            allowFileAccess = false
            allowContentAccess = false
            mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
        }
        applyUa(t, wv)
        if (WebViewFeature.isFeatureSupported(WebViewFeature.ALGORITHMIC_DARKENING)) {
            WebSettingsCompat.setAlgorithmicDarkeningAllowed(wv.settings, false)
        }
        CookieManager.getInstance().setAcceptThirdPartyCookies(wv, true)
        wv.webViewClient = Client(t)
        wv.webChromeClient = Chrome(t)
        wv.setDownloadListener { url, ua, cd, mime, len -> host.download(t, url, ua, cd, mime, len) }
        wv.setFindListener { activeMatch, count, _ -> if (t.id == activeId) host.findResult(activeMatch, count) }
        wv.setOnLongClickListener { linkMenu(t, wv) }
        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            WebViewCompat.addWebMessageListener(wv, "__lemon", setOf("*")) { _, message, _, _, reply ->
                val data = message.data ?: return@addWebMessageListener
                val o = try { JSONObject(data) } catch (_: Throwable) { return@addWebMessageListener }
                when (o.optString("t")) {
                    "css" -> {
                        val h = o.optString("h")
                        if (!settings.blockingActive(AdBlock.site(t.topHost))) return@addWebMessageListener
                        bg.execute {
                            val sel = AdBlock.cosmetic(h)
                            main.post {
                                runCatching { reply.postMessage(JSONObject().put("t", "css").put("s", JSONArray(sel)).toString()) }
                            }
                        }
                    }
                    "pop" -> {
                        t.popups++
                        L.i("PopGuard", "blocked ${o.optString("u").take(120)} on ${o.optString("h")}: ${o.optString("r")} (script ${o.optString("s").take(100)})")
                        if (t.id == activeId) host.toast(act.getString(R.string.popup_blocked))
                    }
                }
            }
        }
        installScripts(t, wv)
        t.webView = wv
        if (load) {
            t.topHost = hostOf(t.url)
            wv.loadUrl(t.url)
        }
        return wv
    }

    private fun linkMenu(t: Tab, wv: WebView): Boolean {
        val r = wv.hitTestResult
        return when (r.type) {
            WebView.HitTestResult.SRC_ANCHOR_TYPE -> {
                host.linkMenu(t, r.extra, null); true
            }
            WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE -> {
                val msg = Message.obtain(Handler(Looper.getMainLooper()))
                wv.requestFocusNodeHref(msg)
                host.linkMenu(t, msg.data?.getString("url") ?: r.extra, r.extra); true
            }
            WebView.HitTestResult.IMAGE_TYPE -> {
                host.linkMenu(t, null, r.extra); true
            }
            else -> false
        }
    }

    private val empty get() = WebResourceResponse("text/plain", "utf-8", ByteArrayInputStream(ByteArray(0)))

    private fun flushCount(t: Tab) {
        if (t.flushQueued) return
        t.flushQueued = true
        main.postDelayed({
            t.flushQueued = false
            t.blocked = t.blockedCount.get()
        }, 250)
    }

    /** intent:, market:, tel: … links: only when the user tapped them, never from a script. */
    fun openExternal(url: String, view: WebView?): Boolean {
        return try {
            val i = if (url.startsWith("intent:")) Intent.parseUri(url, Intent.URI_INTENT_SCHEME) else Intent(Intent.ACTION_VIEW, Uri.parse(url))
            i.addCategory(Intent.CATEGORY_BROWSABLE)
            i.component = null
            i.selector = null
            try {
                act.startActivity(i)
            } catch (e: ActivityNotFoundException) {
                val fb = i.getStringExtra("browser_fallback_url")
                if (fb != null && fb.startsWith("http")) view?.loadUrl(fb) else host.toast(act.getString(R.string.no_app_for_link))
            }
            true
        } catch (e: Throwable) {
            L.w("Nav", "cannot open $url: ${e.message}")
            true
        }
    }

    private inner class Client(val t: Tab) : WebViewClient() {
        override fun shouldInterceptRequest(view: WebView, req: WebResourceRequest): WebResourceResponse? {
            if (req.isForMainFrame) return null
            val u = req.url
            val h = u.host?.lowercase() ?: return null
            val top = t.topHost
            if (!settings.blockingActive(AdBlock.site(top))) return null
            if (AdBlock.shouldBlock(h, u.encodedPath ?: "/", top)) {
                t.blockedCount.incrementAndGet()
                flushCount(t)
                return empty
            }
            return null
        }

        override fun shouldOverrideUrlLoading(view: WebView, req: WebResourceRequest): Boolean {
            val url = req.url.toString()
            val scheme = req.url.scheme?.lowercase() ?: ""
            if (scheme == "http" || scheme == "https") {
                if (req.isForMainFrame) {
                    if (closeIfPopupAd(t, req.url.host ?: "")) return true
                    t.topHost = req.url.host?.lowercase() ?: ""
                }
                return false
            }
            if (scheme in setOf("about", "data", "javascript", "blob", "file")) return scheme == "file"
            if (!req.hasGesture()) {
                L.i("Nav", "blocked app link without a tap: ${url.take(100)}")
                return true
            }
            return openExternal(url, view)
        }

        override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
            if (closeIfPopupAd(t, hostOf(url))) return
            t.url = url
            t.topHost = hostOf(url)
            t.loading = true
            t.blockedCount.set(0)
            t.blocked = 0
            t.popups = 0
            if (favicon != null) t.favicon = favicon
        }

        override fun onPageFinished(view: WebView, url: String) {
            t.loading = false
            t.canBack = view.canGoBack()
            t.canFwd = view.canGoForward()
            if (t.muted) view.evaluateJavascript(Scripts.mute(true), null)
            t.blocked = t.blockedCount.get()
        }

        override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
            t.url = url
            t.canBack = view.canGoBack()
            t.canFwd = view.canGoForward()
            if (!isReload) store.addVisit(url, view.title ?: "")
            saveSession()
        }

        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: android.net.http.SslError) {
            L.w("Nav", "TLS error ${error.primaryError} on ${hostOf(error.url)}")
            handler.cancel()
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            L.w("Tabs", "page process gone (crash=${detail.didCrash()}) in tab ${t.id} ${hostOf(t.url)}")
            if (t.webView === view) {
                destroyView(t)
                if (t.id == activeId) main.post { select(t) }
            }
            return true
        }
    }

    /** A tab the page itself opened that lands on a pop-up ad host within 15 s is closed. */
    private fun closeIfPopupAd(t: Tab, h: String): Boolean {
        if (!t.openedByPage || h.isEmpty() || System.currentTimeMillis() - t.createdAt > 15_000) return false
        if (!settings.popupGuard.value || !settings.adblockOn.value) return false
        val opener = tabs.firstOrNull { it.id == t.openerId }
        if (opener != null && !settings.blockingActive(AdBlock.site(opener.topHost))) return false
        if (!AdBlock.isPopupHost(h.lowercase())) return false
        L.i("PopGuard", "closed a page-opened tab to $h")
        opener?.let { it.popups++ }
        main.post {
            close(t)
            host.toast(act.getString(R.string.popup_blocked))
        }
        return true
    }

    private inner class Chrome(val t: Tab) : WebChromeClient() {
        override fun onProgressChanged(view: WebView, newProgress: Int) {
            t.progress = newProgress
        }

        override fun onReceivedTitle(view: WebView, title: String?) {
            t.title = title ?: ""
            store.updateTitle(t.url, t.title)
        }

        override fun onReceivedIcon(view: WebView, icon: Bitmap?) {
            if (icon != null) t.favicon = icon
        }

        override fun onCreateWindow(view: WebView, isDialog: Boolean, isUserGesture: Boolean, resultMsg: Message): Boolean {
            val guard = settings.popupGuard.value && settings.adblockOn.value && settings.blockingActive(AdBlock.site(t.topHost))
            if (guard && !isUserGesture) {
                t.popups++
                L.i("PopGuard", "blocked a window without a tap on ${t.topHost}")
                host.toast(act.getString(R.string.popup_blocked))
                return false
            }
            val nt = newTab(null, front = settings.switchToNewTabs.value, opener = t, openedByPage = true, load = false)
            nt.url = ""
            val wv = ensureWebView(nt, false)
            val transport = resultMsg.obj as WebView.WebViewTransport
            transport.webView = wv
            resultMsg.sendToTarget()
            if (nt.id == activeId) select(nt)
            return true
        }

        override fun onCloseWindow(window: WebView) {
            tabs.firstOrNull { it.webView === window }?.let { close(it) }
        }

        override fun onShowCustomView(view: View, callback: CustomViewCallback) {
            host.enterFullscreen(view, callback)
        }

        override fun onHideCustomView() {
            host.exitFullscreen()
        }

        override fun onShowFileChooser(webView: WebView, filePathCallback: ValueCallback<Array<Uri>>, fileChooserParams: FileChooserParams): Boolean =
            host.chooseFile(filePathCallback, fileChooserParams)

        override fun onPermissionRequest(request: PermissionRequest) {
            request.deny()
        }

        override fun onGeolocationPermissionsShowPrompt(origin: String, callback: GeolocationPermissions.Callback) {
            callback.invoke(origin, false, false)
        }

        override fun getDefaultVideoPoster(): Bitmap = Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888)
    }

    // --------------------------------------------------------------- session

    private var sessionQueued = false

    fun saveSession() {
        if (sessionQueued) return
        sessionQueued = true
        main.postDelayed({
            sessionQueued = false
            val a = JSONArray()
            tabs.filter { it.url.startsWith("http") }.forEach {
                a.put(JSONObject().put("u", it.url).put("t", it.title).put("p", it.pinned).put("d", it.desktop))
            }
            val idx = tabs.filter { it.url.startsWith("http") }.indexOfFirst { it.id == activeId }
            store.saveSession(JSONObject().put("tabs", a).put("active", idx).toString())
        }, 600)
    }

    fun restore(): Boolean {
        val o = store.loadSession() ?: return false
        val a = o.optJSONArray("tabs") ?: return false
        if (a.length() == 0) return false
        for (i in 0 until a.length()) {
            val j = a.optJSONObject(i) ?: continue
            val t = Tab(nextId++, j.optString("u"), j.optString("t"), j.optBoolean("p"))
            t.desktop = j.optBoolean("d")
            tabs.add(t)
        }
        if (tabs.isEmpty()) return false
        val idx = o.optInt("active", 0).coerceIn(0, tabs.size - 1)
        select(tabs[idx])
        L.i("Tabs", "restored ${tabs.size} tabs")
        return true
    }

    fun pauseAll() { active?.webView?.onPause() }
    fun resumeActive() { active?.webView?.onResume() }

    fun destroy() {
        tabs.forEach { destroyView(it) }
    }
}
