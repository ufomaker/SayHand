package com.ufomaker.sayhand

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Foreground service hosting Android MediaProjection capture.
 *
 * Strictly follows Android 14+ (API 34-36) ordering:
 * 1. `startForeground(..., FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)`
 * 2. `getMediaProjection(resultCode, data)`
 * 3. `mediaProjection.registerCallback(...)`
 * 4. `mediaProjection.createVirtualDisplay(...)`
 *
 * Improvements adapted from Joyride (fundotinc/joyride v0.1.30, MIT License, Copyright (c) 2026 Thomas Dimson):
 * - Monotonic timestamps (`SystemClock.elapsedRealtime()`) so clock jumps never stall capture.
 * - Even-aligned dimensions and epoch-fenced resize on rotation without restarting MediaProjection.
 * - Static-screen keepalive heartbeat (`1000ms`) so downstream consumers never wait on a screen change.
 */
class ScreenCaptureService : Service() {

    private var mediaProjection: MediaProjection? = null
    private var virtualDisplay: VirtualDisplay? = null
    private var imageReader: ImageReader? = null
    private var captureThread: HandlerThread? = null
    private var captureHandler: Handler? = null
    private var reusableDirectBuf: ByteBuffer? = null
    private var lastFrameBuf: ByteBuffer? = null
    private var lastFrameW: Int = 0
    private var lastFrameH: Int = 0
    private var lastFrameRowStride: Int = 0
    private var lastFramePixelStride: Int = 4
    private var lastFramePushMs: Long = 0L
    private val mainHandler = Handler(Looper.getMainLooper())
    private val resizeEpoch = AtomicLong(0L)

    private val keepaliveRunnable = object : Runnable {
        override fun run() {
            if (!isCapturing || !SayHandCore.isLoaded) return
            val handler = captureHandler ?: return
            val now = SystemClock.elapsedRealtime()
            val buf = lastFrameBuf
            if (buf != null && lastFrameW > 0 && lastFrameH > 0 && now - lastFramePushMs >= STATIC_KEEPALIVE_MS) {
                try {
                    buf.rewind()
                    val count = SayHandCore.nativePushRgbaFrame(
                        w = lastFrameW,
                        h = lastFrameH,
                        rowStride = lastFrameRowStride,
                        pixelStride = lastFramePixelStride,
                        buffer = buf,
                        offset = 0,
                        displayX = 0,
                        displayY = 0,
                        displayIndex = 0,
                    )
                    if (count >= 0) {
                        lastFramePushMs = now
                        lastCaptureElapsedMs = now
                        framesCaptured = count
                    }
                } catch (_: Throwable) {
                }
            }
            handler.postDelayed(this, STATIC_KEEPALIVE_MS)
        }
    }

