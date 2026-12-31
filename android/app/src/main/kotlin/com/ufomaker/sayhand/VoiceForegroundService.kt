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
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Unified microphone foreground service (`FOREGROUND_SERVICE_TYPE_MICROPHONE`).
 * - Primary path (PhoneDive instant feel): Android system streaming `SpeechRecognizer`
 *   ([AndroidSpeechEngine]) pushing real-time partial words into [LiveSpeechStore]
 *   and sending finalized commands directly via `SayHandCore.nativeSendText`.
 * - Automatic fallback: 16 kHz MONO PCM16 `AudioRecord` feeding `SayHandCore.nativePushPcm16`
 *   if system ASR is unavailable or encounters repeated fatal errors.
 */
class VoiceForegroundService : Service() {

    private var speechEngine: AndroidSpeechEngine? = null
    private var audioRecord: AudioRecord? = null
    private var captureThread: Thread? = null
    private val loopActive = AtomicBoolean(false)
    private var usingCloudFallback = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        speechEngine = AndroidSpeechEngine(
            context = this,
            onFallbackToCloud = { reason ->
                Log.w(TAG, "switching to cloud ASR fallback: $reason")
                usingCloudFallback = true
                activeEngineLabel = "云端转写"
                LiveSpeechStore.setEngineMode(LiveSpeechStore.ENGINE_CLOUD_ASR)
                if (isRunning && currentMode != MODE_IDLE) {
                    if (currentMode == MODE_PTT) {
                        startCloudCapture(MODE_PTT)
                        if (SayHandCore.isLoaded) SayHandCore.nativeSendTalk(true)
                    } else {
                        startCloudCapture(MODE_OPEN_MIC)
                    }
                }
            },
            onPttFinished = {
                if (!usingCloudFallback && (currentMode == MODE_PTT || currentMode == MODE_SINGLE_TURN)) {
                    isRunning = false
                    currentMode = MODE_IDLE
                    SayHandCore.syncRuntimeState(this)
                    notifyStateChanged()
                    removeForegroundAndStop()
                }
            },
        )
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START_PTT -> startMode(MODE_PTT)
            ACTION_STOP_PTT -> {
                if (usingCloudFallback) {
                    if (SayHandCore.isLoaded) SayHandCore.nativeSendTalk(false)
                    stopCloudCapture()
                    removeForegroundAndStop()
                } else {
                    speechEngine?.stopPtt()
                }
            }
            ACTION_START_SINGLE_TURN -> startMode(MODE_SINGLE_TURN)
            ACTION_START_OPEN_MIC -> startMode(MODE_OPEN_MIC)
            ACTION_STOP -> {
                if (usingCloudFallback) {
                    if (currentMode == MODE_PTT && SayHandCore.isLoaded) SayHandCore.nativeSendTalk(false)
                    stopCloudCapture()
                } else {
                    speechEngine?.stop()
                    isRunning = false
                    currentMode = MODE_IDLE
                    SayHandCore.syncRuntimeState(this)
                    notifyStateChanged()
                }
                removeForegroundAndStop()
            }
            else -> return START_NOT_STICKY
        }
        return START_NOT_STICKY
    }

    private fun startMode(mode: String) {
        if (!SayHandCore.hasRecordAudioPermission(this)) {
            setError("缺少麦克风权限 (RECORD_AUDIO)")
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }
        SayHandCore.ensureInitialized(this)
        ensureForeground(mode)
        lastError = ""
        currentMode = mode
        isRunning = true

        val canUseSystemAsr = !forceCloud && AndroidSpeechEngine.isAvailable(this)
        if (canUseSystemAsr) {
            usingCloudFallback = false
            activeEngineLabel = "极速流式识别"
            stopCloudCaptureOnly()
            SayHandCore.syncRuntimeState(this)
            notifyStateChanged()
            when (mode) {
                MODE_PTT -> speechEngine?.startPtt()
                MODE_SINGLE_TURN -> speechEngine?.startSingleTurn()
                else -> speechEngine?.startOpenMic()
            }
        } else {
            usingCloudFallback = true
            activeEngineLabel = "云端转写"
            LiveSpeechStore.setEngineMode(LiveSpeechStore.ENGINE_CLOUD_ASR)
            if (startCloudCapture(mode) && mode == MODE_PTT && SayHandCore.isLoaded) {
                SayHandCore.nativeSendTalk(true)
            }
        }
    }

    @SuppressLint("MissingPermission")
    private fun startCloudCapture(mode: String): Boolean {
        if (loopActive.get() && currentMode == mode) {
            return true
        }
        stopCloudCaptureOnly()

        val minBuf = AudioRecord.getMinBufferSize(
            SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        )
        if (minBuf <= 0) {
            setError("无法初始化 16kHz 麦克风缓冲区")
            removeForegroundAndStop()
            return false
        }
        val bufBytes = maxOf(minBuf * 2, CHUNK_SAMPLES * 2 * 4)
        val rec = try {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_RECOGNITION,
                SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                bufBytes,
            )
        } catch (t: Throwable) {
            setError("创建 AudioRecord 失败：${t.message}")
            removeForegroundAndStop()
            return false
        }
        if (rec.state != AudioRecord.STATE_INITIALIZED) {
            rec.release()
            setError("麦克风初始化失败")
            removeForegroundAndStop()
            return false
        }

        audioRecord = rec
        currentMode = mode
        isRunning = true
        lastError = ""
        loopActive.set(true)
        SayHandCore.syncRuntimeState(this)
        notifyStateChanged()

        captureThread = Thread({
            val pcm = ShortArray(CHUNK_SAMPLES)
            try {
                rec.startRecording()
                while (loopActive.get()) {
                    val n = rec.read(pcm, 0, pcm.size)
                    if (n > 0 && SayHandCore.isLoaded) {
                        val rms = SayHandCore.nativePushPcm16(pcm, n, SAMPLE_RATE)
                        lastLevel = rms
                        LiveSpeechStore.onLevel(rms)
                    } else if (n < 0) {
                        Log.w(TAG, "AudioRecord read error: $n")
                        break
                    }
                }
            } catch (t: Throwable) {
                setError("录音线程异常：${t.message}")
            } finally {
                lastLevel = 0f
                LiveSpeechStore.onLevel(0f)
                try { rec.stop() } catch (_: Throwable) {}
                try { rec.release() } catch (_: Throwable) {}
            }
        }, "sayhand-mic").apply { start() }
        return true
    }

    private fun stopCloudCaptureOnly() {
        loopActive.set(false)
        val t = captureThread
        captureThread = null
        if (t != null && t !== Thread.currentThread()) {
            try { t.join(400L) } catch (_: Throwable) {}
        }
        audioRecord = null
        lastLevel = 0f
    }

    private fun stopCloudCapture() {
        stopCloudCaptureOnly()
        isRunning = false
        currentMode = MODE_IDLE
        SayHandCore.syncRuntimeState(this)
        notifyStateChanged()
    }

    private fun ensureForeground(mode: String) {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val ch = NotificationChannel(
                CHANNEL_ID,
                "SayHand 语音采集",
                NotificationManager.IMPORTANCE_LOW,
            )
            nm.createNotificationChannel(ch)
        }
        val pi = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notif = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
            .setContentTitle("SayHand")
            .setContentText(
                when (mode) {
                    MODE_PTT -> "正在实时聆听…"
                    MODE_SINGLE_TURN -> "请说话，说完自动执行…"
                    else -> "常开语音聆听中"
                },
            )
            .setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setContentIntent(pi)
            .setOngoing(true)
            .build()

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
        } else {
            startForeground(NOTIF_ID, notif)
        }
    }

    private fun removeForegroundAndStop() {
        try {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } catch (_: Throwable) {
        }
        stopSelf()
    }

    override fun onDestroy() {
        speechEngine?.destroy()
        speechEngine = null
        stopCloudCapture()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "SayHandVoice"
        private const val CHANNEL_ID = "sayhand_voice"
        private const val NOTIF_ID = 2002
        const val SAMPLE_RATE = 16000
        private const val CHUNK_SAMPLES = 320 // 20 ms

        const val ACTION_START_PTT = "com.ufomaker.sayhand.action.VOICE_START_PTT"
        const val ACTION_STOP_PTT = "com.ufomaker.sayhand.action.VOICE_STOP_PTT"
        const val ACTION_START_SINGLE_TURN = "com.ufomaker.sayhand.action.VOICE_START_SINGLE_TURN"
        const val ACTION_START_OPEN_MIC = "com.ufomaker.sayhand.action.VOICE_START_OPEN_MIC"
        const val ACTION_STOP = "com.ufomaker.sayhand.action.VOICE_STOP"

        const val MODE_IDLE = "idle"
        const val MODE_PTT = "ptt"
        const val MODE_SINGLE_TURN = "single_turn"
        const val MODE_OPEN_MIC = "open_mic"

        private val pttSeq = AtomicLong(0L)

        @Volatile
        var forceCloud: Boolean = false

        @Volatile
        var activeEngineLabel: String = "极速流式识别"
            private set

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var currentMode: String = MODE_IDLE
            private set

        @Volatile
        var lastLevel: Float = 0f
            private set

        @Volatile
        var lastError: String = ""
            private set

        @Volatile
        var onStateChanged: (() -> Unit)? = null

        private fun setError(msg: String) {
            lastError = msg
            Log.e(TAG, msg)
        }

        private fun notifyStateChanged() {
            onStateChanged?.invoke()
        }

        fun startPtt(context: Context): Long {
            if (!SayHandCore.hasRecordAudioPermission(context)) {
                setError("缺少麦克风权限 (RECORD_AUDIO)")
                notifyStateChanged()
                return 0L
            }
            val token = pttSeq.incrementAndGet()
            return try {
                context.startForegroundService(
                    Intent(context, VoiceForegroundService::class.java).apply {
                        action = ACTION_START_PTT
                    },
                )
                token
            } catch (t: Throwable) {
                setError("无法启动录音服务：${t.message}")
                notifyStateChanged()
                0L
            }
        }

        fun stopPtt(context: Context) {
            try {
                context.startService(
                    Intent(context, VoiceForegroundService::class.java).apply {
                        action = ACTION_STOP_PTT
                    },
                )
            } catch (t: Throwable) {
                setError("停止录音服务失败：${t.message}")
                notifyStateChanged()
            }
        }

        fun startSingleTurn(context: Context): Boolean {
            if (!SayHandCore.hasRecordAudioPermission(context)) {
                setError("缺少麦克风权限 (RECORD_AUDIO)")
                notifyStateChanged()
                return false
            }
            return try {
                context.startForegroundService(
                    Intent(context, VoiceForegroundService::class.java).apply {
                        action = ACTION_START_SINGLE_TURN
                    },
                )
                true
            } catch (t: Throwable) {
                setError("无法启动单句语音：${t.message}")
                notifyStateChanged()
                false
            }
        }

        fun startOpenMic(context: Context): Boolean {
            if (!SayHandCore.hasRecordAudioPermission(context)) {
                setError("缺少麦克风权限 (RECORD_AUDIO)")
                notifyStateChanged()
                return false
            }
            return try {
                context.startForegroundService(
                    Intent(context, VoiceForegroundService::class.java).apply {
                        action = ACTION_START_OPEN_MIC
                    },
                )
                true
            } catch (t: Throwable) {
                setError("无法启动常开语音：${t.message}")
                notifyStateChanged()
                false
            }
        }

        fun stop(context: Context) {
            try {
                context.startService(
                    Intent(context, VoiceForegroundService::class.java).apply {
                        action = ACTION_STOP
                    },
                )
            } catch (t: Throwable) {
                setError("停止语音服务失败：${t.message}")
                notifyStateChanged()
            }
        }
    }
}
