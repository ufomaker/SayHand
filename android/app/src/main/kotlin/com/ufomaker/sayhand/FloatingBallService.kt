package com.ufomaker.sayhand

import android.animation.ValueAnimator
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.Settings
import android.util.Log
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
import android.widget.Toast
import org.json.JSONObject
import kotlin.math.hypot

/**
 * SayHand Floating Ball Overlay (`TYPE_APPLICATION_OVERLAY`):
 * - Draggable with smooth edge-snapping on release (inspired by Floating-Bubble-View).
 * - Short tap expands/collapses a compact control panel (inspired by termux-bubble & OmniBot).
 * - Long press starts Push-to-Talk with haptic feedback + inline tooltip ("松开执行");
 *   releasing stops recording and submits transcription immediately.
 */
class FloatingBallService : Service() {

    private lateinit var windowManager: WindowManager
    private lateinit var subtitleOverlay: SubtitleOverlay
    private lateinit var pointerOverlay: PointerOverlay
    private lateinit var annotationOverlay: AnnotationOverlay
    private lateinit var params: WindowManager.LayoutParams
    private lateinit var rootView: FrameLayout
    private lateinit var ballRow: LinearLayout
    private lateinit var ballView: FrameLayout
    private lateinit var ballLabel: TextView
    private lateinit var dotView: View
    private lateinit var pttTooltipLeft: TextView
    private lateinit var pttTooltipRight: TextView

    private lateinit var panelView: LinearLayout
    private lateinit var panelDot: View
    private lateinit var statusLineCompact: TextView
    private lateinit var statusModelLine: TextView
    private lateinit var statusQuota: TextView
    private lateinit var statusTranscript: TextView
    private lateinit var openMicBtn: Button
    private lateinit var muteBtn: Button

    private val handler = Handler(Looper.getMainLooper())
    private var snapAnimator: ValueAnimator? = null
    private var expanded = false
    private var dragSlop = 0
    private var pttActiveByBall = false
    private var pttToken: Long = 0L
    private var lastSeenErrorSeq: Long = 0L
    private var snappedRight = false
    private var lastVoiceState = "idle"

    private fun pollIntervalMs(): Long = when {
        VoiceForegroundService.isRunning || pttActiveByBall || lastVoiceState == "transcribing" -> 50L
        else -> 250L
    }

    private val agentListener: () -> Unit = {
        if (isRunning) {
            updateStatusText()
            handler.removeCallbacks(refreshTick)
            if (expanded || VoiceForegroundService.isRunning || pttActiveByBall || AgentRunner.isRunning || lastVoiceState == "transcribing") {
                handler.postDelayed(refreshTick, pollIntervalMs())
            }
        }
    }

    private val refreshTick = object : Runnable {
        override fun run() {
            if (!isRunning) return
            updateStatusText()
            if (expanded || VoiceForegroundService.isRunning || pttActiveByBall || AgentRunner.isRunning || lastVoiceState == "transcribing") {
                handler.postDelayed(this, pollIntervalMs())
            }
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
        val touchSlop = ViewConfiguration.get(this).scaledTouchSlop
        dragSlop = maxOf(touchSlop, dp(10))
        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(this)
        snappedRight = true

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
        ballRow = buildBallRow()
        panelView = buildPanelView()
        panelView.visibility = View.GONE

        rootView.addView(ballRow)
        rootView.addView(panelView)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            // Prevent HyperOS/Android edge back gestures from cancelling long-press PTT on the ball.
            rootView.addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ ->
                if (!expanded && v.width > 0 && v.height > 0) {
                    v.systemGestureExclusionRects = listOf(Rect(0, 0, v.width, v.height))
                } else {
                    v.systemGestureExclusionRects = emptyList()
                }
            }
        }

