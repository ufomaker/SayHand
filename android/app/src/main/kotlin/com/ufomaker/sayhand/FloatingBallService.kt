package com.ufomaker.sayhand

import android.animation.ValueAnimator
import android.app.Service
import android.content.Context
import android.content.Intent
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.Settings
import android.util.TypedValue
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.hypot

/**
 * Slim unified Floating Ball overlay powered by the shared Rust v0.3.0 core.
 * Hosts PointerOverlay, AnnotationOverlay, and SubtitleOverlay (Skydive silent UX).
 */
class FloatingBallService : Service() {

    private lateinit var windowManager: WindowManager
    private lateinit var subtitleOverlay: SubtitleOverlay
    private lateinit var pointerOverlay: PointerOverlay
    private lateinit var annotationOverlay: AnnotationOverlay
    private lateinit var params: WindowManager.LayoutParams
    private lateinit var rootView: FrameLayout
    private lateinit var ballView: FrameLayout
    private lateinit var ballLabel: TextView
    private lateinit var dotView: View
    private lateinit var panelView: LinearLayout
    private lateinit var statusLine: TextView
    private lateinit var modelLine: TextView
    private lateinit var stopBtn: Button

    private val handler = Handler(Looper.getMainLooper())
    private var snapAnimator: ValueAnimator? = null
    private var expanded = false
    private var dragSlop = 0
    private var pttActiveByBall = false
    private var snappedRight = true

    private val tick = object : Runnable {
        override fun run() {
            if (!isRunning) return
            drainSubtitles()
            updateState()
            handler.postDelayed(this, if (expanded || pttActiveByBall || VoiceForegroundService.isRunning) 80L else 250L)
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

        params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = (screenW - dp(BALL_SIZE_DP) - dp(EDGE_MARGIN_DP)).coerceAtLeast(0)
            y = (screenH / 3).coerceAtLeast(dp(140))
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                setFitInsetsTypes(0)
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        }

        rootView = FrameLayout(this)
        ballView = buildBallView()
        panelView = buildPanelView().apply { visibility = View.GONE }
        rootView.addView(ballView)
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
        pointerOverlay = PointerOverlay(this, windowManager).also { it.show() }
        annotationOverlay = AnnotationOverlay(this, windowManager).also { it.show() }
        subtitleOverlay = SubtitleOverlay(this, windowManager).also { it.show() }
        SayHandActionBridge.setAppContext(this)
        SayHandActionBridge.bindOverlays(pointerOverlay, annotationOverlay)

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

    private fun buildBallView(): FrameLayout {
        val frame = FrameLayout(this).apply {
            layoutParams = FrameLayout.LayoutParams(dp(BALL_SIZE_DP), dp(BALL_SIZE_DP))
            background = SayHandTheme.roundedRect(
                SayHandTheme.BALL_FILL,
                dp(BALL_SIZE_DP / 2).toFloat(),
                SayHandTheme.BORDER_STRONG,
                2,
            )
            elevation = dp(6).toFloat()
        }
        ballLabel = TextView(this).apply {
            text = "SH"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            gravity = Gravity.CENTER
            layoutParams = FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
        }
        dotView = View(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.ACCENT)
            }
            layoutParams = FrameLayout.LayoutParams(dp(10), dp(10), Gravity.TOP or Gravity.END).apply {
                topMargin = dp(6)
                marginEnd = dp(6)
            }
        }
        frame.addView(ballLabel)
        frame.addView(dotView)

        var downRawX = 0f
        var downRawY = 0f
        var startX = 0
        var startY = 0
        var dragging = false
        val longPressRunnable = Runnable {
            if (!dragging) {
                pttActiveByBall = true
                frame.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                SubtitleStore.clear()
                VoiceForegroundService.startPtt(this@FloatingBallService)
                updateState()
            }
        }

