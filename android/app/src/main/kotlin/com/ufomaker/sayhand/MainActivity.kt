package com.ufomaker.sayhand

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.TypedValue
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONArray
import org.json.JSONObject

/**
 * Slim unified SayHand Android home screen powered 1:1 by the shared Rust v0.3.0 core.
 */
class MainActivity : Activity() {

    private val uiHandler = Handler(Looper.getMainLooper())

    private lateinit var statusDot: View
    private lateinit var statusText: TextView
    private lateinit var modelChip: TextView
    private lateinit var permBanner: LinearLayout
    private lateinit var permBannerText: TextView
    private lateinit var permBannerBtn: TextView
    private lateinit var heroTitle: TextView
    private lateinit var heroHint: TextView
    private lateinit var orbRing: OrbRingView
    private lateinit var orbCore: FrameLayout
    private lateinit var orbLabel: TextView
    private lateinit var orbSubLabel: TextView
    private lateinit var replyText: TextView
    private lateinit var errorText: TextView
    private lateinit var confirmRow: LinearLayout
    private lateinit var stopBtn: Button
    private lateinit var textCmdBtn: Button
    private lateinit var ballToggleBtn: Button
    private lateinit var openMicToggleBtn: Button

    private var isResumed = false
    private var pttTouching = false
    private var lastLiveMode = false
    private var lastBusy = false

