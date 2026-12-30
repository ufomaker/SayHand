package com.ufomaker.sayhand

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread

/**
 * Process-wide closed-loop runner:
 *   PTT transcription completes -> capture screenshot -> Rust `nativePlanAgentStep`
 *   -> execute tap/long_press/swipe/input_text/press_key via `SayHandAccessibilityService`
 *   -> wait for UI settle -> repeat until `done`, `fail`, cancel, or `maxSteps`.
 */
object AgentRunner {
    private const val TAG = "SayHandAgent"
    const val DEFAULT_MAX_STEPS = 12
    private const val MAX_TASK_DURATION_MS = 180_000L
    private const val SETTLE_INITIAL_MS = 260L
    private const val SETTLE_POLL_MS = 180L
    private const val SETTLE_MAX_MS = 1_260L
    private const val GESTURE_TIMEOUT_MS = 5_000L
    private const val SCREENSHOT_TIMEOUT_MS = 6_000L
    private const val MAX_FULL_HISTORY_ITEMS = 6
    private const val STUCK_TAP_RADIUS_PX = 48
    private const val STUCK_REPEAT_THRESHOLD = 3
    private const val TAKEOVER_STILL_MS = 1_200L
    private const val TAKEOVER_MAX_WAIT_MS = 15_000L

    const val STATE_IDLE = "idle"
    const val STATE_RUNNING = "running"
    const val STATE_DONE = "done"
    const val STATE_ERROR = "error"
    const val STATE_STOPPED = "stopped"

    data class Status(
        val state: String = STATE_IDLE,
        val task: String = "",
        val step: Int = 0,
        val maxSteps: Int = DEFAULT_MAX_STEPS,
        val lastAction: String = "",
        val lastReason: String = "",
        val lastSummary: String = "",
        val lastError: String = "",
    )

    @Volatile
    var status: Status = Status()
        private set

    val isRunning: Boolean
        get() = status.state == STATE_RUNNING

    private val mainHandler = Handler(Looper.getMainLooper())
    private val listeners = mutableSetOf<() -> Unit>()
    private val runSeq = AtomicLong(0L)
    private val cancelled = AtomicBoolean(false)
    private val lastHandledTranscriptSeq = AtomicLong(0L)
    private val watcherActive = AtomicBoolean(false)
    @Volatile
    private var workerThread: Thread? = null
    @Volatile
    private var pendingMeanwhileNote: String = ""
    private val replanPending = AtomicBoolean(false)
    private val userTakeoverPending = AtomicBoolean(false)
    @Volatile
    private var lastTakeoverTouchMs: Long = 0L

    private fun isCancelPhrase(text: String): Boolean {
        val core = SayHandCore.checkPhrases(text, 0)
        if (core.isStop || core.endsInStop) return true
        // Minimal fallback only if Rust core failed to load.
        if (!SayHandCore.isLoaded) {
            val t = text.trim().lowercase().replace(Regex("[，。！？!?,\\s]"), "")
            return t in setOf("停", "停止", "停一下", "暂停", "取消", "中止", "stop", "cancel", "abort")
        }
        return false
    }

    internal fun isSensitiveNodeText(reason: String, nodeLabel: String): Boolean {
        val reasonLower = reason.trim().lowercase()
        val labelLower = nodeLabel.trim().lowercase()
        if (reasonLower.isEmpty() && labelLower.isEmpty()) return false
        val risky = listOf(
            "确认支付", "立即支付", "确认付款", "立即付款", "确认转账", "立即转账",
            "立即扣款", "付款", "支付", "免密支付", "提交订单并支付", "提交订单", "下单", "购买",
            "发红包", "确认发送红包", "发送",
            "永久删除", "彻底删除", "删除全部", "删除", "清空数据", "恢复出厂", "注销账号", "卸载",
            "confirm payment", "pay now", "transfer now", "purchase", "checkout",
            "delete account", "factory reset", "uninstall", "wipe data", "delete", "send",
        )
        val dismissWords = listOf(
            "取消", "返回", "关闭", "不删", "不要删", "放弃", "cancel", "back", "dismiss", "decline",
        )
        val reasonRisky = risky.any { reasonLower.contains(it) }
        val labelRisky = risky.any { labelLower.contains(it) }
        if (!reasonRisky && !labelRisky) return false
        if (labelLower.isNotEmpty() && dismissWords.any { labelLower.contains(it) } && !labelRisky && !reasonRisky) {
            return false
        }
        return true
    }

    private fun buildCompressedHistory(history: List<String>): String {
        if (history.size <= MAX_FULL_HISTORY_ITEMS) {
            return JSONArray(history).toString()
        }
        val oldCount = history.size - MAX_FULL_HISTORY_ITEMS
        val compactOld = history.take(oldCount)
            .mapIndexed { idx, line -> "${idx + 1}:${line.substringBefore(" · ").take(18)}" }
            .joinToString(" -> ")
        val arr = JSONArray()
        arr.put("[前${oldCount}步摘要] ${compactOld.take(260)}")
        for (item in history.takeLast(MAX_FULL_HISTORY_ITEMS)) {
            arr.put(item)
        }
        return arr.toString()
    }

    fun addListener(listener: () -> Unit) {
        synchronized(listeners) {
            listeners.add(listener)
        }
    }

    fun removeListener(listener: () -> Unit) {
        synchronized(listeners) {
            listeners.remove(listener)
        }
    }

    private fun updateStatus(next: Status) {
        status = next
        val snapshot = synchronized(listeners) { listeners.toList() }
        mainHandler.post {
            for (cb in snapshot) {
                try {
                    cb()
                } catch (_: Throwable) {
                }
            }
        }
    }