        frame.setOnTouchListener { _, ev ->
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    snapAnimator?.cancel()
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
                    if (!pttActiveByBall && !dragging && hypot(dx, dy) > dragSlop) {
                        dragging = true
                        handler.removeCallbacks(longPressRunnable)
                    }
                    if (dragging) {
                        params.x = (startX + dx.toInt()).coerceAtLeast(0)
                        params.y = (startY + dy.toInt()).coerceAtLeast(dp(24))
                        safeUpdateLayout()
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    handler.removeCallbacks(longPressRunnable)
                    if (pttActiveByBall) {
                        pttActiveByBall = false
                        VoiceForegroundService.stopPtt(this@FloatingBallService)
                        updateState()
                    } else if (dragging) {
                        snapToEdge()
                    } else {
                        expanded = !expanded
                        panelView.visibility = if (expanded) View.VISIBLE else View.GONE
                        ballView.visibility = if (expanded) View.GONE else View.VISIBLE
                        safeUpdateLayout()
                        updateState()
                    }
                    true
                }
                else -> false
            }
        }
        return frame
    }

    private fun buildPanelView(): LinearLayout {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(12), dp(12), dp(12))
            background = SayHandTheme.roundedRect(SayHandTheme.PANEL_FILL, dp(16).toFloat(), SayHandTheme.BORDER_STRONG, 1)
            layoutParams = FrameLayout.LayoutParams(dp(PANEL_WIDTH_DP), FrameLayout.LayoutParams.WRAP_CONTENT)
            elevation = dp(8).toFloat()
        }
        val hdr = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        hdr.addView(TextView(this).apply {
            text = "SayHand v0.3.0"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        hdr.addView(TextView(this).apply {
            text = "收起"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.TEXT_DIM)
            setPadding(dp(8), dp(2), dp(2), dp(2))
            setOnClickListener {
                expanded = false
                panelView.visibility = View.GONE
                ballView.visibility = View.VISIBLE
                safeUpdateLayout()
            }
        })
        box.addView(hdr)

        statusLine = TextView(this).apply {
            text = "就绪"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            setPadding(0, dp(6), 0, 0)
        }
        modelLine = TextView(this).apply {
            text = "—"
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(SayHandTheme.TEXT_DIM)
            setPadding(0, dp(2), 0, dp(8))
        }
        box.addView(statusLine)
        box.addView(modelLine)

        stopBtn = Button(this).apply {
            text = "停止任务"
            isAllCaps = false
            setTextColor(SayHandTheme.FAIL)
            background = SayHandTheme.roundedRect(SayHandTheme.FAIL_BG, dp(10).toFloat(), SayHandTheme.FAIL_BORDER, 1)
            visibility = View.GONE
            setOnClickListener {
                SayHandCore.nativeSendStop()
                SubtitleStore.clear()
            }
        }
        box.addView(stopBtn)

        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(6) }
        }
        val settingsBtn = Button(this).apply {
            text = "设置"
            isAllCaps = false
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            background = SayHandTheme.roundedRect(SayHandTheme.SUBTLE, dp(8).toFloat())
            setOnClickListener {
                startActivity(Intent(this@FloatingBallService, SettingsActivity::class.java).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                })
            }
        }
        val clearBtn = Button(this).apply {
            text = "清标注"
            isAllCaps = false
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            background = SayHandTheme.roundedRect(SayHandTheme.SUBTLE, dp(8).toFloat())
            setOnClickListener {
                annotationOverlay.clear(null)
                SubtitleStore.clear()
            }
        }
        val closeBtn = Button(this).apply {
            text = "隐藏"
            isAllCaps = false
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(SayHandTheme.TEXT_MUTED)
            background = SayHandTheme.roundedRect(SayHandTheme.SUBTLE, dp(8).toFloat())
            setOnClickListener {
                userDismissed = true
                stopSelf()
            }
        }
        row.addView(settingsBtn, LinearLayout.LayoutParams(0, dp(34), 1f).apply { marginEnd = dp(6) })
        row.addView(clearBtn, LinearLayout.LayoutParams(0, dp(34), 1f).apply { marginEnd = dp(6) })
        row.addView(closeBtn, LinearLayout.LayoutParams(0, dp(34), 1f))
        box.addView(row)
        return box
    }

    private fun snapToEdge() {
        val (sw, _, _) = SayHandCore.getScreenMetrics(this)
        val rightX = (sw - dp(BALL_SIZE_DP) - dp(EDGE_MARGIN_DP)).coerceAtLeast(0)
        val leftX = dp(EDGE_MARGIN_DP)
        val target = if (params.x + dp(BALL_SIZE_DP) / 2 >= sw / 2) {
            snappedRight = true
            rightX
        } else {
            snappedRight = false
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
        val barStop = st.optBoolean("bar_stop", false)
        val barText = st.optString("bar_text", "")
        val dotColor = when {
            pttActiveByBall -> SayHandTheme.FAIL
            barStop -> SayHandTheme.INFO
            engine == "trouble" -> SayHandTheme.FAIL
            engine == "on" -> SayHandTheme.ACCENT
            else -> SayHandTheme.WARN
        }
        (dotView.background as? GradientDrawable)?.setColor(dotColor)
        if (expanded) {
            statusLine.text = when {
                pttActiveByBall -> "聆听中… 松开执行"
                barStop -> barText.ifBlank { "执行中…" }
                engine == "on" -> "已就绪（长按球说话）"
                engine == "trouble" -> st.optString("engine_text", "异常")
                else -> "未连接账号"
            }
            modelLine.text = SayHandCore.nativeModelSummary()
            stopBtn.visibility = if (barStop) View.VISIBLE else View.GONE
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
        SayHandActionBridge.bindOverlays(null, null)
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

    companion object {
        const val ACTION_STOP = "com.ufomaker.sayhand.action.BALL_STOP"
        private const val BALL_SIZE_DP = 56
        private const val EDGE_MARGIN_DP = 10
        private const val PANEL_WIDTH_DP = 240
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
                lastError = "启动悬浮球失败：${t.message}"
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
                lastError = "关闭悬浮球失败：${t.message}"
                onStateChanged?.invoke()
                false
            }
        }
    }
}
