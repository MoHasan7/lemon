package com.mohasan.lemon

import android.content.Context
import android.util.Log
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.Executors

/**
 * Lemon's log: Android's log plus a small ring buffer on disk (files/logs/lemon.log, rolled over to
 * lemon.1.log at 512 KB), which Settings › Send diagnostics report attaches.
 */
object L {
    private const val MAX = 512 * 1024L
    private val io = Executors.newSingleThreadExecutor { r -> Thread(r, "lemon-log").apply { isDaemon = true } }
    private val fmt = SimpleDateFormat("MM-dd HH:mm:ss.SSS", Locale.US)
    @Volatile private var dir: File? = null

    fun init(ctx: Context) {
        dir = File(ctx.filesDir, "logs").apply { mkdirs() }
    }

    val files: List<File>
        get() = dir?.let { d -> listOf(File(d, "lemon.1.log"), File(d, "lemon.log")).filter { it.exists() } } ?: emptyList()

    fun i(tag: String, msg: String) = write('I', tag, msg, null)
    fun w(tag: String, msg: String, t: Throwable? = null) = write('W', tag, msg, t)
    fun e(tag: String, msg: String, t: Throwable? = null) = write('E', tag, msg, t)

    private fun write(level: Char, tag: String, msg: String, t: Throwable?) {
        when (level) {
            'E' -> Log.e("Lemon/$tag", msg, t)
            'W' -> Log.w("Lemon/$tag", msg, t)
            else -> Log.i("Lemon/$tag", msg)
        }
        val d = dir ?: return
        val line = buildString {
            append(synchronized(fmt) { fmt.format(Date()) }).append(' ').append(level).append(' ')
            append(tag).append(": ").append(msg)
            if (t != null) append('\n').append(Log.getStackTraceString(t))
            append('\n')
        }
        io.execute {
            try {
                val f = File(d, "lemon.log")
                if (f.length() > MAX) {
                    val old = File(d, "lemon.1.log")
                    old.delete()
                    f.renameTo(old)
                }
                File(d, "lemon.log").appendText(line)
            } catch (_: Throwable) {
            }
        }
    }

    /** Writes synchronously (used by the crash handler, which runs just before the process dies). */
    fun crash(t: Throwable) {
        val d = dir ?: return
        try {
            File(d, "lemon.log").appendText("${synchronized(fmt) { fmt.format(Date()) }} E Crash: ${Log.getStackTraceString(t)}\n")
        } catch (_: Throwable) {
        }
    }
}
