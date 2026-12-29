package com.ufomaker.sayhand

import android.app.Service
import android.content.Context
import android.content.Intent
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
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import org.json.JSONObject
import kotlin.math.hypot

/**
 * SayHand A2 Floating Ball Overlay (`TYPE_APPLICATION_OVERLAY`):
 * - Draggable anywhere within screen bounds.
 * - Short tap toggles between collapsed 52dp ball and expanded live status panel.
 * - Long press on the collapsed ball starts Push-to-Talk (PTT); releasing stops & transcribes.
 */
class FloatingBallService : Service() {

    private lateinit var windowManager: WindowManager
    private lateinit var params: WindowManager.LayoutParams
    private lateinit var rootView: FrameLayout
    private lateinit var ballView: FrameLayout
    private lateinit var ballLabel: TextView
    private lateinit var dotView: View
    private lateinit var panelView: LinearLayout
    private lateinit var statusA11y: TextView
    private lateinit var statusCapture: TextView
    private lateinit var statusFrames: TextView
    private lateinit var statusVoice: TextView
    private lateinit var statusQuota: TextView
    private lateinit var openMicBtn: Button

    private val handler = Handler(Looper.getMainLooper())
    private var expanded = false
    private var touchSlop = 0
    private var dragSlop = 0
    private var pttActiveByBall = false
    private var pttToken: Long = 0L
    private var lastSeenErrorSeq: Long = 0L

    private val refreshTick = object : Runnable {
        override fun run() {
            if (!isRunning) return
            updateStatusText()
            if (expanded || VoiceForegroundService.isRunning || pttActiveByBall) {
                handler.postDelayed(this, 250L)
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
        dragSlop = maxOf(touchSlop, dp(12))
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
            isRunning = true
            lastError = ""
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

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        updateStatusText()
        return START_STICKY
    }

    override fun onDestroy() {
        if (pttActiveByBall) {
            val tok = pttToken
            pttActiveByBall = false
            pttToken = 0L
            VoiceForegroundService.stopPtt(this, tok)
        }
        handler.removeCallbacksAndMessages(null)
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
                setColor(COLOR_WARN)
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
            text = "SayHand · v${BuildConfig.VERSION_NAME}"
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
        attachDragAndTap(header, toggleOnTap = false, enableLongPressPtt = false)
        panel.addView(header)

        statusA11y = statusLine("无障碍：-")
        statusCapture = statusLine("截图：-")
        statusFrames = statusLine("帧缓存：-")
        statusVoice = statusLine("语音：-")
        statusQuota = statusLine("额度：-")
        panel.addView(statusA11y)
        panel.addView(statusCapture)
        panel.addView(statusFrames)
        panel.addView(statusVoice)
        panel.addView(statusQuota)

        val voiceTip = TextView(this).apply {
            text = "提示：收起后长按小球可按住说话"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(0, dp(4), 0, 0)
        }
        panel.addView(voiceTip)

        val voiceBtnRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(8), 0, 0)
        }
        openMicBtn = smallBtn("开启常开语音", COLOR_ACCENT_BG, COLOR_ACCENT) {
            if (VoiceForegroundService.isRunning && VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC) {
                VoiceForegroundService.stop(this)
            } else if (SayHandCore.hasRecordAudioPermission(this)) {
                val ok = VoiceForegroundService.startOpenMic(this)
                if (!ok) {
                    showShortToast(VoiceForegroundService.lastError.ifEmpty { "常开语音启动失败" })
                }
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
        val settingsBtn = smallBtn("设置", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            setExpanded(false)
            val res = KeepAliveHelper.safeStartActivity(
                this,
                Intent(this, SettingsActivity::class.java),
                "设置页",
            )
            if (!res.first) showShortToast(res.second)
        }
        voiceBtnRow.addView(openMicBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.6f).apply { marginEnd = dp(4) })
        voiceBtnRow.addView(settingsBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        panel.addView(voiceBtnRow)

        val btnRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(6), 0, 0)
        }
        val openAppBtn = smallBtn("主界面", COLOR_ACCENT_BG, COLOR_ACCENT) {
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
        val guideBtn = smallBtn("权限页", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            setExpanded(false)
            val res = KeepAliveHelper.safeStartActivity(
                this,
                Intent(this, PermissionGuideActivity::class.java),
                "权限引导页",
            )
            if (!res.first) showShortToast(res.second)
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
                    Log.i(TAG, "ball long-press PTT started token=$token")
                    handler.removeCallbacks(refreshTick)
                    handler.postDelayed(refreshTick, 200L)
                } else {
                    pttActiveByBall = false
                    pttToken = 0L
                    val err = VoiceForegroundService.lastError.ifEmpty { "按住说话启动失败" }
                    Log.w(TAG, "ball long-press PTT failed: $err")
                    showShortToast(err)
                }
                updateStatusText()
            } else {
                startActivity(Intent(this, PermissionGuideActivity::class.java).apply {
                    flags = Intent.FLAG_ACTIVITY_NEW_TASK
                })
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
                Log.i(TAG, "ball PTT end via $actionLabel heldMs=$heldMs token=$tok")
                VoiceForegroundService.stopPtt(this, tok)
                updateStatusText()
            } else if (!dragging && !longPressTriggered && toggleOnTap && allowTap) {
                setExpanded(!expanded)
            }
        }

        target.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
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
                        params.y = (startY + dy.toInt()).coerceIn(0, (screenH - viewH).coerceAtLeast(0))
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

