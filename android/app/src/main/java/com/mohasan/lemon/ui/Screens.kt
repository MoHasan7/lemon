package com.mohasan.lemon.ui

import android.app.LocaleManager
import android.os.Build
import android.os.LocaleList
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import android.webkit.CookieManager
import android.webkit.WebStorage
import com.mohasan.lemon.AdBlock
import com.mohasan.lemon.Browser
import com.mohasan.lemon.BuildConfig
import com.mohasan.lemon.Downloads
import com.mohasan.lemon.ENGINES
import com.mohasan.lemon.Keys
import com.mohasan.lemon.LemonApp
import com.mohasan.lemon.R
import com.mohasan.lemon.Updater
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun ScreenFrame(title: String, onBack: () -> Unit, actions: @Composable () -> Unit = {}, content: LazyListScope.() -> Unit) {
    BackHandler(onBack = onBack)
    Column(Modifier.fillMaxSize().background(C.bg).statusBarsPadding().navigationBarsPadding().imePadding()) {
        Row(Modifier.fillMaxWidth().height(54.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconBtn(Ic.back, stringResource(R.string.back), onClick = onBack)
            Text(title, color = C.text, fontSize = 19.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f).padding(start = 4.dp))
            actions()
        }
        LazyColumn(Modifier.fillMaxSize(), content = content)
    }
}

@Composable
fun Section(text: String) {
    Text(text, color = C.accent, fontSize = 12.5.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 18.dp, top = 18.dp, bottom = 4.dp))
}

