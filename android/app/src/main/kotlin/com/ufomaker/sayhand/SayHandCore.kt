package com.ufomaker.sayhand

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import android.util.DisplayMetrics
import android.util.Log
import android.view.WindowManager
import androidx.core.content.ContextCompat
import org.json.JSONObject
import java.nio.ByteBuffer

/**
 * JNI bridge to the Rust SayHand core (`libsayhand.so`, arm64-v8a).
 */
object SayHandCore {
    val loadError: Throwable? = try {
        System.loadLibrary("c++_shared")
        System.loadLibrary("sayhand")
        null
    } catch (t: Throwable) {
        t
    }

    val isLoaded: Boolean
        get() = loadError == null

    external fun nativeCoreInfo(): String
    external fun nativeInit(filesDir: String): String
    external fun nativeSelfCheck(): String

    external fun nativeSetDisplayInfo(w: Int, h: Int, dpi: Int)
    external fun nativeUpdateA1Status(
        accessibility: String,
        mediaProjection: String,
        overlay: String,
        ballRunning: Boolean,
        capturing: Boolean,
    )
    external fun nativePushRgbaFrame(
        w: Int,
        h: Int,
        rowStride: Int,
        pixelStride: Int,
        buffer: ByteBuffer,
        offset: Int,
        displayX: Int,
        displayY: Int,
        displayIndex: Int,
    ): Long
    external fun nativeCaptureStats(): String

    // A2 voice & settings JNI entrypoints
    external fun nativeUpdateVoiceStatus(
        micPermission: String,
        notifPermission: String,
        serviceRunning: Boolean,
        sampleRate: Int,
    )
    external fun nativeUpdateKeepAliveStatus(batteryExempt: Boolean)
    external fun nativeSetLaunchableApps(appsJson: String)
    external fun nativeStartVoiceSession(mode: String, sampleRate: Int): String
    external fun nativeStopVoiceSession(): String
    external fun nativeCancelTranscribe(): String
    external fun nativeRetryTranscribe(): String
    external fun nativePushPcm16(samples: ShortArray, count: Int, sampleRate: Int): Float
    external fun nativeVoiceStatus(): String

    // Closed-loop screenshot -> model -> accessibility action entrypoints
    external fun nativePlanAgentStep(
        task: String,
        step: Int,
        maxSteps: Int,
        historyJson: String,
        screenW: Int,
        screenH: Int,
    ): String
    external fun nativePlanAgentStepExt(
        task: String,
        step: Int,
        maxSteps: Int,
        historyJson: String,
        screenW: Int,
        screenH: Int,
        uiTreeText: String,
        meanwhileNote: String,
        prevUnmoved: Boolean,
    ): String
    external fun nativeBeginAgentTask()
    external fun nativeStartAgentStepExt(
        task: String,
        step: Int,
        maxSteps: Int,
        historyJson: String,
        screenW: Int,
        screenH: Int,
        uiTreeText: String,
        meanwhileNote: String,
        prevUnmoved: Boolean,
    ): Long
    external fun nativePollAgentStepEvent(stepGen: Long, timeoutMs: Long): String
    external fun nativeResetAgentSession()
    external fun nativeMarkActionStart()
    external fun nativeWaitScreenSettle(firstMs: Long, quietMs: Long, maxMs: Long): Boolean
    external fun nativeWarmModelLine()
    external fun nativeSnapshotPreActionFrame(tapX: Int, tapY: Int): Boolean
    external fun nativeCheckScreenChanged(tapX: Int, tapY: Int, radiusPx: Int): String
    external fun nativeCancelAgentStep()
    external fun nativeCheckPhrases(utterance: String, addedLen: Int): String

    data class PhraseCheck(
        val isStop: Boolean = false,
        val endsInStop: Boolean = false,
        val isConfirm: Boolean = false,
        val isRefuse: Boolean = false,
        val turnedAround: Boolean = false,
    )

    fun checkPhrases(utterance: String, addedLen: Int = 0): PhraseCheck {
        if (!isLoaded || utterance.isBlank()) return PhraseCheck()
        return runCatching {
            val obj = JSONObject(nativeCheckPhrases(utterance, addedLen))
            PhraseCheck(
                isStop = obj.optBoolean("is_stop", false),
                endsInStop = obj.optBoolean("ends_in_stop", false),
                isConfirm = obj.optBoolean("is_confirm", false),
                isRefuse = obj.optBoolean("is_refuse", false),
                turnedAround = obj.optBoolean("turned_around", false),
            )
        }.getOrDefault(PhraseCheck())
    }
    external fun nativeLoadSettings(): String
    external fun nativeLoadSettingsForEdit(): String
    external fun nativeSaveSettings(rawJson: String): String
    external fun nativeClearKeys(): String