    private val ticker = object : Runnable {
        override fun run() {
            if (!isResumed || isFinishing || isDestroyed) return
            drainSubtitles()
            updateAllState()
            uiHandler.postDelayed(this, if (pttTouching || VoiceForegroundService.isRunning || lastBusy) 80L else 250L)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        SayHandTheme.applyLightSystemBars(this)

        if (SayHandCore.isLoaded) {
            SayHandCore.ensureInitialized(this)
            SayHandCore.syncRuntimeState(this)
            SayHandAccessibilityService.onUserTakeover = { _ ->
                if (SayHandCore.isLoaded) {
                    SayHandCore.nativeSendTakeover(0, 0)
                }
            }
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(SayHandTheme.BG)
            setPadding(dp(20), dp(14), dp(20), dp(18))
        }
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            v.setPadding(bars.left + dp(20), bars.top + dp(14), bars.right + dp(20), bars.bottom + dp(18))
            insets
        }

        // Top bar
        val topBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val brandCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        brandCol.addView(TextView(this).apply {
            text = "SayHand"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 22f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
        })
        brandCol.addView(TextView(this).apply {
            text = "v${BuildConfig.VERSION_NAME} · 1:1 共享核心 v0.3.0"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(SayHandTheme.TEXT_DIM)
        })
        val settingsBtn = TextView(this).apply {
            text = "设置"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            background = SayHandTheme.roundedRect(SayHandTheme.CARD, dp(12).toFloat(), SayHandTheme.BORDER, 1)
            setPadding(dp(16), dp(8), dp(16), dp(8))
            setOnClickListener { startActivity(Intent(this@MainActivity, SettingsActivity::class.java)) }
        }
        topBar.addView(brandCol)
        topBar.addView(settingsBtn)
        root.addView(topBar)

        // Status pill
        val pill = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = SayHandTheme.roundedRect(SayHandTheme.CARD, dp(14).toFloat(), SayHandTheme.BORDER, 1)
            setPadding(dp(14), dp(10), dp(14), dp(10))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(14) }
        }
        statusDot = View(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.ACCENT)
            }
            layoutParams = LinearLayout.LayoutParams(dp(9), dp(9)).apply { marginEnd = dp(8) }
        }
        statusText = TextView(this).apply {
            text = "启动中…"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        modelChip = TextView(this).apply {
            text = "—"
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(SayHandTheme.TEXT_MUTED)
            background = SayHandTheme.roundedRect(SayHandTheme.SUBTLE, dp(8).toFloat())
            setPadding(dp(8), dp(4), dp(8), dp(4))
        }
        pill.addView(statusDot)
        pill.addView(statusText)
        pill.addView(modelChip)
        root.addView(pill)

        // Missing permission banner
        permBanner = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = SayHandTheme.roundedRect(SayHandTheme.WARN_BG, dp(12).toFloat(), SayHandTheme.WARN_BORDER, 1)
            setPadding(dp(12), dp(10), dp(12), dp(10))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(10) }
            visibility = View.GONE
        }
        permBannerText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.WARN)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        permBannerBtn = TextView(this).apply {
            text = "去开启"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.WARN)
            setPadding(dp(10), dp(4), dp(4), dp(4))
            setOnClickListener { startActivity(Intent(this@MainActivity, PermissionGuideActivity::class.java)) }
        }
        permBanner.addView(permBannerText)
        permBanner.addView(permBannerBtn)
        root.addView(permBanner)

        // Center hero Hold-to-Talk orb
        val centerCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f,
            )
        }
        heroTitle = TextView(this).apply {
            text = "按住说话，松开执行"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 19f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            gravity = Gravity.CENTER
        }
        heroHint = TextView(this).apply {
            text = "静默执行 · 仅在必要时文字回复"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.TEXT_DIM)
            gravity = Gravity.CENTER
            setPadding(0, dp(4), 0, dp(22))
        }
        val orbContainer = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(186), dp(186))
        }
        orbRing = OrbRingView(this)
        orbCore = FrameLayout(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.ORB_IDLE)
                setStroke(dp(2), SayHandTheme.BORDER_STRONG)
            }
            layoutParams = FrameLayout.LayoutParams(dp(136), dp(136), Gravity.CENTER)
            elevation = dp(6).toFloat()
        }
        val orbTexts = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER,
            )
        }
        orbLabel = TextView(this).apply {
            text = "按住"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 20f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            gravity = Gravity.CENTER
        }
        orbSubLabel = TextView(this).apply {
            text = "说话"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.TEXT_DIM)
            gravity = Gravity.CENTER
        }
        orbTexts.addView(orbLabel)
        orbTexts.addView(orbSubLabel)
        orbCore.addView(orbTexts)
        orbContainer.addView(orbRing, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT))
        orbContainer.addView(orbCore)

        orbCore.setOnTouchListener { v, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    v.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                    pttTouching = true
                    SubtitleStore.clear()
                    VoiceForegroundService.startPtt(this@MainActivity)
                    updateAllState()
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    if (pttTouching) {
                        pttTouching = false
                        VoiceForegroundService.stopPtt(this@MainActivity)
                        updateAllState()
                    }
                    true
                }
                else -> false
            }
        }

        replyText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            gravity = Gravity.CENTER
            maxLines = 3
            ellipsize = android.text.TextUtils.TruncateAt.END
            setPadding(dp(16), dp(18), dp(16), 0)
            visibility = View.GONE
        }
        errorText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.FAIL)
            gravity = Gravity.CENTER
            maxLines = 3
            setPadding(dp(16), dp(8), dp(16), 0)
            visibility = View.GONE
        }

        confirmRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            visibility = View.GONE
            setPadding(0, dp(12), 0, 0)
        }
        val yesBtn = Button(this).apply {
            text = "确认执行"
            setTextColor(Color.WHITE)
            background = SayHandTheme.roundedRect(SayHandTheme.ACCENT, dp(10).toFloat())
            setOnClickListener {
                SayHandCore.nativeSendConfirm(true)
                SubtitleStore.clear()
            }
        }
        val noBtn = Button(this).apply {
            text = "拒绝"
            setTextColor(SayHandTheme.FAIL)
            background = SayHandTheme.roundedRect(SayHandTheme.FAIL_BG, dp(10).toFloat(), SayHandTheme.FAIL_BORDER, 1)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { marginStart = dp(10) }
            setOnClickListener {
                SayHandCore.nativeSendConfirm(false)
                SubtitleStore.clear()
            }
        }
        confirmRow.addView(yesBtn)
        confirmRow.addView(noBtn)

        stopBtn = Button(this).apply {
            text = "停止当前任务"
            setTextColor(SayHandTheme.FAIL)
            background = SayHandTheme.roundedRect(SayHandTheme.FAIL_BG, dp(10).toFloat(), SayHandTheme.FAIL_BORDER, 1)
            visibility = View.GONE
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(12) }
            setOnClickListener {
                SayHandCore.nativeSendStop()
                SubtitleStore.clear()
            }
        }

        centerCol.addView(heroTitle)
        centerCol.addView(heroHint)
        centerCol.addView(orbContainer)
        centerCol.addView(replyText)
        centerCol.addView(errorText)
        centerCol.addView(confirmRow)
        centerCol.addView(stopBtn)
        root.addView(centerCol)

        // Bottom quick controls
        val bottomRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        textCmdBtn = makeBottomBtn("输入指令") { promptTextCommand() }
        ballToggleBtn = makeBottomBtn("开启悬浮球") { toggleFloatingBall() }
        openMicToggleBtn = makeBottomBtn("常开语音") { toggleOpenMic() }
        bottomRow.addView(textCmdBtn, LinearLayout.LayoutParams(0, dp(44), 1f).apply { marginEnd = dp(8) })
        bottomRow.addView(ballToggleBtn, LinearLayout.LayoutParams(0, dp(44), 1f).apply { marginEnd = dp(8) })
        bottomRow.addView(openMicToggleBtn, LinearLayout.LayoutParams(0, dp(44), 1f))
        root.addView(bottomRow)
    }

    private fun makeBottomBtn(label: String, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        setTextColor(SayHandTheme.TEXT_PRIMARY)
        background = SayHandTheme.roundedRect(SayHandTheme.CARD, dp(12).toFloat(), SayHandTheme.BORDER, 1)
        setOnClickListener { onClick() }
    }

    private fun promptTextCommand() {
        val input = EditText(this).apply {
            hint = "例如：打开设置并查看 Wi-Fi"
            setSingleLine(false)
            maxLines = 3
        }
        AlertDialog.Builder(this)
            .setTitle("输入指令")
            .setView(input)
            .setPositiveButton("发送") { _, _ ->
                val txt = input.text?.toString()?.trim().orEmpty()
                if (txt.isNotEmpty() && SayHandCore.isLoaded) {
                    SubtitleStore.clear()
                    SayHandCore.nativeSendText(txt)
                }
            }
            .setNegativeButton("取消", null)
            .show()
    }

    private fun toggleFloatingBall() {
        if (FloatingBallService.isRunning) {
            FloatingBallService.stop(this)
        } else if (Settings.canDrawOverlays(this)) {
            FloatingBallService.start(this)
        } else {
            startActivity(Intent(this, PermissionGuideActivity::class.java))
        }
        updateAllState()
    }

    private fun toggleOpenMic() {
        if (VoiceForegroundService.isRunning && VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC) {
            VoiceForegroundService.stop(this)
        } else {
            SubtitleStore.clear()
            VoiceForegroundService.startOpenMic(this)
        }
        updateAllState()
    }

    override fun onResume() {
        super.onResume()
        isResumed = true
        if (SayHandCore.isLoaded) {
            SayHandCore.syncRuntimeState(this)
        }
        if (Settings.canDrawOverlays(this) && !FloatingBallService.isRunning && !FloatingBallService.userDismissed) {
            FloatingBallService.start(this)
        }
        updateAllState()
        uiHandler.removeCallbacks(ticker)
        uiHandler.post(ticker)
    }

    override fun onPause() {
        isResumed = false
        uiHandler.removeCallbacks(ticker)
        super.onPause()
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

    private fun updateAllState() {
        val a11yOk = SayHandAccessibilityService.statusString(this) == SayHandAccessibilityService.STATUS_ENABLED
        val overlayOk = Settings.canDrawOverlays(this)
        val micOk = SayHandCore.hasRecordAudioPermission(this)
        val missing = mutableListOf<String>()
        if (!a11yOk) missing.add("无障碍")
        if (!overlayOk) missing.add("悬浮窗")
        if (!micOk) missing.add("麦克风")
        if (missing.isEmpty()) {
            permBanner.visibility = View.GONE
        } else {
            permBanner.visibility = View.VISIBLE
            permBannerText.text = "待开启权限：${missing.joinToString("、")}"
        }

        ballToggleBtn.text = if (FloatingBallService.isRunning) "关闭悬浮球" else "开启悬浮球"
        openMicToggleBtn.text = if (VoiceForegroundService.isRunning && VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC) "停止常开" else "常开语音"

        val st = if (SayHandCore.isLoaded) {
            try { JSONObject(SayHandCore.nativeAgentStatus()) } catch (_: Throwable) { JSONObject() }
        } else {
            JSONObject()
        }
        val engine = st.optString("engine", "off")
        val engineText = st.optString("engine_text", "")
        val barText = st.optString("bar_text", "")
        val barStop = st.optBoolean("bar_stop", false)
        val question = st.optString("question", "").takeUnless { it == "null" }.orEmpty()
        val reply = st.optString("reply_text", "")
        val trouble = st.optString("trouble_text", "")
        lastLiveMode = st.optBoolean("live", false)
        lastBusy = barStop || question.isNotEmpty()

        modelChip.text = if (SayHandCore.isLoaded) SayHandCore.nativeModelSummary() else "未加载"

        val dotColor: Int
        statusText.text = when {
            !SayHandCore.isLoaded -> { dotColor = SayHandTheme.FAIL; "核心未加载" }
            pttTouching || (VoiceForegroundService.isRunning && VoiceForegroundService.currentMode == VoiceForegroundService.MODE_PTT) -> { dotColor = SayHandTheme.FAIL; "聆听中…" }
            barStop -> { dotColor = SayHandTheme.INFO; barText.ifBlank { "执行中…" } }
            engine == "trouble" -> { dotColor = SayHandTheme.FAIL; engineText.ifBlank { "未连接或异常" } }
            engine == "starting" -> { dotColor = SayHandTheme.WARN; "连接中…" }
            engine == "on" -> { dotColor = SayHandTheme.ACCENT; if (lastLiveMode) "常开聆听中" else "已就绪" }
            else -> { dotColor = SayHandTheme.TEXT_DIM; "请在设置连接账号" }
        }
        (statusDot.background as? GradientDrawable)?.setColor(dotColor)

        val orbBg = when {
            pttTouching -> SayHandTheme.ORB_REC
            barStop -> SayHandTheme.ORB_BUSY
            lastLiveMode -> SayHandTheme.ORB_OPEN
            else -> SayHandTheme.ORB_IDLE
        }
        (orbCore.background as? GradientDrawable)?.setColor(orbBg)
        orbLabel.text = if (pttTouching) "松开" else "按住"
        orbSubLabel.text = if (pttTouching) "执行" else "说话"
        orbRing.level = if (VoiceForegroundService.isRunning) VoiceForegroundService.lastLevel else 0f

        if (question.isNotEmpty()) {
            confirmRow.visibility = View.VISIBLE
            replyText.visibility = View.VISIBLE
            replyText.text = question
            SubtitleStore.append(SubtitleStore.Kind.CONFIRM, question)
        } else {
            confirmRow.visibility = View.GONE
            if (reply.isNotEmpty()) {
                replyText.visibility = View.VISIBLE
                replyText.text = reply
            } else {
                replyText.visibility = View.GONE
            }
        }

        val err = trouble.ifBlank { if (engine == "trouble") engineText else "" }.ifBlank { VoiceForegroundService.lastError }
        if (err.isNotEmpty()) {
            errorText.visibility = View.VISIBLE
            errorText.text = err
        } else {
            errorText.visibility = View.GONE
        }
        stopBtn.visibility = if (barStop) View.VISIBLE else View.GONE
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    private class OrbRingView(context: android.content.Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = 6f
            color = Color.argb(64, 5, 150, 105)
        }
        var level: Float = 0f
            set(value) {
                field = value.coerceIn(0f, 1f)
                invalidate()
            }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            if (level <= 0.01f) return
            val cx = width / 2f
            val cy = height / 2f
            val baseR = minOf(width, height) * 0.37f
            val r = baseR + level * (minOf(width, height) * 0.12f)
            paint.color = Color.argb((70 + (level * 120).toInt()).coerceIn(0, 200), 220, 38, 38)
            canvas.drawCircle(cx, cy, r, paint)
        }
    }
}
