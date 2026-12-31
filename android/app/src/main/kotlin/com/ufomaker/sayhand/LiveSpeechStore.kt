package com.ufomaker.sayhand

import android.os.Handler
import android.os.Looper
import android.os.SystemClock

/**
 * Process-wide observable state for instant real-time user speech streaming
 * (drives the top-center PhoneDive speech pill & MainActivity transcript bar)
 * and the top notch `Paused` transient indicator.
 */
object LiveSpeechStore {
    data class Snapshot(
        val partialText: String = "",
        val isListening: Boolean = false,
        val isFinalConfirmed: Boolean = false,
        val rmsLevel: Float = 0f,
        val pausedUntilMs: Long = 0L,
        val engineMode: String = ENGINE_SYSTEM_ASR,
        val finalExpiresAtMs: Long = 0L,
    ) {
        val isPausedVisible: Boolean
            get() = SystemClock.elapsedRealtime() < pausedUntilMs

        val isSpeechVisible: Boolean
            get() = partialText.isNotBlank() && (isListening || !isFinalConfirmed || SystemClock.elapsedRealtime() < finalExpiresAtMs)
    }

    const val ENGINE_SYSTEM_ASR = "system_asr"
    const val ENGINE_CLOUD_ASR = "cloud_asr"

    private const val FINAL_SHOW_MS = 1600L
    private const val PAUSED_SHOW_MS = 1800L

    private val mainHandler = Handler(Looper.getMainLooper())
    private val lock = Any()
    private var state = Snapshot()
    private val listeners = mutableSetOf<(Snapshot) -> Unit>()

    fun snapshot(): Snapshot = synchronized(lock) { state }

    fun addListener(listener: (Snapshot) -> Unit) {
        val snap = synchronized(lock) {
            listeners.add(listener)
            state
        }
        mainHandler.post { listener(snap) }
    }

    fun removeListener(listener: (Snapshot) -> Unit) {
        synchronized(lock) { listeners.remove(listener) }
    }

    fun setEngineMode(mode: String) {
        update { it.copy(engineMode = mode) }
    }

    fun onListening(active: Boolean) {
        update {
            if (active) {
                if (it.isFinalConfirmed) {
                    if (SystemClock.elapsedRealtime() >= it.finalExpiresAtMs) {
                        it.copy(
                            partialText = "",
                            isListening = true,
                            isFinalConfirmed = false,
                            finalExpiresAtMs = 0L,
                        )
                    } else {
                        // Preserve `isFinalConfirmed` & `finalExpiresAtMs` so the previous
                        // finalized utterance still auto-clears instead of staying pinned.
                        it.copy(isListening = true)
                    }
                } else {
                    it.copy(isListening = true, rmsLevel = if (it.isListening) it.rmsLevel else 0f)
                }
            } else {
                it.copy(isListening = false, rmsLevel = 0f)
            }
        }
    }

    fun onPartial(rawText: String) {
        val text = clean(rawText)
        if (text.isEmpty()) return
        update {
            it.copy(
                partialText = text,
                isListening = true,
                isFinalConfirmed = false,
                finalExpiresAtMs = 0L,
            )
        }
    }

    fun onFinal(rawText: String) {
        val text = clean(rawText)
        if (text.isEmpty()) {
            clearSpeech()
            return
        }
        val expires = SystemClock.elapsedRealtime() + FINAL_SHOW_MS
        update {
            it.copy(
                partialText = text,
                isListening = false,
                isFinalConfirmed = true,
                rmsLevel = 0f,
                finalExpiresAtMs = expires,
            )
        }
        mainHandler.postDelayed({
            update {
                if (it.isFinalConfirmed && SystemClock.elapsedRealtime() >= it.finalExpiresAtMs) {
                    it.copy(
                        partialText = "",
                        isFinalConfirmed = false,
                        finalExpiresAtMs = 0L,
                    )
                } else {
                    it
                }
            }
        }, FINAL_SHOW_MS + 60L)
    }

    fun onLevel(rms: Float) {
        val clamped = rms.coerceIn(0f, 1f)
        synchronized(lock) {
            state = state.copy(rmsLevel = clamped)
        }
    }

    fun triggerPaused(@Suppress("UNUSED_PARAMETER") reason: String = "") {
        val until = SystemClock.elapsedRealtime() + PAUSED_SHOW_MS
        update { it.copy(pausedUntilMs = until) }
        mainHandler.postDelayed({
            val s = snapshot()
            if (SystemClock.elapsedRealtime() >= s.pausedUntilMs) {
                notifyListeners(s)
            }
        }, PAUSED_SHOW_MS + 60L)
    }

    fun clearSpeech() {
        update {
            it.copy(
                partialText = "",
                isFinalConfirmed = false,
                rmsLevel = 0f,
                finalExpiresAtMs = 0L,
            )
        }
    }

    private fun clean(raw: String): String =
        raw.replace('\n', ' ').replace(Regex("\\s+"), " ").trim()

    private fun update(transform: (Snapshot) -> Snapshot) {
        val next = synchronized(lock) {
            state = transform(state)
            state
        }
        notifyListeners(next)
    }

    private fun notifyListeners(snap: Snapshot) {
        val targets = synchronized(lock) { listeners.toList() }
        if (targets.isEmpty()) return
        mainHandler.post {
            for (cb in targets) {
                try {
                    cb(snap)
                } catch (_: Throwable) {
                }
            }
        }
    }
}
