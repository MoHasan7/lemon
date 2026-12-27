package com.mohasan.lemon.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp

/** One line-icon family (the toolbar icons of Lemon for Windows 0.4.0), drawn in a 24 grid. */
object Ic {
    private fun line(name: String, vararg d: String, width: Float = 1.7f): ImageVector =
        ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f).apply {
            for (p in d) {
                addPath(
                    pathData = addPathNodes(p),
                    fill = null,
                    stroke = SolidColor(Color.White),
                    strokeLineWidth = width,
                    strokeLineCap = StrokeCap.Round,
                    strokeLineJoin = StrokeJoin.Round,
                )
            }
        }.build()

    private fun filled(name: String, vararg d: String): ImageVector =
        ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f).apply {
            for (p in d) addPath(pathData = addPathNodes(p), fill = SolidColor(Color.White))
        }.build()

    private fun circle(cx: Float, cy: Float, r: Float) = "M${cx - r} ${cy}a$r $r 0 1 0 ${2 * r} 0a$r $r 0 1 0 ${-2 * r} 0"

    val back = line("back", "M19 12H5", "M11 18l-6-6 6-6")
    val forward = line("forward", "M5 12h14", "M13 6l6 6-6 6")
    val reload = line("reload", "M20 12a8 8 0 1 1-2.34-5.66", "M20 4v5h-5")
    val close = line("close", "M6 6l12 12M18 6L6 18")
    val plus = line("plus", "M12 5v14M5 12h14")
    val tabs = line("tabs", "M7.5 4.5h9a3 3 0 0 1 3 3v9a3 3 0 0 1-3 3h-9a3 3 0 0 1-3-3v-9a3 3 0 0 1 3-3z")
    val more = line("more", "M6 12h.01M12 12h.01M18 12h.01", width = 2.8f)
    val shield = line("shield", "M12 3.5l7 2.8v5.2c0 4.3-2.9 7.6-7 9-4.1-1.4-7-4.7-7-9V6.3z")
    val search = line("search", circle(11f, 11f, 6.5f), "M20 20l-4.2-4.2")
    val star = line("star", "M12 4l2.4 4.9 5.4.8-3.9 3.8.9 5.4L12 16.4 7.2 18.9l.9-5.4-3.9-3.8 5.4-.8z")
    val starFilled = filled("starFilled", "M12 4l2.4 4.9 5.4.8-3.9 3.8.9 5.4L12 16.4 7.2 18.9l.9-5.4-3.9-3.8 5.4-.8z")
    val bookmark = line("bookmark", "M7 3.5h10a1.5 1.5 0 0 1 1.5 1.5v15.5l-6.5-4-6.5 4V5A1.5 1.5 0 0 1 7 3.5z")
    val history = line("history", circle(12f, 12f, 8f), "M12 8v4l3 2")
    val download = line("download", "M12 4v11", "M7.5 10.5L12 15l4.5-4.5", "M5 19.5h14")
    val gear = line(
        "gear", circle(12f, 12f, 3f),
        "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.830l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z",
        width = 1.5f,
    )
    val desktop = line("desktop", "M5.5 4.5h13a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2z", "M9 19.5h6", "M12 15.5v4")
    val share = line("share", "M12 15V4", "M7.5 8.5L12 4l4.5 4.5", "M5 13v5.5a1.5 1.5 0 0 0 1.5 1.5h11a1.5 1.5 0 0 0 1.5-1.5V13")
    val pin = line("pin", "M9 4h6l-1 5 3 3v2H7v-2l3-3z", "M12 14v6")
    val mute = line("mute", "M4 9.5h3.5L12 5.5v13l-4.5-4H4z", "M16 9.5l5 5M21 9.5l-5 5")
    val sound = line("sound", "M4 9.5h3.5L12 5.5v13l-4.5-4H4z", "M16 9a4.5 4.5 0 0 1 0 6M18.5 6.5a8 8 0 0 1 0 11")
    val link = line("link", "M10 14a4 4 0 0 0 5.66 0l3-3a4 4 0 0 0-5.66-5.66l-1 1", "M14 10a4 4 0 0 0-5.66 0l-3 3a4 4 0 0 0 5.66 5.66l1-1")
    val dup = line("dup", "M10.5 8h7a2.5 2.5 0 0 1 2.5 2.5v7a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 8 17.5v-7A2.5 2.5 0 0 1 10.5 8z", "M16 8V6.5A2.5 2.5 0 0 0 13.5 4h-7A2.5 2.5 0 0 0 4 6.5v7A2.5 2.5 0 0 0 6.5 16H8")
    val others = line("others", "M7 4h10a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3z", "M9 9l6 6M15 9l-6 6")
    val right = line("right", "M4 12h12", "M11 7l5 5-5 5", "M20 5v14")
    val left = line("left", "M20 12H8", "M13 7l-5 5 5 5", "M4 5v14")
    val undo = line("undo", "M9 14l-5-5 5-5", "M4 9h10.5a5.5 5.5 0 0 1 0 11H11")
    val update = line("update", "M12 19V6", "M6.5 11.5L12 6l5.5 5.5")
    val lock = line("lock", "M8 11V8a4 4 0 0 1 8 0v3", "M7 11h10a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2z")
    val bolt = line("bolt", "M13 3L5 13.5h6L10 21l8-10.5h-6z")
    val proxy = line("proxy", circle(7f, 18f, 2f), circle(17f, 6f, 2f), "M9 18h5.5a3.5 3.5 0 0 0 0-7h-5a3.5 3.5 0 0 1 0-7H15")
    val trash = line("trash", "M5 7h14", "M10 7V5h4v2", "M7 7l1 12.5h8L17 7")
    val check = line("check", "M5 12.5l4.5 4.5L19 7.5")
    val home = line("home", "M4 11l8-7 8 7", "M6 9.5V20h12V9.5")
    val keyboard = line("keyboard", "M5 6.5h14a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2z", "M7 10h.01M11 10h.01M15 10h.01M17 10h.01", "M8 14h8")
    val monitor = line("monitor", "M4 19.5h16", "M6.5 15.5l3.5-4.5 3 2.5 4.5-6.5")
    val external = line("external", "M14 5h5v5", "M19 5l-8 8", "M18 13.5V18a1.5 1.5 0 0 1-1.5 1.5h-10A1.5 1.5 0 0 1 5 18V8a1.5 1.5 0 0 1 1.5-1.5H11")
    val image = line("image", "M6 4.5h12a1.5 1.5 0 0 1 1.5 1.5v12a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 18V6A1.5 1.5 0 0 1 6 4.5z", "M4.5 16l4.5-4.5 4 4 2.5-2.5 4 4")
    val down = line("down", "M6 9l6 6 6-6")
    val up = line("up", "M6 15l6-6 6 6")
    val globe = line("globe", circle(12f, 12f, 8.5f), "M3.5 12h17", "M12 3.5c2.5 2.6 3.5 5.4 3.5 8.5s-1 5.9-3.5 8.5c-2.5-2.6-3.5-5.4-3.5-8.5s1-5.9 3.5-8.5z")
    val find = line("find", "M5 5.5h9", "M5 10h6", circle(15.5f, 15.5f, 3.5f), "M18 18l2.5 2.5")
}