    private fun showShortToast(message: String) {
        try {
            Toast.makeText(applicationContext, message, Toast.LENGTH_SHORT).show()
        } catch (_: Throwable) {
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
        val expectedH = if (expanded) dp(258) else dp(BALL_SIZE_DP)
        params.x = params.x.coerceIn(0, (screenW - expectedW).coerceAtLeast(0))
        params.y = params.y.coerceIn(0, (screenH - expectedH).coerceAtLeast(0))
        safeUpdateLayout()

        handler.removeCallbacks(refreshTick)
        if (expanded) {
            handler.postDelayed(refreshTick, 250L)
        }
    }

    private fun updateStatusText() {
        val a11y = SayHandAccessibilityService.statusString(this)
        val capturing = ScreenCaptureService.isCapturing
        val frames = ScreenCaptureService.framesCaptured
        val w = ScreenCaptureService.captureWidth
        val h = ScreenCaptureService.captureHeight
        val voiceRunning = VoiceForegroundService.isRunning
        val voiceMode = VoiceForegroundService.currentMode
        val curErrSeq = VoiceForegroundService.errorSeq.get()
        if (pttActiveByBall && !voiceRunning && curErrSeq != lastSeenErrorSeq) {
            lastSeenErrorSeq = curErrSeq
            pttActiveByBall = false
            pttToken = 0L
            val err = VoiceForegroundService.lastError.ifEmpty { "按住说话异常退出" }
            showShortToast(err)
        }

        statusA11y.text = "无障碍：${SayHandAccessibilityService.displayLabel(a11y)}"
        statusCapture.text = "采集：${if (capturing) "运行中" else "未启动"}"
        statusFrames.text = if (frames > 0) "帧缓存：${frames}帧 ${w}×${h}" else "帧缓存：暂无帧"

        val baseVoiceText = if (SayHandCore.isLoaded) {
            try {
                val vs = JSONObject(SayHandCore.nativeVoiceStatus())
                val st = vs.optString("state", "idle")
                val db = vs.optInt("db", -100)
                val sr = vs.optInt("sample_rate", 16000) / 1000
                when {
                    pttActiveByBall || (voiceRunning && voiceMode == VoiceForegroundService.MODE_PTT) ->
                        "语音：录音中 ${sr}k ${db}dB"
                    voiceRunning && voiceMode == VoiceForegroundService.MODE_OPEN_MIC ->
                        "语音：常开 ${sr}k ${db}dB"
                    st == "transcribing" -> "语音：转写中..."
                    else -> "语音：空闲（${sr}k）"
                }
            } catch (t: Throwable) {
                if (voiceRunning) "语音：运行中（状态读取异常）" else "语音：状态异常 ${t.javaClass.simpleName}"
            }
        } else {
            if (voiceRunning) "语音：运行中" else "语音：核心未加载"
        }
        val errNote = VoiceForegroundService.lastError
        statusVoice.text = if (errNote.isNotEmpty() && !voiceRunning) {
            "$baseVoiceText · ${errNote.take(40)}"
        } else {
            baseVoiceText
        }

        if (SayHandCore.isLoaded) {
            try {
                val q = JSONObject(SayHandCore.nativeQuotaStatus())
                val showOnBall = q.optBoolean("show_on_ball", true)
                if (showOnBall) {
                    val ballObj = q.optJSONObject("ball")
                    val text = ballObj?.optString("text", "").orEmpty()
                        .ifEmpty { q.optString("real_balance_text", "无法获取") }
                    val warn = ballObj?.optBoolean("warn", false) == true
                    statusQuota.text = "额度：$text"
                    statusQuota.setTextColor(if (warn) COLOR_FAIL else COLOR_TEXT_PRIMARY)
                    statusQuota.visibility = View.VISIBLE
                } else {
                    statusQuota.visibility = View.GONE
                }
            } catch (t: Throwable) {
                statusQuota.text = "额度：读取异常 (${t.javaClass.simpleName})"
                statusQuota.setTextColor(COLOR_WARN)
                statusQuota.visibility = View.VISIBLE
            }
        } else {
            statusQuota.text = "额度：核心未加载"
            statusQuota.setTextColor(COLOR_TEXT_MUTED)
            statusQuota.visibility = View.VISIBLE
        }

        val isOpenMic = voiceRunning && voiceMode == VoiceForegroundService.MODE_OPEN_MIC
        openMicBtn.text = if (isOpenMic) "停止常开语音" else "开启常开语音"
        openMicBtn.setTextColor(if (isOpenMic) COLOR_FAIL else COLOR_ACCENT)
        (openMicBtn.background as? GradientDrawable)?.setColor(if (isOpenMic) COLOR_FAIL_BG else COLOR_ACCENT_BG)

        val isPtt = pttActiveByBall || (voiceRunning && voiceMode == VoiceForegroundService.MODE_PTT)
        ballLabel.text = when {
            isPtt -> "说"
            isOpenMic -> "听"
            else -> "SH"
        }
        val strokeColor = when {
            isPtt -> COLOR_FAIL
            isOpenMic -> COLOR_WARN
            else -> COLOR_ACCENT
        }
        (ballView.background as? GradientDrawable)?.setStroke(dp(2), strokeColor)

        val dotColor = when {
            isPtt -> COLOR_FAIL
            isOpenMic -> COLOR_WARN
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
        private const val TAG = "SayHandBall"
        const val ACTION_STOP = "com.ufomaker.sayhand.action.BALL_STOP"
        private const val BALL_SIZE_DP = 52
        private const val PANEL_WIDTH_DP = 252
        private const val LONG_PRESS_MS = 350L

        @Volatile
        var isRunning: Boolean = false
            private set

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
