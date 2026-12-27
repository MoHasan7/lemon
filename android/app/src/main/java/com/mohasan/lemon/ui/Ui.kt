package com.mohasan.lemon.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

data class LinkTarget(val tabId: Long, val link: String?, val image: String?)

/** What the chrome shows right now (sheets, screens, find bar, toasts). */
class UiState {
    var editing by mutableStateOf(false)
    var sheet by mutableStateOf<String?>(null) // menu | tabs | shield | proxy
    var screen by mutableStateOf<String?>(null) // settings | bookmarks | history | downloads | shortcuts
    var findOpen by mutableStateOf(false)
    var findQuery by mutableStateOf("")
    var findIndex by mutableIntStateOf(0)
    var findCount by mutableIntStateOf(0)
    var tabMenuFor by mutableStateOf<Long?>(null)
    var linkMenu by mutableStateOf<LinkTarget?>(null)
    var toast by mutableStateOf<String?>(null)
    var toastSeq by mutableIntStateOf(0)
    var ramMb by mutableIntStateOf(0)
    var fullscreen by mutableStateOf(false)

    fun toast(msg: String) {
        toast = msg
        toastSeq++
    }
}
