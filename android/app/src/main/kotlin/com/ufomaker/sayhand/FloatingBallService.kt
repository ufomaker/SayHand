package com.ufomaker.sayhand

import android.animation.ValueAnimator
import android.app.Service
import android.content.Context
import android.content.Intent
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.Settings
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.view.animation.LinearInterpolator
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.abs
import kotlin.math.hypot

/**
 * Agent-VScreen / PhoneDive-style right-edge dark dynamic capsule (`TYPE_APPLICATION_OVERLAY`):
 * - Idle: compact dark pill (`SH` + status dot). Short tap opens mini action popover; long press starts instant PTT.
 * - Listening: `Listening` + pulsing red dot.
 * - Thinking: `Thinking` + smoothly rotating amber circular arc.
 * - Acting: expands left (<= 52% screen width) showing `Acting · <action_label>` + green solid circle
 *   with white square 1-tap Stop button.
 * - Auto-avoids the soft keyboard when IME is visible, and supports swiping toward edge to tuck.
 */
class FloatingBallService : Service() {

    private lateinit var windowManager: WindowManager
    private lateinit var topStatusOverlay: TopStatusOverlay
    private lateinit var subtitleOverlay: SubtitleOverlay
    private lateinit var pointerOverlay: PointerOverlay
    private lateinit var annotationOverlay: AnnotationOverlay
    private lateinit var params: WindowManager.LayoutParams

    private lateinit var rootView: LinearLayout
    private lateinit var pillView: LinearLayout
    private lateinit var pillLabel: TextView
    private lateinit var idleDot: View
    private lateinit var spinnerView: AmberSpinnerView
    private lateinit var stopCircle: FrameLayout
    private lateinit var tuckHandle: View
    private lateinit var panelView: LinearLayout
    private lateinit var panelStatus: TextView
    private lateinit var panelModel: TextView

    private val handler = Handler(Looper.getMainLooper())
    private var snapAnimator: ValueAnimator? = null
    private var yAnimator: ValueAnimator? = null
    private var expanded = false
    private var tucked = false
    private var dragSlop = 0
    private var pttActiveByPill = false
    private var snappedRight = true
    private var userPreferredY = -1
    private var imeAvoiding = false

