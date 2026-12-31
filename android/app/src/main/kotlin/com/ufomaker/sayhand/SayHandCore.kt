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
 * Slim unified JNI bridge to the Rust SayHand v0.3.0 core (`libsayhand.so`, arm64-v8a).
 * Matches Windows & macOS v0.3.0 1:1 (`src/android/jni_bridge.rs`).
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

    // Core lifecycle & diagnostics
    external fun nativeInit(filesDir: String): String
    external fun nativeCoreInfo(): String
    external fun nativeSelfCheck(): String

    // Permissions, display & capture
    external fun nativeSetPermissions(
        accessibility: Boolean,
        overlay: Boolean,
        recordAudio: Boolean,
        mediaProjection: Boolean,
        batteryIgnored: Boolean,
    )
    external fun nativeUpdateA1Status(
        accessibility: String,
        mediaProjection: String,
        overlay: String,
        ballRunning: Boolean,
        capturing: Boolean,
    )
    external fun nativeUpdateVoiceStatus(
        micPermission: String,
        notifPermission: String,
        serviceRunning: Boolean,
        sampleRate: Int,
    )
    external fun nativeUpdateKeepAliveStatus(batteryExempt: Boolean)
    external fun nativeSetDisplayInfo(w: Int, h: Int, dpi: Int)
    external fun nativeSetInstalledApps(apps: String)
    external fun nativeSetCapturing(capturing: Boolean)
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

    // Unified v0.3.0 Agent runtime controls
    external fun nativeReloadRuntime()
    external fun nativeAgentStatus(): String
    external fun nativeDrainSubtitles(): String
    external fun nativeSendTalk(down: Boolean)
    external fun nativeSendText(text: String)
    external fun nativeSendStop()
    external fun nativeSendConfirm(yes: Boolean)
    external fun nativeSendTakeover(x: Int, y: Int)
    external fun nativePushPcm16(samples: ShortArray, count: Int, sampleRate: Int): Float
    external fun nativeModelSummary(): String

    // Unified v0.3.0 WebView Settings bridge (`assets/settings.html`)
    external fun nativeSettingsHtml(): String
    external fun nativeSettingsOpen(page: String)
    external fun nativeSettingsClose()
    external fun nativeSettingsPostMessage(json: String)
    external fun nativeSettingsPollMessages(): String
    external fun nativeSettingsClipboardPaste(text: String)
    external fun nativeSetHotkeyLabel(label: String)

    private val initLock = Any()

    @Volatile
    var lastSyncError: String = ""
        private set

    fun ensureInitialized(context: Context) {
        if (!isLoaded) return
        val appCtx = context.applicationContext ?: context
        synchronized(initLock) {
            SayHandActionBridge.setAppContext(appCtx)
            val (w, h, dpi) = getScreenMetrics(appCtx)
            nativeSetDisplayInfo(w, h, dpi)
            val apps = runCatching { AppLauncher.getTopLaunchableAppNames(appCtx, 80).joinToString("、") }.getOrDefault("")
            if (apps.isNotEmpty()) {
                nativeSetInstalledApps(apps)
            }
            seedPresetKeyIfMissing(appCtx)
            nativeInit(appCtx.filesDir.absolutePath)
            nativeSetHotkeyLabel(HotkeyPrefs.displayLabel(appCtx))
        }
    }

    private fun seedPresetKeyIfMissing(appCtx: Context) {
        val preset = BuildConfig.DEFAULT_OFFICIAL_OPENAI_KEY
        if (preset.isBlank()) return
        val envFile = java.io.File(appCtx.filesDir, ".env")
        if (envFile.exists()) return
        runCatching {
            envFile.writeText("OPENAI_API_KEY=$preset\n", Charsets.UTF_8)
            envFile.setReadable(false, false)
            envFile.setReadable(true, true)
            envFile.setWritable(false, false)
            envFile.setWritable(true, true)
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

    fun isIgnoringBatteryOptimizations(context: Context): Boolean =
        KeepAliveHelper.isIgnoringBatteryOptimizations(context)

    fun syncRuntimeState(context: Context) {
        if (!isLoaded) return
        try {
            SayHandActionBridge.setAppContext(context)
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
                sampleRate = VoiceForegroundService.SAMPLE_RATE,
            )
            nativeUpdateKeepAliveStatus(isIgnoringBatteryOptimizations(context))
            lastSyncError = ""
        } catch (t: Throwable) {
            lastSyncError = "状态同步异常：${t.javaClass.simpleName}: ${t.message}"
        }
    }
}