        try {
            windowManager.addView(rootView, params)
            pointerOverlay = PointerOverlay(this, windowManager)
            pointerOverlay.show()
            annotationOverlay = AnnotationOverlay(this, windowManager)
            annotationOverlay.show()
            subtitleOverlay = SubtitleOverlay(this, windowManager)
            subtitleOverlay.show()
            isRunning = true
            lastError = ""
            AgentRunner.addListener(agentListener)
            updateStatusText()
            SayHandCore.syncRuntimeState(this)
            onStateChanged?.invoke()
        } catch (t: Throwable) {
            lastError = "悬浮球创建失败：${t.javaClass.simpleName}: ${t.message}"
            Log.e(TAG, lastError)
            showShortToast(lastError)
            isRunning = false
            onStateChanged?.invoke()
            stopSelf()
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (!isRunning || !::params.isInitialized) return
        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(this)
        val margin = dp(EDGE_MARGIN_DP)
        val viewW = if (::rootView.isInitialized && rootView.width > 0) rootView.width else dp(BALL_SIZE_DP)
        val viewH = if (::rootView.isInitialized && rootView.height > 0) rootView.height else dp(BALL_SIZE_DP)
        params.x = if (expanded) {
            params.x.coerceIn(0, (screenW - viewW).coerceAtLeast(0))
        } else if (snappedRight) {
            (screenW - viewW - margin).coerceAtLeast(0)
        } else {
            margin
        }
        params.y = params.y.coerceIn(dp(28), (screenH - viewH - dp(24)).coerceAtLeast(dp(28)))
        if (::rootView.isInitialized && rootView.isAttachedToWindow) {
            try {
                windowManager.updateViewLayout(rootView, params)
            } catch (_: Throwable) {
            }
        }
        if (::subtitleOverlay.isInitialized) {
            subtitleOverlay.onScreenSizeChanged()
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            userDismissed = true
            stopSelf()
            return START_NOT_STICKY
        }
        userDismissed = false
        updateStatusText()
        return START_STICKY
    }

    override fun onDestroy() {
        AgentRunner.removeListener(agentListener)
        snapAnimator?.cancel()
        if (pttActiveByBall) {
            val tok = pttToken
            pttActiveByBall = false
            pttToken = 0L
            VoiceForegroundService.stopPtt(this, tok)
        }
        handler.removeCallbacksAndMessages(null)
        if (::subtitleOverlay.isInitialized) {
            subtitleOverlay.hide()
        }
        if (::annotationOverlay.isInitialized) {
            annotationOverlay.hide()
        }
        if (::pointerOverlay.isInitialized) {
            pointerOverlay.hide()
        }
        if (::rootView.isInitialized && rootView.isAttachedToWindow) {
            try {
                windowManager.removeView(rootView)
            } catch (_: Throwable) {
            }
        }
        isRunning = false
        SayHandCore.syncRuntimeState(this)
        onStateChanged?.invoke()
        super.onDestroy()
    }

    private fun makePttTooltip(): TextView = TextView(this).apply {
        text = "松开执行"
        visibility = View.GONE
        setTextColor(COLOR_TEXT_PRIMARY)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        setPadding(dp(11), dp(7), dp(11), dp(7))
        background = GradientDrawable().apply {
            setColor(SayHandTheme.TOOLTIP_BG)
            setStroke(dp(1), COLOR_FAIL)
            cornerRadius = dp(99).toFloat()
        }
        elevation = dp(8).toFloat()
    }