    private val projectionCallback = object : MediaProjection.Callback() {
        override fun onStop() {
            mainHandler.post {
                stopCaptureInternal()
                stopSelf()
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (!isCapturing) return
        val handler = captureHandler ?: return
        val vd = virtualDisplay ?: return
        val (capW, capH, dpi) = computeEvenCaptureSize()
        if (capW == captureWidth && capH == captureHeight) return
        val epoch = resizeEpoch.incrementAndGet()
        handler.post {
            if (!isCapturing || epoch != resizeEpoch.get()) return@post
            var newReader: ImageReader? = null
            try {
                // Retire previous static frame before changing format (ResizeFence pattern).
                lastFrameBuf = null
                lastFrameW = 0
                lastFrameH = 0
                newReader = createConfiguredImageReader(capW, capH, handler, epoch)
                vd.resize(capW, capH, dpi)
                vd.surface = newReader.surface
                val oldReader = imageReader
                imageReader = newReader
                newReader = null
                captureWidth = capW
                captureHeight = capH
                try {
                    oldReader?.setOnImageAvailableListener(null, null)
                    oldReader?.close()
                } catch (_: Throwable) {
                }
                notifyStateChanged()
            } catch (t: Throwable) {
                try {
                    newReader?.setOnImageAvailableListener(null, null)
                    newReader?.close()
                } catch (_: Throwable) {
                }
                lastError = "录屏分辨率旋转适配失败: ${t.javaClass.simpleName}: ${t.message}"
                notifyStateChanged()
            }
        }
    }

    private fun computeEvenCaptureSize(): Triple<Int, Int, Int> {
        val (rawW, rawH, dpi) = SayHandCore.getScreenMetrics(this)
        val maxEdge = MAX_CAPTURE_EDGE.toFloat()
        val scale = if (max(rawW, rawH) > MAX_CAPTURE_EDGE) {
            maxEdge / max(rawW, rawH).toFloat()
        } else {
            1f
        }
        val capW = if (scale < 1f) {
            ((rawW * scale) / 14f).roundToInt().coerceAtLeast(1) * 14
        } else {
            (rawW / 14).coerceAtLeast(1) * 14
        }
        val capH = if (scale < 1f) {
            ((rawH * scale) / 14f).roundToInt().coerceAtLeast(1) * 14
        } else {
            (rawH / 14).coerceAtLeast(1) * 14
        }
        return Triple(capW, capH, dpi)
    }

    private fun createConfiguredImageReader(
        capW: Int,
        capH: Int,
        handler: Handler,
        epoch: Long,
    ): ImageReader {
        val reader = ImageReader.newInstance(capW, capH, PixelFormat.RGBA_8888, 2)
        reader.setOnImageAvailableListener({ r ->
            if (epoch != resizeEpoch.get()) return@setOnImageAvailableListener
            val image = try {
                r.acquireLatestImage()
            } catch (_: Throwable) {
                null
            } ?: return@setOnImageAvailableListener
            try {
                val now = SystemClock.elapsedRealtime()
                if (now - lastFramePushMs < MIN_FRAME_INTERVAL_MS) {
                    return@setOnImageAvailableListener
                }
                val plane = image.planes.firstOrNull() ?: return@setOnImageAvailableListener
                val srcBuf = plane.buffer
                val offset = srcBuf.position()
                val directBuf: ByteBuffer
                val directOffset: Int
                if (srcBuf.isDirect) {
                    directBuf = srcBuf
                    directOffset = offset
                } else {
                    val rem = srcBuf.remaining()
                    var tmp = reusableDirectBuf
                    if (tmp == null || tmp.capacity() < rem) {
                        tmp = ByteBuffer.allocateDirect(rem)
                        reusableDirectBuf = tmp
                    }
                    tmp.clear()
                    val copy = srcBuf.duplicate()
                    tmp.put(copy)
                    tmp.flip()
                    directBuf = tmp
                    directOffset = 0
                }

                // Cache latest RGBA frame for static-screen keepalive replay.
                val rem = srcBuf.remaining()
                var keep = lastFrameBuf
                if (keep == null || keep.capacity() < rem) {
                    keep = ByteBuffer.allocateDirect(rem)
                    lastFrameBuf = keep
                }
                keep.clear()
                keep.put(srcBuf.duplicate())
                keep.flip()
                lastFrameW = image.width
                lastFrameH = image.height
                lastFrameRowStride = plane.rowStride
                lastFramePixelStride = plane.pixelStride

                if (SayHandCore.isLoaded) {
                    val count = SayHandCore.nativePushRgbaFrame(
                        w = image.width,
                        h = image.height,
                        rowStride = plane.rowStride,
                        pixelStride = plane.pixelStride,
                        buffer = directBuf,
                        offset = directOffset,
                        displayX = 0,
                        displayY = 0,
                        displayIndex = 0,
                    )
                    if (count >= 0) {
                        lastFramePushMs = now
                        lastCaptureElapsedMs = now
                        framesCaptured = count
                        captureWidth = image.width
                        captureHeight = image.height
                        lastError = ""
                        if (count == 1L || count % 10L == 0L) {
                            notifyStateChanged()
                        }
                    } else {
                        lastError = "FrameStore 写入失败"
                    }
                }
            } catch (t: Throwable) {
                lastError = "取帧异常: ${t.javaClass.simpleName}: ${t.message}"
            } finally {
                image.close()
            }
        }, handler)
        return reader
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopCaptureInternal()
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_START -> {
                ensureNotificationChannel()
                val notification = buildNotification()
                try {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        startForeground(
                            NOTIFICATION_ID,
                            notification,
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION,
                        )
                    } else {
                        startForeground(NOTIFICATION_ID, notification)
                    }
                } catch (t: Throwable) {
                    lastError = "startForeground 失败: ${t.javaClass.simpleName}: ${t.message}"
                    isCapturing = false
                    notifyStateChanged()
                    stopSelf()
                    return START_NOT_STICKY
                }

                val resultCode = intent.getIntExtra(EXTRA_RESULT_CODE, 0)
                val dataIntent: Intent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(EXTRA_DATA, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(EXTRA_DATA)
                }
                if (dataIntent == null || resultCode == 0) {
                    lastError = "缺少 MediaProjection 授权凭证"
                    isCapturing = false
                    notifyStateChanged()
                    stopCaptureInternal(removeForeground = true, notify = false)
                    stopSelf()
                    return START_NOT_STICKY
                }
                startCaptureInternal(resultCode, dataIntent)
                return START_NOT_STICKY
            }
            else -> return START_NOT_STICKY
        }
    }

