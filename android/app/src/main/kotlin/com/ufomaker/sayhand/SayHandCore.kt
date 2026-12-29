package com.ufomaker.sayhand

import android.content.Context
import android.os.Build
import android.provider.Settings
import android.util.DisplayMetrics
import android.view.WindowManager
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
        } catch (_: Throwable) {
            // Keep UI resilient even if a JNI call throws.
        }
    }
}
