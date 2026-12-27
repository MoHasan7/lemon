package com.mohasan.lemon.ui

import android.text.format.Formatter
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.mohasan.lemon.AdBlock
import com.mohasan.lemon.Browser
import com.mohasan.lemon.BuildConfig
import com.mohasan.lemon.Diagnostics
import com.mohasan.lemon.LemonApp
import com.mohasan.lemon.ProxyState
import com.mohasan.lemon.R
import com.mohasan.lemon.Updater
import com.mohasan.lemon.hostOf

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LemonSheet(onDismiss: () -> Unit, content: @Composable () -> Unit) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = C.surface,
        contentColor = C.text,
        dragHandle = { BottomSheetDefaults.DragHandle(color = C.muted.copy(alpha = 0.4f), width = 36.dp, height = 4.dp) },
    ) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 8.dp)) { content() }
    }
}

@Composable
fun SwitchRow(title: String, sub: String? = null, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable { onChange(!checked) }.padding(horizontal = 18.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, color = C.text, fontSize = 15.sp)
            if (sub != null) Text(sub, color = C.muted, fontSize = 12.sp)
        }
        Switch(
            checked = checked, onCheckedChange = onChange,
            colors = SwitchDefaults.colors(checkedThumbColor = C.onAccent, checkedTrackColor = C.accent, uncheckedTrackColor = C.surface2, uncheckedBorderColor = C.line),
        )
    }
}

@Composable
private fun Tile(icon: ImageVector, label: String, on: Boolean = false, modifier: Modifier, onClick: () -> Unit) {
    Column(
        modifier.clip(R12).clickable(onClick = onClick).padding(vertical = 10.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier.size(44.dp).clip(R12).background(if (on) C.chip else C.surface2).border(1.dp, if (on) C.line else C.hair, R12),
            contentAlignment = Alignment.Center,
        ) { Icon(icon, null, Modifier.size(21.dp), tint = if (on) C.accent else C.text) }
        Spacer(Modifier.height(6.dp))
        Text(label, color = C.muted, fontSize = 11.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
    }
}

// ------------------------------------------------------------------- main menu

class TileSpec(val icon: ImageVector, val label: String, val on: Boolean, val action: () -> Unit)

@Composable
fun MenuSheet(b: Browser, ui: UiState) {
    val ctx = LocalContext.current
    val s = LemonApp.settings
    val t = b.active
    val close = { ui.sheet = null }
    LemonSheet(close) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (s.showUsage.value) Chip(Ic.bolt, stringResource(R.string.ram_mb, ui.ramMb)) { }
            if (t != null) {
                val on = s.blockingActive(AdBlock.site(t.topHost))
                Chip(Ic.shield, if (on) (t.blocked + t.popups).toString() else stringResource(R.string.off), on) { ui.sheet = "shield" }
            }
            Chip(Ic.proxy, if (s.proxyOn.value) (if (s.proxyType.value == "http") "HTTP" else "SOCKS5") else stringResource(R.string.proxy_off), s.proxyOn.value) { ui.sheet = "proxy" }
        }
        Spacer(Modifier.height(6.dp))
        val bookmarked = t != null && LemonApp.store.isBookmarked(t.url)
        val tiles = listOf(
            TileSpec(Ic.plus, stringResource(R.string.new_tab), false) { close(); b.newTab(); ui.editing = true },
            TileSpec(if (bookmarked) Ic.starFilled else Ic.star, stringResource(if (bookmarked) R.string.bookmarked else R.string.add_bookmark), bookmarked) {
                if (t != null) LemonApp.store.toggleBookmark(t.url, t.title)
            },
            TileSpec(Ic.bookmark, stringResource(R.string.bookmarks), false) { close(); ui.screen = "bookmarks" },
            TileSpec(Ic.history, stringResource(R.string.history), false) { close(); ui.screen = "history" },
            TileSpec(Ic.download, stringResource(R.string.downloads), false) { close(); ui.screen = "downloads" },
            TileSpec(Ic.find, stringResource(R.string.find_in_page), false) { close(); ui.findOpen = true },
            TileSpec(Ic.desktop, stringResource(R.string.desktop_site), (t?.desktop == true)) { if (t != null) b.toggleDesktop(t) },
            TileSpec(Ic.share, stringResource(R.string.share), false) { close(); t?.let { shareText(ctx, it.url) } },
            TileSpec(Ic.tabs, stringResource(R.string.tabs), false) { ui.sheet = "tabs" },
            TileSpec(Ic.undo, stringResource(R.string.reopen_closed), false) { close(); b.reopenClosed() },
            TileSpec(Ic.update, stringResource(R.string.check_update), (Updater.state is Updater.S.Available)) { close(); Updater.check(ctx, true) },
            TileSpec(Ic.gear, stringResource(R.string.settings), false) { close(); ui.screen = "settings" },
        )
        tiles.chunked(4).forEach { row ->
            Row(Modifier.fillMaxWidth().padding(horizontal = 10.dp)) {
                row.forEach { sp -> Tile(sp.icon, sp.label, sp.on, Modifier.weight(1f), sp.action) }
                repeat(4 - row.size) { Spacer(Modifier.weight(1f)) }
            }
        }
    }
}

