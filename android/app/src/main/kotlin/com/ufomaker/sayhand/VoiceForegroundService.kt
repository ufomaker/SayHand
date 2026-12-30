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
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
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

    private val mainHandler = Handler(Looper.getMainLooper())
    private var audioRecord: AudioRecord? = null
    private var captureThread: Thread? = null
    private var miniCpmPumpThread: Thread? = null
    private var miniCpmFrameThread: Thread? = null
    private var toolExecutor: ExecutorService? = null
    private var loopActiveFlag: AtomicBoolean? = null
    private val activeCaptureId = AtomicLong(0L)
    private val hybridActionSeq = AtomicLong(0L)
    private val hybridEventSeq = AtomicLong(0L)
    private val screenshotLock = Any()
    @Volatile private var lastScreenshotOkMs: Long = 0L
    @Volatile private var lastScreenshotInFlight: Boolean = false
    private var activePttServiceToken: Long = 0L

    private val sessionLimitRunnable = Runnable {
        if (isRunning && currentMode == MODE_OPEN_MIC) {
            val mins = SessionLimit.getMinutes(applicationContext)
            val msg = "常开语音已达设定时长上限（${mins} 分钟），已自动结束"
            Log.i(TAG, msg)
            SubtitleStore.append(SubtitleStore.Kind.REPLY, msg)
            stopEverything(preserveError = false)
            removeForegroundAndStop()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val action = intent?.action
        Log.i(TAG, "onStartCommand action=$action startId=$startId isRunning=$isRunning mode=$currentMode")
        when (action) {
            ACTION_START_PTT -> startMode(intent, MODE_PTT)
            ACTION_START_OPEN_MIC -> {
                activePttServiceToken = 0L
                startMode(intent, MODE_OPEN_MIC)
            }
            ACTION_STOP_PTT -> {
                val intentToken = intent.getLongExtra(EXTRA_PTT_TOKEN, 0L)
                if (intentToken != 0L && activePttServiceToken != 0L && intentToken != activePttServiceToken) {
                    Log.i(TAG, "ignore stale ACTION_STOP_PTT token=$intentToken active=$activePttServiceToken")
                    return START_NOT_STICKY
                }
                if (currentMode != MODE_PTT) {
                    Log.i(TAG, "ignore ACTION_STOP_PTT because currentMode=$currentMode")
                    return START_NOT_STICKY
                }
                activePttServiceToken = 0L
                stopAudioLoop()
                if (SayHandCore.isLoaded) {
                    try {
                        SayHandCore.nativeStopVoiceSession()
                        AgentRunner.watchPendingTranscript(applicationContext)
                    } catch (t: Throwable) {
                        setError("停止 Rust 语音会话异常: ${t.javaClass.simpleName}: ${t.message}")
                    }
                }
                isRunning = false
                currentMode = MODE_IDLE
                SayHandCore.syncRuntimeState(this)
                notifyStateChanged()
                removeForegroundAndStop()
            }
            ACTION_STOP -> {
                activePttServiceToken = 0L
                stopEverything(preserveError = false)
                removeForegroundAndStop()
            }
            else -> return START_NOT_STICKY
        }
        return START_NOT_STICKY
    }

    private fun startMode(intent: Intent, mode: String) {
        val pttToken = if (mode == MODE_PTT) intent.getLongExtra(EXTRA_PTT_TOKEN, 0L) else 0L

        if (!SayHandCore.hasRecordAudioPermission(this)) {
            setError("缺少麦克风权限 (RECORD_AUDIO)，请先在权限引导页授权")
            isRunning = false
            currentMode = MODE_IDLE
            activePttServiceToken = 0L
            notifyStateChanged()
            // Do not call startForeground(MICROPHONE) without RECORD_AUDIO (throws SecurityException on API 34+).
            stopSelf()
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
            setError("启动麦克风前台服务失败（若在澎湃OS后台触发，请检查自启动/后台录音权限）: ${t.javaClass.simpleName}: ${t.message}")
            isRunning = false
            currentMode = MODE_IDLE
            activePttServiceToken = 0L
            notifyStateChanged()
            stopSelf()
            return
        }

        // If the user already released PTT before the service finished starting, stop cleanly now
        // (after startForeground has already satisfied the Android 8+ FGS timing contract).
        if (mode == MODE_PTT && pttToken != 0L && activePttToken.get() != pttToken) {
            Log.i(TAG, "PTT released before startMode completed token=$pttToken active=${activePttToken.get()}")
            if (isRunning && currentMode == MODE_OPEN_MIC) {
                return
            }
            activePttServiceToken = 0L
            isRunning = false
            currentMode = MODE_IDLE
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }

        // Stop any previous capture loop while keeping foreground state active.
        stopAudioLoop()

        val requestedRate = intent.getIntExtra(EXTRA_SAMPLE_RATE, SayHandCore.configuredSampleRate())
            .let { if (it == 48000) 48000 else 16000 }

        val (opened, openDiag) = openAudioRecord(requestedRate)
        if (opened == null) {
            setError("AudioRecord 初始化失败：$openDiag")
            isRunning = false
            currentMode = MODE_IDLE
            activePttServiceToken = 0L
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }

        val (record, actualRate, readBufSize, sourceName) = opened

        // Re-check release race in case openAudioRecord() took tens of milliseconds.
        if (mode == MODE_PTT && pttToken != 0L && activePttToken.get() != pttToken) {
            Log.i(TAG, "PTT released during openAudioRecord token=$pttToken active=${activePttToken.get()}")
            releaseAudioRecordQuietly(record)
            activePttServiceToken = 0L
            isRunning = false
            currentMode = MODE_IDLE
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }

        // Start AudioRecord BEFORE starting the Rust session so startRecording failures
        // preserve their real error message instead of being overwritten by "未采集到音频数据".
        try {
            record.startRecording()
        } catch (t: Throwable) {
            releaseAudioRecordQuietly(record)
            setError("AudioRecord.startRecording 失败（若在澎湃OS后台，请检查后台录音权限）: ${t.javaClass.simpleName}: ${t.message}")
            isRunning = false
            currentMode = MODE_IDLE
            activePttServiceToken = 0L
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }

        if (record.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
            val state = record.recordingState
            releaseAudioRecordQuietly(record)
            setError("AudioRecord 未进入录音状态 (recordingState=$state)，可能被系统麦克风开关/澎湃OS后台限制或其它应用占用")
            isRunning = false
            currentMode = MODE_IDLE
            activePttServiceToken = 0L
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }

        // Re-check release race after startRecording() so we never open an empty Rust PTT session.
        if (mode == MODE_PTT && pttToken != 0L && activePttToken.get() != pttToken) {
            Log.i(TAG, "PTT released during startRecording token=$pttToken active=${activePttToken.get()}")
            releaseAudioRecordQuietly(record)
            activePttServiceToken = 0L
            isRunning = false
            currentMode = MODE_IDLE
            notifyStateChanged()
            removeForegroundAndStop()
            return
        }

        audioRecord = record
        activeSampleRate = actualRate
        activeAudioSource = sourceName
        activePttServiceToken = if (mode == MODE_PTT) pttToken else 0L
        currentMode = mode
        isRunning = true
        lastError = ""
        currentLevel = 0f
        lastReadFrames = 0L
        lastZeroSampleFrames = 0L
        lastMaxPeak = 0f
        SubtitleStore.clear()
        SayHandAccessibilityService.clearLastError()

        if (SayHandCore.isLoaded) {
            try {
                SayHandCore.ensureInitializedAndSeeded(this)
                thread(name = "SayHandWarmWs", isDaemon = true) {
                    runCatching { SayHandCore.nativeWarmModelLine() }
                }
                SayHandCore.nativeUpdateVoiceStatus(
                    micPermission = SayHandCore.micStatusString(this),
                    notifPermission = SayHandCore.notifStatusString(this),
                    serviceRunning = true,
                    sampleRate = actualRate,
                )
                if (mode == MODE_OPEN_MIC) {
                    runCatching {
                        val names = AppLauncher.getTopLaunchableAppNames(this, 36)
                        SayHandCore.nativeSetLaunchableApps(org.json.JSONArray(names).toString())
                    }
                }
                val startJson = SayHandCore.nativeStartVoiceSession(mode, actualRate)
                val startObj = runCatching { org.json.JSONObject(startJson) }.getOrNull()
                if (startObj != null && startObj.optString("state", "") == "error") {
                    val err = startObj.optString("last_error", "Rust 语音会话启动失败")
                    throw IllegalStateException(err)
                }
            } catch (t: Throwable) {
                audioRecord = null
                releaseAudioRecordQuietly(record)
                activePttServiceToken = 0L
                isRunning = false
                currentMode = MODE_IDLE
                setError("Rust 语音会话启动失败: ${t.message ?: t.javaClass.simpleName}")
                SayHandCore.syncRuntimeState(this)
                notifyStateChanged()
                removeForegroundAndStop()
                return
            }
        }

        val loopId = activeCaptureId.incrementAndGet()
        val loopActive = AtomicBoolean(true)
        loopActiveFlag = loopActive
        Log.i(
            TAG,
            "capture started mode=$mode rate=$actualRate source=$sourceName sessionId=${record.audioSessionId} bufShorts=$readBufSize loopId=$loopId token=$pttToken",
        )
        notifyStateChanged()
        mainHandler.removeCallbacks(sessionLimitRunnable)
        if (mode == MODE_OPEN_MIC) {
            mainHandler.postDelayed(sessionLimitRunnable, SessionLimit.getTimeoutMs(applicationContext))
            if (SayHandCore.isLoaded) {
                startMiniCpmPump(loopId, loopActive)
            }
        }

        captureThread = thread(name = "SayHandAudioCapture-$loopId", isDaemon = true) {
            val buf = ShortArray(readBufSize.coerceAtLeast(1024))
            var lastUiPushMs = 0L
            var consecutiveZeros = 0
            var consecutiveAllZeroSamples = 0
            var warnedAllZero = false
            var totalSamples = 0L
            var readFrames = 0L
            var maxPeakSeen = 0f
            var unexpectedErr: String? = null

            while (loopActive.get() && activeCaptureId.get() == loopId) {
                val n = try {
                    record.read(buf, 0, buf.size)
                } catch (t: Throwable) {
                    if (loopActive.get() && activeCaptureId.get() == loopId) {
                        unexpectedErr = "音频读取异常: ${t.javaClass.simpleName}: ${t.message}"
                    }
                    break
                }
                if (!loopActive.get() || activeCaptureId.get() != loopId) break

                if (n > 0) {
                    consecutiveZeros = 0
                    readFrames += 1
                    totalSamples += n
                    val micMuted = mode == MODE_OPEN_MIC && isMuted
                    val rawPeak = if (micMuted) {
                        buf.fill(0, 0, n)
                        consecutiveAllZeroSamples = 0
                        if (warnedAllZero) {
                            warnedAllZero = false
                            lastError = ""
                            notifyStateChanged()
                        }
                        0f
                    } else {
                        computePeak(buf, n)
                    }
                    if (rawPeak > maxPeakSeen) maxPeakSeen = rawPeak
                    if (!micMuted) {
                        if (rawPeak == 0f) {
                            consecutiveAllZeroSamples += 1
                            if (consecutiveAllZeroSamples >= MAX_CONSECUTIVE_SILENCE_FRAMES && !warnedAllZero) {
                                warnedAllZero = true
                                setError("麦克风连续返回静音零值（可能被系统静音/澎湃OS后台录音限制拦截）")
                                notifyStateChanged()
                            }
                        } else {
                            consecutiveAllZeroSamples = 0
                            if (warnedAllZero) {
                                warnedAllZero = false
                                lastError = ""
                                notifyStateChanged()
                            }
                        }
                    }
                    lastReadFrames = readFrames
                    lastZeroSampleFrames = consecutiveAllZeroSamples.toLong()
                    lastMaxPeak = maxPeakSeen

                    val lvl = if (SayHandCore.isLoaded) {
                        try {
                            SayHandCore.nativePushPcm16(buf, n, actualRate)
                        } catch (t: Throwable) {
                            if (lastError.isEmpty()) {
                                setError("音频送入核心异常（已回退本地电平）: ${t.javaClass.simpleName}: ${t.message}")
                            }
                            rawPeak
                        }
                    } else {
                        rawPeak
                    }
                    if (lvl >= 0f) {
                        currentLevel = lvl
                    }
                    val now = System.currentTimeMillis()
                    if (now - lastUiPushMs >= 120L) {
                        lastUiPushMs = now
                        notifyStateChanged()
                    }
                } else if (n == 0) {
                    consecutiveZeros += 1
                    if (consecutiveZeros >= MAX_CONSECUTIVE_ZERO_READS) {
                        unexpectedErr = "AudioRecord.read 连续 $consecutiveZeros 次返回 0，可能被系统/澎湃OS静默拦截或麦克风被占用"
                        break
                    }
                    try {
                        Thread.sleep(5L)
                    } catch (_: InterruptedException) {
                        break
                    }
                } else {
                    unexpectedErr = "AudioRecord.read 返回错误码 ${audioReadErrorName(n)} ($n)"
                    break
                }
            }

            Log.i(
                TAG,
                "capture loop exit loopId=$loopId source=$sourceName frames=$readFrames totalSamples=$totalSamples maxPeak=${"%.4f".format(maxPeakSeen)} err=$unexpectedErr",
            )
            if (unexpectedErr != null && loopActive.get() && activeCaptureId.get() == loopId) {
                val errMsg = unexpectedErr
                setError(errMsg)
                mainHandler.post {
                    if (activeCaptureId.get() == loopId) {
                        activePttServiceToken = 0L
                        stopEverything(preserveError = true)
                        removeForegroundAndStop()
                    }
                }
            }
        }
    }

    private data class OpenedRecord(
        val record: AudioRecord,
        val rate: Int,
        val chunkShorts: Int,
        val sourceName: String,
    )

    @SuppressLint("MissingPermission")
    private fun openAudioRecord(preferredRate: Int): Pair<OpenedRecord?, String> {
        val rates = if (preferredRate == 48000) listOf(48000, 16000) else listOf(16000, 48000)
        val sources = listOf(
            MediaRecorder.AudioSource.VOICE_RECOGNITION to "VOICE_RECOGNITION",
            MediaRecorder.AudioSource.MIC to "MIC",
            MediaRecorder.AudioSource.DEFAULT to "DEFAULT",
        )
        val attempts = mutableListOf<String>()
        for (rate in rates) {
            val minBytes = AudioRecord.getMinBufferSize(
                rate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            if (minBytes <= 0) {
                attempts += "${rate}Hz:minBuf=$minBytes"
                continue
            }
            val chunkShorts = (rate * 40) / 1000 // 40ms frame
            val bufferBytes = maxOf(minBytes * 2, chunkShorts * 2 * 4)
            for ((src, srcName) in sources) {
                try {
                    val rec = AudioRecord(
                        src,
                        rate,
                        AudioFormat.CHANNEL_IN_MONO,
                        AudioFormat.ENCODING_PCM_16BIT,
                        bufferBytes,
                    )
                    if (rec.state == AudioRecord.STATE_INITIALIZED) {
                        Log.i(TAG, "openAudioRecord ok rate=$rate source=$srcName bufferBytes=$bufferBytes")
                        return OpenedRecord(rec, rate, chunkShorts, srcName) to ""
                    }
                    attempts += "${rate}Hz/$srcName:state=${rec.state}"
                    rec.release()
                } catch (t: Throwable) {
                    attempts += "${rate}Hz/$srcName:${t.javaClass.simpleName}:${t.message}"
                }
            }
        }
        val summary = attempts.joinToString("; ")
        Log.e(TAG, "openAudioRecord failed: $summary")
        return null to summary
    }

    private fun releaseAudioRecordQuietly(rec: AudioRecord) {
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

    private fun audioReadErrorName(code: Int): String = when (code) {
        AudioRecord.ERROR_INVALID_OPERATION -> "ERROR_INVALID_OPERATION"
        AudioRecord.ERROR_BAD_VALUE -> "ERROR_BAD_VALUE"
        AudioRecord.ERROR_DEAD_OBJECT -> "ERROR_DEAD_OBJECT"
        AudioRecord.ERROR -> "ERROR"
        else -> "UNKNOWN"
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
        mainHandler.removeCallbacks(sessionLimitRunnable)
        activeCaptureId.incrementAndGet()
        loopActiveFlag?.set(false)
        loopActiveFlag = null
        val rec = audioRecord
        audioRecord = null
        if (rec != null) {
            releaseAudioRecordQuietly(rec)
        }
        val th = captureThread
        captureThread = null
        if (th != null && th !== Thread.currentThread()) {
            try {
                th.join(400L)
            } catch (_: InterruptedException) {
            }
        }
        currentLevel = 0f
        miniCpmPumpThread?.interrupt()
        miniCpmPumpThread = null
        miniCpmFrameThread?.interrupt()
        miniCpmFrameThread = null
        toolExecutor?.shutdownNow()
        toolExecutor = null
        MiniCpmAudioPlayer.release()
    }

    private fun captureScreenshotSerialized(a11y: SayHandAccessibilityService, timeoutMs: Long = 2_500L): Boolean {
        val now = SystemClock.elapsedRealtime()
        synchronized(screenshotLock) {
            if (lastScreenshotInFlight) {
                return now - lastScreenshotOkMs < SCREENSHOT_CACHE_TTL_MS || ScreenCaptureService.hasFrames
            }
            if (now - lastScreenshotOkMs < SCREENSHOT_CACHE_TTL_MS) {
                return true
            }
            lastScreenshotInFlight = true
        }
        val latch = CountDownLatch(1)
        var shotOk = false
        try {
            mainHandler.post {
                a11y.captureScreenshotToCore { ok, _ ->
                    shotOk = ok
                    if (ok) {
                        lastScreenshotOkMs = SystemClock.elapsedRealtime()
                    }
                    latch.countDown()
                }
            }
            latch.await(timeoutMs, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
            shotOk = false
        } finally {
            synchronized(screenshotLock) {
                lastScreenshotInFlight = false
            }
        }
        return shotOk || ScreenCaptureService.hasFrames
    }

    private fun startMiniCpmPump(loopId: Long, loopActive: AtomicBoolean) {
        miniCpmPumpThread?.interrupt()
        miniCpmFrameThread?.interrupt()
        toolExecutor?.shutdownNow()
        val exec = Executors.newSingleThreadExecutor { r ->
            Thread(r, "MiniCpmToolExec-$loopId").apply { isDaemon = true }
        }
        toolExecutor = exec
        val isOmniSession = try {
            val st = org.json.JSONObject(SayHandCore.nativeVoiceStatus())
            st.optBoolean("minicpm_omni", false)
        } catch (_: Throwable) {
            false
        }
        if (isOmniSession) {
            startMiniCpmOmniFramePump(loopId, loopActive)
        }
        miniCpmPumpThread = thread(name = "MiniCpmPump-$loopId", isDaemon = true) {
            var lastEarlyAppSeq = 0L
            while (loopActive.get() && activeCaptureId.get() == loopId && currentMode == MODE_OPEN_MIC) {
                try {
                    // Skydive silent execution: always drain audio/interrupt buffers so Rust queues never stall,
                    // but never play synthesized speech or narrate intermediate steps on screen.
                    SayHandCore.nativeTakeMiniCpmInterruptFlag()
                    val pcm = SayHandCore.nativeDrainMiniCpmAudio(4800)
                    val toolRaw = SayHandCore.nativePollMiniCpmToolCall()
                    if (toolRaw.isNotBlank()) {
                        try {
                            exec.execute {
                                if (loopActive.get() && activeCaptureId.get() == loopId) {
                                    handleMiniCpmToolCall(toolRaw, loopId, loopActive)
                                }
                            }
                        } catch (_: Throwable) {
                        }
                    }
                    val st = org.json.JSONObject(SayHandCore.nativeVoiceStatus())
                    val vState = st.optString("state", "idle")
                    val earlyAppSeq = st.optLong("early_open_app_seq", 0L)
                    if (earlyAppSeq > lastEarlyAppSeq) {
                        lastEarlyAppSeq = earlyAppSeq
                        val earlyApp = st.optString("early_open_app", "").trim()
                        if (earlyApp.isNotEmpty() && !AgentRunner.isRunning) {
                            mainHandler.post {
                                val (ok, label, pkg) = AppLauncher.launchByNameWithPackage(applicationContext, earlyApp)
                                Log.i(TAG, "early_open_app ok=$ok app=$label($pkg) raw=$earlyApp seq=$earlyAppSeq")
                            }
                        }
                    }
                    val trSeq = st.optLong("last_transcript_seq", 0L)
                    val trTxt = st.optString("last_transcript", "").trim()
                    if (trSeq > 0L && trTxt.isNotEmpty() && vState != "transcribing" && vState != "recording") {
                        AgentRunner.onNewTranscript(applicationContext, trSeq, trTxt)
                    }
                    Thread.sleep(if (pcm.isNotEmpty()) 25L else 60L)
                } catch (_: InterruptedException) {
                    break
                } catch (t: Throwable) {
                    Log.w(TAG, "MiniCpm pump error: ${t.javaClass.simpleName}: ${t.message}")
                    try { Thread.sleep(150L) } catch (_: InterruptedException) { break }
                }
            }
        }
    }

    private fun startMiniCpmOmniFramePump(loopId: Long, loopActive: AtomicBoolean) {
        miniCpmFrameThread = thread(name = "MiniCpmOmniFrame-$loopId", isDaemon = true) {
            var hasSentFirst = false
            while (loopActive.get() && activeCaptureId.get() == loopId && currentMode == MODE_OPEN_MIC) {
                try {
                    // Pause frame pushing while GPT AgentRunner owns the screen so the two brains never fight.
                    if (AgentRunner.isRunning) {
                        Thread.sleep(400L)
                        continue
                    }
                    val vs = org.json.JSONObject(SayHandCore.nativeVoiceStatus())
                    val lastActMs = vs.optLong("minicpm_last_activity_unix_ms", 0L)
                    val idleMs = if (lastActMs > 0L) System.currentTimeMillis() - lastActMs else 0L
                    val intervalMs = if (!hasSentFirst) 0L else if (idleMs >= 15_000L) 5_000L else 1_000L
                    if (intervalMs > 0L) {
                        Thread.sleep(intervalMs)
                    }
                    if (!loopActive.get() || activeCaptureId.get() != loopId) break
                    if (AgentRunner.isRunning) continue

                    // Prefer AccessibilityService.takeScreenshot (API 30+, serialized with short TTL cache);
                    // fallback to existing MediaProjection FrameStore if throttled/unavailable.
                    val a11y = SayHandAccessibilityService.instance
                    if (a11y != null) {
                        if (captureScreenshotSerialized(a11y)) {
                            val bytes = SayHandCore.nativePushMiniCpmOmniFrameFromStore()
                            if (bytes > 0) hasSentFirst = true
                        }
                    } else if (ScreenCaptureService.hasFrames) {
                        val bytes = SayHandCore.nativePushMiniCpmOmniFrameFromStore()
                        if (bytes > 0) hasSentFirst = true
                    } else if (!hasSentFirst) {
                        Thread.sleep(500L)
                    }
                } catch (_: InterruptedException) {
                    break
                } catch (t: Throwable) {
                    Log.w(TAG, "MiniCpm omni frame pump error: ${t.javaClass.simpleName}: ${t.message}")
                    try { Thread.sleep(1_000L) } catch (_: InterruptedException) { break }
                }
            }
        }
    }

    private fun handleMiniCpmToolCall(rawJson: String, loopId: Long, loopActive: AtomicBoolean) {
        try {
            val obj = org.json.JSONObject(rawJson)
            val id = obj.optString("tool_call_id", "").trim()
            val name = obj.optString("name", "").trim().lowercase()
            val isOmni = obj.optBoolean("omni", false)
            val isHybrid = obj.optBoolean("hybrid", false)
            val args = obj.optJSONObject("arguments") ?: org.json.JSONObject()
            if (id.isEmpty()) return
            // While GPT AgentRunner is actively driving the screen, only allow stop commands from the voice model.
            if (AgentRunner.isRunning && name != "stop" && name != "stop_current_task") {
                val skipped = org.json.JSONObject()
                    .put("ok", true)
                    .put("skipped", true)
                    .put("status", "gpt_running")
                SayHandCore.nativeSubmitMiniCpmToolResult(id, skipped.toString())
                return
            }
            val result = if (isOmni) {
                executeOmniDirectTool(name, obj, args, isHybrid, loopId, loopActive)
            } else {
                when (name) {
                    "run_desktop_task" -> {
                        val task = args.optString("task", "").trim()
                        if (task.isEmpty()) {
                            org.json.JSONObject().put("status", "error").put("message", "缺少 task 参数")
                        } else {
                            val started = AgentRunner.start(applicationContext, task)
                            org.json.JSONObject().put("status", if (started) "started" else "failed").put("task", task)
                        }
                    }
                    "open_app" -> {
                        val appName = args.optString("name", "").trim()
                        val started = if (appName.isNotEmpty()) {
                            AgentRunner.start(applicationContext, "打开 $appName")
                        } else false
                        org.json.JSONObject().put("status", if (started) "started" else "failed").put("app", appName)
                    }
                    "stop_current_task", "stop" -> {
                        AgentRunner.stop()
                        org.json.JSONObject().put("status", "stopped")
                    }
                    else -> org.json.JSONObject().put("status", "error").put("message", "未支持的工具: $name")
                }
            }
            SayHandCore.nativeSubmitMiniCpmToolResult(id, result.toString())
        } catch (t: Throwable) {
            Log.w(TAG, "handleMiniCpmToolCall failed: ${t.message}")
        }
    }

    private fun pushHybridStandaloneProgress(phase: String, detail: String) {
        // Skydive silent handoff: do NOT push progress narration back to Gemini Live,
        // avoiding ping-pong tool calls and repeated "Let me check" chatter.
        Log.d(TAG, "hybrid progress [$phase]: $detail")
    }

    private fun launchHybridGptEscalation(
        task: String,
        reason: String,
        contextNote: String,
        hintPx: Int,
        hintPy: Int,
        planOnly: Boolean = false,
    ): Boolean {
        return AgentRunner.startHybridEscalation(
            context = applicationContext,
            task = task.ifBlank { "精确定位并完成当前操作" },
            reason = reason,
            contextNote = contextNote,
            hintX = hintPx,
            hintY = hintPy,
            planOnly = planOnly,
            onProgress = { phase, detail -> pushHybridStandaloneProgress(phase, detail) },
        )
    }

    private fun executeOmniDirectTool(
        name: String,
        envelope: org.json.JSONObject,
        args: org.json.JSONObject,
        isHybrid: Boolean,
        loopId: Long,
        loopActive: AtomicBoolean,
    ): org.json.JSONObject {
        val a11y = SayHandAccessibilityService.instance
        return when (name) {
            "escalate_to_gpt" -> {
                if (!isHybrid) {
                    return org.json.JSONObject().put("ok", false).put("error", "当前非混合模式，未启用 GPT 后援")
                }
                val task = args.optString("task", "").trim()
                val rawReason = args.optString("reason", "self_request").trim()
                val ctxNote = args.optString("context", "").trim()
                val planOnly = args.optBoolean("plan_only", false)
                val hintPx = if (envelope.has("px")) envelope.optInt("px", -1) else -1
                val hintPy = if (envelope.has("py")) envelope.optInt("py", -1) else -1
                val gate = try {
                    org.json.JSONObject(
                        SayHandCore.nativeEvaluateHybridTrigger("explicit", -1.0, rawReason, -1.0, -1.0, false, false),
                    )
                } catch (_: Throwable) {
                    org.json.JSONObject().put("escalate", true).put("reason", rawReason)
                }
                if (!gate.optBoolean("escalate", false)) {
                    return org.json.JSONObject()
                        .put("ok", false)
                        .put("skipped", true)
                        .put("message", "刚刚已呼叫过 GPT 后援，请等待当前结果")
                }
                val resolvedReason = gate.optString("reason", rawReason)
                val started = launchHybridGptEscalation(task, resolvedReason, ctxNote, hintPx, hintPy, planOnly)
                org.json.JSONObject()
                    .put("ok", started)
                    .put("status", if (started) "escalated" else "failed")
                    .put("reason", resolvedReason)
                    .put("message", if (started) "已升级呼叫 GPT 高清视觉后援，完成后将同步进度" else "启动 GPT 后援失败")
            }
            "stop", "stop_current_task" -> {
                AgentRunner.stop()
                PointerOverlay.active?.hideLater(250L)
                org.json.JSONObject().put("ok", true).put("action", "stop")
            }
            "click", "tap" -> {
                if (a11y == null) {
                    return org.json.JSONObject().put("ok", false).put("error", "无障碍服务未连接")
                }
                if (!envelope.has("px") || !envelope.has("py")) {
                    return org.json.JSONObject().put("ok", false).put("error", "click 缺少坐标 x/y (0-1000)")
                }
                val px = envelope.optInt("px", 0).toFloat()
                val py = envelope.optInt("py", 0).toFloat()
                val normX = args.optDouble("x", -1.0)
                val normY = args.optDouble("y", -1.0)
                val reasonHint = args.optString("reason", "")
                val nodeLabel = runCatching { a11y.describeNodeAt(px.toInt(), py.toInt()) }.getOrDefault("")
                if (AgentRunner.isSensitiveNodeText(reasonHint, nodeLabel)) {
                    val confirmMsg = "高危操作需您手动确认：${nodeLabel.ifBlank { reasonHint }}"
                    PointerOverlay.active?.hideLater()
                    SubtitleStore.append(SubtitleStore.Kind.CONFIRM, confirmMsg, isError = false)
                    return org.json.JSONObject()
                        .put("ok", false)
                        .put("needs_confirm", true)
                        .put("error", confirmMsg)
                }
                val conf = if (args.has("confidence")) args.optDouble("confidence", -1.0) else -1.0
                if (isHybrid) {
                    // Trigger #2: low coordinate confidence / small or dense UI -> escalate BEFORE pressing.
                    val preGate = try {
                        org.json.JSONObject(
                            SayHandCore.nativeEvaluateHybridTrigger("pre", conf, reasonHint, normX, normY, false, false),
                        )
                    } catch (_: Throwable) {
                        org.json.JSONObject().put("escalate", false)
                    }
                    if (preGate.optBoolean("escalate", false)) {
                        val r = preGate.optString("reason", "small_target")
                        launchHybridGptEscalation(
                            task = reasonHint.ifBlank { "精确定位并点击目标" },
                            reason = r,
                            contextNote = "MiniCPM 置信度=$conf，候选坐标=(${px.toInt()}, ${py.toInt()})",
                            hintPx = px.toInt(),
                            hintPy = py.toInt(),
                        )
                        return org.json.JSONObject()
                            .put("ok", true)
                            .put("status", "escalated")
                            .put("reason", r)
                            .put("message", "坐标置信度低/目标较小，已转交 GPT 高清精修后再点击")
                    }
                    try { SayHandCore.nativeSnapshotPreActionFrame(px.toInt(), py.toInt()) } catch (_: Throwable) {}
                }
                mainHandler.post { PointerOverlay.active?.tapAt(px, py) {} }
                val ok = execGestureOnA11y { cb -> a11y.tap(px, py, cb) }
                mainHandler.post { PointerOverlay.active?.hideLater(700L) }
                if (isHybrid && ok) {
                    // Trigger #1: verify screen/region changed after click; escalate with red-ring crop if unchanged.
                    val capPx = px.toInt()
                    val capPy = py.toInt()
                    val actionSeq = hybridActionSeq.incrementAndGet()
                    thread(name = "HybridDiffCheck-$actionSeq", isDaemon = true) {
                        try {
                            Thread.sleep(260L)
                            if (!loopActive.get() || activeCaptureId.get() != loopId || hybridActionSeq.get() != actionSeq || AgentRunner.isRunning) {
                                return@thread
                            }
                            if (captureScreenshotSerialized(a11y)) {
                                if (!loopActive.get() || activeCaptureId.get() != loopId || hybridActionSeq.get() != actionSeq || AgentRunner.isRunning) {
                                    return@thread
                                }
                                val diff = org.json.JSONObject(SayHandCore.nativeCheckScreenChanged(capPx, capPy, 96))
                                if (diff.optBoolean("has_before", false)) {
                                    val postGate = org.json.JSONObject(
                                        SayHandCore.nativeEvaluateHybridTrigger(
                                            "post",
                                            -1.0,
                                            "",
                                            normX,
                                            normY,
                                            diff.optBoolean("screen_changed", false),
                                            diff.optBoolean("region_changed", false),
                                        ),
                                    )
                                    if (postGate.optBoolean("escalate", false) && loopActive.get() && !AgentRunner.isRunning) {
                                        val r = postGate.optString("reason", "no_change")
                                        launchHybridGptEscalation(
                                            task = if (reasonHint.isBlank()) "刚才点击后画面无变化，请定位正确目标并点击" else "刚才尝试「$reasonHint」后画面无变化，请复核并精修点击",
                                            reason = r,
                                            contextNote = "MiniCPM 原点击屏幕坐标=($capPx, $capPy)，未产生画面变化",
                                            hintPx = capPx,
                                            hintPy = capPy,
                                        )
                                    }
                                }
                            }
                        } catch (_: Throwable) {
                        }
                    }
                }
                org.json.JSONObject()
                    .put("ok", ok)
                    .put("action", "click")
                    .put("screen", org.json.JSONArray().put(px.toInt()).put(py.toInt()))
                    .apply { if (!ok) put("error", SayHandAccessibilityService.lastError.ifBlank { "点击失败" }) }
            }
            "long_press" -> {
                if (a11y == null) {
                    return org.json.JSONObject().put("ok", false).put("error", "无障碍服务未连接")
                }
                if (!envelope.has("px") || !envelope.has("py")) {
                    return org.json.JSONObject().put("ok", false).put("error", "long_press 缺少坐标 x/y (0-1000)")
                }
                val px = envelope.optInt("px", 0).toFloat()
                val py = envelope.optInt("py", 0).toFloat()
                val dur = args.optLong("duration_ms", 600L).coerceIn(400L, 3000L)
                val reasonHint = args.optString("reason", "")
                val nodeLabel = runCatching { a11y.describeNodeAt(px.toInt(), py.toInt()) }.getOrDefault("")
                if (AgentRunner.isSensitiveNodeText(reasonHint, nodeLabel)) {
                    val confirmMsg = "高危操作需您手动确认：${nodeLabel.ifBlank { reasonHint }}"
                    PointerOverlay.active?.hideLater()
                    SubtitleStore.append(SubtitleStore.Kind.CONFIRM, confirmMsg, isError = false)
                    return org.json.JSONObject()
                        .put("ok", false)
                        .put("needs_confirm", true)
                        .put("error", confirmMsg)
                }
                val conf = if (args.has("confidence")) args.optDouble("confidence", -1.0) else -1.0
                if (isHybrid) {
                    val preGate = try {
                        org.json.JSONObject(
                            SayHandCore.nativeEvaluateHybridTrigger("pre", conf, reasonHint, args.optDouble("x", -1.0), args.optDouble("y", -1.0), false, false),
                        )
                    } catch (_: Throwable) {
                        org.json.JSONObject().put("escalate", false)
                    }
                    if (preGate.optBoolean("escalate", false)) {
                        val r = preGate.optString("reason", "small_target")
                        launchHybridGptEscalation(
                            task = reasonHint.ifBlank { "精确定位并长按目标" },
                            reason = r,
                            contextNote = "MiniCPM 长按置信度=$conf，候选坐标=(${px.toInt()}, ${py.toInt()})",
                            hintPx = px.toInt(),
                            hintPy = py.toInt(),
                        )
                        return org.json.JSONObject()
                            .put("ok", true)
                            .put("status", "escalated")
                            .put("reason", r)
                    }
                }
                mainHandler.post { PointerOverlay.active?.longPressAt(px, py, dur) {} }
                val ok = execGestureOnA11y { cb -> a11y.longPress(px, py, dur, cb) }
                mainHandler.post { PointerOverlay.active?.hideLater(700L) }
                org.json.JSONObject()
                    .put("ok", ok)
                    .put("action", "long_press")
                    .put("screen", org.json.JSONArray().put(px.toInt()).put(py.toInt()))
                    .apply { if (!ok) put("error", SayHandAccessibilityService.lastError.ifBlank { "长按失败" }) }
            }
            "swipe", "drag" -> {
                if (a11y == null) {
                    return org.json.JSONObject().put("ok", false).put("error", "无障碍服务未连接")
                }
                if (!envelope.has("px1") || !envelope.has("py1") || !envelope.has("px2") || !envelope.has("py2")) {
                    return org.json.JSONObject().put("ok", false).put("error", "swipe 缺少坐标 x1/y1/x2/y2 (0-1000)")
                }
                val px1 = envelope.optInt("px1", 0).toFloat()
                val py1 = envelope.optInt("py1", 0).toFloat()
                val px2 = envelope.optInt("px2", 0).toFloat()
                val py2 = envelope.optInt("py2", 0).toFloat()
                val dur = args.optLong("duration_ms", 350L).coerceIn(120L, 2000L)
                mainHandler.post { PointerOverlay.active?.swipe(px1, py1, px2, py2, dur) {} }
                val ok = execGestureOnA11y { cb -> a11y.swipe(px1, py1, px2, py2, dur, cb) }
                mainHandler.post { PointerOverlay.active?.hideLater(700L) }
                org.json.JSONObject()
                    .put("ok", ok)
                    .put("action", "swipe")
                    .apply { if (!ok) put("error", SayHandAccessibilityService.lastError.ifBlank { "滑动失败" }) }
            }
            "input_text", "type_text" -> {
                if (a11y == null) {
                    return org.json.JSONObject().put("ok", false).put("error", "无障碍服务未连接")
                }
                val text = args.optString("text", "")
                if (text.isEmpty()) {
                    return org.json.JSONObject().put("ok", false).put("error", "缺少 text 参数")
                }
                val hasCoords = envelope.has("px") && envelope.has("py")
                val x = if (hasCoords) envelope.optInt("px").toFloat() else null
                val y = if (hasCoords) envelope.optInt("py").toFloat() else null
                val ok = execOnMainSync { a11y.inputText(text, x, y) }
                mainHandler.post { PointerOverlay.active?.hideLater(700L) }
                org.json.JSONObject()
                    .put("ok", ok)
                    .put("action", "input_text")
                    .put("len", text.length)
                    .apply { if (!ok) put("error", SayHandAccessibilityService.lastError.ifBlank { "输入失败" }) }
            }
            "press_key" -> {
                if (a11y == null) {
                    return org.json.JSONObject().put("ok", false).put("error", "无障碍服务未连接")
                }
                val key = args.optString("key", "").trim().lowercase()
                val ok = execOnMainSync { a11y.pressGlobalKey(key) }
                org.json.JSONObject()
                    .put("ok", ok)
                    .put("action", "press_key")
                    .put("key", key)
                    .apply { if (!ok) put("error", SayHandAccessibilityService.lastError.ifBlank { "按键不支持或失败" }) }
            }
            "reply_text" -> {
                val msg = args.optString("message", "").trim()
                if (msg.isNotEmpty()) {
                    SubtitleStore.append(SubtitleStore.Kind.REPLY, msg, replaceLastIfSameKind = true)
                }
                org.json.JSONObject()
                    .put("ok", true)
                    .put("action", "reply_text")
            }
            "open_url" -> {
                val url = args.optString("url", "").trim()
                val browser = args.optString("browser", "浏览器").trim()
                if (url.isEmpty()) {
                    return org.json.JSONObject().put("ok", false).put("error", "缺少 url 参数")
                }
                var detail = ""
                val ok = execOnMainSync {
                    val (success, info) = AppLauncher.launchUrl(applicationContext, url, browser)
                    detail = info
                    success
                }
                org.json.JSONObject()
                    .put("ok", ok)
                    .put("action", "open_url")
                    .put("url", url)
                    .put(if (ok) "browser" else "error", detail)
            }
            "browser_search" -> {
                val query = args.optString("query", "").trim()
                val browser = args.optString("browser", "浏览器").trim().ifEmpty { "浏览器" }
                if (query.isEmpty()) {
                    return org.json.JSONObject().put("ok", false).put("error", "缺少 query 参数")
                }
                var detail = ""
                val ok = execOnMainSync {
                    val (success, info) = AppLauncher.launchBrowserSearch(applicationContext, browser, query)
                    detail = info
                    success
                }
                org.json.JSONObject()
                    .put("ok", ok)
                    .put("action", "browser_search")
                    .put("query", query)
                    .put(if (ok) "detail" else "error", detail)
            }
            "open_app" -> {
                val appName = args.optString("name", "").trim()
                if (appName.isEmpty()) {
                    return org.json.JSONObject().put("ok", false).put("error", "缺少 name 参数")
                }
                var detail = ""
                val ok = execOnMainSync {
                    val (success, label, pkg) = AppLauncher.launchByNameWithPackage(applicationContext, appName)
                    detail = if (success) "$label($pkg)" else label
                    success
                }
                org.json.JSONObject()
                    .put("ok", ok)
                    .put("action", "open_app")
                    .put("name", appName)
                    .put(if (ok) "package" else "error", detail)
            }
            else -> org.json.JSONObject().put("ok", false).put("error", "未支持的 omni 工具: $name")
        }
    }

    private fun execOnMainSync(block: () -> Boolean): Boolean {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return try {
                block()
            } catch (_: Throwable) {
                false
            }
        }
        val latch = CountDownLatch(1)
        val okRef = AtomicBoolean(false)
        mainHandler.post {
            okRef.set(
                try {
                    block()
                } catch (_: Throwable) {
                    false
                },
            )
            latch.countDown()
        }
        return try {
            latch.await(4_000L, TimeUnit.MILLISECONDS) && okRef.get()
        } catch (_: InterruptedException) {
            false
        }
    }

    private fun execGestureOnA11y(dispatch: ((Boolean) -> Unit) -> Boolean): Boolean {
        val latch = CountDownLatch(1)
        val okRef = AtomicBoolean(false)
        mainHandler.post {
            val accepted = dispatch { completed ->
                okRef.set(completed)
                latch.countDown()
            }
            if (!accepted) {
                okRef.set(false)
                latch.countDown()
            }
        }
        return try {
            latch.await(4_000L, TimeUnit.MILLISECONDS) && okRef.get()
        } catch (_: InterruptedException) {
            false
        }
    }

    private fun launchAppDirectly(appName: String): Pair<Boolean, String> {
        return try {
            val pm = packageManager
            val q = appName.trim().lowercase()
            val queryIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
            val activities = pm.queryIntentActivities(queryIntent, 0)
            var matchedPkg: String? = null
            for (ri in activities) {
                val ai = ri.activityInfo ?: continue
                val pkg = ai.packageName
                val label = ri.loadLabel(pm).toString().trim().lowercase()
                if (label == q || pkg.lowercase() == q) {
                    matchedPkg = pkg
                    break
                }
                if (matchedPkg == null && label.contains(q)) {
                    matchedPkg = pkg
                }
            }
            val pkg = matchedPkg ?: return false to "未找到已安装应用：$appName"
            val intent = pm.getLaunchIntentForPackage(pkg) ?: return false to "应用无法启动：$pkg"
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            startActivity(intent)
            true to pkg
        } catch (t: Throwable) {
            false to "启动应用失败: ${t.javaClass.simpleName}: ${t.message}"
        }
    }

    private fun stopEverything(preserveError: Boolean = false) {
        val savedError = if (preserveError) lastError else ""
        val wasOpenMic = currentMode == MODE_OPEN_MIC
        val wasActive = isRunning || currentMode != MODE_IDLE
        stopAudioLoop()
        if (wasOpenMic && AgentRunner.isRunning) {
            AgentRunner.stop()
        }
        if (wasActive && SayHandCore.isLoaded) {
            try {
                SayHandCore.nativeStopVoiceSession()
            } catch (_: Throwable) {
            }
        }
        if (preserveError && savedError.isNotEmpty()) {
            lastError = savedError
        }
        isRunning = false
        currentMode = MODE_IDLE
        isMuted = false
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
        Log.i(TAG, "onDestroy isRunning=$isRunning mode=$currentMode")
        activePttServiceToken = 0L
        if (isRunning || currentMode != MODE_IDLE || audioRecord != null || captureThread != null) {
            stopEverything(preserveError = lastError.isNotEmpty())
        }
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
                description = getString(R.string.voice_notif_channel_desc)
                setShowBadge(false)
            }
            nm.createNotificationChannel(ch)
        }
    }

    private fun buildNotification(mode: String): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val openPi = PendingIntent.getActivity(this, 2001, openIntent, piFlags)

        val stopIntent = Intent(this, VoiceForegroundService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPi = PendingIntent.getService(this, 2002, stopIntent, piFlags)

        val titleRes = if (mode == MODE_OPEN_MIC) {
            R.string.voice_notif_title_open
        } else {
            R.string.voice_notif_title_ptt
        }

        val builder = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_sayhand)
            .setContentTitle(getString(titleRes))
            .setContentText(getString(R.string.voice_notif_text))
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
        private const val TAG = "SayHandVoice"
        const val ACTION_START_PTT = "com.ufomaker.sayhand.action.VOICE_START_PTT"
        const val ACTION_STOP_PTT = "com.ufomaker.sayhand.action.VOICE_STOP_PTT"
        const val ACTION_START_OPEN_MIC = "com.ufomaker.sayhand.action.VOICE_START_OPEN_MIC"
        const val ACTION_STOP = "com.ufomaker.sayhand.action.VOICE_STOP"
        const val EXTRA_SAMPLE_RATE = "sample_rate"
        const val EXTRA_PTT_TOKEN = "ptt_token"

        const val MODE_IDLE = "idle"
        const val MODE_PTT = "ptt"
        const val MODE_OPEN_MIC = "open_mic"

        private const val CHANNEL_ID = "sayhand_voice_capture"
        private const val NOTIFICATION_ID = 1002
        private const val MAX_CONSECUTIVE_ZERO_READS = 60
        private const val MAX_CONSECUTIVE_SILENCE_FRAMES = 50 // ~2s of exact digital zeros
        private const val SCREENSHOT_CACHE_TTL_MS = 450L

        private val pttSeq = AtomicLong(0L)
        private val activePttToken = AtomicLong(0L)
        val errorSeq = AtomicLong(0L)

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var isMuted: Boolean = false
            private set

        fun setMuted(muted: Boolean) {
            if (isMuted == muted) return
            isMuted = muted
            Log.i(TAG, "microphone muted=$muted mode=$currentMode")
            notifyStateChanged()
        }

        @Volatile
        var currentMode: String = MODE_IDLE
            private set

        @Volatile
        var activeSampleRate: Int = 16000
            private set

        @Volatile
        var activeAudioSource: String = ""
            private set

        @Volatile
        var lastReadFrames: Long = 0L
            private set

        @Volatile
        var lastZeroSampleFrames: Long = 0L
            private set

        @Volatile
        var lastMaxPeak: Float = 0f
            private set

        @Volatile
        var currentLevel: Float = 0f
            private set

        @Volatile
        var lastError: String = ""
            private set

        @Volatile
        var onStateChanged: (() -> Unit)? = null

        private fun setError(msg: String) {
            lastError = msg
            errorSeq.incrementAndGet()
            Log.e(TAG, msg)
        }

        private fun notifyStateChanged() {
            onStateChanged?.invoke()
        }

        /**
         * Requests a PTT foreground microphone session.
         * Returns a non-zero session token on dispatch, or `0L` if refused/failed (error recorded in [lastError]).
         */
        fun startPtt(context: Context, sampleRate: Int = SayHandCore.configuredSampleRate()): Long {
            if (!SayHandCore.hasRecordAudioPermission(context)) {
                setError("缺少麦克风权限 (RECORD_AUDIO)，请先在权限引导页授权")
                notifyStateChanged()
                return 0L
            }
            val token = pttSeq.incrementAndGet()
            activePttToken.set(token)
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_START_PTT
                putExtra(EXTRA_SAMPLE_RATE, sampleRate)
                putExtra(EXTRA_PTT_TOKEN, token)
            }
            return try {
                Log.i(TAG, "startPtt dispatch token=$token rate=$sampleRate")
                context.startForegroundService(intent)
                token
            } catch (t: Throwable) {
                activePttToken.compareAndSet(token, 0L)
                setError("无法拉起麦克风前台服务（若在澎湃OS后台触发，请检查自启动/后台弹窗/后台录音权限）: ${t.javaClass.simpleName}: ${t.message}")
                notifyStateChanged()
                0L
            }
        }

        fun stopPtt(context: Context, token: Long = 0L) {
            if (token != 0L) {
                activePttToken.compareAndSet(token, 0L)
            } else {
                activePttToken.set(0L)
            }
            if (!isRunning || currentMode != MODE_PTT) {
                Log.i(TAG, "stopPtt deferred/noop token=$token isRunning=$isRunning mode=$currentMode")
                return
            }
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_STOP_PTT
                if (token != 0L) {
                    putExtra(EXTRA_PTT_TOKEN, token)
                }
            }
            try {
                Log.i(TAG, "stopPtt dispatch token=$token")
                context.startService(intent)
            } catch (t: Throwable) {
                setError("停止按住说话服务失败：${t.javaClass.simpleName}: ${t.message}")
                notifyStateChanged()
            }
        }

        fun startOpenMic(context: Context, sampleRate: Int = SayHandCore.configuredSampleRate()): Boolean {
            if (!SayHandCore.hasRecordAudioPermission(context)) {
                setError("缺少麦克风权限 (RECORD_AUDIO)，请先在权限引导页授权")
                notifyStateChanged()
                return false
            }
            activePttToken.set(0L)
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_START_OPEN_MIC
                putExtra(EXTRA_SAMPLE_RATE, sampleRate)
            }
            return try {
                Log.i(TAG, "startOpenMic dispatch rate=$sampleRate")
                context.startForegroundService(intent)
                true
            } catch (t: Throwable) {
                setError("无法拉起常开语音服务: ${t.javaClass.simpleName}: ${t.message}")
                notifyStateChanged()
                false
            }
        }

        fun stop(context: Context) {
            activePttToken.set(0L)
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_STOP
            }
            try {
                context.startService(intent)
            } catch (t: Throwable) {
                setError("停止语音服务失败：${t.javaClass.simpleName}: ${t.message}")
                notifyStateChanged()
            }
        }
    }
}