    // A3 Keystore, ChatGPT OAuth & quota JNI entrypoints
    external fun nativeClearKey(name: String): String
    external fun nativeStartChatGptLogin(fresh: Boolean): String
    external fun nativeCancelChatGptLogin(): String
    external fun nativeChatGptLogout(): String
    external fun nativeChatGptStatus(): String
    external fun nativeQuotaStatus(): String
    external fun nativeRefreshQuota(): String

    // MiniCPM-o 5.5 full-duplex audio output, barge-in interrupt, omni frames, hybrid GPT escalation & FC tool bridge
    external fun nativeDrainMiniCpmAudio(maxSamples: Int): FloatArray
    external fun nativeTakeMiniCpmInterruptFlag(): Boolean
    external fun nativePollMiniCpmToolCall(): String
    external fun nativeSubmitMiniCpmToolResult(toolCallId: String, content: String): Boolean
    external fun nativePushMiniCpmOmniFrameFromStore(): Int
    external fun nativePushMiniCpmVideoFrame(jpegB64: String): Boolean
    external fun nativePushMiniCpmStandaloneEvent(eventId: String, content: String): Boolean
    external fun nativeEvaluateHybridTrigger(
        phase: String,
        confidence: Double,
        reasonHint: String,
        normX: Double,
        normY: Double,
        screenChanged: Boolean,
        regionChanged: Boolean,
    ): String
    external fun nativePlanHybridEscalation(
        task: String,
        step: Int,
        maxSteps: Int,
        historyJson: String,
        screenW: Int,
        screenH: Int,
        uiTreeText: String,
        contextNote: String,
        reason: String,
        hintX: Int,
        hintY: Int,
    ): String
    external fun nativeGetUploadDimensions(screenW: Int, screenH: Int, isHybrid: Boolean): Long

    fun getUploadDimensions(screenW: Int, screenH: Int, isHybrid: Boolean): Pair<Int, Int> {
        if (!isLoaded || screenW <= 0 || screenH <= 0) {
            return screenW.coerceAtLeast(1) to screenH.coerceAtLeast(1)
        }
        return runCatching {
            val packed = nativeGetUploadDimensions(screenW, screenH, isHybrid)
            val w = (packed ushr 32).toInt().coerceAtLeast(1)
            val h = (packed and 0xffff_ffffL).toInt().coerceAtLeast(1)
            w to h
        }.getOrElse {
            screenW.coerceAtLeast(1) to screenH.coerceAtLeast(1)
        }
    }