// ------------------------------------------------------------------- tabs

@Composable
fun TabsSheet(b: Browser, ui: UiState) {
    var q by remember { mutableStateOf("") }
    LemonSheet({ ui.sheet = null }) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.n_tabs, b.tabs.size), color = C.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            IconBtn(Ic.undo, stringResource(R.string.reopen_closed), enabled = b.closed.isNotEmpty()) { b.reopenClosed() }
            IconBtn(Ic.trash, stringResource(R.string.close_all)) { b.closeAll(); ui.sheet = null }
            IconBtn(Ic.plus, stringResource(R.string.new_tab)) { ui.sheet = null; b.newTab(); ui.editing = true }
        }
        Row(
            Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth().height(38.dp).clip(R12).background(C.surface2).border(1.dp, C.hair, R12).padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Ic.search, null, Modifier.size(15.dp), tint = C.muted)
            Spacer(Modifier.width(8.dp))
            Box(Modifier.weight(1f)) {
                if (q.isEmpty()) Text(stringResource(R.string.search_tabs), color = C.muted, fontSize = 14.sp)
                BasicTextField(q, { q = it }, singleLine = true, textStyle = TextStyle(color = C.text, fontSize = 14.sp), cursorBrush = SolidColor(C.accent), modifier = Modifier.fillMaxWidth())
            }
        }
        val list = b.tabs.filter { q.isBlank() || it.label.contains(q, true) || it.url.contains(q, true) }
        LazyColumn(Modifier.heightIn(max = 520.dp)) {
            items(list, key = { it.id }) { t ->
                val active = t.id == b.activeId
                Row(
                    Modifier.padding(horizontal = 10.dp, vertical = 2.dp).fillMaxWidth().clip(R12)
                        .background(if (active) C.chip else C.surface)
                        .clickable { b.select(t); ui.sheet = null }
                        .padding(start = 12.dp, top = 8.dp, bottom = 8.dp, end = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Favicon(t, 18)
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(t.label, color = C.text, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(hostOf(t.url).removePrefix("www."), color = C.muted, fontSize = 11.5.sp, maxLines = 1)
                    }
                    if (t.pinned) Icon(Ic.pin, null, Modifier.size(14.dp), tint = C.accent)
                    if (t.muted) Icon(Ic.mute, null, Modifier.padding(start = 6.dp).size(14.dp), tint = C.muted)
                    IconBtn(Ic.close, stringResource(R.string.close_tab), size = 36, iconSize = 15, tint = C.muted) { b.close(t) }
                }
            }
        }
    }
}

// ------------------------------------------------------------------- ad blocking