@Composable
fun ItemRow(icon: ImageVector?, title: String, sub: String? = null, trailing: @Composable () -> Unit = {}, onClick: (() -> Unit)?) {
    Row(
        Modifier.fillMaxWidth().then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier).padding(horizontal = 18.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(icon, null, Modifier.size(19.dp), tint = C.muted)
            Spacer(Modifier.width(14.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(title, color = C.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (sub != null) Text(sub, color = C.muted, fontSize = 12.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        trailing()
    }
}

// ------------------------------------------------------------------- settings

@Composable
fun SettingsScreen(b: Browser, ui: UiState) {
    val s = LemonApp.settings
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var confirmClear by remember { mutableStateOf(false) }
    ScreenFrame(stringResource(R.string.settings), { ui.screen = null }) {
        item { Section(stringResource(R.string.search_engine)) }
        items(ENGINES) { e ->
            ItemRow(null, e.name, e.home, trailing = {
                if (s.searchUrl.value == e.search) Icon(Ic.check, null, Modifier.size(18.dp), tint = C.accent)
            }) { s.searchUrl.value = e.search }
        }
        item {
            Section(stringResource(R.string.tabs))
            SwitchRow(stringResource(R.string.switch_to_new_tabs), stringResource(R.string.switch_to_new_tabs_sub), s.switchToNewTabs.value) { s.switchToNewTabs.value = it }
            SwitchRow(stringResource(R.string.desktop_default), null, s.desktopByDefault.value) { s.desktopByDefault.value = it }
            SwitchRow(stringResource(R.string.show_usage), stringResource(R.string.show_usage_sub), s.showUsage.value) { s.showUsage.value = it }
        }
        item {
            Section(stringResource(R.string.ad_blocking))
            SwitchRow(stringResource(R.string.ad_blocking_everywhere), stringResource(R.string.rules_count, AdBlock.status), s.adblockOn.value) {
                s.adblockOn.value = it
                b.refreshScripts()
            }
            SwitchRow(stringResource(R.string.popup_guard), stringResource(R.string.popup_guard_sub), s.popupGuard.value) {
                s.popupGuard.value = it
                b.refreshScripts()
            }
            val upd = s.listsUpdated.value
            ItemRow(
                Ic.reload, stringResource(R.string.update_lists),
                if (AdBlock.busy) stringResource(R.string.updating) else stringResource(R.string.lists_updated, DateUtils.getRelativeTimeSpanString(upd).toString()),
            ) {
                if (!AdBlock.busy) scope.launch {
                    val ok = withContext(Dispatchers.IO) { AdBlock.updateLists(ctx) }
                    ui.toast(ctx.getString(if (ok) R.string.lists_ok else R.string.lists_failed))
                }
            }
            if (AdBlock.busy) LinearProgressIndicator(Modifier.fillMaxWidth().padding(horizontal = 18.dp), color = C.accent, trackColor = C.surface2)
            val learned = s.autoBlock.value.lines().count { it.contains('|') }
            if (learned > 0) {
                ItemRow(Ic.shield, stringResource(R.string.learned_sources), stringResource(R.string.learned_sources_sub, learned)) {
                    AdBlock.clearLearned()
                    b.refreshScripts()
                    ui.toast(ctx.getString(R.string.learned_cleared))
                }
            }
            val off = s.offSites()
            if (off.isNotEmpty()) {
                Text(stringResource(R.string.allowed_sites), color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(start = 18.dp, top = 8.dp))
            }
        }
        items(s.offSites().sorted()) { site ->
            ItemRow(Ic.globe, site, null, trailing = {
                IconBtn(Ic.close, null, size = 34, iconSize = 14, tint = C.muted) { s.setSiteOff(site, false); b.refreshScripts() }
            }, onClick = null)
        }
        item {
            Section(stringResource(R.string.proxy))
            ItemRow(
                Ic.proxy, stringResource(R.string.proxy),
                if (s.proxyOn.value) "${if (s.proxyType.value == "http") "HTTP" else "SOCKS5"} ${s.proxyHost.value}:${s.proxyPort.value}" else stringResource(R.string.proxy_off),
            ) { ui.sheet = "proxy" }
        }
        item {
            Section(stringResource(R.string.general))
            ItemRow(Ic.keyboard, stringResource(R.string.shortcuts), stringResource(R.string.shortcuts_sub)) { ui.screen = "shortcuts" }
            if (Build.VERSION.SDK_INT >= 33) {
                val lm = ctx.getSystemService(LocaleManager::class.java)
                val cur = lm.applicationLocales.toLanguageTags()
                ItemRow(Ic.globe, stringResource(R.string.language), when {
                    cur.startsWith("fa") -> "فارسی"
                    cur.startsWith("en") -> "English"
                    else -> stringResource(R.string.language_system)
                }) {
                    val next = when {
                        cur.isEmpty() -> "fa"
                        cur.startsWith("fa") -> "en"
                        else -> ""
                    }
                    lm.applicationLocales = if (next.isEmpty()) LocaleList.getEmptyLocaleList() else LocaleList.forLanguageTags(next)
                }
            }
            ItemRow(Ic.trash, stringResource(R.string.clear_data), stringResource(R.string.clear_data_sub)) { confirmClear = true }
        }
        item {
            Section(stringResource(R.string.updates))
            SwitchRow(stringResource(R.string.auto_update), stringResource(R.string.auto_update_sub), s.autoUpdate.value) { s.autoUpdate.value = it }
            ItemRow(Ic.update, stringResource(R.string.check_update), stringResource(R.string.version_line, BuildConfig.VERSION_NAME, BuildConfig.VERSION_CODE)) {
                Updater.check(ctx, true)
            }
            Section(stringResource(R.string.help))
            ItemRow(Ic.monitor, stringResource(R.string.diag_send), stringResource(R.string.diag_sub)) { shareDiagnostics(ctx, b) }
            Spacer(Modifier.height(30.dp))
        }
    }
    if (confirmClear) {
        AlertDialog(
            onDismissRequest = { confirmClear = false },
            containerColor = C.surface,
            title = { Text(stringResource(R.string.clear_data), color = C.text) },
            text = { Text(stringResource(R.string.clear_data_confirm), color = C.muted) },
            confirmButton = {
                TextButton(onClick = {
                    confirmClear = false
                    LemonApp.store.clearHistory()
                    CookieManager.getInstance().removeAllCookies(null)
                    WebStorage.getInstance().deleteAllData()
                    b.tabs.forEach { it.webView?.clearCache(true) }
                    b.active?.webView?.clearCache(true)
                    ui.toast(ctx.getString(R.string.cleared))
                }) { Text(stringResource(R.string.clear), color = C.berry) }
            },
            dismissButton = { TextButton(onClick = { confirmClear = false }) { Text(stringResource(R.string.cancel), color = C.muted) } },
        )
    }
}

// ------------------------------------------------------------------- bookmarks / history

@Composable
private fun SearchBox(q: String, onChange: (String) -> Unit) {
    Row(
        Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth().height(40.dp).clip(R12).background(C.surface).border(1.dp, C.hair, R12).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Ic.search, null, Modifier.size(15.dp), tint = C.muted)
        Spacer(Modifier.width(8.dp))
        Box(Modifier.weight(1f)) {
            if (q.isEmpty()) Text(stringResource(R.string.search), color = C.muted, fontSize = 14.sp)
            BasicTextField(q, onChange, singleLine = true, textStyle = TextStyle(color = C.text, fontSize = 14.sp), cursorBrush = SolidColor(C.accent), modifier = Modifier.fillMaxWidth())
        }
    }
}

@Composable
fun BookmarksScreen(b: Browser, ui: UiState) {
    var q by remember { mutableStateOf("") }
    val store = LemonApp.store
    ScreenFrame(stringResource(R.string.bookmarks), { ui.screen = null }) {
        item { SearchBox(q) { q = it } }
        val list = store.bookmarks.filter { q.isBlank() || it.title.contains(q, true) || it.url.contains(q, true) }
        if (list.isEmpty()) item { Text(stringResource(R.string.nothing_here), color = C.muted, modifier = Modifier.padding(18.dp)) }
        items(list, key = { "b" + it.url }) { bm ->
            ItemRow(Ic.star, bm.title, bm.url, trailing = {
                IconBtn(Ic.trash, null, size = 34, iconSize = 15, tint = C.muted) { store.removeBookmark(bm) }
            }) { ui.screen = null; b.newTab(bm.url) }
        }
    }
}

@Composable
fun HistoryScreen(b: Browser, ui: UiState) {
    var q by remember { mutableStateOf("") }
    val store = LemonApp.store
    var confirm by remember { mutableStateOf(false) }
    ScreenFrame(stringResource(R.string.history), { ui.screen = null }, actions = {
        IconBtn(Ic.trash, stringResource(R.string.clear_history)) { confirm = true }
    }) {
        item { SearchBox(q) { q = it } }
        val list = store.history.filter { q.isBlank() || it.title.contains(q, true) || it.url.contains(q, true) }.take(500)
        if (list.isEmpty()) item { Text(stringResource(R.string.nothing_here), color = C.muted, modifier = Modifier.padding(18.dp)) }
        items(list) { v ->
            ItemRow(null, v.title.ifBlank { v.url }, "${DateUtils.getRelativeTimeSpanString(v.time)} · ${v.url}", trailing = {
                IconBtn(Ic.close, null, size = 34, iconSize = 14, tint = C.muted) { store.removeVisit(v) }
            }) { ui.screen = null; b.go(v.url) }
        }
    }
    if (confirm) {
        AlertDialog(
            onDismissRequest = { confirm = false },
            containerColor = C.surface,
            title = { Text(stringResource(R.string.clear_history), color = C.text) },
            confirmButton = { TextButton(onClick = { confirm = false; store.clearHistory() }) { Text(stringResource(R.string.clear), color = C.berry) } },
            dismissButton = { TextButton(onClick = { confirm = false }) { Text(stringResource(R.string.cancel), color = C.muted) } },
        )
    }
}

@Composable
fun DownloadsScreen(ui: UiState) {
    val ctx = LocalContext.current
    ScreenFrame(stringResource(R.string.downloads), { ui.screen = null }, actions = {
        IconBtn(Ic.external, stringResource(R.string.system_downloads)) { Downloads.openSystemList(ctx) }
    }) {
        if (Downloads.items.isEmpty()) item { Text(stringResource(R.string.no_downloads), color = C.muted, modifier = Modifier.padding(18.dp)) }
        items(Downloads.items, key = { it.id }) { d ->
            val sub = when (d.state) {
                "running" -> if (d.total > 0) "${Formatter.formatShortFileSize(ctx, d.done)} / ${Formatter.formatShortFileSize(ctx, d.total)}" else Formatter.formatShortFileSize(ctx, d.done)
                "done" -> Formatter.formatShortFileSize(ctx, d.total)
                "system" -> stringResource(R.string.download_system)
                else -> stringResource(R.string.download_failed, d.error)
            }
            Column {
                ItemRow(Ic.download, d.name, sub, trailing = {
                    if (d.state == "running") IconBtn(Ic.close, null, size = 34, iconSize = 14, tint = C.muted) { Downloads.cancel(d) }
                }) {
                    if (d.state == "done") Downloads.open(ctx, d) else if (d.state == "system") Downloads.openSystemList(ctx)
                }
                if (d.state == "running") {
                    val f = if (d.total > 0) d.done.toFloat() / d.total else 0f
                    LinearProgressIndicator(progress = { f }, modifier = Modifier.fillMaxWidth().padding(horizontal = 18.dp), color = C.accent, trackColor = C.surface2)
                }
            }
        }
    }
}

// ------------------------------------------------------------------- shortcuts

@Composable
fun ShortcutsScreen(ui: UiState) {
    val s = LemonApp.settings
    val user = s.hotkeyMap()
    var editing by remember { mutableStateOf<String?>(null) }
    var text by remember { mutableStateOf("") }
    ScreenFrame(stringResource(R.string.shortcuts), { ui.screen = "settings" }) {
        item { Text(stringResource(R.string.shortcuts_help), color = C.muted, fontSize = 12.5.sp, modifier = Modifier.padding(horizontal = 18.dp, vertical = 6.dp)) }
        items(Keys.ACTIONS) { (id, label, def) ->
            val cur = user[id] ?: def
            ItemRow(null, stringResource(label), cur.ifBlank { "—" } + if (user.containsKey(id)) " •" else "") {
                editing = id
                text = cur
            }
        }
    }
    val id = editing
    if (id != null) {
        val def = Keys.ACTIONS.first { it.first == id }.third
        AlertDialog(
            onDismissRequest = { editing = null },
            containerColor = C.surface,
            title = { Text(stringResource(Keys.ACTIONS.first { it.first == id }.second), color = C.text) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(stringResource(R.string.shortcut_format), color = C.muted, fontSize = 12.sp)
                    Field(stringResource(R.string.shortcut), text, Modifier.fillMaxWidth()) { text = it }
                    Text(stringResource(R.string.default_is, def.ifBlank { "—" }), color = C.muted, fontSize = 12.sp)
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    val v = Keys.split(text).joinToString(", ")
                    s.setHotkey(id, if (v == def) null else v)
                    editing = null
                }) { Text(stringResource(R.string.save), color = C.accent) }
            },
            dismissButton = {
                TextButton(onClick = { s.setHotkey(id, null); editing = null }) { Text(stringResource(R.string.reset), color = C.muted) }
            },
        )
    }
}