    private fun buildBallRow(): LinearLayout {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
            )
        }

        // Static sibling tooltips prevent detaching ballView during active long-press touch events
        // (removeAllViews() would fire ACTION_CANCEL and instantly abort PTT).
        pttTooltipLeft = makePttTooltip()
        pttTooltipRight = makePttTooltip()
        ballView = buildBallView()

        row.addView(pttTooltipLeft, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT,
            LinearLayout.LayoutParams.WRAP_CONTENT,
        ).apply { marginEnd = dp(8) })
        row.addView(ballView)
        row.addView(pttTooltipRight, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT,
            LinearLayout.LayoutParams.WRAP_CONTENT,
        ).apply { marginStart = dp(8) })
        return row
    }

    private fun buildBallView(): FrameLayout {
        val size = dp(BALL_SIZE_DP)
        val container = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(size, size)
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.BALL_FILL)
                setStroke(dp(2), COLOR_ACCENT)
            }
            elevation = dp(8).toFloat()
        }

        val label = TextView(this).apply {
            text = "SH"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            gravity = Gravity.CENTER
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            )
        }
        ballLabel = label
        container.addView(label)

        dotView = View(this).apply {
            val d = dp(10)
            layoutParams = FrameLayout.LayoutParams(d, d, Gravity.TOP or Gravity.END).apply {
                topMargin = dp(4)
                marginEnd = dp(4)
            }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(COLOR_ACCENT)
                setStroke(dp(1), COLOR_BG)
            }
        }
        container.addView(dotView)

        attachDragAndTap(container, toggleOnTap = true, enableLongPressPtt = true)
        return container
    }

    private fun buildPanelView(): LinearLayout {
        val panel = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            val pad = dp(14)
            setPadding(pad, pad, pad, pad)
            layoutParams = FrameLayout.LayoutParams(dp(PANEL_WIDTH_DP), FrameLayout.LayoutParams.WRAP_CONTENT)
            background = GradientDrawable().apply {
                setColor(SayHandTheme.PANEL_FILL)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(18).toFloat()
            }
            elevation = dp(12).toFloat()
        }

        // Draggable header
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, 0, 0, dp(8))
        }
        panelDot = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { marginEnd = dp(7) }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(COLOR_ACCENT)
            }
        }
        val title = TextView(this).apply {
            text = "SayHand"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        val collapseBtn = TextView(this).apply {
            text = "收起"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(10), dp(4), dp(4), dp(4))
            setOnClickListener { setExpanded(false) }
        }
        header.addView(panelDot)
        header.addView(title)
        header.addView(collapseBtn)
        attachDragAndTap(header, toggleOnTap = false, enableLongPressPtt = false)
        panel.addView(header)

        statusLineCompact = TextView(this).apply {
            text = "无障碍 - · 录屏 - · 麦 -"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        }
        panel.addView(statusLineCompact)

        statusModelLine = TextView(this).apply {
            text = "-"
            setTextColor(COLOR_ACCENT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(4), 0, 0)
            isSingleLine = true
        }
        panel.addView(statusModelLine)

        statusQuota = TextView(this).apply {
            visibility = View.GONE
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(0, dp(3), 0, 0)
            isSingleLine = true
        }
        panel.addView(statusQuota)

        statusTranscript = TextView(this).apply {
            visibility = View.GONE
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            maxLines = 2
            setPadding(dp(9), dp(7), dp(9), dp(7))
            background = GradientDrawable().apply {
                setColor(SayHandTheme.INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(8) }
        }
        panel.addView(statusTranscript)

        val tip = TextView(this).apply {
            text = "字幕仅显示当前一条，结束后自动清空 · 触摸穿透不挡操作"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(0, dp(8), 0, 0)
        }
        panel.addView(tip)

        val row1 = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(10), 0, 0)
        }
        openMicBtn = smallBtn("常开语音", COLOR_ACCENT_BG, COLOR_ACCENT) {
            if (AgentRunner.isRunning) {
                AgentRunner.stop()
            } else if (lastVoiceState == "transcribing" && SayHandCore.isLoaded) {
                try {
                    SayHandCore.nativeCancelTranscribe()
                } catch (_: Throwable) {
                }
            } else if (lastVoiceState == "error" && SayHandCore.isLoaded) {
                try {
                    SayHandCore.nativeRetryTranscribe()
                    AgentRunner.watchPendingTranscript(applicationContext)
                } catch (_: Throwable) {
                }
            } else if (VoiceForegroundService.isRunning && VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC) {
                VoiceForegroundService.stop(this)
            } else if (SayHandCore.hasRecordAudioPermission(this)) {
                val ok = VoiceForegroundService.startOpenMic(this)
                if (!ok) showShortToast(VoiceForegroundService.lastError.ifEmpty { "常开语音启动失败" })
            } else {
                setExpanded(false)
                val res = KeepAliveHelper.safeStartActivity(
                    this,
                    Intent(this, PermissionGuideActivity::class.java),
                    "权限引导页",
                )
                if (!res.first) showShortToast(res.second)
            }
            updateStatusText()
        }
        muteBtn = smallBtn("静音", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            VoiceForegroundService.setMuted(!VoiceForegroundService.isMuted)
            updateStatusText()
        }.apply { visibility = View.GONE }
        val settingsBtn = smallBtn("设置", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            setExpanded(false)
            val res = KeepAliveHelper.safeStartActivity(
                this,
                Intent(this, SettingsActivity::class.java),
                "设置页",
            )
            if (!res.first) showShortToast(res.second)
        }
        row1.addView(openMicBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.4f).apply { marginEnd = dp(6) })
        row1.addView(muteBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) })
        row1.addView(settingsBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 0.9f))
        panel.addView(row1)

        val row2 = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(6), 0, 0)
        }
        val demoBtn = smallBtn("演示", COLOR_CHIP_BG, COLOR_ACCENT) {
            setExpanded(false)
            if (::annotationOverlay.isInitialized) annotationOverlay.runDemoCircle()
            if (::pointerOverlay.isInitialized) pointerOverlay.runDemo()
        }
        val clearMarksBtn = smallBtn("清标注", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            if (::annotationOverlay.isInitialized) annotationOverlay.clear(null)
        }
        val openAppBtn = smallBtn("主界面", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            setExpanded(false)
            val res = KeepAliveHelper.safeStartActivity(
                this,
                Intent(this, MainActivity::class.java).apply {
                    flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
                },
                "主界面",
            )
            if (!res.first) showShortToast(res.second)
        }
        val closeBtn = smallBtn("关闭球", COLOR_FAIL_BG, COLOR_FAIL) {
            userDismissed = true
            stopSelf()
        }
        row2.addView(demoBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(4) })
        row2.addView(clearMarksBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(4) })
        row2.addView(openAppBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(4) })
        row2.addView(closeBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        panel.addView(row2)

        return panel
    }

    private fun smallBtn(label: String, bg: Int, fg: Int, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        minHeight = dp(34)
        minimumHeight = dp(34)
        setPadding(dp(4), dp(4), dp(4), dp(4))
        background = GradientDrawable().apply {
            setColor(bg)
            cornerRadius = dp(9).toFloat()
        }
        setOnClickListener { onClick() }
    }

    private fun attachDragAndTap(
        target: View,
        toggleOnTap: Boolean = true,
        enableLongPressPtt: Boolean = false,
    ) {
        var activePointerId = MotionEvent.INVALID_POINTER_ID
        var downRawX = 0f
        var downRawY = 0f
        var downTimeMs = 0L
        var startX = 0
        var startY = 0
        var dragging = false
        var longPressTriggered = false

        val longPressRunnable = Runnable {
            if (!isRunning || dragging || !enableLongPressPtt || expanded || activePointerId == MotionEvent.INVALID_POINTER_ID) {
                return@Runnable
            }
            longPressTriggered = true
            if (SayHandCore.hasRecordAudioPermission(this)) {
                lastSeenErrorSeq = VoiceForegroundService.errorSeq.get()
                val token = VoiceForegroundService.startPtt(this)
                if (token != 0L) {
                    pttActiveByBall = true
                    pttToken = token
                    target.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                    showPttFeedback(true)
                    Log.i(TAG, "ball long-press PTT started token=$token")
                    handler.removeCallbacks(refreshTick)
                    handler.postDelayed(refreshTick, 50L)
                } else {
                    pttActiveByBall = false
                    pttToken = 0L
                    showShortToast(VoiceForegroundService.lastError.ifEmpty { "按住说话启动失败" })
                }
                updateStatusText()
            } else {
                KeepAliveHelper.safeStartActivity(
                    this,
                    Intent(this, PermissionGuideActivity::class.java),
                    "权限引导页",
                )
            }
        }

        fun finishGesture(actionLabel: String, allowTap: Boolean) {
            handler.removeCallbacks(longPressRunnable)
            val heldMs = System.currentTimeMillis() - downTimeMs
            activePointerId = MotionEvent.INVALID_POINTER_ID
            if (pttActiveByBall) {
                val tok = pttToken
                pttActiveByBall = false
                pttToken = 0L
                showPttFeedback(false)
                Log.i(TAG, "ball PTT end via $actionLabel heldMs=$heldMs token=$tok")
                VoiceForegroundService.stopPtt(this, tok)
                AgentRunner.watchPendingTranscript(applicationContext)
                updateStatusText()
                handler.removeCallbacks(refreshTick)
                handler.postDelayed(refreshTick, 50L)
            } else if (dragging && !expanded) {
                snapToNearestEdge()
            } else if (!dragging && !longPressTriggered && toggleOnTap && allowTap) {
                setExpanded(!expanded)
            }
        }

        target.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    snapAnimator?.cancel()
                    handler.removeCallbacks(longPressRunnable)
                    activePointerId = event.getPointerId(0)
                    downRawX = event.rawX
                    downRawY = event.rawY
                    downTimeMs = System.currentTimeMillis()
                    startX = params.x
                    startY = params.y
                    dragging = false
                    longPressTriggered = false
                    if (enableLongPressPtt) {
                        handler.postDelayed(longPressRunnable, LONG_PRESS_MS)
                    }
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val idx = event.findPointerIndex(activePointerId)
                    if (idx < 0) return@setOnTouchListener true
                    val curRawX = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) event.getRawX(idx) else event.rawX
                    val curRawY = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) event.getRawY(idx) else event.rawY
                    val dx = curRawX - downRawX
                    val dy = curRawY - downRawY
                    if (!longPressTriggered && !dragging && hypot(dx.toDouble(), dy.toDouble()) > dragSlop) {
                        dragging = true
                        handler.removeCallbacks(longPressRunnable)
                    }
                    if (dragging) {
                        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(this)
                        val viewW = rootView.width.coerceAtLeast(dp(BALL_SIZE_DP))
                        val viewH = rootView.height.coerceAtLeast(dp(BALL_SIZE_DP))
                        params.x = (startX + dx.toInt()).coerceIn(0, (screenW - viewW).coerceAtLeast(0))
                        params.y = (startY + dy.toInt()).coerceIn(dp(24), (screenH - viewH - dp(24)).coerceAtLeast(dp(24)))
                        safeUpdateLayout()
                    }
                    true
                }
                MotionEvent.ACTION_POINTER_UP -> {
                    val liftedId = event.getPointerId(event.actionIndex)
                    if (liftedId == activePointerId) {
                        finishGesture("ACTION_POINTER_UP", allowTap = false)
                    }
                    true
                }
                MotionEvent.ACTION_UP -> {
                    finishGesture("ACTION_UP", allowTap = true)
                    true
                }
                MotionEvent.ACTION_CANCEL -> {
                    finishGesture("ACTION_CANCEL", allowTap = false)
                    true
                }
                else -> false
            }
        }
    }

    private fun showPttFeedback(active: Boolean) {
        val (screenW, _, _) = SayHandCore.getScreenMetrics(this)
        val ballW = dp(BALL_SIZE_DP)
        if (active) {
            val activeTip = if (snappedRight) pttTooltipLeft else pttTooltipRight
            val otherTip = if (snappedRight) pttTooltipRight else pttTooltipLeft
            otherTip.visibility = View.GONE
            activeTip.text = "松开执行"
            activeTip.visibility = View.VISIBLE
            if (snappedRight) {
                activeTip.measure(
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED),
                )
                val shift = activeTip.measuredWidth + dp(8)
                params.x = (screenW - ballW - dp(EDGE_MARGIN_DP) - shift).coerceAtLeast(dp(EDGE_MARGIN_DP))
            } else {
                params.x = dp(EDGE_MARGIN_DP)
            }
            ballView.animate().scaleX(1.12f).scaleY(1.12f).setDuration(110L).start()
            safeUpdateLayout()
        } else {
            pttTooltipLeft.visibility = View.GONE
            pttTooltipRight.visibility = View.GONE
            ballView.animate().scaleX(1f).scaleY(1f).setDuration(120L).start()
            params.x = if (snappedRight) {
                (screenW - ballW - dp(EDGE_MARGIN_DP)).coerceAtLeast(0)
            } else {
                dp(EDGE_MARGIN_DP)
            }
            safeUpdateLayout()
        }
    }

    private fun snapToNearestEdge() {
        val (screenW, _, _) = SayHandCore.getScreenMetrics(this)
        val ballW = dp(BALL_SIZE_DP)
        val mid = params.x + ballW / 2
        snappedRight = mid >= screenW / 2
        val targetX = if (snappedRight) {
            (screenW - ballW - dp(EDGE_MARGIN_DP)).coerceAtLeast(0)
        } else {
            dp(EDGE_MARGIN_DP)
        }
        val startX = params.x
        snapAnimator?.cancel()
        snapAnimator = ValueAnimator.ofInt(startX, targetX).apply {
            duration = 180L
            interpolator = DecelerateInterpolator()
            addUpdateListener { anim ->
                params.x = anim.animatedValue as Int
                safeUpdateLayout()
            }
            start()
        }
    }

    private fun showShortToast(message: String) {
        try {
            Toast.makeText(applicationContext, message, Toast.LENGTH_SHORT).show()
        } catch (_: Throwable) {
        }
    }

    private fun setExpanded(expand: Boolean) {
        if (expanded == expand) return
        snapAnimator?.cancel()
        expanded = expand
        pttTooltipLeft.visibility = View.GONE
        pttTooltipRight.visibility = View.GONE
        ballRow.visibility = if (expanded) View.GONE else View.VISIBLE
        panelView.visibility = if (expanded) View.VISIBLE else View.GONE
        updateStatusText()

        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(this)
        if (expanded) {
            val expectedW = dp(PANEL_WIDTH_DP)
            val expectedH = dp(248)
            params.x = if (snappedRight) {
                (screenW - expectedW - dp(EDGE_MARGIN_DP)).coerceAtLeast(dp(EDGE_MARGIN_DP))
            } else {
                dp(EDGE_MARGIN_DP)
            }
            params.y = params.y.coerceIn(dp(32), (screenH - expectedH - dp(32)).coerceAtLeast(dp(32)))
        } else {
            val ballW = dp(BALL_SIZE_DP)
            params.x = if (snappedRight) {
                (screenW - ballW - dp(EDGE_MARGIN_DP)).coerceAtLeast(0)
            } else {
                dp(EDGE_MARGIN_DP)
            }
        }
        safeUpdateLayout()

        handler.removeCallbacks(refreshTick)
        if (expanded) {
            handler.postDelayed(refreshTick, 200L)
        }
    }

    private fun updateStatusText() {
        val a11yOk = SayHandAccessibilityService.statusString(this) == SayHandAccessibilityService.STATUS_ENABLED
        val capOk = ScreenCaptureService.isCapturing
        val micOk = SayHandCore.hasRecordAudioPermission(this)
        val voiceRunning = VoiceForegroundService.isRunning
        val voiceMode = VoiceForegroundService.currentMode
        val curErrSeq = VoiceForegroundService.errorSeq.get()
        if (pttActiveByBall && !voiceRunning && curErrSeq != lastSeenErrorSeq) {
            lastSeenErrorSeq = curErrSeq
            pttActiveByBall = false
            pttToken = 0L
            showPttFeedback(false)
            showShortToast(VoiceForegroundService.lastError.ifEmpty { "按住说话异常退出" })
        }

        statusLineCompact.text = "无障碍 ${if (a11yOk) "✓" else "✗"} · 录屏 ${if (capOk) "✓" else "✗"} · 麦 ${if (micOk) "✓" else "✗"}"

        var pttSecs = 0.0
        var trLine = ""
        var voiceState = "idle"
        var rustErr = ""
        var trElapsed = 0.0
        var trTimeout = 28L
        var canRetry = false
        var lastTrSeq = 0L
        var lastTr = ""
        var replyLine = ""
        if (SayHandCore.isLoaded) {
            try {
                val vs = JSONObject(SayHandCore.nativeVoiceStatus())
                voiceState = vs.optString("state", "idle")
                pttSecs = vs.optDouble("ptt_seconds", 0.0)
                trElapsed = vs.optDouble("transcribe_elapsed_s", 0.0)
                trTimeout = vs.optLong("transcribe_timeout_s", 28L)
                canRetry = vs.optBoolean("can_retry_transcribe", false)
                rustErr = vs.optString("last_error", "")
                lastTr = vs.optString("last_transcript", "")
                lastTrSeq = vs.optLong("last_transcript_seq", 0L)
                replyLine = vs.optString("live_reply_caption", "").trim()
                trLine = replyLine
                val sObj = JSONObject(SayHandCore.nativeLoadSettings())
                statusModelLine.text = ModelPresets.summaryFromSettings(sObj)

                val q = JSONObject(SayHandCore.nativeQuotaStatus())
                if (q.optBoolean("show_on_ball", true)) {
                    val bText = q.optJSONObject("ball")?.optString("text", "").orEmpty()
                    if (bText.isNotEmpty()) {
                        statusQuota.text = "额度：$bText"
                        val warn = q.optJSONObject("ball")?.optBoolean("warn", false) == true
                        statusQuota.setTextColor(if (warn) COLOR_FAIL else COLOR_TEXT_MUTED)
                        statusQuota.visibility = View.VISIBLE
                    } else {
                        statusQuota.visibility = View.GONE
                    }
                } else {
                    statusQuota.visibility = View.GONE
                }
            } catch (_: Throwable) {
            }
        } else {
            statusModelLine.text = "核心未加载"
        }

        lastVoiceState = voiceState
        if (lastTrSeq > 0L && lastTr.isNotBlank() && voiceState != "transcribing" && voiceState != "recording") {
            AgentRunner.onNewTranscript(applicationContext, lastTrSeq, lastTr)
        }
        if (voiceState == "error" && rustErr.isNotBlank() && rustErr != SubtitleStore.lastErrorText) {
            SubtitleStore.append(SubtitleStore.Kind.ERROR, rustErr)
        }

        val agentSt = AgentRunner.status
        val agentRunning = agentSt.state == AgentRunner.STATE_RUNNING
        val isTranscribing = voiceState == "transcribing"

        val errNote = when {
            VoiceForegroundService.lastError.isNotEmpty() -> VoiceForegroundService.lastError
            rustErr.isNotEmpty() -> rustErr
            agentSt.state == AgentRunner.STATE_ERROR -> agentSt.lastError
            else -> ""
        }
        val displayStrip = when {
            agentRunning -> {
                val stepTag = if (agentSt.maxSteps > 0) "${agentSt.step}/${agentSt.maxSteps}" else "第 ${agentSt.step} 步"
                "执行 $stepTag：${agentSt.lastAction.ifBlank { agentSt.lastReason }}"
            }
            isTranscribing -> "转写中 ${"%.1f".format(trElapsed)}/${trTimeout}s…"
            errNote.isNotEmpty() && !voiceRunning -> errNote
            agentSt.state == AgentRunner.STATE_DONE && agentSt.lastSummary.isNotBlank() -> "✓ ${agentSt.lastSummary}"
            trLine.isNotEmpty() -> trLine
            else -> ""
        }
        if (displayStrip.isNotEmpty()) {
            statusTranscript.text = displayStrip
            statusTranscript.setTextColor(
                when {
                    agentRunning -> COLOR_WARN
                    errNote.isNotEmpty() && !voiceRunning && !isTranscribing -> COLOR_FAIL
                    else -> COLOR_TEXT_PRIMARY
                },
            )
            statusTranscript.visibility = View.VISIBLE
        } else {
            statusTranscript.visibility = View.GONE
        }

        val isOpenMic = voiceRunning && voiceMode == VoiceForegroundService.MODE_OPEN_MIC
        val isMutedNow = isOpenMic && VoiceForegroundService.isMuted
        val isPtt = pttActiveByBall || (voiceRunning && voiceMode == VoiceForegroundService.MODE_PTT)

        if (::muteBtn.isInitialized) {
            muteBtn.visibility = if (isOpenMic) View.VISIBLE else View.GONE
            muteBtn.text = if (isMutedNow) "取消静音" else "静音"
            muteBtn.setTextColor(if (isMutedNow) COLOR_WARN else COLOR_TEXT_PRIMARY)
            (muteBtn.background as? GradientDrawable)?.setColor(if (isMutedNow) SayHandTheme.WARN_BG else COLOR_CHIP_BG)
        }

        if (isPtt) {
            val tipText = "松开执行 · ${"%.1f".format(pttSecs)}s"
            if (pttTooltipLeft.visibility == View.VISIBLE) pttTooltipLeft.text = tipText
            if (pttTooltipRight.visibility == View.VISIBLE) pttTooltipRight.text = tipText
        }

        when {
            agentRunning -> {
                openMicBtn.text = "停止执行"
                openMicBtn.setTextColor(COLOR_WARN)
                (openMicBtn.background as? GradientDrawable)?.setColor(COLOR_FAIL_BG)
            }
            isTranscribing -> {
                openMicBtn.text = "取消转写"
                openMicBtn.setTextColor(COLOR_FAIL)
                (openMicBtn.background as? GradientDrawable)?.setColor(COLOR_FAIL_BG)
            }
            voiceState == "error" && canRetry -> {
                openMicBtn.text = "重试转写"
                openMicBtn.setTextColor(COLOR_ACCENT)
                (openMicBtn.background as? GradientDrawable)?.setColor(COLOR_ACCENT_BG)
            }
            else -> {
                openMicBtn.text = if (isOpenMic) "停止常开" else "常开语音"
                openMicBtn.setTextColor(if (isOpenMic) COLOR_FAIL else COLOR_ACCENT)
                (openMicBtn.background as? GradientDrawable)?.setColor(if (isOpenMic) COLOR_FAIL_BG else COLOR_ACCENT_BG)
            }
        }

        ballLabel.text = when {
            isPtt -> "说"
            isTranscribing -> "转"
            agentRunning -> "${agentSt.step.coerceAtLeast(1)}"
            isMutedNow -> "静"
            isOpenMic -> "听"
            else -> "SH"
        }
        val strokeColor = when {
            isPtt -> COLOR_FAIL
            isTranscribing -> SayHandTheme.INFO
            agentRunning -> COLOR_WARN
            isOpenMic -> COLOR_WARN
            else -> COLOR_ACCENT
        }
        (ballView.background as? GradientDrawable)?.setStroke(dp(2), strokeColor)

        val dotColor = when {
            isPtt -> COLOR_FAIL
            isTranscribing -> SayHandTheme.INFO
            agentRunning -> COLOR_WARN
            isOpenMic -> COLOR_WARN
            a11yOk && micOk -> COLOR_ACCENT
            a11yOk || micOk -> COLOR_WARN
            else -> COLOR_TEXT_MUTED
        }
        (dotView.background as? GradientDrawable)?.setColor(dotColor)
        (panelDot.background as? GradientDrawable)?.setColor(dotColor)
    }

    private fun safeUpdateLayout() {
        if (rootView.isAttachedToWindow) {
            try {
                windowManager.updateViewLayout(rootView, params)
            } catch (_: Throwable) {
            }
        }
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    companion object {
        private const val TAG = "SayHandBall"
        const val ACTION_STOP = "com.ufomaker.sayhand.action.BALL_STOP"
        private const val BALL_SIZE_DP = 56
        private const val EDGE_MARGIN_DP = 10
        private const val PANEL_WIDTH_DP = 260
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
                lastError = "缺少悬浮窗权限 (SYSTEM_ALERT_WINDOW)，请先在权限引导页授权"
                onStateChanged?.invoke()
                return false
            }
            return try {
                userDismissed = false
                context.startService(Intent(context, FloatingBallService::class.java))
                lastError = ""
                true
            } catch (t: Throwable) {
                lastError = "启动悬浮球失败：${t.javaClass.simpleName}: ${t.message}"
                onStateChanged?.invoke()
                false
            }
        }

        fun stop(context: Context): Boolean {
            return try {
                userDismissed = true
                context.startService(Intent(context, FloatingBallService::class.java).apply {
                    action = ACTION_STOP
                })
                true
            } catch (t: Throwable) {
                lastError = "关闭悬浮球失败：${t.javaClass.simpleName}: ${t.message}"
                onStateChanged?.invoke()
                false
            }
        }

        private val COLOR_BG = SayHandTheme.CARD
        private val COLOR_BORDER = SayHandTheme.BORDER_STRONG
        private val COLOR_CHIP_BG = SayHandTheme.SUBTLE
        private val COLOR_TEXT_PRIMARY = SayHandTheme.TEXT_PRIMARY
        private val COLOR_TEXT_MUTED = SayHandTheme.TEXT_MUTED
        private val COLOR_TEXT_DIM = SayHandTheme.TEXT_DIM
        private val COLOR_ACCENT = SayHandTheme.ACCENT
        private val COLOR_ACCENT_BG = SayHandTheme.ACCENT_BG
        private val COLOR_WARN = SayHandTheme.WARN
        private val COLOR_FAIL = SayHandTheme.FAIL
        private val COLOR_FAIL_BG = SayHandTheme.FAIL_BG
    }
}