    private val tick = object : Runnable {
        override fun run() {
            if (!isRunning) return
            drainSubtitles()
            updateState()
            checkImeAvoidance()
            handler.postDelayed(this, if (expanded || pttActiveByPill || VoiceForegroundService.isRunning) 80L else 180L)
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        if (!Settings.canDrawOverlays(this)) {
            stopSelf()
            return
        }
        windowManager = getSystemService(Context.WINDOW_SERVICE) as WindowManager
        dragSlop = maxOf(ViewConfiguration.get(this).scaledTouchSlop, dp(10))
        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(this)
        userPreferredY = (screenH * 0.42f).toInt().coerceAtLeast(dp(140))

        params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = (screenW - dp(80) - dp(EDGE_MARGIN_DP)).coerceAtLeast(0)
            y = userPreferredY
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                setFitInsetsTypes(0)
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        }

        rootView = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.END
        }
        pillView = buildPillView()
        tuckHandle = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(10), dp(48))
            background = SayHandTheme.roundedRect(Color.parseColor("#CC141822"), dp(6).toFloat(), Color.parseColor("#44FFFFFF"), 1)
            visibility = View.GONE
            setOnClickListener {
                tucked = false
                tuckHandle.visibility = View.GONE
                pillView.visibility = View.VISIBLE
                snapToEdge()
            }
        }
        panelView = buildPanelView().apply { visibility = View.GONE }

        rootView.addView(pillView)
        rootView.addView(tuckHandle)
        rootView.addView(panelView)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            rootView.addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ ->
                v.systemGestureExclusionRects = if (!expanded && v.width > 0 && v.height > 0) {
                    listOf(Rect(0, 0, v.width, v.height))
                } else {
                    emptyList()
                }
            }
        }

        windowManager.addView(rootView, params)
        topStatusOverlay = TopStatusOverlay(this, windowManager).also { it.show() }
        pointerOverlay = PointerOverlay(this, windowManager).also { it.show() }
        annotationOverlay = AnnotationOverlay(this, windowManager).also { it.show() }
        subtitleOverlay = SubtitleOverlay(this, windowManager).also { it.show() }
        SayHandActionBridge.setAppContext(this)
        SayHandActionBridge.bindOverlays(pointerOverlay, annotationOverlay)

        SayHandAccessibilityService.onUserTakeover = { _ ->
            if (SayHandCore.isLoaded) {
                SayHandCore.nativeSendTakeover(0, 0)
            }
            LiveSpeechStore.triggerPaused("takeover")
        }

        isRunning = true
        lastError = ""
        if (SayHandCore.isLoaded) {
            SayHandCore.syncRuntimeState(this)
        }
        onStateChanged?.invoke()
        handler.post(tick)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        return START_STICKY
    }

    private fun buildPillView(): LinearLayout {
        val pill = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(38)
            setPadding(dp(12), dp(6), dp(8), dp(6))
            background = SayHandTheme.roundedRect(SayHandTheme.DARK_PILL, dp(999).toFloat(), Color.parseColor("#33FFFFFF"), 1)
            elevation = dp(8).toFloat()
        }

        pillLabel = TextView(this).apply {
            text = "SH"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.WHITE)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            maxWidth = (SayHandCore.getScreenMetrics(this@FloatingBallService).first * 0.44f).toInt()
        }

        idleDot = View(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.EMERALD)
            }
            layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { marginStart = dp(8) }
        }

        spinnerView = AmberSpinnerView(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(22), dp(22)).apply { marginStart = dp(8) }
            visibility = View.GONE
        }

        stopCircle = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(24), dp(24)).apply { marginStart = dp(8) }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.EMERALD)
            }
            visibility = View.GONE
            addView(View(this@FloatingBallService).apply {
                background = SayHandTheme.roundedRect(Color.WHITE, dp(2).toFloat())
                layoutParams = FrameLayout.LayoutParams(dp(9), dp(9), Gravity.CENTER)
            })
            setOnClickListener {
                performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                if (SayHandCore.isLoaded) {
                    SayHandCore.nativeSendStop()
                }
                LiveSpeechStore.triggerPaused("manual_stop")
                SubtitleStore.clear()
            }
        }

        pill.addView(pillLabel)
        pill.addView(idleDot)
        pill.addView(spinnerView)
        pill.addView(stopCircle)

        var downRawX = 0f
        var downRawY = 0f
        var startX = 0
        var startY = 0
        var dragging = false
        val longPressRunnable = Runnable {
            if (!dragging) {
                pttActiveByPill = true
                pill.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                SubtitleStore.clear()
                VoiceForegroundService.startPtt(this@FloatingBallService)
                updateState()
            }
        }

        pill.setOnTouchListener { _, ev ->
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    snapAnimator?.cancel()
                    yAnimator?.cancel()
                    downRawX = ev.rawX
                    downRawY = ev.rawY
                    startX = params.x
                    startY = params.y
                    dragging = false
                    handler.postDelayed(longPressRunnable, LONG_PRESS_MS)
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = ev.rawX - downRawX
                    val dy = ev.rawY - downRawY
                    if (!pttActiveByPill && !dragging && hypot(dx, dy) > dragSlop) {
                        dragging = true
                        handler.removeCallbacks(longPressRunnable)
                    }
                    if (dragging) {
                        val (sw, sh, _) = SayHandCore.getScreenMetrics(this@FloatingBallService)
                        params.x = (startX + dx.toInt()).coerceIn(0, (sw - dp(40)).coerceAtLeast(0))
                        params.y = (startY + dy.toInt()).coerceIn(dp(48), (sh - dp(96)).coerceAtLeast(dp(48)))
                        userPreferredY = params.y
                        safeUpdateLayout()
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    handler.removeCallbacks(longPressRunnable)
                    val dx = ev.rawX - downRawX
                    val dy = ev.rawY - downRawY
                    if (pttActiveByPill) {
                        pttActiveByPill = false
                        VoiceForegroundService.stopPtt(this@FloatingBallService)
                        updateState()
                    } else if (dragging) {
                        // Swipe quickly toward right edge while mostly horizontal -> tuck slim handle.
                        if (snappedRight && dx > dp(48) && abs(dy) < dp(36)) {
                            tucked = true
                            expanded = false
                            panelView.visibility = View.GONE
                            pillView.visibility = View.GONE
                            tuckHandle.visibility = View.VISIBLE
                            val sw = SayHandCore.getScreenMetrics(this@FloatingBallService).first
                            params.x = (sw - dp(10)).coerceAtLeast(0)
                            safeUpdateLayout()
                        } else {
                            snapToEdge()
                        }
                    } else {
                        expanded = !expanded
                        panelView.visibility = if (expanded) View.VISIBLE else View.GONE
                        safeUpdateLayout()
                        updateState()
                    }
                    true
                }
                else -> false
            }
        }
        return pill
    }

    private fun buildPanelView(): LinearLayout {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = SayHandTheme.roundedRect(Color.parseColor("#F0141822"), dp(16).toFloat(), Color.parseColor("#33FFFFFF"), 1)
            layoutParams = LinearLayout.LayoutParams(dp(220), LinearLayout.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(6) }
            elevation = dp(10).toFloat()
        }
        panelStatus = TextView(this).apply {
            text = "已就绪 · 长按说话"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.WHITE)
        }
        panelModel = TextView(this).apply {
            text = "—"
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(Color.parseColor("#94A3B8"))
            setPadding(0, dp(2), 0, dp(8))
        }
        box.addView(panelStatus)
        box.addView(panelModel)

        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
        }
        val settingsBtn = darkMiniBtn("设置") {
            expanded = false
            panelView.visibility = View.GONE
            startActivity(Intent(this@FloatingBallService, SettingsActivity::class.java).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            })
        }
        val clearBtn = darkMiniBtn("清标注") {
            annotationOverlay.clear(null)
            SubtitleStore.clear()
        }
        val closeBtn = darkMiniBtn("隐藏") {
            userDismissed = true
            stopSelf()
        }
        row.addView(settingsBtn, LinearLayout.LayoutParams(0, dp(32), 1f).apply { marginEnd = dp(6) })
        row.addView(clearBtn, LinearLayout.LayoutParams(0, dp(32), 1f).apply { marginEnd = dp(6) })
        row.addView(closeBtn, LinearLayout.LayoutParams(0, dp(32), 1f))
        box.addView(row)
        return box
    }

    private fun darkMiniBtn(label: String, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        setTextColor(Color.WHITE)
        setPadding(0, 0, 0, 0)
        background = SayHandTheme.roundedRect(Color.parseColor("#2AFFFFFF"), dp(8).toFloat())
        setOnClickListener { onClick() }
    }

    private fun checkImeAvoidance() {
        val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager ?: return
        val swSh = SayHandCore.getScreenMetrics(this)
        val screenH = swSh.second
        val imeOpen = try {
            val m = InputMethodManager::class.java.getMethod("getInputMethodWindowVisibleHeight")
            val h = (m.invoke(imm) as? Int) ?: 0
            h > dp(100)
        } catch (_: Throwable) {
            false
        }
        if (imeOpen && userPreferredY > (screenH * 0.48f).toInt()) {
            if (!imeAvoiding) {
                imeAvoiding = true
                animateY((screenH * 0.36f).toInt().coerceAtLeast(dp(110)))
            }
        } else if (!imeOpen && imeAvoiding) {
            imeAvoiding = false
            animateY(userPreferredY)
        }
    }

    private fun animateY(targetY: Int) {
        yAnimator?.cancel()
        yAnimator = ValueAnimator.ofInt(params.y, targetY).apply {
            duration = 180L
            interpolator = DecelerateInterpolator()
            addUpdateListener {
                params.y = it.animatedValue as Int
                safeUpdateLayout()
            }
            start()
        }
    }

    private fun snapToEdge() {
        val (sw, _, _) = SayHandCore.getScreenMetrics(this)
        val w = rootView.width.coerceAtLeast(dp(64))
        val rightX = (sw - w - dp(EDGE_MARGIN_DP)).coerceAtLeast(0)
        val leftX = dp(EDGE_MARGIN_DP)
        val target = if (params.x + w / 2 >= sw / 2) {
            snappedRight = true
            rootView.gravity = Gravity.END
            rightX
        } else {
            snappedRight = false
            rootView.gravity = Gravity.START
            leftX
        }
        snapAnimator?.cancel()
        snapAnimator = ValueAnimator.ofInt(params.x, target).apply {
            duration = 160L
            interpolator = DecelerateInterpolator()
            addUpdateListener {
                params.x = it.animatedValue as Int
                safeUpdateLayout()
            }
            start()
        }
    }

    private fun drainSubtitles() {
        if (!SayHandCore.isLoaded) return
        val raw = SayHandCore.nativeDrainSubtitles()
        if (raw.isBlank() || raw == "[]") return
        val arr = try { JSONArray(raw) } catch (_: Throwable) { return }
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val text = obj.optString("text", "").trim()
            if (text.isEmpty()) continue
            when (obj.optString("kind", "reply")) {
                "error" -> SubtitleStore.append(SubtitleStore.Kind.ERROR, text)
                "confirm" -> SubtitleStore.append(SubtitleStore.Kind.CONFIRM, text)
                else -> SubtitleStore.append(SubtitleStore.Kind.REPLY, text)
            }
        }
    }

    private fun updateState() {
        if (!SayHandCore.isLoaded) return
        val st = try { JSONObject(SayHandCore.nativeAgentStatus()) } catch (_: Throwable) { JSONObject() }
        val engine = st.optString("engine", "off")
        val phase = st.optString("phase", "idle")
        val actionLabel = st.optString("action_label", "").ifBlank { st.optString("bar_text", "") }
        val barStop = st.optBoolean("bar_stop", false)
        val heard = st.optString("heard_text", "")
        if (::topStatusOverlay.isInitialized) {
            topStatusOverlay.updateCloudHeard(heard)
        }

        val isListening = pttActiveByPill || LiveSpeechStore.snapshot().isListening
        val isActing = !isListening && (phase == "acting" || (barStop && actionLabel.isNotEmpty() && phase != "thinking"))
        val isThinking = !isListening && !isActing && (phase == "thinking" || barStop)

        val prevW = rootView.width
        when {
            isListening -> {
                pillLabel.text = "Listening"
                idleDot.visibility = View.VISIBLE
                (idleDot.background as? GradientDrawable)?.setColor(SayHandTheme.FAIL)
                spinnerView.stopSpin()
                spinnerView.visibility = View.GONE
                stopCircle.visibility = View.GONE
            }
            isActing -> {
                val concise = actionLabel.ifBlank { "执行中" }
                pillLabel.text = "Acting · $concise"
                idleDot.visibility = View.GONE
                spinnerView.stopSpin()
                spinnerView.visibility = View.GONE
                stopCircle.visibility = View.VISIBLE
            }
            isThinking -> {
                pillLabel.text = "Thinking"
                idleDot.visibility = View.GONE
                spinnerView.visibility = View.VISIBLE
                spinnerView.startSpin()
                stopCircle.visibility = View.GONE
            }
            else -> {
                pillLabel.text = "SH"
                idleDot.visibility = View.VISIBLE
                (idleDot.background as? GradientDrawable)?.setColor(
                    when (engine) {
                        "on" -> SayHandTheme.EMERALD
                        "trouble" -> SayHandTheme.FAIL
                        else -> SayHandTheme.AMBER
                    },
                )
                spinnerView.stopSpin()
                spinnerView.visibility = View.GONE
                stopCircle.visibility = View.GONE
            }
        }

        // Keep right edge pinned when pill width expands/shrinks.
        if (!tucked && snappedRight && rootView.isAttachedToWindow) {
            rootView.post {
                val sw = SayHandCore.getScreenMetrics(this@FloatingBallService).first
                val newW = rootView.width
                if (newW > 0 && newW != prevW) {
                    params.x = (sw - newW - dp(EDGE_MARGIN_DP)).coerceAtLeast(0)
                    safeUpdateLayout()
                }
            }
        }

        if (expanded) {
            val summary = SayHandCore.nativeModelSummary()
            val hasAccount = summary.isNotBlank() &&
                summary != "未连接模型" &&
                summary != "启动中…" &&
                summary != "启动失败"
            panelStatus.text = when {
                isListening -> "实时聆听中…"
                isActing -> "执行中 · 点击绿钮急停"
                isThinking -> "思考中…"
                engine == "on" -> "已就绪 · 长按说话"
                engine == "starting" -> "连接中…"
                engine == "trouble" -> st.optString("engine_text", "异常")
                hasAccount -> "设置中 · 点击「完成」生效"
                else -> "待设置 · 未连接账号"
            }
            panelModel.text = summary
        }
    }

    private fun safeUpdateLayout() {
        if (rootView.isAttachedToWindow) {
            try { windowManager.updateViewLayout(rootView, params) } catch (_: Throwable) {}
        }
    }

    override fun onDestroy() {
        isRunning = false
        handler.removeCallbacks(tick)
        spinnerView.stopSpin()
        snapAnimator?.cancel()
        yAnimator?.cancel()
        SayHandActionBridge.bindOverlays(null, null)
        SayHandAccessibilityService.onUserTakeover = null
        try { topStatusOverlay.hide() } catch (_: Throwable) {}
        try { subtitleOverlay.hide() } catch (_: Throwable) {}
        try { pointerOverlay.hide() } catch (_: Throwable) {}
        try { annotationOverlay.hide() } catch (_: Throwable) {}
        try { windowManager.removeView(rootView) } catch (_: Throwable) {}
        if (SayHandCore.isLoaded) {
            try { SayHandCore.syncRuntimeState(this) } catch (_: Throwable) {}
        }
        onStateChanged?.invoke()
        super.onDestroy()
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    /** Smooth rotating amber circular progress ring matching Agent-VScreen's `Thinking` spinner. */
    private class AmberSpinnerView(context: Context) : View(context) {
        private val trackPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = 5f
            color = Color.parseColor("#38F59E0B")
        }
        private val arcPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = 5f
            strokeCap = Paint.Cap.ROUND
            color = SayHandTheme.AMBER
        }
        private val rect = RectF()
        private var angle = 0f
        private var animator: ValueAnimator? = null

        fun startSpin() {
            if (animator?.isRunning == true) return
            animator = ValueAnimator.ofFloat(0f, 360f).apply {
                duration = 900L
                repeatCount = ValueAnimator.INFINITE
                interpolator = LinearInterpolator()
                addUpdateListener {
                    angle = it.animatedValue as Float
                    invalidate()
                }
                start()
            }
        }

        fun stopSpin() {
            animator?.cancel()
            animator = null
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val pad = 4f
            rect.set(pad, pad, width - pad, height - pad)
            canvas.drawOval(rect, trackPaint)
            canvas.drawArc(rect, angle, 110f, false, arcPaint)
        }
    }

    companion object {
        const val ACTION_STOP = "com.ufomaker.sayhand.action.BALL_STOP"
        private const val EDGE_MARGIN_DP = 10
        private const val LONG_PRESS_MS = 300L

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var userDismissed: Boolean = false

        @Volatile
        var lastError: String = ""
            private set

        @Volatile
        var onStateChanged: (() -> Unit)? = null

        fun start(context: Context): Boolean {
            if (!Settings.canDrawOverlays(context)) {
                lastError = "缺少悬浮窗权限"
                onStateChanged?.invoke()
                return false
            }
            return try {
                userDismissed = false
                context.startService(Intent(context, FloatingBallService::class.java))
                lastError = ""
                true
            } catch (t: Throwable) {
                lastError = "启动悬浮胶囊失败：${t.message}"
                onStateChanged?.invoke()
                false
            }
        }

        fun stop(context: Context): Boolean {
            return try {
                userDismissed = true
                context.startService(Intent(context, FloatingBallService::class.java).apply { action = ACTION_STOP })
                true
            } catch (t: Throwable) {
                lastError = "关闭悬浮胶囊失败：${t.message}"
                onStateChanged?.invoke()
                false
            }
        }
    }
}
