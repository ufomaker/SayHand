package com.ufomaker.sayhand

import android.app.Service
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.Settings
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.abs

/**
 * SayHand A1 Floating Ball Overlay (`TYPE_APPLICATION_OVERLAY`):
 * - Draggable anywhere within screen bounds.
 * - Tap toggles between collapsed 52dp ball and expanded live status panel.
 */
class FloatingBallService : Service() {

    private lateinit var windowManager: WindowManager
    private lateinit var params: WindowManager.LayoutParams
    private lateinit var rootView: FrameLayout
    private lateinit var ballView: FrameLayout
    private lateinit var dotView: View
    private lateinit var panelView: LinearLayout
    private lateinit var statusA11y: TextView
    private lateinit var statusCapture: TextView
    private lateinit var statusFrames: TextView

    private val handler = Handler(Looper.getMainLooper())
    private var expanded = false
    private var touchSlop = 0

    private val refreshTick = object : Runnable {
        override fun run() {
            if (!isRunning) return
            updateStatusText()
            if (expanded) {
                handler.postDelayed(this, 1000L)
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
        touchSlop = ViewConfiguration.get(this).scaledTouchSlop
        val (_, screenH, _) = SayHandCore.getScreenMetrics(this)

        params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = dp(16)
            y = (screenH / 3).coerceAtLeast(dp(120))
        }

        rootView = FrameLayout(this)
        ballView = buildBallView()
        panelView = buildPanelView()
        panelView.visibility = View.GONE

        rootView.addView(ballView)
        rootView.addView(panelView)

        try {
            windowManager.addView(rootView, params)
            isRunning = true
            updateStatusText()
            SayHandCore.syncRuntimeState(this)
            onStateChanged?.invoke()
        } catch (_: Throwable) {
            isRunning = false
            stopSelf()
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        updateStatusText()
        return START_STICKY
    }

    override fun onDestroy() {
        handler.removeCallbacks(refreshTick)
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

    private fun buildBallView(): FrameLayout {
        val size = dp(BALL_SIZE_DP)
        val container = FrameLayout(this).apply {
            layoutParams = FrameLayout.LayoutParams(size, size)
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(COLOR_CARD)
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
        container.addView(label)

        dotView = View(this).apply {
            val d = dp(10)
            layoutParams = FrameLayout.LayoutParams(d, d, Gravity.TOP or Gravity.END).apply {
                topMargin = dp(4)
                marginEnd = dp(4)
            }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(COLOR_WARN)
                setStroke(dp(1), COLOR_BG)
            }
        }
        container.addView(dotView)

        attachDragAndTap(container)
        return container
    }

    private fun buildPanelView(): LinearLayout {
        val panel = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            val pad = dp(12)
            setPadding(pad, pad, pad, pad)
            layoutParams = FrameLayout.LayoutParams(dp(PANEL_WIDTH_DP), FrameLayout.LayoutParams.WRAP_CONTENT)
            background = GradientDrawable().apply {
                setColor(Color.parseColor("#F0131A24"))
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(16).toFloat()
            }
            elevation = dp(10).toFloat()
        }

        // Draggable header
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, 0, 0, dp(8))
        }
        val title = TextView(this).apply {
            text = "SayHand · A1"
            setTextColor(COLOR_ACCENT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        val collapseBtn = TextView(this).apply {
            text = "收起"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(8), dp(2), dp(4), dp(2))
            setOnClickListener { setExpanded(false) }
        }
        header.addView(title)
        header.addView(collapseBtn)
        attachDragAndTap(header, toggleOnTap = false)
        panel.addView(header)

        statusA11y = statusLine("无障碍：-")
        statusCapture = statusLine("截图：-")
        statusFrames = statusLine("帧缓存：-")
        panel.addView(statusA11y)
        panel.addView(statusCapture)
        panel.addView(statusFrames)

        val btnRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(10), 0, 0)
        }
        val openAppBtn = smallBtn("主界面", COLOR_ACCENT_BG, COLOR_ACCENT) {
            setExpanded(false)
            startActivity(Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
            })
        }
        val guideBtn = smallBtn("权限页", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            setExpanded(false)
            startActivity(Intent(this, PermissionGuideActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK
            })
        }
        val closeBtn = smallBtn("关闭", COLOR_FAIL_BG, COLOR_FAIL) {
            stopSelf()
        }
        btnRow.addView(openAppBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(4) })
        btnRow.addView(guideBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(4) })
        btnRow.addView(closeBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        panel.addView(btnRow)

        return panel
    }

    private fun statusLine(initial: String): TextView = TextView(this).apply {
        text = initial
        setTextColor(COLOR_TEXT_PRIMARY)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.MONOSPACE
        setPadding(0, dp(2), 0, dp(2))
    }

    private fun smallBtn(label: String, bg: Int, fg: Int, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        minHeight = dp(32)
        minimumHeight = dp(32)
        setPadding(dp(4), dp(4), dp(4), dp(4))
        background = GradientDrawable().apply {
            setColor(bg)
            cornerRadius = dp(8).toFloat()
        }
        setOnClickListener { onClick() }
    }

    private fun attachDragAndTap(target: View, toggleOnTap: Boolean = true) {
        var downRawX = 0f
        var downRawY = 0f
        var startX = 0
        var startY = 0
        var dragging = false

        target.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downRawX = event.rawX
                    downRawY = event.rawY
                    startX = params.x
                    startY = params.y
                    dragging = false
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - downRawX
                    val dy = event.rawY - downRawY
                    if (!dragging && (abs(dx) > touchSlop || abs(dy) > touchSlop)) {
                        dragging = true
                    }
                    if (dragging) {
                        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(this)
                        val viewW = rootView.width.coerceAtLeast(dp(BALL_SIZE_DP))
                        val viewH = rootView.height.coerceAtLeast(dp(BALL_SIZE_DP))
                        params.x = (startX + dx.toInt()).coerceIn(0, (screenW - viewW).coerceAtLeast(0))
                        params.y = (startY + dy.toInt()).coerceIn(0, (screenH - viewH).coerceAtLeast(0))
                        safeUpdateLayout()
                    }
                    true
                }
                MotionEvent.ACTION_UP -> {
                    if (!dragging && toggleOnTap) {
                        setExpanded(!expanded)
                    }
                    true
                }
                else -> false
            }
        }
    }

    private fun setExpanded(expand: Boolean) {
        if (expanded == expand) return
        expanded = expand
        ballView.visibility = if (expanded) View.GONE else View.VISIBLE
        panelView.visibility = if (expanded) View.VISIBLE else View.GONE
        updateStatusText()

        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(this)
        val expectedW = if (expanded) dp(PANEL_WIDTH_DP) else dp(BALL_SIZE_DP)
        val expectedH = if (expanded) dp(156) else dp(BALL_SIZE_DP)
        params.x = params.x.coerceIn(0, (screenW - expectedW).coerceAtLeast(0))
        params.y = params.y.coerceIn(0, (screenH - expectedH).coerceAtLeast(0))
        safeUpdateLayout()

        handler.removeCallbacks(refreshTick)
        if (expanded) {
            handler.postDelayed(refreshTick, 1000L)
        }
    }

    private fun updateStatusText() {
        val a11y = SayHandAccessibilityService.statusString(this)
        val capturing = ScreenCaptureService.isCapturing
        val frames = ScreenCaptureService.framesCaptured
        val w = ScreenCaptureService.captureWidth
        val h = ScreenCaptureService.captureHeight

        statusA11y.text = "无障碍：${SayHandAccessibilityService.displayLabel(a11y)}"
        statusCapture.text = "采集：${if (capturing) "运行中" else "未启动"}"
        statusFrames.text = if (frames > 0) "帧缓存：${frames}帧 ${w}×${h}" else "帧缓存：暂无帧"

        val dotColor = when {
            a11y == SayHandAccessibilityService.STATUS_ENABLED && capturing -> COLOR_ACCENT
            a11y == SayHandAccessibilityService.STATUS_ENABLED || capturing -> COLOR_WARN
            else -> COLOR_TEXT_MUTED
        }
        (dotView.background as? GradientDrawable)?.setColor(dotColor)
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
        const val ACTION_STOP = "com.ufomaker.sayhand.action.BALL_STOP"
        private const val BALL_SIZE_DP = 52
        private const val PANEL_WIDTH_DP = 236

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var onStateChanged: (() -> Unit)? = null

        fun start(context: Context) {
            context.startService(Intent(context, FloatingBallService::class.java))
        }

        fun stop(context: Context) {
            context.startService(Intent(context, FloatingBallService::class.java).apply {
                action = ACTION_STOP
            })
        }

        private val COLOR_BG = Color.parseColor("#0B0F14")
        private val COLOR_CARD = Color.parseColor("#131A24")
        private val COLOR_BORDER = Color.parseColor("#243041")
        private val COLOR_CHIP_BG = Color.parseColor("#1E293B")
        private val COLOR_TEXT_PRIMARY = Color.parseColor("#F1F5F9")
        private val COLOR_TEXT_MUTED = Color.parseColor("#94A3B8")
        private val COLOR_ACCENT = Color.parseColor("#34D399")
        private val COLOR_ACCENT_BG = Color.parseColor("#0D2B22")
        private val COLOR_WARN = Color.parseColor("#FBBF24")
        private val COLOR_FAIL = Color.parseColor("#FB7185")
        private val COLOR_FAIL_BG = Color.parseColor("#33151B")
    }
}
