package com.mohasan.lemon

import android.view.KeyEvent

/**
 * Hardware-keyboard shortcuts: the same action table and default bindings as Lemon for Windows
 * (src/keys.rs). Bindings are named after the physical key, so they work with a Persian layout too.
 */
object Keys {
    /** (action id, label resource, default binding; "" = none) */
    val ACTIONS: List<Triple<String, Int, String>> = listOf(
        Triple("new_tab", R.string.k_new_tab, "Ctrl+T"),
        Triple("close_tab", R.string.k_close_tab, "Ctrl+W"),
        Triple("reopen_tab", R.string.k_reopen_tab, "Ctrl+Shift+T"),
        Triple("next_tab", R.string.k_next_tab, "Ctrl+Tab, Ctrl+PageDown"),
        Triple("prev_tab", R.string.k_prev_tab, "Ctrl+Shift+Tab, Ctrl+PageUp"),
        Triple("tab_1", R.string.k_tab_1, "Ctrl+1"),
        Triple("tab_2", R.string.k_tab_2, "Ctrl+2"),
        Triple("tab_3", R.string.k_tab_3, "Ctrl+3"),
        Triple("tab_4", R.string.k_tab_4, "Ctrl+4"),
        Triple("tab_5", R.string.k_tab_5, "Ctrl+5"),
        Triple("tab_6", R.string.k_tab_6, "Ctrl+6"),
        Triple("tab_7", R.string.k_tab_7, "Ctrl+7"),
        Triple("tab_8", R.string.k_tab_8, "Ctrl+8"),
        Triple("last_tab", R.string.k_last_tab, "Ctrl+9"),
        Triple("duplicate_tab", R.string.k_duplicate_tab, ""),
        Triple("pin_tab", R.string.k_pin_tab, ""),
        Triple("mute_tab", R.string.k_mute_tab, ""),
        Triple("close_other_tabs", R.string.k_close_other_tabs, ""),
        Triple("new_window", R.string.k_new_window, "Ctrl+N"),
        Triple("focus_address", R.string.k_focus_address, "Ctrl+L, Alt+D"),
        Triple("reload", R.string.k_reload, "F5, Ctrl+R"),
        Triple("back", R.string.k_back, "Alt+Left"),
        Triple("forward", R.string.k_forward, "Alt+Right"),
        Triple("bookmark", R.string.k_bookmark, "Ctrl+D"),
        Triple("bookmarks_bar", R.string.k_bookmarks_bar, "Ctrl+Shift+B"),
        Triple("library_bookmarks", R.string.k_library_bookmarks, "Ctrl+Shift+O"),
        Triple("history", R.string.k_history, "Ctrl+H"),
        Triple("search_tabs", R.string.k_search_tabs, "Ctrl+Shift+A"),
        Triple("find", R.string.k_find, "Ctrl+F"),
        Triple("fullscreen", R.string.k_fullscreen, "F11"),
        Triple("monitor", R.string.k_monitor, "Shift+Esc"),
        Triple("settings", R.string.k_settings, "Ctrl+Comma"),
    )

    fun effective(user: Map<String, String>): Map<String, String> =
        ACTIONS.associate { (id, _, def) -> id to (user[id] ?: def) }

    fun split(b: String) = b.split(',').map { it.trim() }.filter { it.isNotEmpty() }

    fun lookup(user: Map<String, String>, combo: String): String? =
        effective(user).entries.firstOrNull { (_, b) -> split(b).any { it.equals(combo, ignoreCase = true) } }?.key

    private val NAMES = mapOf(
        KeyEvent.KEYCODE_DPAD_LEFT to "Left", KeyEvent.KEYCODE_DPAD_RIGHT to "Right", KeyEvent.KEYCODE_DPAD_UP to "Up",
        KeyEvent.KEYCODE_DPAD_DOWN to "Down", KeyEvent.KEYCODE_ESCAPE to "Esc", KeyEvent.KEYCODE_SPACE to "Space",
        KeyEvent.KEYCODE_ENTER to "Enter", KeyEvent.KEYCODE_TAB to "Tab", KeyEvent.KEYCODE_DEL to "Backspace",
        KeyEvent.KEYCODE_FORWARD_DEL to "Delete", KeyEvent.KEYCODE_INSERT to "Insert", KeyEvent.KEYCODE_MOVE_HOME to "Home",
        KeyEvent.KEYCODE_MOVE_END to "End", KeyEvent.KEYCODE_PAGE_UP to "PageUp", KeyEvent.KEYCODE_PAGE_DOWN to "PageDown",
        KeyEvent.KEYCODE_MINUS to "Minus", KeyEvent.KEYCODE_EQUALS to "Equal", KeyEvent.KEYCODE_COMMA to "Comma",
        KeyEvent.KEYCODE_PERIOD to "Period", KeyEvent.KEYCODE_SLASH to "Slash", KeyEvent.KEYCODE_BACKSLASH to "Backslash",
        KeyEvent.KEYCODE_LEFT_BRACKET to "BracketLeft", KeyEvent.KEYCODE_RIGHT_BRACKET to "BracketRight",
        KeyEvent.KEYCODE_SEMICOLON to "Semicolon", KeyEvent.KEYCODE_APOSTROPHE to "Quote", KeyEvent.KEYCODE_GRAVE to "Backquote",
    )

    /** "Ctrl+Shift+T" for a key press, or "" for a lone modifier. */
    fun combo(e: KeyEvent): String {
        val c = e.keyCode
        val k = when (c) {
            in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> ('A' + (c - KeyEvent.KEYCODE_A)).toString()
            in KeyEvent.KEYCODE_0..KeyEvent.KEYCODE_9 -> ('0' + (c - KeyEvent.KEYCODE_0)).toString()
            in KeyEvent.KEYCODE_NUMPAD_0..KeyEvent.KEYCODE_NUMPAD_9 -> "Num" + (c - KeyEvent.KEYCODE_NUMPAD_0)
            in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> "F" + (c - KeyEvent.KEYCODE_F1 + 1)
            else -> NAMES[c] ?: return ""
        }
        return (if (e.isCtrlPressed) "Ctrl+" else "") + (if (e.isAltPressed) "Alt+" else "") +
            (if (e.isShiftPressed) "Shift+" else "") + (if (e.isMetaPressed) "Win+" else "") + k
    }
}
