package com.ufomaker.sayhand

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import android.util.DisplayMetrics
import android.view.WindowManager
import androidx.core.content.ContextCompat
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
    external fun nativeCancelAgentStep()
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
