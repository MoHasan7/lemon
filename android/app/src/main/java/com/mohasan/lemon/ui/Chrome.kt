package com.mohasan.lemon.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.mohasan.lemon.AdBlock
import com.mohasan.lemon.Browser
import com.mohasan.lemon.LemonApp
import com.mohasan.lemon.R
import com.mohasan.lemon.Tab
import com.mohasan.lemon.hostOf
import kotlin.math.abs

fun copyText(ctx: Context, s: String) {
    (ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText("link", s))
}

fun shareText(ctx: Context, s: String) {
    ctx.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, s), null))
}

@Composable
fun IconBtn(icon: ImageVector, desc: String?, enabled: Boolean = true, tint: Color = C.text, size: Int = 40, iconSize: Int = 21, onClick: () -> Unit) {
    Box(
        Modifier.size(size.dp).clip(CircleShape).clickable(enabled = enabled, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, desc, Modifier.size(iconSize.dp).alpha(if (enabled) 1f else 0.3f), tint = tint)
    }
}

@Composable
fun Favicon(t: Tab, size: Int = 16) {
    val b = t.favicon
    if (b != null) {
        Image(b.asImageBitmap(), null, Modifier.size(size.dp).clip(RoundedCorner4))
    } else {
        Icon(Ic.globe, null, Modifier.size(size.dp), tint = C.muted)
    }
}

private val RoundedCorner4 = androidx.compose.foundation.shape.RoundedCornerShape(4.dp)

/** A small pill chip like the ones beside the address bar on Windows. */
@Composable
fun Chip(icon: ImageVector?, text: String, on: Boolean = true, onClick: () -> Unit) {
    Row(
        Modifier.height(26.dp).clip(Pill).background(if (on) C.chip else C.surface2).border(1.dp, if (on) C.line else C.hair, Pill)
            .clickable(onClick = onClick).padding(horizontal = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(icon, null, Modifier.size(13.dp), tint = if (on) C.accent else C.muted)
            Spacer(Modifier.width(4.dp))
        }
        Text(text, color = if (on) C.accent else C.muted, fontSize = 11.5.sp, fontWeight = FontWeight.Medium, maxLines = 1)
    }
}

// ------------------------------------------------------------------- bottom chrome

@Composable
fun BottomChrome(b: Browser, ui: UiState) {
    val t = b.active
    val s = LemonApp.settings
    Column(
        Modifier.fillMaxWidth().background(C.bar)
            .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime)),
    ) {
        // progress: a 2 dp lime line on the top edge of the chrome
        val p = if (t != null && t.loading) t.progress / 100f else 0f
        val anim by animateFloatAsState(p, label = "progress")
        Box(Modifier.fillMaxWidth().height(2.dp).background(C.hair)) {
            if (t != null && t.loading) Box(Modifier.fillMaxWidth(anim.coerceIn(0.05f, 1f)).height(2.dp).background(C.accent))
        }
        if (ui.editing) {
            AddressEditor(b, ui)
        } else {
            TabStrip(b, ui)
            Row(
                Modifier.fillMaxWidth().height(50.dp).padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconBtn(Ic.back, stringResource(R.string.back), enabled = t?.canBack == true) { b.back() }
                IconBtn(Ic.forward, stringResource(R.string.forward), enabled = t?.canFwd == true) { b.forward() }
                AddressPill(b, ui, t, Modifier.weight(1f))
                TabsButton(b.tabs.size) { ui.sheet = "tabs" }
                IconBtn(Ic.more, stringResource(R.string.menu)) { ui.sheet = "menu" }
            }
        }
    }
}

