package com.ufomaker.sayhand

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.util.Log
import org.json.JSONObject
import java.util.Locale

/**
 * Zero-delay streaming Android speech recognizer matching PhoneDive's instant feel:
 * - Emits live partial words into [LiveSpeechStore] (~100-200ms) for the top-center pill.
 * - Detects 0-LLM instant stop keywords while the Agent is busy.
 * - Sends finalized text directly via `SayHandCore.nativeSendText` with zero WAV upload lag.
 * - Supports PTT release safety fallback (550ms) and continuous open-mic restart loop.
 * - Transparently notifies caller to fall back to cloud ASR if unavailable or fatal error occurs.
 */
class AndroidSpeechEngine(
    private val context: Context,
    private val onFallbackToCloud: (reason: String) -> Unit,
    private val onPttFinished: () -> Unit,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var recognizer: SpeechRecognizer? = null
    private var active = false
    private var continuous = false
    private var awaitingFinal = false
    private var submittedForTurn = false
    private var lastPartial = ""
    private var fatalErrors = 0
    private var consecutiveErrors = 0
    private var lastInstantStopMs = 0L

    private val pttFallbackRunnable = Runnable {
        if (!submittedForTurn && lastPartial.isNotBlank()) {
            val text = lastPartial
            submittedForTurn = true
            awaitingFinal = false
            submitFinal(text)
        }
        if (!continuous) {
            active = false
            onPttFinished()
        }
    }

    private val restartRunnable = Runnable {
        if (active && continuous) {
            beginListeningInternal()
        }
    }

    fun startPtt() {
        mainHandler.post {
            continuous = false
            active = true
            awaitingFinal = false
            submittedForTurn = false
            lastPartial = ""
            fatalErrors = 0
            consecutiveErrors = 0
            mainHandler.removeCallbacks(pttFallbackRunnable)
            mainHandler.removeCallbacks(restartRunnable)
            LiveSpeechStore.setEngineMode(LiveSpeechStore.ENGINE_SYSTEM_ASR)
            beginListeningInternal()
        }
    }

    fun stopPtt() {
        mainHandler.post {
            if (!active || continuous) return@post
            awaitingFinal = true
            mainHandler.removeCallbacks(pttFallbackRunnable)
            mainHandler.postDelayed(pttFallbackRunnable, PTT_FINAL_WAIT_MS)
            try {
                recognizer?.stopListening()
            } catch (t: Throwable) {
                Log.w(TAG, "stopListening error: ${t.message}")
            }
        }
    }

    fun startOpenMic() {
        mainHandler.post {
            continuous = true
            active = true
            awaitingFinal = false
            submittedForTurn = false
            lastPartial = ""
            fatalErrors = 0
            consecutiveErrors = 0
            mainHandler.removeCallbacks(pttFallbackRunnable)
            mainHandler.removeCallbacks(restartRunnable)
            LiveSpeechStore.setEngineMode(LiveSpeechStore.ENGINE_SYSTEM_ASR)
            beginListeningInternal()
        }
    }

    fun stop() {
        mainHandler.post {
            active = false
            continuous = false
            awaitingFinal = false
            mainHandler.removeCallbacks(pttFallbackRunnable)
            mainHandler.removeCallbacks(restartRunnable)
            LiveSpeechStore.onListening(false)
            try {
                recognizer?.cancel()
            } catch (_: Throwable) {
            }
        }
    }

    fun destroy() {
        mainHandler.post {
            active = false
            continuous = false
            mainHandler.removeCallbacks(pttFallbackRunnable)
            mainHandler.removeCallbacks(restartRunnable)
            LiveSpeechStore.onListening(false)
            try {
                recognizer?.destroy()
            } catch (_: Throwable) {
            }
            recognizer = null
        }
    }

    private fun ensureRecognizer(): SpeechRecognizer? {
        if (recognizer != null) return recognizer
        return try {
            SpeechRecognizer.createSpeechRecognizer(context.applicationContext).also { sr ->
                sr.setRecognitionListener(listener)
                recognizer = sr
            }
        } catch (t: Throwable) {
            Log.w(TAG, "createSpeechRecognizer failed: ${t.message}")
            triggerFallback("系统语音服务创建失败")
            null
        }
    }

    private fun beginListeningInternal() {
        val sr = ensureRecognizer() ?: return
        submittedForTurn = false
        lastPartial = ""
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag())
            putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, context.packageName)
            putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 650L)
            putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS, 450L)
        }
        try {
            sr.startListening(intent)
            LiveSpeechStore.onListening(true)
        } catch (t: Throwable) {
            Log.w(TAG, "startListening failed: ${t.message}")
            triggerFallback("系统语音启动失败")
        }
    }

    private val listener = object : RecognitionListener {
        override fun onReadyForSpeech(params: Bundle?) {
            consecutiveErrors = 0
            fatalErrors = 0
            LiveSpeechStore.onListening(true)
        }

        override fun onBeginningOfSpeech() {
            LiveSpeechStore.onListening(true)
        }

        override fun onRmsChanged(rmsdB: Float) {
            // Map typical speech RMS dB (-2..10+) into 0..1 smoothly.
            val norm = ((rmsdB + 2f) / 12f).coerceIn(0f, 1f)
            LiveSpeechStore.onLevel(norm)
        }

        override fun onBufferReceived(buffer: ByteArray?) {}

        override fun onEndOfSpeech() {
            LiveSpeechStore.onListening(false)
        }

        override fun onError(error: Int) {
            LiveSpeechStore.onListening(false)
            Log.i(TAG, "onError code=$error continuous=$continuous awaitingFinal=$awaitingFinal partial='$lastPartial'")

            // If PTT was released and we got no match, still submit partial text immediately.
            if (awaitingFinal && (error == SpeechRecognizer.ERROR_NO_MATCH || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT)) {
                mainHandler.removeCallbacks(pttFallbackRunnable)
                if (!submittedForTurn && lastPartial.isNotBlank()) {
                    submittedForTurn = true
                    submitFinal(lastPartial)
                }
                awaitingFinal = false
                active = false
                onPttFinished()
                return
            }

            val isFatal = error == SpeechRecognizer.ERROR_CLIENT ||
                error == SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS ||
                error == SpeechRecognizer.ERROR_SERVER ||
                error == SpeechRecognizer.ERROR_NETWORK ||
                error == SpeechRecognizer.ERROR_RECOGNIZER_BUSY

            if (isFatal) {
                fatalErrors++
                if (fatalErrors >= MAX_FATAL_ERRORS) {
                    triggerFallback("系统语音不可用 (code=$error)")
                    return
                }
            }

            if (continuous && active) {
                consecutiveErrors++
                val delay = (RESTART_BASE_MS * consecutiveErrors.coerceAtMost(6)).coerceAtMost(RESTART_MAX_MS)
                mainHandler.removeCallbacks(restartRunnable)
                mainHandler.postDelayed(restartRunnable, delay)
            } else if (!continuous) {
                mainHandler.removeCallbacks(pttFallbackRunnable)
                if (!submittedForTurn && lastPartial.isNotBlank()) {
                    submittedForTurn = true
                    submitFinal(lastPartial)
                }
                active = false
                onPttFinished()
            }
        }

        override fun onResults(results: Bundle?) {
            mainHandler.removeCallbacks(pttFallbackRunnable)
            LiveSpeechStore.onListening(false)
            val best = results
                ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                ?.firstOrNull()
                ?.trim()
                .orEmpty()
                .ifBlank { lastPartial }
            if (!submittedForTurn && best.isNotBlank()) {
                submittedForTurn = true
                submitFinal(best)
            }
            awaitingFinal = false
            lastPartial = ""
            if (continuous && active) {
                mainHandler.removeCallbacks(restartRunnable)
                mainHandler.postDelayed(restartRunnable, RESTART_BASE_MS)
            } else {
                active = false
                onPttFinished()
            }
        }

        override fun onPartialResults(partialResults: Bundle?) {
            val text = partialResults
                ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                ?.firstOrNull()
                ?.trim()
                .orEmpty()
            if (text.isEmpty()) return
            lastPartial = text
            LiveSpeechStore.onPartial(text)

            // 0-LLM instant stop detection while Agent is actively running.
            if (isInstantStopPhrase(text) && isAgentBusy()) {
                val now = android.os.SystemClock.elapsedRealtime()
                if (now - lastInstantStopMs > 1200L) {
                    lastInstantStopMs = now
                    submittedForTurn = true
                    if (SayHandCore.isLoaded) {
                        SayHandCore.nativeSendStop()
                    }
                    LiveSpeechStore.triggerPaused("voice_stop")
                    LiveSpeechStore.onFinal(text)
                    Log.i(TAG, "0-LLM instant stop triggered by '$text'")
                }
            }
        }

        override fun onEvent(eventType: Int, params: Bundle?) {}
    }

    private fun submitFinal(text: String) {
        val cleaned = text.trim()
        if (cleaned.isEmpty()) return
        LiveSpeechStore.onFinal(cleaned)
        if (!isInstantStopPhrase(cleaned) && SayHandCore.isLoaded) {
            Log.i(TAG, "submitFinal len=${cleaned.length}")
            SayHandCore.nativeSendText(cleaned)
        } else if (isInstantStopPhrase(cleaned) && isAgentBusy() && SayHandCore.isLoaded) {
            SayHandCore.nativeSendStop()
            LiveSpeechStore.triggerPaused("voice_stop")
        }
    }

    private fun triggerFallback(reason: String) {
        Log.w(TAG, "falling back to cloud ASR: $reason")
        active = false
        continuous = false
        awaitingFinal = false
        mainHandler.removeCallbacks(pttFallbackRunnable)
        mainHandler.removeCallbacks(restartRunnable)
        LiveSpeechStore.setEngineMode(LiveSpeechStore.ENGINE_CLOUD_ASR)
        onFallbackToCloud(reason)
    }

    private fun isAgentBusy(): Boolean {
        if (!SayHandCore.isLoaded) return false
        return try {
            val st = JSONObject(SayHandCore.nativeAgentStatus())
            st.optBoolean("bar_stop", false) || st.optString("phase", "idle") == "acting" || st.optString("phase", "idle") == "thinking"
        } catch (_: Throwable) {
            false
        }
    }

    companion object {
        private const val TAG = "AndroidSpeechEngine"
        private const val PTT_FINAL_WAIT_MS = 550L
        private const val RESTART_BASE_MS = 180L
        private const val RESTART_MAX_MS = 1500L
        private const val MAX_FATAL_ERRORS = 2

        private val INSTANT_STOP_PHRASES = setOf(
            "停", "停止", "别动", "停下来", "暂停", "取消", "算了",
            "stop", "cancel", "pause", "halt",
        )

        fun isAvailable(context: Context): Boolean = try {
            SpeechRecognizer.isRecognitionAvailable(context)
        } catch (_: Throwable) {
            false
        }

        private fun isInstantStopPhrase(raw: String): Boolean {
            val normalized = raw.trim().lowercase().trimEnd('。', '！', '!', '.', '，', ',')
            return normalized in INSTANT_STOP_PHRASES
        }
    }
}