    /**
     * Watches the Rust transcription state after PTT stops so that even when MainActivity is
     * backgrounded or FloatingBallService is collapsed, a completed transcript automatically
     * launches the screenshot -> model -> accessibility loop (and stops watching on error/timeout).
     */
    fun watchPendingTranscript(context: Context) {
        if (!SayHandCore.isLoaded) return
        if (!watcherActive.compareAndSet(false, true)) return
        val appCtx = context.applicationContext
        thread(name = "SayHandTranscriptWatch", isDaemon = true) {
            try {
                val startMs = System.currentTimeMillis()
                while (System.currentTimeMillis() - startMs < 40_000L) {
                    val vs = try {
                        JSONObject(SayHandCore.nativeVoiceStatus())
                    } catch (_: Throwable) {
                        break
                    }
                    val state = vs.optString("state", "idle")
                    val seq = vs.optLong("last_transcript_seq", 0L)
                    val transcript = vs.optString("last_transcript", "").trim()
                    if (seq > 0L && transcript.isNotEmpty() && seq > lastHandledTranscriptSeq.get()) {
                        onNewTranscript(appCtx, seq, transcript)
                        break
                    }
                    if (state != "transcribing" && state != "recording") {
                        break
                    }
                    try {
                        Thread.sleep(200L)
                    } catch (_: InterruptedException) {
                        break
                    }
                }
            } finally {
                watcherActive.set(false)
            }
        }
    }

    /**
     * Called when a new PTT transcription finishes. Guarantees each `seq` runs exactly once.
     */
    fun onNewTranscript(context: Context, seq: Long, transcript: String): Boolean {
        val text = transcript.trim()
        if (seq <= 0L || text.isEmpty()) return false
        while (true) {
            val prev = lastHandledTranscriptSeq.get()
            if (seq <= prev) return false
            if (lastHandledTranscriptSeq.compareAndSet(prev, seq)) {
                if (isRunning) {
                    if (isCancelPhrase(text)) {
                        Log.i(TAG, "mid-task voice stop triggered seq=$seq")
                        stop()
                        return true
                    }
                    // Upstream `b2937e4` / `phrases::turned_around`: if the user changed their mind,
                    // cancel the in-flight planning call immediately so the next plan uses the new note.
                    val check = SayHandCore.checkPhrases(text, text.length)
                    pendingMeanwhileNote = text.take(120)
                    if (check.turnedAround) {
                        Log.i(TAG, "mid-task turned_around detected; cancelling in-flight step seq=$seq")
                        replanPending.set(true)
                        SayHandCore.nativeCancelAgentStep()
                    } else {
                        Log.i(TAG, "mid-task meanwhile note queued seq=$seq len=${text.length}")
                    }
                    return true
                }
                Log.i(TAG, "auto-executing transcript seq=$seq len=${text.length}")
                return start(context, text)
            }
        }
    }

    data class HybridConfig(
        val reason: String,
        val contextNote: String = "",
        val hintX: Int = -1,
        val hintY: Int = -1,
        val planOnly: Boolean = false,
        val onProgress: ((phase: String, detail: String) -> Unit)? = null,
    )

    fun start(
        context: Context,
        task: String,
        maxSteps: Int = DEFAULT_MAX_STEPS,
    ): Boolean = startInternal(context, task, maxSteps, null)

    /**
     * Launches a GPT HD escalation (JPEG quality 85 + crops + pre-tap zoom) from hybrid MiniCPM mode,
     * pushing progress updates back to MiniCPM via `onProgress` (`input.standalone_event`).
     */
    fun startHybridEscalation(
        context: Context,
        task: String,
        reason: String,
        contextNote: String = "",
        hintX: Int = -1,
        hintY: Int = -1,
        planOnly: Boolean = false,
        maxSteps: Int = if (planOnly) 1 else if (reason == "complex_plan" || reason == "self_request") 4 else 1,
        onProgress: ((phase: String, detail: String) -> Unit)? = null,
    ): Boolean {
        val cfg = HybridConfig(
            reason = reason,
            contextNote = contextNote,
            hintX = hintX,
            hintY = hintY,
            planOnly = planOnly,
            onProgress = onProgress,
        )
        return startInternal(context, task, maxSteps.coerceIn(1, 6), cfg)
    }

    private fun startInternal(
        context: Context,
        task: String,
        maxSteps: Int = DEFAULT_MAX_STEPS,
        hybrid: HybridConfig? = null,
    ): Boolean {
        val cleaned = task.trim()
        if (cleaned.isEmpty()) {
            updateStatus(Status(state = STATE_ERROR, lastError = "指令为空，无法执行"))
            return false
        }
        if (hybrid == null) {
            SubtitleStore.clear()
            val directApp = AppLauncher.extractDirectOpenAppTarget(cleaned)
            if (directApp != null) {
                val (launched, label) = AppLauncher.launchByName(context.applicationContext, directApp)
                if (launched) {
                    val summary = "已打开$label"
                    SubtitleStore.append(SubtitleStore.Kind.REPLY, summary)
                    updateStatus(
                        Status(
                            state = STATE_DONE,
                            task = cleaned,
                            step = 1,
                            maxSteps = 1,
                            lastAction = "打开应用",
                            lastSummary = summary,
                            lastReason = summary,
                        ),
                    )
                    return true
                }
            }
        }
        if (!SayHandCore.isLoaded) {
            SubtitleStore.append(SubtitleStore.Kind.ERROR, "核心未加载")
            updateStatus(Status(state = STATE_ERROR, task = cleaned, lastError = "Rust 核心未加载"))
            return false
        }
        val a11y = SayHandAccessibilityService.instance
        if (a11y == null) {
            val enabledInSettings = SayHandAccessibilityService.isEnabledInSettings(context)
            if (enabledInSettings) {
                // Transient enabled_not_bound window (e.g. right after APK update or HyperOS wake):
                // wait up to ControlsWait.RECONNECT_MS and resume once connected (adapted from Joyride).
                val appCtx = context.applicationContext
                val myWaitRun = runSeq.incrementAndGet()
                cancelled.set(false)
                replanPending.set(false)
                SayHandCore.nativeCancelAgentStep()
                workerThread?.interrupt()
                updateStatus(
                    Status(
                        state = STATE_RUNNING,
                        task = cleaned,
                        step = 0,
                        maxSteps = maxSteps.coerceIn(1, 30),
                        lastReason = "等待无障碍服务重新连接…",
                    ),
                )
                workerThread = thread(name = "SayHandControlsWait-$myWaitRun", isDaemon = true) {
                    val waiter = ControlsWait()
                    waiter.begin(SystemClock.elapsedRealtime())
                    while (!cancelled.get() && runSeq.get() == myWaitRun) {
                        val connected = SayHandAccessibilityService.instance != null
                        val enabled = SayHandAccessibilityService.isEnabledInSettings(appCtx)
                        when (waiter.advance(SystemClock.elapsedRealtime(), connected, enabled)) {
                            ControlsWait.Result.READY -> {
                                mainHandler.post {
                                    if (!cancelled.get() && runSeq.get() == myWaitRun) {
                                        startInternal(appCtx, cleaned, maxSteps, hybrid)
                                    }
                                }
                                return@thread
                            }
                            ControlsWait.Result.ENABLE, ControlsWait.Result.TIMEOUT -> {
                                val msg = if (!enabled) {
                                    "无障碍服务未开启，请先开启「SayHand 无障碍操控」"
                                } else {
                                    "等待无障碍服务连接超时，请到无障碍设置关闭后重新开启"
                                }
                                hybrid?.onProgress?.invoke("失败", msg)
                                SubtitleStore.append(SubtitleStore.Kind.ERROR, msg)
                                updateStatus(Status(state = STATE_ERROR, task = cleaned, lastError = msg))
                                return@thread
                            }
                            else -> try {
                                Thread.sleep(150L)
                            } catch (_: InterruptedException) {
                                return@thread
                            }
                        }
                    }
                }
                return true
            }
            val msg = "无障碍服务未连接，请先开启「SayHand 无障碍操控」"
            hybrid?.onProgress?.invoke("失败", msg)
            SubtitleStore.append(SubtitleStore.Kind.ERROR, msg)
            updateStatus(
                Status(
                    state = STATE_ERROR,
                    task = cleaned,
                    lastError = msg,
                ),
            )
            return false
        }

        // Stop any previous run cleanly.
        val myRun = runSeq.incrementAndGet()
        cancelled.set(false)
        replanPending.set(false)
        pendingMeanwhileNote = ""
        SayHandCore.nativeCancelAgentStep()
        SayHandCore.nativeResetAgentSession()
        workerThread?.interrupt()

        val appCtx = context.applicationContext
        val limit = maxSteps.coerceIn(1, 30)
        // Overlap WS/TLS handshake with Step 1 screenshot capture.
        thread(name = "SayHandWarmWs", isDaemon = true) {
            runCatching { SayHandCore.nativeWarmModelLine() }
        }
        updateStatus(
            Status(
                state = STATE_RUNNING,
                task = cleaned,
                step = 0,
                maxSteps = limit,
                lastReason = "准备截图并规划…",
            ),
        )

        val th = thread(name = "SayHandAgentLoop-$myRun", isDaemon = true) {
            runLoop(appCtx, myRun, cleaned, limit, hybrid)
        }
        workerThread = th
        return true
    }

