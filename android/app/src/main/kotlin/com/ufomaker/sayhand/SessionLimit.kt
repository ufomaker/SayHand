package com.ufomaker.sayhand

import android.content.Context
import java.util.concurrent.TimeUnit

/**
 * Persisted open-mic / live session duration cap (10 / 30 / 60 min, default 60 min) to avoid
 * leaving paid realtime sessions (e.g. MiniCPM-o 5.5 omni) running indefinitely by accident.
 * Adapted from Joyride (fundotinc/joyride, v0.1.30, MIT License, Copyright (c) 2026 Thomas Dimson).
 */
object SessionLimit {
    private const val PREFS = "sayhand_session"
    private const val KEY_MINUTES = "open_mic_limit_minutes"
    val CHOICES = listOf(10, 30, 60)

    fun getMinutes(context: Context): Int {
        val raw = context.applicationContext
            .getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getInt(KEY_MINUTES, 0)
        return raw.takeIf { it in CHOICES } ?: CHOICES.last()
    }

    fun setMinutes(context: Context, minutes: Int) {
        val safe = if (minutes in CHOICES) minutes else CHOICES.last()
        context.applicationContext
            .getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putInt(KEY_MINUTES, safe)
            .apply()
    }

    fun getTimeoutMs(context: Context): Long = TimeUnit.MINUTES.toMillis(getMinutes(context).toLong())
}
