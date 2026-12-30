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
    private const val SETTLE_DELAY_MS = 700L
    private const val GESTURE_TIMEOUT_MS = 5_000L
    private const val SCREENSHOT_TIMEOUT_MS = 6_000L
    private const val MAX_HISTORY_ITEMS = 8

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
                Log.i(TAG, "auto-executing transcript seq=$seq len=${text.length}")
                return start(context, text)
            }
        }
    }

    fun start(
        context: Context,
        task: String,
        maxSteps: Int = DEFAULT_MAX_STEPS,
    ): Boolean {
        val cleaned = task.trim()
        if (cleaned.isEmpty()) {
            updateStatus(Status(state = STATE_ERROR, lastError = "指令为空，无法执行"))
            return false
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
                                        start(appCtx, cleaned, maxSteps)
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
        SayHandCore.nativeCancelAgentStep()
        workerThread?.interrupt()

        val appCtx = context.applicationContext
        val limit = maxSteps.coerceIn(1, 30)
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
            runLoop(appCtx, myRun, cleaned, limit)
        }
        workerThread = th
        return true
    }

    fun stop() {
        runSeq.incrementAndGet()
        cancelled.set(true)
        SayHandCore.nativeCancelAgentStep()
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

    private fun runLoop(context: Context, myRun: Long, task: String, maxSteps: Int) {
        val history = mutableListOf<String>()
        val startedMs = SystemClock.elapsedRealtime()

        fun isAlive(): Boolean =
            !cancelled.get() && runSeq.get() == myRun && !Thread.currentThread().isInterrupted

        for (step in 1..maxSteps) {
            if (!isAlive()) {
                return
            }
            if (SystemClock.elapsedRealtime() - startedMs > MAX_TASK_DURATION_MS) {
                val msg = "执行超时（已超过 ${MAX_TASK_DURATION_MS / 1000} 秒）"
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

            // 1. Acquire a fresh screenshot (prefer AccessibilityService.takeScreenshot so
            // MediaProjection isn't required; reuse MediaProjection only if it's actively capturing).
            val (shotOk, shotMsg) = captureFreshFrame(a11y)
            if (!isAlive()) return
            if (!shotOk) {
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
            val histJson = JSONArray(history.takeLast(MAX_HISTORY_ITEMS)).toString()
            val rawResp = try {
                SayHandCore.nativePlanAgentStep(
                    task = task,
                    step = step,
                    maxSteps = maxSteps,
                    historyJson = histJson,
                    screenW = screenW,
                    screenH = screenH,
                )
            } catch (t: Throwable) {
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
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastError = "模型响应解析失败：${t.message}",
                    ),
                )
                return
            }

            if (resp.optBoolean("cancelled", false)) {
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
                Log.e(TAG, "step=$step model error: $err")
                SubtitleStore.append(SubtitleStore.Kind.ERROR, err)
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastError = err,
                    ),
                )
                return
            }

            val dec = resp.optJSONObject("decision")
            if (dec == null) {
                updateStatus(
                    Status(
                        state = STATE_ERROR,
                        task = task,
                        step = step,
                        maxSteps = maxSteps,
                        lastError = "模型未返回动作",
                    ),
                )
                return
            }

            val action = dec.optString("action", "")
            val reason = dec.optString("reason", "")
            Log.i(
                TAG,
                "step=$step/$maxSteps api=${resp.optString("api")} ms=${resp.optLong("ms")} kb=${resp.optInt("image_kb")} action=$action reason=$reason",
            )

            // 3. Execute decision via AccessibilityService.
            when (action) {
                "done" -> {
                    val summary = dec.optString("summary", "").ifBlank { "已完成" }
                    PointerOverlay.active?.hideLater()
                    if (summary.isNotBlank()) {
                        SubtitleStore.append(SubtitleStore.Kind.REPLY, summary)
                    }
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
                    return
                }
                "fail" -> {
                    val failReason = reason.ifBlank { "模型判断无法继续" }
                    PointerOverlay.active?.hideLater()
                    val needsConfirm = failReason.contains("确认") ||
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
                "tap" -> {
                    val x = dec.optInt("x", 0)
                    val y = dec.optInt("y", 0)
                    val desc = "点击 ($x, $y)"
                    // Execution steps stay out of floating subtitles — only pointer feedback runs.
                    // Never block gesture delivery waiting for pointer animation (Joyride principle).
                    updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, reason))
                    PointerOverlay.active?.tapAt(x.toFloat(), y.toFloat())
                    val ok = execGestureSync { cb -> a11y.tap(x.toFloat(), y.toFloat(), cb) }
                    val note = "$desc ${if (ok) "成功" else "失败(${SayHandAccessibilityService.lastError})"}" +
                        if (reason.isNotBlank()) " · $reason" else ""
                    history.add(note)
                }
                "long_press" -> {
                    val x = dec.optInt("x", 0)
                    val y = dec.optInt("y", 0)
                    val dur = dec.optLong("duration_ms", 600L)
                    val desc = "长按 ($x, $y)"
                    updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, reason))
                    PointerOverlay.active?.longPressAt(x.toFloat(), y.toFloat(), dur)
                    val ok = execGestureSync { cb -> a11y.longPress(x.toFloat(), y.toFloat(), dur, cb) }
                    history.add("$desc ${if (ok) "成功" else "失败"}${if (reason.isNotBlank()) " · $reason" else ""}")
                }
                "swipe" -> {
                    val x1 = dec.optInt("x1", 0)
                    val y1 = dec.optInt("y1", 0)
                    val x2 = dec.optInt("x2", 0)
                    val y2 = dec.optInt("y2", 0)
                    val dur = dec.optLong("duration_ms", 350L)
                    val desc = "滑动 ($x1,$y1→$x2,$y2)"
                    updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, reason))
                    PointerOverlay.active?.swipe(x1.toFloat(), y1.toFloat(), x2.toFloat(), y2.toFloat(), dur)
                    val ok = execGestureSync { cb ->
                        a11y.swipe(x1.toFloat(), y1.toFloat(), x2.toFloat(), y2.toFloat(), dur, cb)
                    }
                    history.add("$desc ${if (ok) "成功" else "失败"}${if (reason.isNotBlank()) " · $reason" else ""}")
                }
                "input_text" -> {
                    val txt = dec.optString("text", "")
                    val hasCoords = !dec.isNull("x") && !dec.isNull("y")
                    val x = if (hasCoords) dec.optInt("x").toFloat() else null
                    val y = if (hasCoords) dec.optInt("y").toFloat() else null
                    val desc = "输入「${txt.take(16)}」"
                    updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, reason))
                    if (x != null && y != null) {
                        PointerOverlay.active?.tapAt(x, y)
                    }
                    val ok = execSyncBool { a11y.inputText(txt, x, y) }
                    history.add(
                        "$desc ${if (ok) "成功" else "失败(${SayHandAccessibilityService.lastError})"}" +
                            if (reason.isNotBlank()) " · $reason" else "",
                    )
                }
                "annotate" -> {
                    val id = dec.optString("id", "mark_$step").ifBlank { "mark_$step" }
                    val shape = dec.optString("shape", "circle")
                    val x0 = dec.optDouble("x0", 0.0).toFloat()
                    val y0 = dec.optDouble("y0", 0.0).toFloat()
                    val x1 = dec.optDouble("x1", 0.0).toFloat()
                    val y1 = dec.optDouble("y1", 0.0).toFloat()
                    val text = dec.optString("text", "")
                    val color = dec.optString("color", "violet")
                    val stay = dec.optString("stay", "long")
                    val ptsArr = dec.optJSONArray("points")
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
                    updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, reason))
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
                        history.add("$desc ($id) 已绘制${if (reason.isNotBlank()) " · $reason" else ""}")
                    } else {
                        history.add("$desc 失败（悬浮窗未运行）")
                    }
                }
                "clear_annotations" -> {
                    val id = dec.optString("id", "").ifBlank { null }
                    AnnotationOverlay.active?.clear(id)
                    val desc = if (id == null) "清除全部标注" else "清除标注 $id"
                    updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, reason))
                    history.add(desc)
                }
                "press_key" -> {
                    val key = dec.optString("key", "")
                    val desc = "按键 $key"
                    updateStatus(Status(STATE_RUNNING, task, step, maxSteps, desc, reason))
                    val ok = a11y.pressGlobalKey(key)
                    history.add("$desc ${if (ok) "成功" else "失败(${SayHandAccessibilityService.lastError})"}")
                }
                "wait" -> {
                    val ms = dec.optLong("ms", 900L).coerceIn(300L, 3000L)
                    updateStatus(Status(STATE_RUNNING, task, step, maxSteps, "等待 ${ms}ms", reason))
                    if (!sleepInterruptibly(ms)) return
                    history.add("等待 ${ms}ms ${if (reason.isNotBlank()) "· $reason" else ""}")
                    continue
                }
                else -> {
                    val msg = "未知动作：$action"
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

            // Give the target app time to animate/render before capturing the next screenshot.
            if (!sleepInterruptibly(SETTLE_DELAY_MS)) return
        }

        val limitMsg = "已达到最大步数上限（${maxSteps} 步），请检查屏幕结果"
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

    private fun captureFreshFrame(a11y: SayHandAccessibilityService): Pair<Boolean, String> {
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
            } else if (ScreenCaptureService.isCapturing && ScreenCaptureService.hasFrames) {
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