@Composable
private fun TabsButton(n: Int, onClick: () -> Unit) {
    Box(Modifier.size(40.dp).clip(CircleShape).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        Box(
            Modifier.size(22.dp).border(1.6.dp, C.text, androidx.compose.foundation.shape.RoundedCornerShape(6.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Text(if (n > 99) "∞" else n.toString(), color = C.text, fontSize = 10.5.sp, fontWeight = FontWeight.SemiBold)
        }
    }
}

@Composable
private fun AddressPill(b: Browser, ui: UiState, t: Tab?, modifier: Modifier) {
    val s = LemonApp.settings
    val url = t?.url ?: ""
    val host = hostOf(url).removePrefix("www.")
    var drag by remember { mutableStateOf(0f) }
    val rtl = androidx.compose.ui.platform.LocalLayoutDirection.current == androidx.compose.ui.unit.LayoutDirection.Rtl
    Row(
        modifier.padding(horizontal = 4.dp).height(38.dp).clip(R12).background(C.surface).border(1.dp, C.hair, R12)
            .clickable { ui.editing = true }
            // swipe along the address bar to move between tabs
            .pointerInput(b.tabs.size) {
                detectHorizontalDragGestures(
                    onDragStart = { drag = 0f },
                    onDragEnd = {
                        val i = b.tabs.indexOfFirst { it.id == b.activeId }
                        if (abs(drag) > 80 && i >= 0) {
                            val dir = if ((drag < 0) != rtl) 1 else -1
                            b.tabs.getOrNull(i + dir)?.let { b.select(it) }
                        }
                    },
                ) { _, d -> drag += d }
            }
            .padding(start = 6.dp, end = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (s.proxyOn.value) {
            Box(
                Modifier.clip(Pill).background(C.chip).clickable { ui.sheet = "proxy" }.padding(horizontal = 6.dp, vertical = 3.dp),
            ) {
                Text(if (s.proxyType.value == "http") "HTTP" else "S5", color = C.accent, fontSize = 10.sp, fontWeight = FontWeight.Bold)
            }
            Spacer(Modifier.width(5.dp))
        } else if (url.startsWith("https://")) {
            Icon(Ic.lock, null, Modifier.size(13.dp), tint = C.muted)
            Spacer(Modifier.width(5.dp))
        }
        Text(
            host.ifBlank { t?.label ?: "" }.ifBlank { stringResource(R.string.search_or_address) },
            Modifier.weight(1f),
            color = if (host.isBlank()) C.muted else C.text,
            fontSize = 14.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (t != null) {
            val active = s.blockingActive(AdBlock.site(t.topHost))
            Row(
                Modifier.clip(Pill).clickable { ui.sheet = "shield" }.padding(horizontal = 6.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Ic.shield, stringResource(R.string.ad_blocking), Modifier.size(15.dp), tint = if (active) C.accent else C.muted)
                val n = t.blocked + t.popups
                if (active && n > 0) {
                    Spacer(Modifier.width(3.dp))
                    Text(if (n > 999) "999+" else n.toString(), color = C.accent, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                }
            }
            IconBtn(if (t.loading) Ic.close else Ic.reload, stringResource(R.string.reload), size = 32, iconSize = 17, tint = C.muted) { b.reload() }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun TabStrip(b: Browser, ui: UiState) {
    val state = rememberLazyListState()
    val idx = b.tabs.indexOfFirst { it.id == b.activeId }
    LaunchedEffect(b.activeId, b.tabs.size) {
        if (idx >= 0) {
            val vis = state.layoutInfo.visibleItemsInfo
            val shown = vis.any { it.index == idx && it.offset >= 0 && it.offset + it.size <= state.layoutInfo.viewportEndOffset }
            if (!shown) state.animateScrollToItem(idx)
        }
    }
    Row(Modifier.fillMaxWidth().height(38.dp).padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        LazyRow(
            Modifier.weight(1f),
            state = state,
            contentPadding = PaddingValues(start = 8.dp, end = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            itemsIndexed(b.tabs, key = { _, t -> t.id }) { _, t ->
                Box(Modifier.animateItem()) { TabPill(b, ui, t) }
            }
        }
        // the + stays outside the scrolling strip, so it is always reachable
        Box(
            Modifier.padding(end = 8.dp).size(30.dp).clip(R12).background(C.surface).border(1.dp, C.hair, R12)
                .clickable { b.newTab(); ui.editing = true },
            contentAlignment = Alignment.Center,
        ) { Icon(Ic.plus, stringResource(R.string.new_tab), Modifier.size(17.dp), tint = C.text) }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TabPill(b: Browser, ui: UiState, t: Tab) {
    val active = t.id == b.activeId
    val ctx = LocalContext.current
    var appeared by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { appeared = true }
    val sc by animateFloatAsState(if (appeared) 1f else 0.6f, spring(dampingRatio = 0.55f, stiffness = Spring.StiffnessMediumLow), label = "tabin")
    Box {
        Row(
            Modifier.scale(sc).height(30.dp).clip(Pill)
                .background(if (active) C.chip else C.surface)
                .border(1.dp, if (active) C.accent.copy(alpha = 0.55f) else C.hair, Pill)
                .combinedClickable(onClick = { b.select(t) }, onLongClick = { ui.tabMenuFor = t.id })
                .padding(start = if (t.pinned) 7.dp else 8.dp, end = if (t.pinned) 7.dp else if (active) 2.dp else 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Favicon(t, 15)
            if (!t.pinned) {
                Spacer(Modifier.width(6.dp))
                Text(
                    t.label, Modifier.widthIn(max = 116.dp), color = if (active) C.text else C.muted,
                    fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                if (t.muted) Icon(Ic.mute, null, Modifier.padding(start = 4.dp).size(12.dp), tint = C.muted)
                if (active) {
                    Box(Modifier.size(26.dp).clip(CircleShape).clickable { b.close(t) }, contentAlignment = Alignment.Center) {
                        Icon(Ic.close, stringResource(R.string.close_tab), Modifier.size(12.dp), tint = C.muted)
                    }
                }
            }
        }
        TabMenu(b, ui, t, ctx)
    }
}

/** The tab menu: the same entries as the right-click menu on Windows. */
@Composable
fun TabMenu(b: Browser, ui: UiState, t: Tab, ctx: Context) {
    val store = LemonApp.store
    DropdownMenu(expanded = ui.tabMenuFor == t.id, onDismissRequest = { ui.tabMenuFor = null }) {
        val item: @Composable (ImageVector, Int, Boolean, () -> Unit) -> Unit = { icon, label, enabled, action ->
            MenuItem(icon, label, enabled) {
                ui.tabMenuFor = null
                action()
            }
        }
        val i = b.tabs.indexOf(t)
        item(Ic.plus, R.string.new_tab_right, true) { b.newTab(null, true, t); ui.editing = true }
        item(Ic.reload, R.string.reload, true) { t.webView?.reload() ?: b.select(t) }
        item(Ic.dup, R.string.duplicate, true) { b.duplicate(t) }
        item(Ic.pin, if (t.pinned) R.string.unpin else R.string.pin, true) { b.togglePin(t) }
        item(if (t.muted) Ic.sound else Ic.mute, if (t.muted) R.string.unmute_site else R.string.mute_site, true) { b.toggleMute(t) }
        HorizontalDivider(color = C.hair)
        item(Ic.close, R.string.close_tab, true) { b.close(t) }
        item(Ic.others, R.string.close_others, b.tabs.size > 1) { b.closeOthers(t) }
        item(Ic.right, R.string.close_right, i < b.tabs.size - 1) { b.closeRight(t) }
        item(Ic.left, R.string.close_left, i > 0) { b.closeLeft(t) }
        item(Ic.undo, R.string.reopen_closed, b.closed.isNotEmpty()) { b.reopenClosed() }
        HorizontalDivider(color = C.hair)
        item(Ic.link, R.string.copy_link, true) { copyText(ctx, t.url); ui.toast(ctx.getString(R.string.copied)) }
        item(Ic.star, if (store.isBookmarked(t.url)) R.string.remove_bookmark else R.string.add_bookmark, true) {
            val on = store.toggleBookmark(t.url, t.title)
            ui.toast(ctx.getString(if (on) R.string.bookmarked else R.string.bookmark_removed))
        }
    }
}

@Composable
fun MenuItem(icon: ImageVector, label: Int, enabled: Boolean = true, onClick: () -> Unit) {
    DropdownMenuItem(
        text = { Text(stringResource(label), fontSize = 14.sp) },
        leadingIcon = { Icon(icon, null, Modifier.size(18.dp)) },
        enabled = enabled,
        onClick = onClick,
    )
}

// ------------------------------------------------------------------- address editing

@Composable
private fun AddressEditor(b: Browser, ui: UiState) {
    val t = b.active
    val start = t?.url?.takeIf { it.startsWith("http") } ?: ""
    var v by remember { mutableStateOf(TextFieldValue(start, TextRange(0, start.length))) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val sugg = remember(v.text) { if (v.text == start) emptyList() else LemonApp.store.suggest(v.text) }
    Column {
        sugg.forEach { (u, title) ->
            Row(
                Modifier.fillMaxWidth().clickable { b.go(u); ui.editing = false }.padding(horizontal = 16.dp, vertical = 9.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(if (LemonApp.store.isBookmarked(u)) Ic.star else Ic.history, null, Modifier.size(16.dp), tint = C.muted)
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(title.ifBlank { u }, color = C.text, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(u, color = C.muted, fontSize = 11.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        Row(Modifier.fillMaxWidth().height(54.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Row(
                Modifier.weight(1f).height(40.dp).clip(R12).background(C.surface).border(1.dp, C.accent.copy(alpha = 0.6f), R12)
                    .padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Ic.search, null, Modifier.size(16.dp), tint = C.muted)
                Spacer(Modifier.width(8.dp))
                Box(Modifier.weight(1f)) {
                    if (v.text.isEmpty()) Text(stringResource(R.string.search_or_address), color = C.muted, fontSize = 14.sp)
                    BasicTextField(
                        value = v,
                        onValueChange = { v = it },
                        singleLine = true,
                        textStyle = TextStyle(color = C.text, fontSize = 14.sp),
                        cursorBrush = SolidColor(C.accent),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go, autoCorrectEnabled = false),
                        keyboardActions = KeyboardActions(onGo = {
                            b.go(v.text)
                            ui.editing = false
                        }),
                        modifier = Modifier.fillMaxWidth().focusRequester(focus),
                    )
                }
                if (v.text.isNotEmpty()) {
                    IconBtn(Ic.close, null, size = 28, iconSize = 14, tint = C.muted) { v = TextFieldValue("") }
                }
            }
            Text(
                stringResource(R.string.cancel),
                Modifier.clip(Pill).clickable { ui.editing = false }.padding(horizontal = 12.dp, vertical = 8.dp),
                color = C.accent, fontSize = 14.sp,
            )
        }
    }
}

// ------------------------------------------------------------------- find bar / toast

@Composable
fun FindBar(b: Browser, ui: UiState) {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    Row(
        Modifier.padding(8.dp).fillMaxWidth().height(44.dp).clip(R12).background(C.surface).border(1.dp, C.line, R12).padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Ic.search, null, Modifier.size(16.dp), tint = C.muted)
        Spacer(Modifier.width(8.dp))
        Box(Modifier.weight(1f)) {
            if (ui.findQuery.isEmpty()) Text(stringResource(R.string.find_in_page), color = C.muted, fontSize = 14.sp)
            BasicTextField(
                value = ui.findQuery,
                onValueChange = { ui.findQuery = it; b.find(it) },
                singleLine = true,
                textStyle = TextStyle(color = C.text, fontSize = 14.sp),
                cursorBrush = SolidColor(C.accent),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { b.findNext(true) }),
                modifier = Modifier.fillMaxWidth().focusRequester(focus),
            )
        }
        if (ui.findQuery.isNotEmpty()) {
            Text(if (ui.findCount == 0) "0/0" else "${ui.findIndex + 1}/${ui.findCount}", color = C.muted, fontSize = 12.sp)
        }
        IconBtn(Ic.up, null, size = 32, iconSize = 17) { b.findNext(false) }
        IconBtn(Ic.down, null, size = 32, iconSize = 17) { b.findNext(true) }
        IconBtn(Ic.close, stringResource(R.string.close), size = 32, iconSize = 15) {
            ui.findOpen = false
            ui.findQuery = ""
            b.findClear()
        }
    }
}

@Composable
fun ToastHost(ui: UiState) {
    val msg = ui.toast
    LaunchedEffect(ui.toastSeq) {
        if (msg != null) {
            kotlinx.coroutines.delay(2200)
            ui.toast = null
        }
    }
    AnimatedVisibility(visible = msg != null, enter = fadeIn() + scaleIn(initialScale = 0.85f), exit = fadeOut()) {
        Box(Modifier.fillMaxWidth().padding(top = 10.dp), contentAlignment = Alignment.TopCenter) {
            Text(
                msg ?: "",
                Modifier.clip(Pill).background(C.surface2).border(1.dp, C.line, Pill).padding(horizontal = 14.dp, vertical = 8.dp),
                color = C.text, fontSize = 13.sp,
            )
        }
    }
}