@Composable
fun ShieldSheet(b: Browser, ui: UiState) {
    val s = LemonApp.settings
    val t = b.active ?: return
    val site = AdBlock.site(t.topHost)
    LemonSheet({ ui.sheet = null }) {
        Row(Modifier.padding(horizontal = 18.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Ic.shield, null, Modifier.size(22.dp), tint = C.accent)
            Spacer(Modifier.width(10.dp))
            Column {
                Text(stringResource(R.string.ad_blocking), color = C.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
                Text(site.ifBlank { "—" }, color = C.muted, fontSize = 12.sp)
            }
        }
        Row(Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Stat(t.blocked.toString(), stringResource(R.string.blocked_requests), Modifier.weight(1f))
            Stat(t.popups.toString(), stringResource(R.string.blocked_popups), Modifier.weight(1f))
        }
        if (site.isNotBlank()) {
            SwitchRow(stringResource(R.string.block_on_site), null, site !in s.offSites()) { on ->
                s.setSiteOff(site, !on)
                b.refreshScripts()
                t.webView?.reload()
            }
        }
        SwitchRow(stringResource(R.string.ad_blocking_everywhere), stringResource(R.string.rules_count, AdBlock.status), s.adblockOn.value) {
            s.adblockOn.value = it
            b.refreshScripts()
        }
        val paused = s.adblockPausedUntil.value > System.currentTimeMillis()
        Row(Modifier.padding(horizontal = 16.dp, vertical = 6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (paused) {
                Chip(Ic.check, stringResource(R.string.resume)) { s.adblockPausedUntil.value = 0; t.webView?.reload() }
            } else {
                Chip(null, stringResource(R.string.pause_15)) { s.adblockPausedUntil.value = System.currentTimeMillis() + 15 * 60_000; t.webView?.reload() }
                Chip(null, stringResource(R.string.pause_60)) { s.adblockPausedUntil.value = System.currentTimeMillis() + 60 * 60_000; t.webView?.reload() }
            }
        }
    }
}

@Composable
private fun Stat(value: String, label: String, modifier: Modifier) {
    Column(modifier.clip(R12).background(C.surface2).border(1.dp, C.hair, R12).padding(12.dp)) {
        Text(value, color = C.accent, fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
        Text(label, color = C.muted, fontSize = 12.sp)
    }
}

// ------------------------------------------------------------------- proxy

@Composable
fun ProxySheet(ui: UiState) {
    val s = LemonApp.settings
    val ctx = LocalContext.current
    var host by remember { mutableStateOf(s.proxyHost.value) }
    var port by remember { mutableStateOf(s.proxyPort.value.toString()) }
    LemonSheet({ ui.sheet = null }) {
        Row(Modifier.padding(horizontal = 18.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Ic.proxy, null, Modifier.size(22.dp), tint = C.accent)
            Spacer(Modifier.width(10.dp))
            Column {
                Text(stringResource(R.string.proxy), color = C.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
                Text(ProxyState.applied, color = C.muted, fontSize = 12.sp)
            }
        }
        Spacer(Modifier.height(6.dp))
        SwitchRow(stringResource(R.string.proxy_use), stringResource(R.string.proxy_sub), s.proxyOn.value) {
            s.proxyHost.value = host.trim().ifBlank { "127.0.0.1" }
            port.toIntOrNull()?.takeIf { p -> p in 1..65535 }?.let { p -> s.proxyPort.value = p }
            s.proxyOn.value = it
            LemonApp.applyProxy()
        }
        Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Chip(null, "SOCKS5", s.proxyType.value == "socks5") { s.proxyType.value = "socks5"; LemonApp.applyProxy() }
            Chip(null, "HTTP", s.proxyType.value == "http") { s.proxyType.value = "http"; LemonApp.applyProxy() }
        }
        Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Field(stringResource(R.string.proxy_host), host, Modifier.weight(2f), KeyboardType.Uri) { host = it }
            Field(stringResource(R.string.proxy_port), port, Modifier.weight(1f), KeyboardType.Number) { port = it.filter { c -> c.isDigit() }.take(5) }
        }
        TextButton(
            onClick = {
                s.proxyHost.value = host.trim().ifBlank { "127.0.0.1" }
                port.toIntOrNull()?.takeIf { it in 1..65535 }?.let { s.proxyPort.value = it }
                LemonApp.applyProxy()
                ui.toast(ctx.getString(R.string.proxy_applied))
                ui.sheet = null
            },
            modifier = Modifier.padding(horizontal = 8.dp),
        ) { Text(stringResource(R.string.apply), color = C.accent) }
        Text(stringResource(R.string.proxy_tip), color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 18.dp))
    }
}

@Composable
fun Field(label: String, value: String, modifier: Modifier, type: KeyboardType = KeyboardType.Text, onChange: (String) -> Unit) {
    Column(modifier) {
        Text(label, color = C.muted, fontSize = 11.5.sp)
        Spacer(Modifier.height(3.dp))
        BasicTextField(
            value, onChange, singleLine = true,
            textStyle = TextStyle(color = C.text, fontSize = 15.sp),
            cursorBrush = SolidColor(C.accent),
            keyboardOptions = KeyboardOptions(keyboardType = type),
            modifier = Modifier.fillMaxWidth().clip(R12).background(C.surface2).border(1.dp, C.hair, R12).padding(horizontal = 12.dp, vertical = 10.dp),
        )
    }
}

// ------------------------------------------------------------------- link long-press

@Composable
fun LinkSheet(b: Browser, ui: UiState) {
    val target = ui.linkMenu ?: return
    val ctx = LocalContext.current
    val tab = b.tabs.firstOrNull { it.id == target.tabId }
    val close = { ui.linkMenu = null }
    LemonSheet(close) {
        Text(
            target.link ?: target.image ?: "", color = C.muted, fontSize = 12.sp, maxLines = 2, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(horizontal = 18.dp, vertical = 4.dp),
        )
        val link = target.link
        if (link != null) {
            LinkRow(close, Ic.plus, R.string.open_new_tab) { b.newTab(link, true, tab) }
            LinkRow(close, Ic.tabs, R.string.open_background) { b.newTab(link, false, tab); ui.toast(ctx.getString(R.string.opened_background)) }
            LinkRow(close, Ic.link, R.string.copy_link) { copyText(ctx, link); ui.toast(ctx.getString(R.string.copied)) }
            LinkRow(close, Ic.share, R.string.share_link) { shareText(ctx, link) }
            LinkRow(close, Ic.star, R.string.add_bookmark) { if (!LemonApp.store.isBookmarked(link)) LemonApp.store.toggleBookmark(link, ""); ui.toast(ctx.getString(R.string.bookmarked)) }
        }
        val img = target.image
        if (img != null && img.startsWith("http")) {
            LinkRow(close, Ic.image, R.string.open_image) { b.newTab(img, true, tab) }
            LinkRow(close, Ic.download, R.string.download_image) {
                val msg = com.mohasan.lemon.Downloads.start(ctx, img, b.mobileUa, null, null, tab?.url)
                if (msg != null) ui.toast(msg)
            }
        }
    }
}

@Composable
private fun LinkRow(close: () -> Unit, icon: ImageVector, label: Int, action: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable { close(); action() }.padding(horizontal = 18.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, Modifier.size(19.dp), tint = C.text)
        Spacer(Modifier.width(14.dp))
        Text(stringResource(label), color = C.text, fontSize = 15.sp)
    }
}

