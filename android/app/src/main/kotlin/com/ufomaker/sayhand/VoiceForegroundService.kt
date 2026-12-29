package com.ufomaker.sayhand

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.os.IBinder
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlin.math.abs

/**
 * Foreground service hosting microphone capture (`FOREGROUND_SERVICE_TYPE_MICROPHONE`, A2).
 *
 * Supports two modes backed by the Rust core via JNI:
 * - PTT (`ACTION_START_PTT` -> `ACTION_STOP_PTT`): whole-utterance recording -> `Transcriber::write_down`.
 * - Open-mic (`ACTION_START_OPEN_MIC`): always-on realtime voice -> `Listener` WebSocket (or local VAD + level meter).
 */
class VoiceForegroundService : Service() {

    private var audioRecord: AudioRecord? = null
    private var captureThread: Thread? = null
    private val keepRecording = AtomicBoolean(false)

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START_PTT -> startMode(intent, MODE_PTT)
            ACTION_START_OPEN_MIC -> startMode(intent, MODE_OPEN_MIC)
            ACTION_STOP_PTT -> {
                stopAudioLoop()
                if (SayHandCore.isLoaded) {
                    try {
                        SayHandCore.nativeStopVoiceSession()
                    } catch (_: Throwable) {
                    }
                }
                isRunning = false
                currentMode = MODE_IDLE
                SayHandCore.syncRuntimeState(this)
                notifyStateChanged()
                removeForegroundAndStop()
            }
            ACTION_STOP -> {
                stopEverything()
                removeForegroundAndStop()
            }
            else -> return START_NOT_STICKY
        }
        return START_NOT_STICKY
    }

    private fun startMode(intent: Intent, mode: String) {
        if (!SayHandCore.hasRecordAudioPermission(this)) {
            lastError = "缺少麦克风权限 (RECORD_AUDIO)，请先在权限引导页授权"
            isRunning = false
            currentMode = MODE_IDLE
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }

        ensureNotificationChannel()
        val notif = buildNotification(mode)
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                startForeground(
                    NOTIFICATION_ID,
                    notif,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE,
                )
            } else {
                startForeground(NOTIFICATION_ID, notif)
            }
        } catch (t: Throwable) {
            lastError = "启动麦克风前台服务失败: ${t.javaClass.simpleName}: ${t.message}"
            isRunning = false
            currentMode = MODE_IDLE
            notifyStateChanged()
            stopSelf()
            return
        }

        // Stop any previous capture loop while keeping foreground state active.
        stopAudioLoop()

        val requestedRate = intent.getIntExtra(EXTRA_SAMPLE_RATE, SayHandCore.configuredSampleRate())
            .let { if (it == 48000) 48000 else 16000 }

        val opened = openAudioRecord(requestedRate)
        if (opened == null) {
            lastError = "AudioRecord 初始化失败（16k/48k 均不可用）"
            isRunning = false
            currentMode = MODE_IDLE
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }

        val (record, actualRate, readBufSize) = opened
        audioRecord = record
        activeSampleRate = actualRate
        currentMode = mode
        isRunning = true
        lastError = ""
        currentLevel = 0f

        if (SayHandCore.isLoaded) {
            try {
                SayHandCore.nativeInit(filesDir.absolutePath)
                SayHandCore.nativeUpdateVoiceStatus(
                    micPermission = SayHandCore.micStatusString(this),
                    notifPermission = SayHandCore.notifStatusString(this),
                    serviceRunning = true,
                    sampleRate = actualRate,
                )
                SayHandCore.nativeStartVoiceSession(mode, actualRate)
            } catch (t: Throwable) {
                lastError = "Rust 语音会话启动异常: ${t.javaClass.simpleName}: ${t.message}"
            }
        }

        keepRecording.set(true)
        try {
            record.startRecording()
        } catch (t: Throwable) {
            lastError = "AudioRecord.startRecording 失败: ${t.javaClass.simpleName}: ${t.message}"
            stopEverything()
            removeForegroundAndStop()
            return
        }

        notifyStateChanged()

        captureThread = thread(name = "SayHandAudioCapture", isDaemon = true) {
            val buf = ShortArray(readBufSize.coerceAtLeast(1024))
            var lastUiPushMs = 0L
            while (keepRecording.get()) {
                val n = try {
                    record.read(buf, 0, buf.size)
                } catch (t: Throwable) {
                    lastError = "音频读取异常: ${t.javaClass.simpleName}: ${t.message}"
                    break
                }
                if (n > 0) {
                    val lvl = if (SayHandCore.isLoaded) {
                        try {
                            SayHandCore.nativePushPcm16(buf, n, actualRate)
                        } catch (_: Throwable) {
                            computePeak(buf, n)
                        }
                    } else {
                        computePeak(buf, n)
                    }
                    if (lvl >= 0f) {
                        currentLevel = lvl
                    }
                    val now = System.currentTimeMillis()
                    if (now - lastUiPushMs >= 120L) {
                        lastUiPushMs = now
                        notifyStateChanged()
                    }
                } else if (n < 0) {
                    lastError = "AudioRecord.read 返回错误码 $n"
                    break
                }
            }
            if (keepRecording.get()) {
                // Loop exited unexpectedly
                isRunning = false
                currentMode = MODE_IDLE
                notifyStateChanged()
            }
        }
    }

    @SuppressLint("MissingPermission")
    private fun openAudioRecord(preferredRate: Int): Triple<AudioRecord, Int, Int>? {
        val rates = if (preferredRate == 48000) listOf(48000, 16000) else listOf(16000, 48000)
        val sources = listOf(MediaRecorder.AudioSource.VOICE_RECOGNITION, MediaRecorder.AudioSource.MIC)
        for (rate in rates) {
            val minBytes = AudioRecord.getMinBufferSize(
                rate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            if (minBytes <= 0) continue
            val chunkShorts = (rate * 40) / 1000 // 40ms frame
            val bufferBytes = maxOf(minBytes * 2, chunkShorts * 2 * 4)
            for (src in sources) {
                try {
                    val rec = AudioRecord(
                        src,
                        rate,
                        AudioFormat.CHANNEL_IN_MONO,
                        AudioFormat.ENCODING_PCM_16BIT,
                        bufferBytes,
                    )
                    if (rec.state == AudioRecord.STATE_INITIALIZED) {
                        return Triple(rec, rate, chunkShorts)
                    }
                    rec.release()
                } catch (_: Throwable) {
                }
            }
        }
        return null
    }

    private fun computePeak(buf: ShortArray, count: Int): Float {
        var max = 0
        for (i in 0 until count) {
            val v = abs(buf[i].toInt())
            if (v > max) max = v
        }
        return (max / 32768f).coerceIn(0f, 1f)
    }

    private fun stopAudioLoop() {
        keepRecording.set(false)
        val rec = audioRecord
        audioRecord = null
        if (rec != null) {
            try {
                if (rec.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
                    rec.stop()
                }
            } catch (_: Throwable) {
            }
            try {
                rec.release()
            } catch (_: Throwable) {
            }
        }
        val th = captureThread
        captureThread = null
        if (th != null && th !== Thread.currentThread()) {
            try {
                th.join(300L)
            } catch (_: InterruptedException) {
            }
        }
        currentLevel = 0f
    }

    private fun stopEverything() {
        stopAudioLoop()
        if (SayHandCore.isLoaded) {
            try {
                SayHandCore.nativeStopVoiceSession()
            } catch (_: Throwable) {
            }
        }
        isRunning = false
        currentMode = MODE_IDLE
        SayHandCore.syncRuntimeState(this)
        notifyStateChanged()
    }

    private fun removeForegroundAndStop() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
        stopSelf()
    }

    override fun onDestroy() {
        stopEverything()
        super.onDestroy()
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            val ch = NotificationChannel(
                CHANNEL_ID,
                getString(R.string.voice_notif_channel),
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "SayHand A2 microphone foreground service"
            }
            nm.createNotificationChannel(ch)
        }
    }

    private fun buildNotification(mode: String): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val openPi = PendingIntent.getActivity(this, 0, openIntent, piFlags)

        val stopIntent = Intent(this, VoiceForegroundService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPi = PendingIntent.getService(this, 1, stopIntent, piFlags)

        val titleRes = if (mode == MODE_OPEN_MIC) {
            R.string.voice_notif_title_open
        } else {
            R.string.voice_notif_title_ptt
        }

        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setContentTitle(getString(titleRes))
            .setContentText(getString(R.string.voice_notif_text))
            .setContentIntent(openPi)
            .addAction(
                Notification.Action.Builder(
                    android.R.drawable.ic_menu_close_clear_cancel,
                    "停止",
                    stopPi,
                ).build()
            )
            .setOngoing(true)
            .build()
    }

    companion object {
        const val ACTION_START_PTT = "com.ufomaker.sayhand.action.VOICE_START_PTT"
        const val ACTION_STOP_PTT = "com.ufomaker.sayhand.action.VOICE_STOP_PTT"
        const val ACTION_START_OPEN_MIC = "com.ufomaker.sayhand.action.VOICE_START_OPEN_MIC"
        const val ACTION_STOP = "com.ufomaker.sayhand.action.VOICE_STOP"
        const val EXTRA_SAMPLE_RATE = "sample_rate"

        const val MODE_IDLE = "idle"
        const val MODE_PTT = "ptt"
        const val MODE_OPEN_MIC = "open_mic"

        private const val CHANNEL_ID = "sayhand_voice_capture"
        private const val NOTIFICATION_ID = 1002

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var currentMode: String = MODE_IDLE
            private set

        @Volatile
        var activeSampleRate: Int = 16000
            private set

        @Volatile
        var currentLevel: Float = 0f
            private set

        @Volatile
        var lastError: String = ""
            private set

        @Volatile
        var onStateChanged: (() -> Unit)? = null

        private fun notifyStateChanged() {
            onStateChanged?.invoke()
        }

        fun startPtt(context: Context, sampleRate: Int = SayHandCore.configuredSampleRate()) {
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_START_PTT
                putExtra(EXTRA_SAMPLE_RATE, sampleRate)
            }
            context.startForegroundService(intent)
        }

        fun stopPtt(context: Context) {
            if (!isRunning) return
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_STOP_PTT
            }
            context.startService(intent)
        }

        fun startOpenMic(context: Context, sampleRate: Int = SayHandCore.configuredSampleRate()) {
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_START_OPEN_MIC
                putExtra(EXTRA_SAMPLE_RATE, sampleRate)
            }
            context.startForegroundService(intent)
        }

        fun stop(context: Context) {
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_STOP
            }
            context.startService(intent)
        }
    }
}
