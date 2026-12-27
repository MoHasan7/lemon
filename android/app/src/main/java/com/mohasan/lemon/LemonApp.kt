package com.mohasan.lemon

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import java.util.concurrent.Executor

object ProxyState {
    var applied by mutableStateOf("off")
}

class LemonApp : Application() {
    companion object {
        lateinit var settings: Settings
        lateinit var store: Store
        lateinit var app: LemonApp

        /** Sends every page through the proxy (or clears it), the same as the SOCKS5 chip on Windows. */
        fun applyProxy() {
            val s = settings
            if (!WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) {
                ProxyState.applied = "unsupported"
                L.w("Proxy", "this WebView cannot use a proxy")
                return
            }
            val direct = Executor { it.run() }
            try {
                if (s.proxyOn.value) {
                    val scheme = if (s.proxyType.value == "http") "http" else "socks5"
                    val rule = "$scheme://${s.proxyHost.value.trim()}:${s.proxyPort.value}"
                    val cfg = ProxyConfig.Builder().addProxyRule(rule).build()
                    ProxyController.getInstance().setProxyOverride(cfg, direct) {
                        ProxyState.applied = rule
                        L.i("Proxy", "pages go through $rule")
                    }
                } else {
                    ProxyController.getInstance().clearProxyOverride(direct) {
                        ProxyState.applied = "off"
                        L.i("Proxy", "proxy off")
                    }
                }
            } catch (e: Throwable) {
                ProxyState.applied = "error: ${e.message}"
                L.e("Proxy", "cannot set proxy", e)
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        app = this
        L.init(this)
        val prev = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { t, e ->
            L.crash(e)
            prev?.uncaughtException(t, e)
        }
        settings = Settings(this)
        store = Store(this)
        Scripts.init(this)
        L.i("App", "start ${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})")
        // the bundled lists count as fresh; they refresh a week after install
        if (settings.listsUpdated.value == 0L) settings.listsUpdated.value = System.currentTimeMillis()
        // only when on: setting it wakes the WebView engine, which Lemon otherwise loads with the first page
        if (settings.proxyOn.value) applyProxy()
        AdBlock.init(this)
    }
}