// ------------------------------------------------------------------- update dialog

@Composable
fun UpdateDialog() {
    if (!Updater.dialog) return
    val ctx = LocalContext.current
    val st = Updater.state
    val dismiss = { Updater.dialog = false }
    AlertDialog(
        onDismissRequest = dismiss,
        containerColor = C.surface,
        titleContentColor = C.text,
        textContentColor = C.text,
        title = {
            Text(
                when (st) {
                    is Updater.S.Available, is Updater.S.Downloading, is Updater.S.Installing -> stringResource(R.string.update_title)
                    else -> stringResource(R.string.check_update)
                }, fontWeight = FontWeight.SemiBold,
            )
        },
        text = {
            Column(Modifier.heightIn(max = 380.dp).verticalScroll(rememberScrollState())) {
                when (st) {
                    is Updater.S.Idle, is Updater.S.Checking -> {
                        Text(stringResource(R.string.update_checking), color = C.muted)
                        Spacer(Modifier.height(10.dp))
                        LinearProgressIndicator(Modifier.fillMaxWidth(), color = C.accent, trackColor = C.surface2)
                    }
                    is Updater.S.UpToDate -> Text(stringResource(R.string.update_none, BuildConfig.VERSION_NAME, BuildConfig.VERSION_CODE), color = C.muted)
                    is Updater.S.Failed -> Text(stringResource(R.string.update_failed, st.msg), color = C.berry)
                    is Updater.S.Available -> {
                        Text(stringResource(R.string.update_line, st.info.version, st.info.code, BuildConfig.VERSION_NAME), color = C.text)
                        Text(stringResource(R.string.update_size, Formatter.formatShortFileSize(ctx, st.info.size)), color = C.accent, fontSize = 13.sp)
                        Spacer(Modifier.height(10.dp))
                        Text(st.info.notes.take(3000), color = C.muted, fontSize = 13.sp)
                    }
                    is Updater.S.Downloading -> {
                        val frac = if (st.total > 0) st.done.toFloat() / st.total else 0f
                        Text(
                            stringResource(R.string.update_downloading, Formatter.formatShortFileSize(ctx, st.done), Formatter.formatShortFileSize(ctx, st.total)),
                            color = C.muted,
                        )
                        Spacer(Modifier.height(10.dp))
                        LinearProgressIndicator(progress = { frac }, modifier = Modifier.fillMaxWidth(), color = C.accent, trackColor = C.surface2)
                    }
                    is Updater.S.Installing -> {
                        Text(st.msg, color = C.muted)
                        Spacer(Modifier.height(10.dp))
                        LinearProgressIndicator(Modifier.fillMaxWidth(), color = C.accent, trackColor = C.surface2)
                    }
                }
            }
        },
        confirmButton = {
            when (st) {
                is Updater.S.Available -> TextButton(onClick = { Updater.download(ctx, st.info) }) { Text(stringResource(R.string.update_now), color = C.accent) }
                is Updater.S.Failed, is Updater.S.UpToDate -> TextButton(onClick = { Updater.check(ctx, true) }) { Text(stringResource(R.string.check_again), color = C.accent) }
                else -> {}
            }
        },
        dismissButton = {
            when (st) {
                is Updater.S.Available -> TextButton(onClick = { Updater.skip(st.info) }) { Text(stringResource(R.string.later), color = C.muted) }
                else -> TextButton(onClick = dismiss) { Text(stringResource(R.string.close), color = C.muted) }
            }
        },
    )
}

fun shareDiagnostics(ctx: android.content.Context, b: Browser?) = Diagnostics.share(ctx, b)
