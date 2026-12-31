package com.ufomaker.sayhand

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognitionService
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
    private var sessionReady = false
    private var fatalErrors = 0
    private var consecutiveErrors = 0
    private var createFailures = 0
    private var lastInstantStopMs = 0L
    private var pendingStopAfterReady = false
    private var lastAudioActivityMs = 0L
    private var sessionStartedMs = 0L

    private val readyWatchdogRunnable = Runnable {
        if (!active || sessionReady) return@Runnable
        Log.w(TAG, "watchdog-no-ready (continuous=$continuous)")
        LogExporter.recordSpeechEvent("watchdog-no-ready continuous=$continuous")
        LiveSpeechStore.onListening(false)
        recreateRecognizer()
        if (continuous && active) {
            consecutiveErrors++
            val delay = (RESTART_BASE_MS + consecutiveErrors.coerceAtMost(5) * 150L).coerceAtMost(RESTART_MAX_MS)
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

    private val healthWatchdogRunnable = object : Runnable {
        override fun run() {
            if (!active || !continuous || !sessionReady) return
            val now = android.os.SystemClock.elapsedRealtime()
            val silentMs = now - lastAudioActivityMs
            val sessionMs = now - sessionStartedMs
            when {
                silentMs >= SILENT_DEAD_MS -> {
                    Log.w(TAG, "watchdog-silent-dead silentMs=$silentMs")
                    LogExporter.recordSpeechEvent("watchdog-silent-dead silentMs=$silentMs")
                    sessionReady = false
                    LiveSpeechStore.onListening(false)
                    recreateRecognizer()
                    mainHandler.removeCallbacks(restartRunnable)
                    mainHandler.postDelayed(restartRunnable, RESTART_BASE_MS)
                }
                lastPartial.isBlank() && sessionMs >= MAX_CONTINUOUS_SESSION_MS -> {
                    Log.i(TAG, "watchdog-max-session sessionMs=$sessionMs")
                    LogExporter.recordSpeechEvent("watchdog-max-session sessionMs=$sessionMs")
                    sessionReady = false
                    LiveSpeechStore.onListening(false)
                    recreateRecognizer()
                    mainHandler.removeCallbacks(restartRunnable)
                    mainHandler.postDelayed(restartRunnable, RESTART_BASE_MS)
                }
                else -> mainHandler.postDelayed(this, HEALTH_CHECK_INTERVAL_MS)
            }
        }
    }

    private val pttStopListeningRunnable = Runnable {
        if (!active || continuous) return@Runnable
        pendingStopAfterReady = false
        mainHandler.removeCallbacks(pttFallbackRunnable)
        mainHandler.postDelayed(pttFallbackRunnable, PTT_FINAL_WAIT_MS)
        try {
            recognizer?.stopListening()
        } catch (t: Throwable) {
            Log.w(TAG, "stopListening error: ${t.message}")
        }
    }

    private val spuriousErrCheckRunnable = Runnable {
        if (!active || sessionReady) return@Runnable
        fatalErrors++
        Log.w(TAG, "deferred code=9 check expired without onReadyForSpeech (fatalErrors=$fatalErrors)")
        if (fatalErrors >= MAX_FATAL_ERRORS) {
            triggerFallback("系统语音权限/服务不可用 (code=9)")
        } else if (continuous && active) {
            mainHandler.removeCallbacks(restartRunnable)
            mainHandler.postDelayed(restartRunnable, RESTART_BASE_MS)
        } else if (!continuous) {
            active = false
            onPttFinished()
        }
    }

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
            LogExporter.recordSpeechEvent("startPtt")
            continuous = false
            active = true
            awaitingFinal = false
            submittedForTurn = false
            lastPartial = ""
            fatalErrors = 0
            consecutiveErrors = 0
            createFailures = 0
            pendingStopAfterReady = false
            cancelWatchdogs()
            mainHandler.removeCallbacks(pttStopListeningRunnable)
            mainHandler.removeCallbacks(pttFallbackRunnable)
            mainHandler.removeCallbacks(restartRunnable)
            LiveSpeechStore.setEngineMode(LiveSpeechStore.ENGINE_SYSTEM_ASR)
            beginListeningInternal()
        }
    }

    /**
     * Hands-free single-turn recognition (e.g. triggered by double-tapping Volume Down):
     * streams live partials until SpeechRecognizer detects end-of-speech, submits once,
     * and notifies [onPttFinished] to stop the foreground service cleanly.
     */
    fun startSingleTurn() {
        startPtt()
    }

    fun stopPtt() {
        mainHandler.post {
            if (!active || continuous) return@post
            awaitingFinal = true
            mainHandler.removeCallbacks(pttStopListeningRunnable)
            mainHandler.removeCallbacks(pttFallbackRunnable)
            if (!sessionReady) {
                // HyperOS may still be binding AsrService when the user releases after a short hold.
                // Defer stopListening until onReadyForSpeech + pre-ready tail so the utterance isn't dropped.
                pendingStopAfterReady = true
                mainHandler.postDelayed(pttFallbackRunnable, PTT_FINAL_WAIT_MS + 800L)
            } else {
                // Brief tail grace captures the last syllable before closing the mic.
                mainHandler.postDelayed(pttStopListeningRunnable, PTT_TAIL_GRACE_MS)
            }
        }
    }

    fun startOpenMic() {
        mainHandler.post {
            LogExporter.recordSpeechEvent("startOpenMic")
            continuous = true
            active = true
            awaitingFinal = false
            submittedForTurn = false
            lastPartial = ""
            fatalErrors = 0
            consecutiveErrors = 0
            createFailures = 0
            pendingStopAfterReady = false
            cancelWatchdogs()
            mainHandler.removeCallbacks(pttStopListeningRunnable)
            mainHandler.removeCallbacks(pttFallbackRunnable)
            mainHandler.removeCallbacks(restartRunnable)
            LiveSpeechStore.setEngineMode(LiveSpeechStore.ENGINE_SYSTEM_ASR)
            beginListeningInternal()
        }
    }

    fun stop() {
        mainHandler.post {
            LogExporter.recordSpeechEvent("stop")
            active = false
            continuous = false
            awaitingFinal = false
            sessionReady = false
            pendingStopAfterReady = false
            cancelWatchdogs()
            mainHandler.removeCallbacks(spuriousErrCheckRunnable)
            mainHandler.removeCallbacks(pttStopListeningRunnable)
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
            LogExporter.recordSpeechEvent("destroy")
            active = false
            continuous = false
            sessionReady = false
            cancelWatchdogs()
            mainHandler.removeCallbacks(spuriousErrCheckRunnable)
            mainHandler.removeCallbacks(pttStopListeningRunnable)
            mainHandler.removeCallbacks(pttFallbackRunnable)
            mainHandler.removeCallbacks(restartRunnable)
            LiveSpeechStore.onListening(false)
            recreateRecognizer()
        }
    }

    private fun cancelWatchdogs() {
        mainHandler.removeCallbacks(readyWatchdogRunnable)
        mainHandler.removeCallbacks(healthWatchdogRunnable)
    }

    private fun recreateRecognizer() {
        LogExporter.recordSpeechEvent("recreateRecognizer")
        val old = recognizer
        recognizer = null
        if (old != null) {
            try {
                old.cancel()
            } catch (_: Throwable) {
            }
            try {
                old.destroy()
            } catch (_: Throwable) {
            }
        }
    }

    private var candidateIndex = 0
    private var triedOnDevice = false
    private var resolvedComponents: List<ComponentName> = emptyList()

    private fun resolveRecognitionComponents(): List<ComponentName> {
        val list = mutableListOf<ComponentName>()
        try {
            val intent = Intent(RecognitionService.SERVICE_INTERFACE)
            val resolved = context.packageManager.queryIntentServices(intent, 0)
            for (ri in resolved) {
                val si = ri.serviceInfo ?: continue
                if (!si.enabled || !si.exported) continue
                // Skip unrelated third-party chat/assistant apps that register a private service.
                val cn = ComponentName(si.packageName, si.name)
                if (si.packageName == "com.xiaomi.mibrain.speech" || si.packageName.contains("googlequicksearchbox")) {
                    list.add(0, cn)
                } else if (si.packageName != "com.facebook.aura" && si.packageName != "ai.x.grok.bot") {
                    list.add(cn)
                }
            }
        } catch (t: Throwable) {
            Log.w(TAG, "queryIntentServices failed: ${t.message}")
        }
        return list
    }

    private fun ensureRecognizer(): SpeechRecognizer? {
        if (recognizer != null) return recognizer
        val appCtx = context.applicationContext
        if (resolvedComponents.isEmpty()) {
            resolvedComponents = resolveRecognitionComponents()
            Log.i(TAG, "resolved RecognitionServices=$resolvedComponents")
        }
        // Try explicit system RecognitionService components first (fixes HyperOS where
        // secure setting `voice_recognition_service` is null -> ERROR_CLIENT 5).
        if (candidateIndex >= resolvedComponents.size && resolvedComponents.isNotEmpty()) {
            candidateIndex = 0
        }
        while (candidateIndex < resolvedComponents.size) {
            val cn = resolvedComponents[candidateIndex++]
            try {
                Log.i(TAG, "creating SpeechRecognizer with component=$cn")
                LogExporter.recordSpeechEvent("createRecognizer comp=${cn.packageName}")
                return SpeechRecognizer.createSpeechRecognizer(appCtx, cn).also { sr ->
                    sr.setRecognitionListener(listener)
                    recognizer = sr
                }
            } catch (t: Throwable) {
                Log.w(TAG, "createSpeechRecognizer($cn) failed: ${t.message}")
                LogExporter.recordSpeechEvent("createRecognizerFailed comp=${cn.packageName} err=${t.javaClass.simpleName}")
            }
        }
        if (!triedOnDevice && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            triedOnDevice = true
            try {
                if (SpeechRecognizer.isOnDeviceRecognitionAvailable(appCtx)) {
                    Log.i(TAG, "creating on-device SpeechRecognizer")
                    return SpeechRecognizer.createOnDeviceSpeechRecognizer(appCtx).also { sr ->
                        sr.setRecognitionListener(listener)
                        recognizer = sr
                    }
                }
            } catch (t: Throwable) {
                Log.w(TAG, "createOnDeviceSpeechRecognizer failed: ${t.message}")
            }
        }
        return try {
            Log.i(TAG, "creating default SpeechRecognizer")
            SpeechRecognizer.createSpeechRecognizer(appCtx).also { sr ->
                sr.setRecognitionListener(listener)
                recognizer = sr
            }
        } catch (t: Throwable) {
            Log.w(TAG, "createSpeechRecognizer failed: ${t.message}")
            createFailures++
            LogExporter.recordSpeechEvent("createDefaultFailed n=$createFailures err=${t.javaClass.simpleName}")
            if (createFailures >= MAX_CREATE_FAILURES || !continuous) {
                triggerFallback("系统语音服务创建失败")
            }
            null
        }
    }

    private fun beginListeningInternal() {
        val sr = ensureRecognizer() ?: run {
            if (continuous && active && createFailures < MAX_CREATE_FAILURES) {
                mainHandler.removeCallbacks(restartRunnable)
                mainHandler.postDelayed(restartRunnable, RESTART_BASE_MS)
            }
            return
        }
        submittedForTurn = false
        lastPartial = ""
        sessionReady = false
        sessionStartedMs = android.os.SystemClock.elapsedRealtime()
        lastAudioActivityMs = sessionStartedMs
        cancelWatchdogs()
        mainHandler.removeCallbacks(spuriousErrCheckRunnable)
        LogExporter.recordSpeechEvent("beginListening continuous=$continuous")
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag())
            putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, context.packageName)
        }
        try {
            sr.startListening(intent)
            mainHandler.postDelayed(readyWatchdogRunnable, READY_TIMEOUT_MS)
            // In PTT mode light up immediately for tactile feedback; in continuous mode
            // wait for onReadyForSpeech so red "聆听中" only shows when ASR is genuinely ready.
            if (!continuous) {
                LiveSpeechStore.onListening(true)
            }
        } catch (t: Throwable) {
            Log.w(TAG, "startListening failed: ${t.message}")
            LogExporter.recordSpeechEvent("startListeningFailed err=${t.javaClass.simpleName}")
            recreateRecognizer()
            if (continuous && active) {
                createFailures++
                if (createFailures >= MAX_CREATE_FAILURES) {
                    triggerFallback("系统语音启动失败")
                } else {
                    mainHandler.removeCallbacks(restartRunnable)
                    mainHandler.postDelayed(restartRunnable, RESTART_BASE_MS)
                }
            } else {
                triggerFallback("系统语音启动失败")
            }
        }
    }

    private val listener = object : RecognitionListener {
        override fun onReadyForSpeech(params: Bundle?) {
            Log.i(TAG, "onReadyForSpeech! (continuous=$continuous pendingStop=$pendingStopAfterReady)")
            LogExporter.recordSpeechEvent("onReadyForSpeech continuous=$continuous pendingStop=$pendingStopAfterReady")
            mainHandler.removeCallbacks(spuriousErrCheckRunnable)
            mainHandler.removeCallbacks(readyWatchdogRunnable)
            mainHandler.removeCallbacks(restartRunnable)
            val now = android.os.SystemClock.elapsedRealtime()
            sessionStartedMs = now
            lastAudioActivityMs = now
            sessionReady = true
            consecutiveErrors = 0
            fatalErrors = 0
            createFailures = 0
            LiveSpeechStore.onListening(true)
            if (continuous && active) {
                mainHandler.removeCallbacks(healthWatchdogRunnable)
                mainHandler.postDelayed(healthWatchdogRunnable, HEALTH_CHECK_INTERVAL_MS)
            }
            if (pendingStopAfterReady && active && !continuous) {
                pendingStopAfterReady = false
                mainHandler.removeCallbacks(pttStopListeningRunnable)
                mainHandler.postDelayed(pttStopListeningRunnable, PTT_PRE_READY_TAIL_MS)
            }
        }

        override fun onBeginningOfSpeech() {
            lastAudioActivityMs = android.os.SystemClock.elapsedRealtime()
            LiveSpeechStore.onListening(true)
        }

        override fun onRmsChanged(rmsdB: Float) {
            lastAudioActivityMs = android.os.SystemClock.elapsedRealtime()
            // Map typical speech RMS dB (-2..10+) into 0..1 smoothly.
            val norm = ((rmsdB + 2f) / 12f).coerceIn(0f, 1f)
            LiveSpeechStore.onLevel(norm)
        }

        override fun onBufferReceived(buffer: ByteArray?) {}

        override fun onEndOfSpeech() {
            lastAudioActivityMs = android.os.SystemClock.elapsedRealtime()
            LiveSpeechStore.onListening(false)
        }

        override fun onError(error: Int) {
            if (!active && !awaitingFinal) return
            Log.i(TAG, "onError code=$error ready=$sessionReady continuous=$continuous awaitingFinal=$awaitingFinal partialLen=${lastPartial.length}")
            LogExporter.recordSpeechEvent("onError code=$error ready=$sessionReady continuous=$continuous partialLen=${lastPartial.length}")
            cancelWatchdogs()

            // HyperOS Xiaomi AsrService emits a spurious ERROR_INSUFFICIENT_PERMISSIONS (9)
            // ~13ms before onReadyForSpeech arrives at ~32ms. Defer briefly when RECORD_AUDIO is granted.
            if (error == SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS &&
                !sessionReady &&
                SayHandCore.hasRecordAudioPermission(context)
            ) {
                mainHandler.removeCallbacks(spuriousErrCheckRunnable)
                mainHandler.postDelayed(spuriousErrCheckRunnable, SPURIOUS_ERR9_WAIT_MS)
                return
            }

            LiveSpeechStore.onListening(false)

            // If PTT was released and we got no match, still submit partial text immediately.
            if (awaitingFinal && (error == SpeechRecognizer.ERROR_NO_MATCH || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT)) {
                pendingStopAfterReady = false
                mainHandler.removeCallbacks(pttStopListeningRunnable)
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

            val shouldRecreate = error == SpeechRecognizer.ERROR_RECOGNIZER_BUSY ||
                error == SpeechRecognizer.ERROR_CLIENT ||
                error == SpeechRecognizer.ERROR_AUDIO ||
                error == SpeechRecognizer.ERROR_SERVER ||
                error == SpeechRecognizer.ERROR_NETWORK ||
                error == SpeechRecognizer.ERROR_NETWORK_TIMEOUT ||
                error == SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS

            if (shouldRecreate) {
                recreateRecognizer()
            }

            if (continuous && active) {
                consecutiveErrors++
                val delay = (RESTART_BASE_MS + (consecutiveErrors.coerceAtMost(6) - 1) * 260L).coerceAtMost(RESTART_MAX_MS)
                mainHandler.removeCallbacks(restartRunnable)
                mainHandler.postDelayed(restartRunnable, delay)
                return
            }

            if (shouldRecreate) {
                fatalErrors++
                if (fatalErrors >= MAX_FATAL_ERRORS) {
                    triggerFallback("系统语音不可用 (code=$error)")
                    return
                }
            }

            if (!continuous) {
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
            cancelWatchdogs()
            pendingStopAfterReady = false
            mainHandler.removeCallbacks(pttStopListeningRunnable)
            mainHandler.removeCallbacks(pttFallbackRunnable)
            lastAudioActivityMs = android.os.SystemClock.elapsedRealtime()
            LiveSpeechStore.onListening(false)
            val best = results
                ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                ?.firstOrNull()
                ?.trim()
                .orEmpty()
                .ifBlank { lastPartial }
            Log.i(TAG, "onResults len=${best.length}")
            LogExporter.recordSpeechEvent("onResults len=${best.length}")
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
            lastAudioActivityMs = android.os.SystemClock.elapsedRealtime()
            Log.i(TAG, "onPartialResults len=${text.length}")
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
        if (!isInstantStopPhrase(cleaned)) {
            if (android.provider.Settings.canDrawOverlays(context) && !FloatingBallService.isRunning) {
                FloatingBallService.start(context)
            }
            if (AppLauncher.tryHandleLocalFastCommand(context, cleaned)) {
                Log.i(TAG, "0-LLM local fast command handled len=${cleaned.length}")
                return
            }
            if (SayHandCore.isLoaded) {
                Log.i(TAG, "submitFinal len=${cleaned.length}")
                SayHandCore.nativeSendText(cleaned)
            }
        } else if (isInstantStopPhrase(cleaned) && isAgentBusy() && SayHandCore.isLoaded) {
            SayHandCore.nativeSendStop()
            LiveSpeechStore.triggerPaused("voice_stop")
        }
    }

    private fun triggerFallback(reason: String) {
        Log.w(TAG, "falling back to cloud ASR: $reason")
        LogExporter.recordSpeechEvent("fallback reason=$reason")
        active = false
        continuous = false
        awaitingFinal = false
        sessionReady = false
        pendingStopAfterReady = false
        cancelWatchdogs()
        mainHandler.removeCallbacks(spuriousErrCheckRunnable)
        mainHandler.removeCallbacks(pttStopListeningRunnable)
        mainHandler.removeCallbacks(pttFallbackRunnable)
        mainHandler.removeCallbacks(restartRunnable)
        recreateRecognizer()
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
        private const val PTT_TAIL_GRACE_MS = 280L
        private const val PTT_PRE_READY_TAIL_MS = 450L
        private const val PTT_FINAL_WAIT_MS = 2200L
        private const val SPURIOUS_ERR9_WAIT_MS = 600L
        private const val READY_TIMEOUT_MS = 3500L
        private const val HEALTH_CHECK_INTERVAL_MS = 4000L
        private const val SILENT_DEAD_MS = 12_000L
        private const val MAX_CONTINUOUS_SESSION_MS = 45_000L
        private const val RESTART_BASE_MS = 380L
        private const val RESTART_MAX_MS = 2000L
        private const val MAX_FATAL_ERRORS = 2
        private const val MAX_CREATE_FAILURES = 3

        private val INSTANT_STOP_PHRASES = setOf(
            "停", "停止", "别动", "停下来", "暂停", "取消", "算了",
            "stop", "cancel", "pause", "halt",
        )

        fun isAvailable(context: Context): Boolean = try {
            val ok = SpeechRecognizer.isRecognitionAvailable(context)
            Log.i(TAG, "isRecognitionAvailable=$ok")
            ok
        } catch (t: Throwable) {
            Log.w(TAG, "isRecognitionAvailable threw: ${t.message}")
            false
        }

        private fun isInstantStopPhrase(raw: String): Boolean {
            val normalized = raw.trim().lowercase().trimEnd('。', '！', '!', '.', '，', ',')
            return normalized in INSTANT_STOP_PHRASES
        }
    }
}