    fun getScreenMetrics(context: Context): Triple<Int, Int, Int> {
        val wm = context.getSystemService(Context.WINDOW_SERVICE) as WindowManager
        val dpi = context.resources.displayMetrics.densityDpi
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val b = wm.maximumWindowMetrics.bounds
            Triple(b.width().coerceAtLeast(1), b.height().coerceAtLeast(1), dpi)
        } else {
            val dm = DisplayMetrics()
            @Suppress("DEPRECATION")
            wm.defaultDisplay.getRealMetrics(dm)
            Triple(dm.widthPixels.coerceAtLeast(1), dm.heightPixels.coerceAtLeast(1), dm.densityDpi)
        }
    }

    fun hasRecordAudioPermission(context: Context): Boolean =
        ContextCompat.checkSelfPermission(
            context,
            android.Manifest.permission.RECORD_AUDIO,
        ) == PackageManager.PERMISSION_GRANTED

    fun hasNotificationsPermission(context: Context): Boolean =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            ContextCompat.checkSelfPermission(
                context,
                android.Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
        } else {
            true
        }

    fun micStatusString(context: Context): String =
        if (hasRecordAudioPermission(context)) "granted" else "not_granted"

    fun notifStatusString(context: Context): String =
        if (hasNotificationsPermission(context)) "granted" else "not_granted"

    fun overlayStatusString(context: Context): String = when {
        FloatingBallService.isRunning -> "running"
        Settings.canDrawOverlays(context) -> "granted"
        else -> "not_granted"
    }

    fun mediaProjectionStatusString(): String = when {
        ScreenCaptureService.isCapturing -> "capturing"
        ScreenCaptureService.hasFrames -> "granted"
        else -> "not_granted"
    }

    private const val TAG = "SayHandCore"
    private const val PREFS_BOOTSTRAP = "sayhand_bootstrap"
    private const val KEY_SEED_XIAOMA_URL_V1 = "seeded_xiaoma_url_v1"
    private const val KEY_SEED_XIAOMA_KEY_V1 = "seeded_xiaoma_key_v1"
    private const val KEY_SEED_OFFICIAL_OPENAI_KEY_V1 = "seeded_official_openai_key_v1"
    private const val KEY_SEED_MINICPM_KEY_V1 = "seeded_minicpm_key_v1"
    private val initLock = Any()

    /**
     * Initializes the Rust core and, on first launch only (per slot), seeds any build-injected
     * preset URL/keys into isolated Android Keystore slots without overwriting user values.
     */
    fun ensureInitializedAndSeeded(context: Context) {
        if (!isLoaded) return
        val appCtx = context.applicationContext ?: context
        synchronized(initLock) {
            nativeInit(appCtx.filesDir.absolutePath)
            seedDefaultsIfNeeded(appCtx)
        }
    }

    private fun seedDefaultsIfNeeded(context: Context) {
        val defaultXiaomaUrl = BuildConfig.DEFAULT_XIAOMA_URL.trim()
        val defaultXiaomaKey = BuildConfig.DEFAULT_XIAOMA_KEY.trim()
        val defaultOfficialKey = BuildConfig.DEFAULT_OFFICIAL_OPENAI_KEY.trim()
        val defaultMiniCpmKey = BuildConfig.DEFAULT_MINICPM_KEY.trim()
        if (defaultXiaomaUrl.isEmpty() && defaultXiaomaKey.isEmpty() && defaultOfficialKey.isEmpty() && defaultMiniCpmKey.isEmpty()) {
            return
        }

        val prefs = context.getSharedPreferences(PREFS_BOOTSTRAP, Context.MODE_PRIVATE)
        val needXiaomaUrl = defaultXiaomaUrl.isNotEmpty() && !prefs.getBoolean(KEY_SEED_XIAOMA_URL_V1, false)
        val needXiaomaKey = defaultXiaomaKey.isNotEmpty() && !prefs.getBoolean(KEY_SEED_XIAOMA_KEY_V1, false)
        val needOfficialKey = defaultOfficialKey.isNotEmpty() && !prefs.getBoolean(KEY_SEED_OFFICIAL_OPENAI_KEY_V1, false)
        val needMiniCpmKey = defaultMiniCpmKey.isNotEmpty() && !prefs.getBoolean(KEY_SEED_MINICPM_KEY_V1, false)
        if (!needXiaomaUrl && !needXiaomaKey && !needOfficialKey && !needMiniCpmKey) {
            return
        }

        try {
            val current = JSONObject(nativeLoadSettings())
            val keysObj = current.optJSONObject("keys")
            val hasXiaoma = keysObj?.optJSONObject("xiaoma_key")?.optBoolean("has", false) == true
            val hasOfficial = keysObj?.optJSONObject("official_openai_key")?.optBoolean("has", false) == true
            val hasMiniCpm = keysObj?.optJSONObject("minicpm_key")?.optBoolean("has", false) == true
            val curProviderUrl = current.optString("provider_url", "").trim()
            val curProviderModel = current.optString("provider_model", "").trim()
            val curXiaomaUrl = current.optString("xiaoma_url", "").trim()

            val patch = JSONObject()
            if (needXiaomaUrl) {
                if (curXiaomaUrl.isEmpty()) {
                    patch.put("xiaoma_url", defaultXiaomaUrl)
                }
                if (curProviderUrl.isEmpty()) {
                    patch.put("provider_url", defaultXiaomaUrl)
                    if (curProviderModel.isEmpty() || curProviderModel == "gpt-6.1-terra") {
                        patch.put("provider_model", "codex/gpt-6.1-terra")
                    }
                }
            }
            if (needXiaomaKey && !hasXiaoma) {
                patch.put("xiaoma_key", defaultXiaomaKey)
            }
            if (needOfficialKey && !hasOfficial) {
                patch.put("official_openai_key", defaultOfficialKey)
            }
            if (needMiniCpmKey && !hasMiniCpm) {
                patch.put("minicpm_key", defaultMiniCpmKey)
            }

            if (patch.length() == 0) {
                val ed = prefs.edit()
                if (needXiaomaUrl) ed.putBoolean(KEY_SEED_XIAOMA_URL_V1, true)
                if (needXiaomaKey) ed.putBoolean(KEY_SEED_XIAOMA_KEY_V1, true)
                if (needOfficialKey) ed.putBoolean(KEY_SEED_OFFICIAL_OPENAI_KEY_V1, true)
                if (needMiniCpmKey) ed.putBoolean(KEY_SEED_MINICPM_KEY_V1, true)
                ed.apply()
                return
            }

            val res = JSONObject(nativeSaveSettings(patch.toString()))
            if (!res.optBoolean("ok", false)) {
                Log.w(TAG, "preset defaults seed failed: ${res.optString("error", "unknown")}")
                return
            }

            val updated = res.optJSONObject("settings") ?: JSONObject(nativeLoadSettings())
            val updatedKeys = updated.optJSONObject("keys")
            val xiaomaObj = updatedKeys?.optJSONObject("xiaoma_key")
            val officialObj = updatedKeys?.optJSONObject("official_openai_key")
            val miniCpmObj = updatedKeys?.optJSONObject("minicpm_key")
            val urlOk = !needXiaomaUrl ||
                updated.optString("xiaoma_url", "").isNotEmpty() ||
                updated.optString("provider_url", "").isNotEmpty()
            val xiaomaOk = !needXiaomaKey || xiaomaObj?.optBoolean("has", false) == true
            val officialOk = !needOfficialKey || officialObj?.optBoolean("has", false) == true
            val miniCpmOk = !needMiniCpmKey || miniCpmObj?.optBoolean("has", false) == true
            val ed = prefs.edit()
            if (needXiaomaUrl && urlOk) ed.putBoolean(KEY_SEED_XIAOMA_URL_V1, true)
            if (needXiaomaKey && xiaomaOk) ed.putBoolean(KEY_SEED_XIAOMA_KEY_V1, true)
            if (needOfficialKey && officialOk) ed.putBoolean(KEY_SEED_OFFICIAL_OPENAI_KEY_V1, true)
            if (needMiniCpmKey && miniCpmOk) ed.putBoolean(KEY_SEED_MINICPM_KEY_V1, true)
            ed.apply()
            if (urlOk && xiaomaOk && officialOk && miniCpmOk) {
                Log.i(
                    TAG,
                    "preset defaults seeded: provider_url=${updated.optString("provider_url")} " +
                        "xiaoma_tail=${xiaomaObj?.optString("tail", "")} " +
                        "official_tail=${officialObj?.optString("tail", "")} " +
                        "minicpm_tail=${miniCpmObj?.optString("tail", "")} " +
                        "plaintext_on_disk=${updated.optBoolean("plaintext_keys_on_disk", false)}",
                )
            } else {
                Log.w(TAG, "preset defaults seed incomplete: urlOk=$urlOk xiaomaOk=$xiaomaOk officialOk=$officialOk minicpmOk=$miniCpmOk")
            }
        } catch (t: Throwable) {
            Log.w(TAG, "preset defaults seed error: ${t.javaClass.simpleName}: ${t.message}")
        }
    }

    @Volatile
    var lastSyncError: String = ""
        private set

    fun configuredSampleRate(): Int {
        if (!isLoaded) return 16000
        return try {
            val obj = org.json.JSONObject(nativeLoadSettings())
            val sr = obj.optInt("sample_rate", 16000)
            if (sr == 48000) 48000 else 16000
        } catch (t: Throwable) {
            lastSyncError = "读取采样率配置异常：${t.javaClass.simpleName}: ${t.message}"
            16000
        }
    }

    fun isIgnoringBatteryOptimizations(context: Context): Boolean =
        KeepAliveHelper.isIgnoringBatteryOptimizations(context)

    fun syncRuntimeState(context: Context) {
        if (!isLoaded) return
        try {
            val (w, h, dpi) = getScreenMetrics(context)
            nativeSetDisplayInfo(w, h, dpi)
            val a11y = SayHandAccessibilityService.statusString(context)
            val mp = mediaProjectionStatusString()
            val ov = overlayStatusString(context)
            nativeUpdateA1Status(
                accessibility = a11y,
                mediaProjection = mp,
                overlay = ov,
                ballRunning = FloatingBallService.isRunning,
                capturing = ScreenCaptureService.isCapturing,
            )
            nativeUpdateVoiceStatus(
                micPermission = micStatusString(context),
                notifPermission = notifStatusString(context),
                serviceRunning = VoiceForegroundService.isRunning,
                sampleRate = VoiceForegroundService.activeSampleRate,
            )
            nativeUpdateKeepAliveStatus(isIgnoringBatteryOptimizations(context))
            lastSyncError = ""
        } catch (t: Throwable) {
            lastSyncError = "状态同步异常：${t.javaClass.simpleName}: ${t.message}"
        }
    }
}
