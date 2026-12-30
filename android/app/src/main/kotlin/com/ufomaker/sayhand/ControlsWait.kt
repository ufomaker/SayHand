package com.ufomaker.sayhand

/**
 * One-shot waiter for transient `enabled_not_bound` accessibility reconnect windows
 * (e.g. right after an in-place APK update or HyperOS background wake).
 * Adapted from Joyride (fundotinc/joyride, v0.1.30, MIT License, Copyright (c) 2026 Thomas Dimson).
 */
internal class ControlsWait(var deadlineMs: Long = 0L) {
    enum class Result { IDLE, ENABLE, WAIT, READY, TIMEOUT }

    fun begin(nowMs: Long, windowMs: Long = RECONNECT_MS) {
        deadlineMs = nowMs + windowMs
    }

    fun advance(nowMs: Long, connected: Boolean, enabledInSettings: Boolean): Result {
        val result = when {
            deadlineMs == 0L -> Result.IDLE
            !enabledInSettings -> Result.ENABLE
            connected -> Result.READY
            nowMs >= deadlineMs -> Result.TIMEOUT
            else -> Result.WAIT
        }
        if (result != Result.WAIT) {
            deadlineMs = 0L
        }
        return result
    }

    fun reset() {
        deadlineMs = 0L
    }

    companion object {
        const val RECONNECT_MS = 5_000L
    }
}