    private fun startCaptureInternal(resultCode: Int, dataIntent: Intent) {
        // Keep the foreground service active with FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION;
        // calling stopForeground() before getMediaProjection() throws SecurityException on API 34+.
        stopCaptureInternal(removeForeground = false, notify = false)
        try {
            val mpm = getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
            val projection = mpm.getMediaProjection(resultCode, dataIntent)
                ?: throw IllegalStateException("getMediaProjection returned null")
            mediaProjection = projection

            val (capW, capH, dpi) = computeEvenCaptureSize()
            captureWidth = capW
            captureHeight = capH

            val thread = HandlerThread("SayHandCapture").apply { start() }
            captureThread = thread
            val handler = Handler(thread.looper)
            captureHandler = handler

            // Required on API 34+ before createVirtualDisplay().
            projection.registerCallback(projectionCallback, handler)

            val epoch = resizeEpoch.incrementAndGet()
            val reader = createConfiguredImageReader(capW, capH, handler, epoch)
            imageReader = reader

            virtualDisplay = projection.createVirtualDisplay(
                "SayHandVirtualDisplay",
                capW,
                capH,
                dpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                reader.surface,
                null,
                handler,
            )

            isCapturing = true
            lastError = ""
            handler.postDelayed(keepaliveRunnable, STATIC_KEEPALIVE_MS)
            SayHandCore.syncRuntimeState(this)
            notifyStateChanged()
        } catch (t: Throwable) {
            lastError = "启动录屏失败: ${t.javaClass.simpleName}: ${t.message}"
            isCapturing = false
            stopCaptureInternal(removeForeground = true, notify = false)
            notifyStateChanged()
            stopSelf()
        }
    }

