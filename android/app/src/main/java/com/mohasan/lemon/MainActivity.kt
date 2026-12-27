package com.mohasan.lemon

import android.app.SearchManager
import android.content.Intent
import android.content.pm.ActivityInfo
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.os.Debug
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsTopHeight
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import com.mohasan.lemon.ui.BookmarksScreen
import com.mohasan.lemon.ui.BottomChrome
import com.mohasan.lemon.ui.C
import com.mohasan.lemon.ui.DownloadsScreen
import com.mohasan.lemon.ui.FindBar
import com.mohasan.lemon.ui.HistoryScreen
import com.mohasan.lemon.ui.LemonTheme
import com.mohasan.lemon.ui.LinkSheet
import com.mohasan.lemon.ui.LinkTarget
import com.mohasan.lemon.ui.MenuSheet
import com.mohasan.lemon.ui.ProxySheet
import com.mohasan.lemon.ui.SettingsScreen
import com.mohasan.lemon.ui.ShieldSheet
import com.mohasan.lemon.ui.ShortcutsScreen
import com.mohasan.lemon.ui.TabsSheet
import com.mohasan.lemon.ui.ToastHost
import com.mohasan.lemon.ui.UiState
import com.mohasan.lemon.ui.UpdateDialog
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity(), BrowserHost {
    private lateinit var browser: Browser
    private val ui = UiState()
    private lateinit var fsLayer: FrameLayout
    private var fsView: View? = null
    private var fsCallback: WebChromeClient.CustomViewCallback? = null
    private var fileCallback: ValueCallback<Array<Uri>>? = null

    private val pickFile = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
        fileCallback?.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(r.resultCode, r.data))
        fileCallback = null
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        browser = Browser(this, this)

        val root = FrameLayout(this)
        val compose = ComposeView(this).apply {
            setContent { LemonTheme { Screen() } }
        }
        root.addView(compose, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        fsLayer = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            visibility = View.GONE
        }
        root.addView(fsLayer, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        setContentView(root)

        val start = intentUrl(intent)
        if (!browser.restore()) browser.newTab(start)
        else if (start != null) browser.newTab(start)

        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() = onBack()
        })

        // RAM chip: this app's memory, sampled every 5 s while Lemon is on screen
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                while (true) {
                    ui.ramMb = withContext(Dispatchers.Default) { Debug.getPss() / 1024 }.toInt()
                    delay(5000)
                }
            }
        }
    }

    @androidx.compose.runtime.Composable
    private fun Screen() {
        Box(Modifier.fillMaxSize().background(C.bg)) {
            Column(Modifier.fillMaxSize()) {
                Box(Modifier.fillMaxWidth().windowInsetsTopHeight(WindowInsets.statusBars).background(C.bar))
                Box(Modifier.weight(1f).fillMaxWidth()) {
                    AndroidView(factory = { browser.webHost }, modifier = Modifier.fillMaxSize())
                    if (ui.findOpen) Box(Modifier.align(Alignment.TopCenter)) { FindBar(browser, ui) }
                    ToastHost(ui)
                }
                BottomChrome(browser, ui)
            }
            when (ui.sheet) {
                "menu" -> MenuSheet(browser, ui)
                "tabs" -> TabsSheet(browser, ui)
                "shield" -> ShieldSheet(browser, ui)
                "proxy" -> ProxySheet(ui)
            }
            if (ui.linkMenu != null) LinkSheet(browser, ui)
            when (ui.screen) {
                "settings" -> SettingsScreen(browser, ui)
                "bookmarks" -> BookmarksScreen(browser, ui)
                "history" -> HistoryScreen(browser, ui)
                "downloads" -> DownloadsScreen(ui)
                "shortcuts" -> ShortcutsScreen(ui)
            }
            UpdateDialog()
        }
        LaunchedEffect(Unit) { Updater.maybeAutoCheck(this@MainActivity) }
    }

    private fun intentUrl(i: Intent?): String? {
        i ?: return null
        return when (i.action) {
            Intent.ACTION_VIEW -> i.dataString?.takeIf { it.startsWith("http") }
            Intent.ACTION_WEB_SEARCH -> i.getStringExtra(SearchManager.QUERY)?.let { browser.toUrl(it) }
            Intent.ACTION_SEND -> i.getStringExtra(Intent.EXTRA_TEXT)?.let { txt ->
                Regex("https?://\\S+").find(txt)?.value ?: browser.toUrl(txt)
            }
            else -> null
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        intentUrl(intent)?.let { browser.newTab(it) }
    }

    private fun onBack() {
        when {
            fsView != null -> exitFullscreen()
            ui.editing -> ui.editing = false
            ui.findOpen -> {
                ui.findOpen = false
                browser.findClear()
            }
            else -> {
                val t = browser.active
                val wv = t?.webView
                if (wv != null && wv.canGoBack()) {
                    wv.goBack()
                } else if (t != null && t.openerId != 0L && browser.tabs.any { it.id == t.openerId }) {
                    browser.close(t)
                } else {
                    moveTaskToBack(true)
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        browser.resumeActive()
        val s = LemonApp.settings
        if (s.adblockOn.value && !AdBlock.busy && System.currentTimeMillis() - s.listsUpdated.value > 7 * 24 * 3600_000L) {
            Thread({ AdBlock.updateLists(applicationContext) }, "lemon-lists").start()
        }
    }

    override fun onPause() {
        super.onPause()
        browser.saveSession()
        browser.pauseAll()
    }

    override fun onDestroy() {
        browser.destroy()
        super.onDestroy()
    }

    // ------------------------------------------------------------- BrowserHost

    override fun toast(msg: String) = ui.toast(msg)

    override fun enterFullscreen(view: View, cb: WebChromeClient.CustomViewCallback) {
        if (fsView != null) {
            cb.onCustomViewHidden()
            return
        }
        fsView = view
        fsCallback = cb
        fsLayer.addView(view, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        fsLayer.visibility = View.VISIBLE
        ui.fullscreen = true
        WindowInsetsControllerCompat(window, window.decorView).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
        requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        L.i("Video", "full screen on")
    }

    override fun exitFullscreen() {
        val v = fsView ?: return
        fsLayer.removeView(v)
        fsLayer.visibility = View.GONE
        fsView = null
        ui.fullscreen = false
        WindowInsetsControllerCompat(window, window.decorView).show(WindowInsetsCompat.Type.systemBars())
        requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        fsCallback?.onCustomViewHidden()
        fsCallback = null
        L.i("Video", "full screen off")
    }

    override fun chooseFile(cb: ValueCallback<Array<Uri>>, params: WebChromeClient.FileChooserParams): Boolean {
        fileCallback?.onReceiveValue(null)
        fileCallback = cb
        return try {
            pickFile.launch(params.createIntent())
            true
        } catch (e: Throwable) {
            fileCallback = null
            false
        }
    }

    override fun linkMenu(tab: Tab, link: String?, image: String?) {
        ui.linkMenu = LinkTarget(tab.id, link, image)
    }

    override fun download(tab: Tab, url: String, userAgent: String?, contentDisposition: String?, mime: String?, length: Long) {
        Downloads.start(this, url, userAgent, contentDisposition, mime, tab.url)?.let { ui.toast(it) }
    }

    override fun findResult(active: Int, count: Int) {
        ui.findIndex = active
        ui.findCount = count
    }

    // ------------------------------------------------------------- keyboard shortcuts

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
            val combo = Keys.combo(event)
            val hasMod = event.isCtrlPressed || event.isAltPressed || event.isMetaPressed ||
                (event.keyCode in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12) || (event.isShiftPressed && event.keyCode == KeyEvent.KEYCODE_ESCAPE)
            if (combo.isNotEmpty() && hasMod) {
                val action = Keys.lookup(LemonApp.settings.hotkeyMap(), combo)
                if (action != null && runAction(action)) return true
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private fun runAction(id: String): Boolean {
        val b = browser
        val t = b.active
        val i = b.tabs.indexOfFirst { it.id == b.activeId }
        when (id) {
            "new_tab", "new_window" -> { b.newTab(); ui.editing = true }
            "close_tab" -> t?.let { b.close(it) }
            "reopen_tab" -> b.reopenClosed()
            "next_tab" -> if (b.tabs.isNotEmpty()) b.select(b.tabs[(i + 1) % b.tabs.size])
            "prev_tab" -> if (b.tabs.isNotEmpty()) b.select(b.tabs[(i - 1 + b.tabs.size) % b.tabs.size])
            "tab_1", "tab_2", "tab_3", "tab_4", "tab_5", "tab_6", "tab_7", "tab_8" -> b.tabs.getOrNull(id.last() - '1')?.let { b.select(it) }
            "last_tab" -> b.tabs.lastOrNull()?.let { b.select(it) }
            "duplicate_tab" -> t?.let { b.duplicate(it) }
            "pin_tab" -> t?.let { b.togglePin(it) }
            "mute_tab" -> t?.let { b.toggleMute(it) }
            "close_other_tabs" -> t?.let { b.closeOthers(it) }
            "focus_address" -> ui.editing = true
            "reload" -> b.reload()
            "back" -> b.back()
            "forward" -> b.forward()
            "bookmark" -> t?.let {
                val on = LemonApp.store.toggleBookmark(it.url, it.title)
                ui.toast(getString(if (on) R.string.bookmarked else R.string.bookmark_removed))
            }
            "bookmarks_bar", "library_bookmarks" -> ui.screen = "bookmarks"
            "history" -> ui.screen = "history"
            "search_tabs" -> ui.sheet = "tabs"
            "find" -> ui.findOpen = true
            "fullscreen" -> if (fsView != null) exitFullscreen() else return false
            "monitor" -> ui.sheet = "menu"
            "settings" -> ui.screen = "settings"
            else -> return false
        }
        return true
    }
}