    fun stop() {
        runSeq.incrementAndGet()
        cancelled.set(true)
        replanPending.set(false)
        SayHandCore.nativeCancelAgentStep()
        SayHandCore.nativeResetAgentSession()
        pendingMeanwhileNote = ""
        userTakeoverPending.set(false)
        SayHandAccessibilityService.onUserTakeover = null
        PointerOverlay.active?.hideLater(250L)
        workerThread?.interrupt()
        if (status.state == STATE_RUNNING) {
            updateStatus(
                status.copy(
                    state = STATE_STOPPED,
                    lastReason = "已手动停止",
                    lastError = "",
                ),
            )
        }
    }

    private fun runLoop(
        context: Context,
        myRun: Long,
        task: String,
        maxSteps: Int,
        hybrid: HybridConfig? = null,
    ) {
        val history = mutableListOf<String>()
        val startedMs = SystemClock.elapsedRealtime()
        var prevUnmoved = false
        var lastTapX = -1
        var lastTapY = -1
        var repeatUnmovedCount = 0
        var hasFreshSettledFrame = false
        var lastSettledFrameElapsedMs = 0L
        var reuseBlocked = false
        hybrid?.onProgress?.invoke("已启动", "原因：${hybrid.reason}，任务：$task")

        fun isAlive(): Boolean =
            !cancelled.get() && runSeq.get() == myRun && !Thread.currentThread().isInterrupted

        fun waitForUserStillnessIfNeeded(currentStep: Int): Boolean {
            if (!userTakeoverPending.compareAndSet(true, false)) return false
            val pauseStart = SystemClock.elapsedRealtime()
            Log.i(TAG, "user takeover detected at step=$currentStep; pausing until user stops touching")
            updateStatus(
                Status(
                    state = STATE_RUNNING,
                    task = task,
                    step = currentStep,
                    maxSteps = maxSteps,
                    lastAction = "等待用户操作完成",
                    lastReason = "检测到您的操作，已暂停；停手后将看新画面继续",
                ),
            )
            while (isAlive()) {
                val now = SystemClock.elapsedRealtime()
                val lastTouch = maxOf(lastTakeoverTouchMs, SayHandAccessibilityService.lastUserTouchMs)
                if (now - lastTouch >= TAKEOVER_STILL_MS) {
                    break
                }
                if (now - pauseStart >= TAKEOVER_MAX_WAIT_MS) {
                    break
                }
                try {
                    Thread.sleep(150L)
                } catch (_: InterruptedException) {
                    return false
                }
            }
            if (!isAlive()) return false
            history.add("用户刚才操作了屏幕（画面可能已变化），请从当前新画面继续完成任务，不要重头开始")
            Log.i(TAG, "resuming after user takeover at step=$currentStep")
            return true
        }

        // Upstream `aa41d57`: real user screen touch cancels the in-flight plan immediately,
        // waits for stillness, captures a fresh screen, and resumes without restarting from scratch.
        userTakeoverPending.set(false)
        SayHandAccessibilityService.onUserTakeover = { touchMs ->
            if (isAlive()) {
                lastTakeoverTouchMs = touchMs
                userTakeoverPending.set(true)
                SayHandCore.nativeCancelAgentStep()
            }
        }

        try {
        for (step in 1..maxSteps) {
            if (!isAlive()) {
                return
            }
            if (waitForUserStillnessIfNeeded(step - 1)) {
                hasFreshSettledFrame = false
                reuseBlocked = true
            }
            if (!isAlive()) {
                return
            }
            val stepStartMs = SystemClock.elapsedRealtime()
            if (SystemClock.elapsedRealtime() - startedMs > MAX_TASK_DURATION_MS) {
                val msg = "执行超时（已超过 ${MAX_TASK_DURATION_MS / 1000} 秒）"
                hybrid?.onProgress?.invoke("失败", msg)
                SubtitleStore.append(SubtitleStore.Kind.ERROR, msg)
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step - 1,
                        maxSteps = maxSteps,
                        lastError = msg,
                    ),
                )
                return
            }

            val a11y = SayHandAccessibilityService.instance
            if (a11y == null) {
                val msg = "无障碍服务已断开，请重新开启后重试"
                hybrid?.onProgress?.invoke("失败", msg)
                SubtitleStore.append(SubtitleStore.Kind.ERROR, msg)
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step - 1,
                        maxSteps = maxSteps,
                        lastError = msg,
                    ),
                )
                return
            }

            updateStatus(
                Status(
                    state = STATE_RUNNING,
                    task = task,
                    step = step,
                    maxSteps = maxSteps,
                    lastAction = status.lastAction,
                    lastReason = "正在截图…",
                ),
            )

            // 1. Acquire a fresh screenshot (MediaProjection first at 0ms; reuse settled A11y F_after within 650ms).
            val mpActive = isMediaProjectionActive()
            val canReuseSettled = !mpActive &&
                step > 1 &&
                hasFreshSettledFrame &&
                !reuseBlocked &&
                (SystemClock.elapsedRealtime() - lastSettledFrameElapsedMs) <= 650L
            hasFreshSettledFrame = false
            reuseBlocked = false

            val shotStartMs = SystemClock.elapsedRealtime()
            val (shotOk, shotMsg) = if (canReuseSettled) {
                true to "reused_settled"
            } else {
                captureFreshFrame(a11y)
            }
            val shotMs = if (canReuseSettled) 0L else SystemClock.elapsedRealtime() - shotStartMs
            if (!isAlive()) return
            if (!shotOk) {
                hybrid?.onProgress?.invoke("失败", shotMsg)
                SubtitleStore.append(SubtitleStore.Kind.ERROR, shotMsg)
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastError = shotMsg,
                    ),
                )
                return
            }

            // Refresh display metrics every step so mid-task rotation never produces stale coordinates.
            val (screenW, screenH, _) = SayHandCore.getScreenMetrics(context)
            val (estSentW, estSentH) = SayHandCore.getUploadDimensions(screenW, screenH, hybrid != null)
            val treeStartMs = SystemClock.elapsedRealtime()
            val uiTreeText = try {
                a11y.dumpCompactUiTree(estSentW, estSentH, screenW, screenH)
            } catch (_: Throwable) {
                ""
            }
            val treeMs = SystemClock.elapsedRealtime() - treeStartMs

            // 2. Ask the main model for the next single action via Rust core.
            updateStatus(
                Status(
                    state = STATE_RUNNING,
                    task = task,
                    step = step,
                    maxSteps = maxSteps,
                    lastAction = status.lastAction,
                    lastReason = "思考下一步 ($step/$maxSteps)…",
                ),
            )
            val histJson = buildCompressedHistory(history)
            val meanwhileNote = pendingMeanwhileNote.also { pendingMeanwhileNote = "" }
            val rawResp = try {
                if (hybrid != null) {
                    val stepNote = listOf(hybrid.contextNote, meanwhileNote)
                        .filter { it.isNotBlank() }
                        .joinToString("；")
                    SayHandCore.nativePlanHybridEscalation(
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        historyJson = histJson,
                        screenW = screenW,
                        screenH = screenH,
                        uiTreeText = uiTreeText,
                        contextNote = stepNote,
                        reason = hybrid.reason,
                        hintX = if (step == 1) hybrid.hintX else -1,
                        hintY = if (step == 1) hybrid.hintY else -1,
                    )
                } else {
                    SayHandCore.nativePlanAgentStepExt(
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        historyJson = histJson,
                        screenW = screenW,
                        screenH = screenH,
                        uiTreeText = uiTreeText,
                        meanwhileNote = meanwhileNote,
                        prevUnmoved = prevUnmoved,
                    )
                }
            } catch (t: Throwable) {
                hybrid?.onProgress?.invoke("失败", "调用后援核心失败：${t.message}")
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastError = "调用规划核心失败：${t.javaClass.simpleName}: ${t.message}",
                    ),
                )
                return
            }
            if (!isAlive()) return

            val resp = try {
                JSONObject(rawResp)
            } catch (t: Throwable) {
                val msg = "模型响应解析失败：${t.message}"
                hybrid?.onProgress?.invoke("失败", msg)
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastError = msg,
                    ),
                )
                return
            }

            if (resp.optBoolean("cancelled", false)) {
                hasFreshSettledFrame = false
                reuseBlocked = true
                if (userTakeoverPending.get() && isAlive()) {
                    waitForUserStillnessIfNeeded(step)
                    continue
                }
                if (replanPending.compareAndSet(true, false) && isAlive()) {
                    Log.i(TAG, "replanning step=$step after turned_around voice correction")
                    continue
                }
                hybrid?.onProgress?.invoke("已停止", "任务已取消")
                updateStatus(
                    Status(
                        state = STATE_STOPPED,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastReason = "已停止",
                    ),
                )
                return
            }

            if (!resp.optBoolean("ok", false)) {
                val err = resp.optString("error", "主模型决策失败")
                val budgetBlocked = resp.optBoolean("budget_blocked", false)
                Log.e(TAG, "step=$step model error (budget=$budgetBlocked): $err")
                hybrid?.onProgress?.invoke("失败", err)
                SubtitleStore.append(SubtitleStore.Kind.ERROR, err)
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastAction = if (budgetBlocked) "达到预算上限" else "出错",
                        lastError = err,
                    ),
                )
                return
            }

            val dec = resp.optJSONObject("decision")
            if (dec == null) {
                val msg = "模型未返回动作"
                hybrid?.onProgress?.invoke("失败", msg)
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastError = msg,
                    ),
                )
                return
            }

            val stepsArr = resp.optJSONArray("steps")
            val isBatch = stepsArr != null && stepsArr.length() > 0
            val batchSteps = if (isBatch) {
                (0 until stepsArr!!.length()).mapNotNull { stepsArr.optJSONObject(it) }
            } else {
                listOf(dec)
            }
            val action = dec.optString("action", "")
            val reason = dec.optString("reason", "")
            val needsConfirmFromCore = resp.optBoolean("needs_confirm", false)
            val refinedMiss = resp.optBoolean("refined_miss", false)
            val transport = resp.optString("transport", resp.optString("api"))
            val tier = resp.optString("tier", "plain")
            val encodeMs = resp.optLong("encode_ms", 0L)
            val wsWaitMs = resp.optLong("ws_wait_ms", 0L)
            val modelMs = resp.optLong("model_ms", resp.optLong("ms", 0L))
            val sentW = resp.optInt("sent_w", estSentW)
            val sentH = resp.optInt("sent_h", estSentH)
            val kb = resp.optInt("kb", resp.optInt("image_kb", 0))
            val stepsCount = resp.optInt("steps_count", batchSteps.size)
            val wantFinish = resp.optBoolean("finish", false)
            val finishSummary = resp.optString("finish_summary", "").trim()

            // 3. Execute decision (or `act` batch) via AccessibilityService.
            var checkTapX = -1
            var checkTapY = -1
            var didMutatingGesture = false
            var didOpenAppOk = false
            var skipToNextLoop = false
            var actionStartElapsedMs = SystemClock.elapsedRealtime()
            prevUnmoved = false

            if (hybrid?.planOnly == true) {
                val summary = "GPT 建议：action=$action ${dec.optString("reason", "")} (${dec.optInt("x", -1)}, ${dec.optInt("y", -1)})"
                hybrid.onProgress?.invoke("完成", "$summary（耗时 ${resp.optLong("ms")}ms，高清JPEG=85）")
                updateStatus(
                    Status(
                        state = STATE_DONE,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastAction = "计划完成",
                        lastSummary = summary,
                        lastReason = summary,
                    ),
                )
                return
            }

            val execStartMs = SystemClock.elapsedRealtime()
            var markedActionStart = false

            for ((subIdx, subDec) in batchSteps.withIndex()) {
                if (!isAlive()) return
                if (userTakeoverPending.get() || replanPending.get()) {
                    replanPending.set(false)
                    hasFreshSettledFrame = false
                    reuseBlocked = true
                    skipToNextLoop = true
                    break
                }
                val subAction = subDec.optString("action", "")
                val subReason = subDec.optString("reason", reason)

                when (subAction) {
                    "done" -> {
                        val summary = subDec.optString("summary", "").ifBlank { "已完成" }
                        PointerOverlay.active?.hideLater()
                        if (summary.isNotBlank()) {
                            SubtitleStore.append(SubtitleStore.Kind.REPLY, summary)
                        }
                        hybrid?.onProgress?.invoke("完成", "$summary（耗时 ${SystemClock.elapsedRealtime() - startedMs}ms）")
                        updateStatus(
                            Status(
                                state = STATE_DONE,
                                task = task,
                                step = step,
                                maxSteps = maxSteps,
                                lastAction = "完成",
                                lastSummary = summary,
                                lastReason = summary,
                            ),
                        )
                        maybeStartQueuedFollowUp(context, hybrid)
                        return
                    }
                    "fail" -> {
                        val failReason = subReason.ifBlank { "模型判断无法继续" }
                        PointerOverlay.active?.hideLater()
                        hybrid?.onProgress?.invoke("失败", failReason)
                        val needsConfirm = needsConfirmFromCore ||
                            failReason.contains("确认") ||
                            failReason.contains("手动") ||
                            failReason.contains("支付") ||
                            failReason.contains("转账") ||
                            failReason.contains("删除") ||
                            failReason.contains("不可撤回")
                        SubtitleStore.append(
                            if (needsConfirm) SubtitleStore.Kind.CONFIRM else SubtitleStore.Kind.ERROR,
                            failReason,
                            isError = !needsConfirm,
                        )
                        updateStatus(
                            Status(
                                state = STATE_ERROR,
                                task = task,
                                step = step,
                                maxSteps = maxSteps,
                                lastAction = if (needsConfirm) "等待确认" else "已中止",
                                lastError = failReason,
                            ),
                        )
                        return
                    }
                    "look_closer" -> {
                        val desc = "放大查看区域"
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        history.add("$desc${if (subReason.isNotBlank()) " · $subReason" else ""}")
                        hasFreshSettledFrame = false
                        reuseBlocked = true
                        skipToNextLoop = true
                        break
                    }
                    "open_app" -> {
                        val appName = subDec.optString("name", "").trim()
                        val desc = "打开「$appName」"
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        if (!markedActionStart) {
                            SayHandCore.nativeMarkActionStart()
                            actionStartElapsedMs = SystemClock.elapsedRealtime()
                            markedActionStart = true
                        }
                        SayHandCore.nativeSnapshotPreActionFrame(-1, -1)
                        var launchLabel = appName
                        val ok = execSyncBool {
                            val (success, info) = AppLauncher.launchByName(context, appName)
                            launchLabel = info
                            success
                        }
                        if (ok) {
                            didOpenAppOk = true
                            didMutatingGesture = true
                        }
                        history.add(
                            "$desc ${if (ok) "成功($launchLabel)" else "失败($launchLabel)"}" +
                                if (subReason.isNotBlank()) " · $subReason" else "",
                        )
                        if (subIdx < batchSteps.lastIndex && !sleepInterruptibly(500L)) return
                    }
                    "tap" -> {
                        val x = subDec.optInt("x", 0)
                        val y = subDec.optInt("y", 0)
                        val nodeLabel = runCatching { a11y.describeNodeAt(x, y) }.getOrDefault("")
                        if (isSensitiveNodeText(subReason, nodeLabel)) {
                            val confirmMsg = "高危操作需您手动确认：${nodeLabel.ifBlank { subReason }}"
                            hybrid?.onProgress?.invoke("需确认", confirmMsg)
                            PointerOverlay.active?.hideLater()
                            SubtitleStore.append(SubtitleStore.Kind.CONFIRM, confirmMsg, isError = false)
                            updateStatus(
                                Status(
                                    state = STATE_ERROR,
                                    task = task,
                                    step = step,
                                    maxSteps = maxSteps,
                                    lastAction = "等待确认",
                                    lastError = confirmMsg,
                                ),
                            )
                            return
                        }
                        if (!markedActionStart) {
                            SayHandCore.nativeMarkActionStart()
                            actionStartElapsedMs = SystemClock.elapsedRealtime()
                            markedActionStart = true
                        }
                        SayHandCore.nativeSnapshotPreActionFrame(x, y)
                        val desc = if (isBatch) "批处理(${subIdx + 1}/${batchSteps.size}) 点击 ($x, $y)" else "点击 ($x, $y)"
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        checkTapX = x
                        checkTapY = y
                        didMutatingGesture = true
                        PointerOverlay.active?.tapAt(x.toFloat(), y.toFloat())
                        val ok = execGestureSync { cb -> a11y.tap(x.toFloat(), y.toFloat(), cb) }
                        val note = "$desc ${if (ok) "成功" else "失败(${SayHandAccessibilityService.lastError})"}" +
                            if (subReason.isNotBlank()) " · $subReason" else ""
                        history.add(note)
                        if (subIdx < batchSteps.lastIndex) {
                            val nextAction = batchSteps[subIdx + 1].optString("action", "")
                            val gapMs = if (nextAction == "input_text") 220L else 100L
                            if (!sleepInterruptibly(gapMs)) return
                        }
                    }
                    "long_press" -> {
                        val x = subDec.optInt("x", 0)
                        val y = subDec.optInt("y", 0)
                        val nodeLabel = runCatching { a11y.describeNodeAt(x, y) }.getOrDefault("")
                        if (isSensitiveNodeText(subReason, nodeLabel)) {
                            val confirmMsg = "高危操作需您手动确认：${nodeLabel.ifBlank { subReason }}"
                            hybrid?.onProgress?.invoke("需确认", confirmMsg)
                            PointerOverlay.active?.hideLater()
                            SubtitleStore.append(SubtitleStore.Kind.CONFIRM, confirmMsg, isError = false)
                            updateStatus(
                                Status(
                                    state = STATE_ERROR,
                                    task = task,
                                    step = step,
                                    maxSteps = maxSteps,
                                    lastAction = "等待确认",
                                    lastError = confirmMsg,
                                ),
                            )
                            return
                        }
                        if (!markedActionStart) {
                            SayHandCore.nativeMarkActionStart()
                            actionStartElapsedMs = SystemClock.elapsedRealtime()
                            markedActionStart = true
                        }
                        val dur = subDec.optLong("duration_ms", 600L)
                        val desc = "长按 ($x, $y)"
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        SayHandCore.nativeSnapshotPreActionFrame(x, y)
                        checkTapX = x
                        checkTapY = y
                        didMutatingGesture = true
                        PointerOverlay.active?.longPressAt(x.toFloat(), y.toFloat(), dur)
                        val ok = execGestureSync { cb -> a11y.longPress(x.toFloat(), y.toFloat(), dur, cb) }
                        history.add("$desc ${if (ok) "成功" else "失败"}${if (subReason.isNotBlank()) " · $subReason" else ""}")
                        if (subIdx < batchSteps.lastIndex && !sleepInterruptibly(100L)) return
                    }
                    "swipe" -> {
                        if (!markedActionStart) {
                            SayHandCore.nativeMarkActionStart()
                            actionStartElapsedMs = SystemClock.elapsedRealtime()
                            markedActionStart = true
                        }
                        val x1 = subDec.optInt("x1", 0)
                        val y1 = subDec.optInt("y1", 0)
                        val x2 = subDec.optInt("x2", 0)
                        val y2 = subDec.optInt("y2", 0)
                        val dur = subDec.optLong("duration_ms", 350L)
                        val desc = "滑动 ($x1,$y1→$x2,$y2)"
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        if (!isBatch || subIdx == 0) {
                            SayHandCore.nativeSnapshotPreActionFrame(-1, -1)
                        }
                        didMutatingGesture = true
                        PointerOverlay.active?.swipe(x1.toFloat(), y1.toFloat(), x2.toFloat(), y2.toFloat(), dur)
                        val ok = execGestureSync { cb ->
                            a11y.swipe(x1.toFloat(), y1.toFloat(), x2.toFloat(), y2.toFloat(), dur, cb)
                        }
                        history.add("$desc ${if (ok) "成功" else "失败"}${if (subReason.isNotBlank()) " · $subReason" else ""}")
                        if (subIdx < batchSteps.lastIndex && !sleepInterruptibly(220L)) return
                    }
                    "input_text" -> {
                        val txt = subDec.optString("text", "")
                        if (isSensitiveNodeText(subReason, txt)) {
                            val confirmMsg = "高危操作需您手动确认：${subReason.ifBlank { txt.take(24) }}"
                            hybrid?.onProgress?.invoke("需确认", confirmMsg)
                            PointerOverlay.active?.hideLater()
                            SubtitleStore.append(SubtitleStore.Kind.CONFIRM, confirmMsg, isError = false)
                            updateStatus(
                                Status(
                                    state = STATE_ERROR,
                                    task = task,
                                    step = step,
                                    maxSteps = maxSteps,
                                    lastAction = "等待确认",
                                    lastError = confirmMsg,
                                ),
                            )
                            return
                        }
                        if (!markedActionStart) {
                            SayHandCore.nativeMarkActionStart()
                            actionStartElapsedMs = SystemClock.elapsedRealtime()
                            markedActionStart = true
                        }
                        val hasCoords = !subDec.isNull("x") && !subDec.isNull("y")
                        val x = if (hasCoords) subDec.optInt("x").toFloat() else null
                        val y = if (hasCoords) subDec.optInt("y").toFloat() else null
                        val desc = "输入「${txt.take(16)}」"
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        if (!isBatch || subIdx == 0) {
                            SayHandCore.nativeSnapshotPreActionFrame(x?.toInt() ?: -1, y?.toInt() ?: -1)
                        }
                        didMutatingGesture = true
                        if (x != null && y != null) {
                            PointerOverlay.active?.tapAt(x, y)
                        }
                        val ok = execSyncBool { a11y.inputText(txt, x, y) }
                        history.add(
                            "$desc ${if (ok) "成功" else "失败(${SayHandAccessibilityService.lastError})"}" +
                                if (subReason.isNotBlank()) " · $subReason" else "",
                        )
                        if (subIdx < batchSteps.lastIndex && !sleepInterruptibly(100L)) return
                    }
                    "annotate" -> {
                        val id = subDec.optString("id", "mark_$step").ifBlank { "mark_$step" }
                        val shape = subDec.optString("shape", "circle")
                        val x0 = subDec.optDouble("x0", 0.0).toFloat()
                        val y0 = subDec.optDouble("y0", 0.0).toFloat()
                        val x1 = subDec.optDouble("x1", 0.0).toFloat()
                        val y1 = subDec.optDouble("y1", 0.0).toFloat()
                        val text = subDec.optString("text", "")
                        val color = subDec.optString("color", "violet")
                        val stay = subDec.optString("stay", "long")
                        val ptsArr = subDec.optJSONArray("points")
                        val pts = mutableListOf<Pair<Float, Float>>()
                        if (ptsArr != null) {
                            for (i in 0 until ptsArr.length()) {
                                val pair = ptsArr.optJSONArray(i) ?: continue
                                if (pair.length() >= 2) {
                                    pts.add(pair.optDouble(0).toFloat() to pair.optDouble(1).toFloat())
                                }
                            }
                        }
                        val desc = when (shape) {
                            "circle" -> "圈选目标${if (text.isNotBlank()) "「$text」" else ""}"
                            "box" -> "框选目标${if (text.isNotBlank()) "「$text」" else ""}"
                            "arrow" -> "箭头标注${if (text.isNotBlank()) "「$text」" else ""}"
                            "line" -> "画线标注"
                            else -> "屏幕文字「${text.take(16)}」"
                        }
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        val targetX = if (pts.isNotEmpty()) pts.first().first else (x0 + x1) * 0.5f
                        val targetY = if (pts.isNotEmpty()) pts.first().second else (y0 + y1) * 0.5f
                        PointerOverlay.active?.moveTo(targetX, targetY, 0L)
                        val overlay = AnnotationOverlay.active
                        if (overlay != null) {
                            overlay.addMark(
                                AnnotationOverlay.MarkSpec(
                                    id = id,
                                    shape = shape,
                                    x0 = x0,
                                    y0 = y0,
                                    x1 = x1,
                                    y1 = y1,
                                    points = pts,
                                    text = text,
                                    colorName = color,
                                    stay = stay,
                                ),
                            )
                            history.add("$desc ($id) 已绘制${if (subReason.isNotBlank()) " · $subReason" else ""}")
                        } else {
                            history.add("$desc 失败（悬浮窗未运行）")
                        }
                    }
                    "clear_annotations" -> {
                        val id = subDec.optString("id", "").ifBlank { null }
                        AnnotationOverlay.active?.clear(id)
                        val desc = if (id == null) "清除全部标注" else "清除标注 $id"
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        history.add(desc)
                    }
                    "press_key" -> {
                        val key = subDec.optString("key", "")
                        if (key.equals("enter", ignoreCase = true) && isSensitiveNodeText(subReason, "")) {
                            val confirmMsg = "高危操作需您手动确认：$subReason"
                            hybrid?.onProgress?.invoke("需确认", confirmMsg)
                            PointerOverlay.active?.hideLater()
                            SubtitleStore.append(SubtitleStore.Kind.CONFIRM, confirmMsg, isError = false)
                            updateStatus(
                                Status(
                                    state = STATE_ERROR,
                                    task = task,
                                    step = step,
                                    maxSteps = maxSteps,
                                    lastAction = "等待确认",
                                    lastError = confirmMsg,
                                ),
                            )
                            return
                        }
                        if (!markedActionStart) {
                            SayHandCore.nativeMarkActionStart()
                            actionStartElapsedMs = SystemClock.elapsedRealtime()
                            markedActionStart = true
                        }
                        val desc = "按键 $key"
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, subReason))
                        val ok = a11y.pressGlobalKey(key)
                        didMutatingGesture = true
                        history.add("$desc ${if (ok) "成功" else "失败(${SayHandAccessibilityService.lastError})"}")
                        if (subIdx < batchSteps.lastIndex && !sleepInterruptibly(100L)) return
                    }
                    "wait" -> {
                        val ms = subDec.optLong("ms", 900L).coerceIn(300L, 3000L)
                        updateStatus(Status(STATE_RUNNING, task, step, maxSteps, if (refinedMiss) "点前核对未命中" else "等待 ${ms}ms", subReason))
                        if (!sleepInterruptibly(ms)) return
                        history.add("${if (refinedMiss) "【点前放大核对未找到目标，已跳过点击】" else "等待 ${ms}ms"} ${if (subReason.isNotBlank()) "· $subReason" else ""}")
                        if (!isBatch) {
                            hasFreshSettledFrame = false
                            reuseBlocked = true
                            skipToNextLoop = true
                            break
                        }
                    }
                    else -> {
                        val msg = "未知动作：$subAction"
                        hybrid?.onProgress?.invoke("失败", msg)
                        SubtitleStore.append(SubtitleStore.Kind.ERROR, msg)
                        updateStatus(
                            Status(
                                state = STATE_ERROR,
                                task = task,
                                step = step,
                                maxSteps = maxSteps,
                                lastError = msg,
                            ),
                        )
                        return
                    }
                }
            }
            val execMs = SystemClock.elapsedRealtime() - execStartMs
            var settleMs = 0L
            var stepEffectiveChange = didOpenAppOk

            if (!skipToNextLoop) {
                // Continuous multi-frame settle (MediaProjection) vs single post-action A11y capture + reuse.
                if (didMutatingGesture) {
                    val settleStartMs = SystemClock.elapsedRealtime()
                    var anyChanged = false
                    if (isMediaProjectionActive()) {
                        val moved = SayHandCore.nativeWaitScreenSettle(220L, 120L, 850L)
                        val diffJson = runCatching {
                            JSONObject(SayHandCore.nativeCheckScreenChanged(checkTapX, checkTapY, 96))
                        }.getOrNull()
                        anyChanged = if (diffJson != null && diffJson.optBoolean("has_before", false)) {
                            diffJson.optBoolean("screen_changed", false) ||
                                diffJson.optBoolean("region_changed", false)
                        } else {
                            moved
                        }
                    } else {
                        if (!sleepInterruptibly(200L)) return
                        val obsStart = SystemClock.elapsedRealtime()
                        while (isAlive()) {
                            val now = SystemClock.elapsedRealtime()
                            val lastWin = a11y.lastWindowChangeElapsedMs
                            if (now - obsStart >= 450L) break
                            if (lastWin >= actionStartElapsedMs && now - lastWin >= 120L) break
                            if (!sleepInterruptibly(40L)) return
                        }
                        val (shotOk2, _) = captureFreshFrame(a11y)
                        if (shotOk2) {
                            hasFreshSettledFrame = true
                            lastSettledFrameElapsedMs = SystemClock.elapsedRealtime()
                            val diffJson = runCatching {
                                JSONObject(SayHandCore.nativeCheckScreenChanged(checkTapX, checkTapY, 96))
                            }.getOrNull()
                            anyChanged = if (diffJson != null && diffJson.optBoolean("has_before", false)) {
                                diffJson.optBoolean("screen_changed", false) ||
                                    diffJson.optBoolean("region_changed", false)
                            } else {
                                true
                            }
                        }
                    }
                    settleMs = SystemClock.elapsedRealtime() - settleStartMs
                    stepEffectiveChange = anyChanged || didOpenAppOk

                    if (!anyChanged && !didOpenAppOk && history.isNotEmpty()) {
                        prevUnmoved = true
                        val lastIdx = history.lastIndex
                        if (checkTapX >= 0 && checkTapY >= 0) {
                            val nearPrev = lastTapX >= 0 &&
                                kotlin.math.abs(checkTapX - lastTapX) <= STUCK_TAP_RADIUS_PX &&
                                kotlin.math.abs(checkTapY - lastTapY) <= STUCK_TAP_RADIUS_PX
                            repeatUnmovedCount = if (nearPrev) repeatUnmovedCount + 1 else 1
                            lastTapX = checkTapX
                            lastTapY = checkTapY
                        }
                        val warn = if (repeatUnmovedCount >= STUCK_REPEAT_THRESHOLD) {
                            " 【未变化×$repeatUnmovedCount，请换位置/滑动/返回】"
                        } else {
                            " 【未变化】"
                        }
                        history[lastIdx] = history[lastIdx] + warn
                    } else {
                        prevUnmoved = false
                        repeatUnmovedCount = 0
                    }
                } else {
                    val settleStartMs = SystemClock.elapsedRealtime()
                    if (!sleepInterruptibly(180L)) return
                    settleMs = SystemClock.elapsedRealtime() - settleStartMs
                }
            }

            val totalStepMs = SystemClock.elapsedRealtime() - stepStartMs
            Log.i(
                TAG,
                "step=$step total=${totalStepMs}ms [shot=${shotMs}ms($shotMsg) tree=${treeMs}ms encode=${encodeMs}ms ws=${wsWaitMs}ms model=${modelMs}ms exec=${execMs}ms settle=${settleMs}ms] sent=${sentW}x${sentH} kb=$kb tier=$tier transport=$transport steps=$stepsCount finish=$wantFinish",
            )
            if (wantFinish && !skipToNextLoop && stepEffectiveChange && !userTakeoverPending.get() && !replanPending.get()) {
                val summary = finishSummary.ifBlank { reason.ifBlank { "已完成" } }
                PointerOverlay.active?.hideLater()
                if (summary.isNotBlank()) {
                    SubtitleStore.append(SubtitleStore.Kind.REPLY, summary)
                }
                hybrid?.onProgress?.invoke("完成", "$summary（耗时 ${SystemClock.elapsedRealtime() - startedMs}ms）")
                updateStatus(
                    Status(
                        state = STATE_DONE,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastAction = "完成",
                        lastSummary = summary,
                        lastReason = summary,
                    ),
                )
                maybeStartQueuedFollowUp(context, hybrid)
                return
            }
        }
        } finally {
            SayHandAccessibilityService.onUserTakeover = null
            userTakeoverPending.set(false)
            replanPending.set(false)
        }

        val limitMsg = "已达到最大步数上限（${maxSteps} 步），请检查屏幕结果"
        hybrid?.onProgress?.invoke("失败", limitMsg)
        SubtitleStore.append(SubtitleStore.Kind.ERROR, limitMsg)
        updateStatus(
            Status(
                state = STATE_ERROR,
                task = task,
                step = maxSteps,
                maxSteps = maxSteps,
                lastError = limitMsg,
            ),
        )
    }

    private fun maybeStartQueuedFollowUp(context: Context, hybrid: HybridConfig?) {
        val nextTask = pendingMeanwhileNote.trim().also { pendingMeanwhileNote = "" }
        if (hybrid == null && nextTask.isNotEmpty() && !isCancelPhrase(nextTask)) {
            Log.i(TAG, "chaining queued follow-up task len=${nextTask.length}")
            mainHandler.post {
                start(context, nextTask)
            }
        }
    }

    private fun isMediaProjectionActive(): Boolean =
        ScreenCaptureService.isCapturing && ScreenCaptureService.hasFrames

    private fun captureFreshFrame(a11y: SayHandAccessibilityService): Pair<Boolean, String> {
        if (isMediaProjectionActive()) {
            return true to "media_projection"
        }
        val latch = CountDownLatch(1)
        var ok = false
        var msg = "截图超时"
        mainHandler.post {
            a11y.captureScreenshotToCore { success, detail ->
                ok = success
                msg = detail
                latch.countDown()
            }
        }
        return try {
            val done = latch.await(SCREENSHOT_TIMEOUT_MS, TimeUnit.MILLISECONDS)
            if (done && ok) {
                true to msg
            } else if (isMediaProjectionActive()) {
                Log.w(TAG, "takeScreenshot failed ($msg), falling back to MediaProjection FrameStore")
                true to "media_projection"
            } else {
                false to if (done) msg else "无障碍截图超时"
            }
        } catch (_: InterruptedException) {
            false to "已中断"
        }
    }

    private fun execSyncBool(block: () -> Boolean): Boolean {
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
            latch.await(GESTURE_TIMEOUT_MS, TimeUnit.MILLISECONDS) && okRef.get()
        } catch (_: InterruptedException) {
            false
        }
    }

    private fun execGestureSync(dispatch: ((Boolean) -> Unit) -> Boolean): Boolean {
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
            latch.await(GESTURE_TIMEOUT_MS, TimeUnit.MILLISECONDS) && okRef.get()
        } catch (_: InterruptedException) {
            false
        }
    }

    private fun sleepInterruptibly(ms: Long): Boolean {
        return try {
            Thread.sleep(ms)
            !cancelled.get()
        } catch (_: InterruptedException) {
            false
        }
    }
}