    private fun stopCaptureInternal(
        removeForeground: Boolean = true,
        notify: Boolean = true,
    ) {
        val wasCapturing = isCapturing
        isCapturing = false
        resizeEpoch.incrementAndGet()
        captureHandler?.removeCallbacks(keepaliveRunnable)
        lastFrameBuf = null
        lastFrameW = 0
        lastFrameH = 0
        try {
            virtualDisplay?.release()
        } catch (_: Throwable) {
        }
        virtualDisplay = null

        try {
            imageReader?.setOnImageAvailableListener(null, null)
            imageReader?.close()
        } catch (_: Throwable) {
        }
        imageReader = null

        val proj = mediaProjection
        mediaProjection = null
        if (proj != null) {
            try {
                proj.unregisterCallback(projectionCallback)
            } catch (_: Throwable) {
            }
            try {
                proj.stop()
            } catch (_: Throwable) {
            }
        }

        val thread = captureThread
        captureThread = null
        captureHandler = null
        reusableDirectBuf = null
        thread?.quitSafely()

        if (removeForeground) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                stopForeground(STOP_FOREGROUND_REMOVE)
            } else {
                @Suppress("DEPRECATION")
                stopForeground(true)
            }
        }

        if (notify) {
            SayHandCore.syncRuntimeState(this)
            if (wasCapturing) {
                notifyStateChanged()
            }
        }
    }

    override fun onDestroy() {
        stopCaptureInternal()
        super.onDestroy()
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            val ch = NotificationChannel(
                CHANNEL_ID,
                getString(R.string.capture_notif_channel),
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = getString(R.string.capture_notif_channel_desc)
                setShowBadge(false)
            }
            nm.createNotificationChannel(ch)
        }
    }

    private fun buildNotification(): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val openPi = PendingIntent.getActivity(this, 1001, openIntent, piFlags)

        val stopIntent = Intent(this, ScreenCaptureService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPi = PendingIntent.getService(this, 1002, stopIntent, piFlags)

        val builder = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_sayhand)
            .setContentTitle(getString(R.string.capture_notif_title))
            .setContentText(getString(R.string.capture_notif_text))
            .setContentIntent(openPi)
            .setCategory(Notification.CATEGORY_SERVICE)
            .setOnlyAlertOnce(true)
            .setShowWhen(true)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .addAction(
                Notification.Action.Builder(
                    android.R.drawable.ic_menu_close_clear_cancel,
                    getString(R.string.notif_action_stop),
                    stopPi,
                ).build()
            )
            .setOngoing(true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
        }
        return builder.build()
    }

    companion object {
        const val ACTION_START = "com.ufomaker.sayhand.action.CAPTURE_START"
        const val ACTION_STOP = "com.ufomaker.sayhand.action.CAPTURE_STOP"
        const val EXTRA_RESULT_CODE = "result_code"
        const val EXTRA_DATA = "projection_data"

        private const val CHANNEL_ID = "sayhand_screen_capture"
        private const val NOTIFICATION_ID = 1001
        private const val MAX_CAPTURE_EDGE = 1274 // 91 * 14: ViT patch-aligned for DeepSeek/OpenAI
        private const val MIN_FRAME_INTERVAL_MS = 80L // ~12.5 fps max when screen changes; zero extra CPU when static
        private const val STATIC_KEEPALIVE_MS = 1_000L // Joyride FrameKeepalive interval

        @Volatile
        var isCapturing: Boolean = false
            private set

        @Volatile
        var framesCaptured: Long = 0L
            private set

        @Volatile
        var lastCaptureElapsedMs: Long = 0L
            private set

        @Volatile
        var captureWidth: Int = 0
            private set

        @Volatile
        var captureHeight: Int = 0
            private set

        @Volatile
        var lastError: String = ""
            private set

        val hasFrames: Boolean
            get() = framesCaptured > 0L

        @Volatile
        var onStateChanged: (() -> Unit)? = null

        private fun notifyStateChanged() {
            onStateChanged?.invoke()
        }

        fun start(context: Context, resultCode: Int, data: Intent): Boolean {
            val intent = Intent(context, ScreenCaptureService::class.java).apply {
                action = ACTION_START
                putExtra(EXTRA_RESULT_CODE, resultCode)
                putExtra(EXTRA_DATA, data)
            }
            return try {
                context.startForegroundService(intent)
                true
            } catch (t: Throwable) {
                lastError = "无法拉起屏幕采集前台服务：${t.javaClass.simpleName}: ${t.message}"
                isCapturing = false
                notifyStateChanged()
                false
            }
        }

        fun stop(context: Context): Boolean {
            val intent = Intent(context, ScreenCaptureService::class.java).apply {
                action = ACTION_STOP
            }
            return try {
                context.startService(intent)
                true
            } catch (t: Throwable) {
                lastError = "停止屏幕采集服务失败：${t.javaClass.simpleName}: ${t.message}"
                notifyStateChanged()
                false
            }
        }
    }
}
