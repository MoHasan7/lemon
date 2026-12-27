package com.mohasan.lemon.ui

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

/** The "mojito" theme of Lemon for Windows: dark olive green, lime accent, hairline borders. */
object C {
    val bg = Color(0xFF0E1A13)
    val bar = Color(0xFF122119)
    val surface = Color(0xFF16261D)
    val surface2 = Color(0xFF1C2E23)
    val chip = Color(0x14C7F24E)
    val text = Color(0xFFEEF7E8)
    val muted = Color(0xFF8FAE9A)
    val line = Color(0x247FE3B5)
    val hair = Color(0x1CEEF7E8)
    val accent = Color(0xFFC7F24E)
    val onAccent = Color(0xFF0B0B12)
    val mint = Color(0xFF7FE3B5)
    val berry = Color(0xFFFF5C8A)
    val lemon = Color(0xFFF5E663)
}

val R12 = RoundedCornerShape(12.dp)
val Pill = RoundedCornerShape(50)

@Composable
fun LemonTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = C.accent,
            onPrimary = C.onAccent,
            secondary = C.mint,
            background = C.bg,
            onBackground = C.text,
            surface = C.surface,
            onSurface = C.text,
            surfaceVariant = C.surface2,
            onSurfaceVariant = C.muted,
            surfaceContainer = C.surface,
            surfaceContainerHigh = C.surface2,
            surfaceContainerLow = C.surface,
            outline = C.line,
            outlineVariant = C.hair,
            error = C.berry,
        ),
        content = content,
    )
}
