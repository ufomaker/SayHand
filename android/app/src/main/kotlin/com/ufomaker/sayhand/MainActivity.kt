package com.ufomaker.sayhand

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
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
import android.util.Log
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
import org.json.JSONObject
import kotlin.math.sqrt

/**
 * Minimal SayHand Android main screen:
 *   Top bar (Brand + Settings) -> Status & Model pill -> One-tap Permission banner (when missing)
 *   -> Hero Hold-to-Talk Orb with live level ring -> Subtle Ball & Open-Mic toggle bar.
 *
 * Diagnostics and full self-check live inside SettingsActivity so the main screen stays uncluttered.
 */
class MainActivity : Activity() {

    private val uiHandler = Handler(Looper.getMainLooper())

    private lateinit var statusDot: View
    private lateinit var statusText: TextView
    private lateinit var modelChip: TextView
    private lateinit var captureHintText: TextView
    private lateinit var permBanner: LinearLayout
    private lateinit var permBannerText: TextView
    private lateinit var permBannerBtn: TextView
    private lateinit var heroTitle: TextView
    private lateinit var heroHint: TextView
    private lateinit var orbRing: OrbRingView
    private lateinit var orbCore: FrameLayout
    private lateinit var orbLabel: TextView
    private lateinit var orbSubLabel: TextView
    private lateinit var transcriptText: TextView
    private lateinit var errorText: TextView
    private lateinit var contextActionBtn: Button
    private lateinit var textCmdBtn: Button
    private lateinit var ballToggleBtn: Button
    private lateinit var openMicToggleBtn: Button

    private var isResumed = false
    private var pttTouching = false
    private var pttToken: Long = 0L
    private var openMicDispatching = false
    private var lastVoiceState = "idle"
    private var contextActionKind = ""

    private val voiceStateListener: () -> Unit = {
        runOnUiThread {
            if (!isFinishing && !isDestroyed) {
                if (VoiceForegroundService.isRunning || VoiceForegroundService.lastError.isNotEmpty()) {
                    openMicDispatching = false
                }
                updateAllState()
                scheduleTickerIfNeeded()
            }
        }
    }

    private val serviceStateListener: () -> Unit = {
        runOnUiThread {
            if (!isFinishing && !isDestroyed) {
                updateAllState()
            }
        }
    }

    private val agentStateListener: () -> Unit = {
        runOnUiThread {
            if (!isFinishing && !isDestroyed) {
                updateAllState()
                scheduleTickerIfNeeded()
            }
        }
    }

    private val ticker = object : Runnable {
        override fun run() {
            if (!isResumed || isFinishing || isDestroyed) return
            updateAllState()
            if (
                pttTouching ||
                VoiceForegroundService.isRunning ||
                openMicDispatching ||
                AgentRunner.isRunning ||
                lastVoiceState == "transcribing" ||
                lastVoiceState == "connecting"
            ) {
                uiHandler.postDelayed(this, 100L)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        SayHandTheme.applyLightSystemBars(this)

        if (SayHandCore.isLoaded) {
            try {
                SayHandCore.ensureInitializedAndSeeded(this)
                SayHandCore.syncRuntimeState(this)
            } catch (_: Throwable) {
            }
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(COLOR_BG)
            setPadding(dp(20), dp(14), dp(20), dp(18))
        }
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            v.setPadding(bars.left + dp(20), bars.top + dp(14), bars.right + dp(20), bars.bottom + dp(18))
            insets
        }

        // 1. Minimal Top Bar: Brand + Settings Entry
        val topBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val brandCol = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        brandCol.addView(TextView(this).apply {
            text = "SayHand"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 24f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        brandCol.addView(TextView(this).apply {
            text = "v${BuildConfig.VERSION_NAME}"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(8), dp(4), 0, 0)
        })
        val settingsBtn = Button(this).apply {
            text = "设置"
            isAllCaps = false
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            minWidth = dp(64)
            minimumWidth = dp(64)
            minHeight = dp(36)
            minimumHeight = dp(36)
            setPadding(dp(14), dp(6), dp(14), dp(6))
            background = GradientDrawable().apply {
                setColor(COLOR_CARD)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(99).toFloat()
            }
            elevation = dp(1).toFloat()
            setOnClickListener {
                startActivity(Intent(this@MainActivity, SettingsActivity::class.java))
            }
        }
        topBar.addView(brandCol)
        topBar.addView(settingsBtn)
        root.addView(topBar)

        root.addView(spacer(16))

        // 2. Clean Status Pill + Active Model Summary Chip
        val statusRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val statusPillWrap = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(7), dp(12), dp(7))
            background = GradientDrawable().apply {
                setColor(COLOR_CARD)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(99).toFloat()
            }
        }
        statusDot = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { marginEnd = dp(7) }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(COLOR_ACCENT)
            }
        }
        statusText = TextView(this).apply {
            text = "就绪"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        }
        statusPillWrap.addView(statusDot)
        statusPillWrap.addView(statusText)
        statusRow.addView(statusPillWrap)
        statusRow.addView(View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(8), 0)
        })

        modelChip = TextView(this).apply {
            text = "加载中…"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            isSingleLine = true
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            setPadding(dp(12), dp(7), dp(12), dp(7))
            background = GradientDrawable().apply {
                setColor(COLOR_CARD)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(99).toFloat()
            }
            setOnClickListener {
                startActivity(Intent(this@MainActivity, SettingsActivity::class.java))
            }
        }
        statusRow.addView(
            modelChip,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT),
        )
        root.addView(statusRow)

        captureHintText = TextView(this).apply {
            text = "仅无障碍可用 · 开启「录屏」可解锁零限流多帧极速"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(dp(4), dp(7), dp(4), 0)
            isSingleLine = true
            ellipsize = android.text.TextUtils.TruncateAt.END
            setOnClickListener {
                startActivity(Intent(this@MainActivity, PermissionGuideActivity::class.java))
            }
        }
        root.addView(captureHintText)

        root.addView(spacer(10))

        // 3. Single Compact One-Tap Permission Banner (hidden when all 5 core permissions are ready)
        permBanner = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(14), dp(11), dp(14), dp(11))
            background = GradientDrawable().apply {
                setColor(COLOR_WARN_BG)
                setStroke(dp(1), COLOR_WARN_BORDER)
                cornerRadius = dp(14).toFloat()
            }
            setOnClickListener {
                startActivity(Intent(this@MainActivity, PermissionGuideActivity::class.java))
            }
        }
        permBannerText = TextView(this).apply {
            text = "权限待开启"
            setTextColor(COLOR_WARN)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        permBannerBtn = TextView(this).apply {
            text = "去引导 →"
            setTextColor(COLOR_WARN)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        }
        permBanner.addView(permBannerText)
        permBanner.addView(permBannerBtn)
        root.addView(permBanner)

        // 4. Hero Center: Status Headline + Big Circular Hold-to-Talk Button
        val heroArea = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f,
            )
        }

        heroTitle = TextView(this).apply {
            text = "按住说话"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 26f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            gravity = Gravity.CENTER
        }
        heroArea.addView(heroTitle)
        heroArea.addView(spacer(6))

        heroHint = TextView(this).apply {
            text = "松开转写 · 悬浮球可随时唤起"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            gravity = Gravity.CENTER
        }
        heroArea.addView(heroHint)
        heroArea.addView(spacer(26))

        val orbWrapSize = dp(228)
        val orbCoreSize = dp(156)
        val orbContainer = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(orbWrapSize, orbWrapSize)
        }

        orbRing = OrbRingView(this).apply {
            layoutParams = FrameLayout.LayoutParams(orbWrapSize, orbWrapSize)
        }
        orbContainer.addView(orbRing)

        orbCore = FrameLayout(this).apply {
            layoutParams = FrameLayout.LayoutParams(orbCoreSize, orbCoreSize, Gravity.CENTER)
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(COLOR_ORB_IDLE)
                setStroke(dp(2.5f.toInt()), COLOR_ACCENT)
            }
            elevation = dp(6).toFloat()
            isClickable = true
            isFocusable = true
        }
        val orbTextCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            )
        }
        orbLabel = TextView(this).apply {
            text = "按住说话"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 20f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            gravity = Gravity.CENTER
        }
        orbSubLabel = TextView(this).apply {
            text = "松开执行"
            setTextColor(COLOR_ACCENT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            gravity = Gravity.CENTER
            setPadding(0, dp(4), 0, 0)
        }
        orbTextCol.addView(orbLabel)
        orbTextCol.addView(orbSubLabel)
        orbCore.addView(orbTextCol)
        attachOrbHoldToTalk(orbCore)
        orbContainer.addView(orbCore)
        heroArea.addView(orbContainer)

        heroArea.addView(spacer(22))

        // Live transcript / error area kept below orb so button position NEVER jumps
        transcriptText = TextView(this).apply {
            text = ""
            visibility = View.INVISIBLE
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            gravity = Gravity.CENTER
            maxLines = 3
            setLineSpacing(dp(3).toFloat(), 1f)
            setPadding(dp(16), dp(10), dp(16), dp(10))
            background = GradientDrawable().apply {
                setColor(COLOR_CARD)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(14).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            )
        }
        heroArea.addView(transcriptText)

        heroArea.addView(spacer(8))

        errorText = TextView(this).apply {
            text = ""
            visibility = View.INVISIBLE
            setTextColor(COLOR_FAIL)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            gravity = Gravity.CENTER
            maxLines = 2
            setPadding(dp(12), dp(6), dp(12), dp(6))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            )
        }
        heroArea.addView(errorText)

        heroArea.addView(spacer(6))

        contextActionBtn = Button(this).apply {
            text = ""
            visibility = View.INVISIBLE
            isAllCaps = false
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            minHeight = dp(36)
            minimumHeight = dp(36)
            setPadding(dp(18), dp(6), dp(18), dp(6))
            background = GradientDrawable().apply {
                setColor(COLOR_CARD)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(99).toFloat()
            }
            setOnClickListener { onContextActionClicked() }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            )
        }
        heroArea.addView(contextActionBtn)

        root.addView(heroArea)

        // 5. Minimal Bottom Action Bar: Text Command + Floating Ball + Always-On Voice
        val bottomBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
        }
        textCmdBtn = Button(this).apply {
            text = "输入指令"
            isAllCaps = false
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(dp(10), dp(13), dp(10), dp(13))
            background = GradientDrawable().apply {
                setColor(COLOR_CARD)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(14).toFloat()
            }
            setOnClickListener { promptTextCommand() }
        }
        ballToggleBtn = Button(this).apply {
            text = "开启悬浮球"
            isAllCaps = false
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(dp(10), dp(13), dp(10), dp(13))
            setOnClickListener { toggleFloatingBall() }
        }
        openMicToggleBtn = Button(this).apply {
            text = "常开语音"
            isAllCaps = false
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(dp(10), dp(13), dp(10), dp(13))
            setOnClickListener { toggleOpenMic() }
        }
        bottomBar.addView(
            textCmdBtn,
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        bottomBar.addView(
            ballToggleBtn,
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        bottomBar.addView(
            openMicToggleBtn,
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        root.addView(bottomBar)

        SayHandAccessibilityService.onStateChanged = serviceStateListener
        ScreenCaptureService.onStateChanged = serviceStateListener
        FloatingBallService.onStateChanged = serviceStateListener
        VoiceForegroundService.onStateChanged = voiceStateListener
        AgentRunner.addListener(agentStateListener)

        updateAllState()
    }

    override fun onResume() {
        super.onResume()
        isResumed = true
        if (SayHandCore.isLoaded) {
            try {
                SayHandCore.syncRuntimeState(this)
            } catch (_: Throwable) {
            }
        }
        // Show the floating ball & transparent subtitle bar by default once overlay permission is granted.
        if (!FloatingBallService.isRunning && !FloatingBallService.userDismissed && Settings.canDrawOverlays(this)) {
            FloatingBallService.start(this)
        }
        updateAllState()
        scheduleTickerIfNeeded()
    }

    override fun onPause() {
        isResumed = false
        if (pttTouching) {
            val tok = pttToken
            pttTouching = false
            pttToken = 0L
            animateOrbScale(1f)
            VoiceForegroundService.stopPtt(this, tok)
        }
        uiHandler.removeCallbacks(ticker)
        super.onPause()
    }

    override fun onDestroy() {
        uiHandler.removeCallbacks(ticker)
        if (pttTouching) {
            val tok = pttToken
            pttTouching = false
            pttToken = 0L
            VoiceForegroundService.stopPtt(this, tok)
        }
        if (SayHandAccessibilityService.onStateChanged === serviceStateListener) {
            SayHandAccessibilityService.onStateChanged = null
        }
        if (ScreenCaptureService.onStateChanged === serviceStateListener) {
            ScreenCaptureService.onStateChanged = null
        }
        if (FloatingBallService.onStateChanged === serviceStateListener) {
            FloatingBallService.onStateChanged = null
        }
        if (VoiceForegroundService.onStateChanged === voiceStateListener) {
            VoiceForegroundService.onStateChanged = null
        }
        AgentRunner.removeListener(agentStateListener)
        super.onDestroy()
    }

    private fun attachOrbHoldToTalk(target: View) {
        target.setOnTouchListener { v, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    v.parent?.requestDisallowInterceptTouchEvent(true)
                    if (!SayHandCore.hasRecordAudioPermission(this)) {
                        v.parent?.requestDisallowInterceptTouchEvent(false)
                        startActivity(Intent(this, PermissionGuideActivity::class.java))
                        return@setOnTouchListener true
                    }
                    val token = VoiceForegroundService.startPtt(this)
                    Log.i(TAG, "Main orb PTT DOWN token=$token")
                    if (token != 0L) {
                        pttTouching = true
                        pttToken = token
                        v.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                        animateOrbScale(1.06f)
                        scheduleTickerIfNeeded()
                    } else {
                        pttTouching = false
                        pttToken = 0L
                    }
                    updateAllState()
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    v.parent?.requestDisallowInterceptTouchEvent(false)
                    if (pttTouching) {
                        val tok = pttToken
                        pttTouching = false
                        pttToken = 0L
                        animateOrbScale(1f)
                        Log.i(TAG, "Main orb PTT ${if (event.actionMasked == MotionEvent.ACTION_CANCEL) "CANCEL" else "UP"} token=$tok")
                        VoiceForegroundService.stopPtt(this, tok)
                    }
                    updateAllState()
                    scheduleTickerIfNeeded()
                    true
                }
                else -> false
            }
        }
    }

    private fun animateOrbScale(scale: Float) {
        orbCore.animate()
            .scaleX(scale)
            .scaleY(scale)
            .setDuration(140L)
            .start()
    }

    private fun toggleFloatingBall() {
        when {
            FloatingBallService.isRunning -> {
                FloatingBallService.stop(this)
            }
            Settings.canDrawOverlays(this) -> {
                FloatingBallService.start(this)
            }
            else -> {
                startActivity(Intent(this, PermissionGuideActivity::class.java))
            }
        }
        updateAllState()
    }

    private fun toggleOpenMic() {
        val runningOpen = VoiceForegroundService.isRunning &&
            VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC
        if (runningOpen) {
            openMicDispatching = false
            VoiceForegroundService.stop(this)
        } else if (!SayHandCore.hasRecordAudioPermission(this)) {
            openMicDispatching = false
            startActivity(Intent(this, PermissionGuideActivity::class.java))
        } else {
            openMicDispatching = true
            val ok = VoiceForegroundService.startOpenMic(this)
            if (!ok) openMicDispatching = false
        }
        scheduleTickerIfNeeded()
        updateAllState()
    }

    private fun onContextActionClicked() {
        when (contextActionKind) {
            "cancel_transcribe" -> {
                if (SayHandCore.isLoaded) {
                    try {
                        SayHandCore.nativeCancelTranscribe()
                    } catch (_: Throwable) {
                    }
                }
            }
            "retry_transcribe" -> {
                if (SayHandCore.isLoaded) {
                    try {
                        SayHandCore.nativeRetryTranscribe()
                        AgentRunner.watchPendingTranscript(applicationContext)
                    } catch (_: Throwable) {
                    }
                }
            }
            "stop_agent" -> AgentRunner.stop()
        }
        updateAllState()
        scheduleTickerIfNeeded()
    }

    private fun promptTextCommand() {
        val input = EditText(this).apply {
            hint = "例如：向上滑一下 / 打开设置"
            setTextColor(COLOR_TEXT_PRIMARY)
            setHintTextColor(COLOR_TEXT_DIM)
            setPadding(dp(16), dp(12), dp(16), dp(12))
            isSingleLine = true
        }
        AlertDialog.Builder(this)
            .setTitle("输入指令并自动执行")
            .setView(input)
            .setNegativeButton("取消", null)
            .setPositiveButton("执行") { _, _ ->
                val cmd = input.text.toString().trim()
                if (cmd.isNotEmpty()) {
                    AgentRunner.start(applicationContext, cmd)
                    updateAllState()
                    scheduleTickerIfNeeded()
                }
            }
            .show()
    }

    private fun scheduleTickerIfNeeded() {
        uiHandler.removeCallbacks(ticker)
        if (
            isResumed && (
                pttTouching ||
                    VoiceForegroundService.isRunning ||
                    openMicDispatching ||
                    AgentRunner.isRunning ||
                    lastVoiceState == "transcribing" ||
                    lastVoiceState == "connecting"
                )
        ) {
            uiHandler.postDelayed(ticker, 100L)
        }
    }

    private fun updateAllState() {
        // 1. Check 5 core permissions
        val hasMic = SayHandCore.hasRecordAudioPermission(this)
        val hasNotif = SayHandCore.hasNotificationsPermission(this)
        val hasOverlay = Settings.canDrawOverlays(this)
        val hasA11y = SayHandAccessibilityService.statusString(this) == SayHandAccessibilityService.STATUS_ENABLED
        val hasBattery = KeepAliveHelper.isIgnoringBatteryOptimizations(this)
        val readyCount = listOf(hasMic, hasNotif, hasOverlay, hasA11y, hasBattery).count { it }
        val nextMissing = when {
            !hasMic -> "麦克风"
            !hasNotif -> "通知"
            !hasOverlay -> "悬浮窗"
            !hasA11y -> "无障碍"
            !hasBattery -> "电池白名单"
            else -> null
        }

        if (nextMissing != null) {
            permBanner.visibility = View.VISIBLE
            permBannerText.text = if (!hasA11y && hasMic && hasOverlay) {
                "无障碍已关闭 · 点此查看恢复指引"
            } else {
                "权限 $readyCount/5 · 下一步：$nextMissing"
            }
        } else {
            permBanner.visibility = View.GONE
        }

        // 2. Read voice & settings state from Rust core
        val vs = if (SayHandCore.isLoaded) {
            try {
                JSONObject(SayHandCore.nativeVoiceStatus())
            } catch (_: Throwable) {
                null
            }
        } else {
            null
        }
        val settingsObj = if (SayHandCore.isLoaded) {
            try {
                JSONObject(SayHandCore.nativeLoadSettings())
            } catch (_: Throwable) {
                null
            }
        } else {
            null
        }

        modelChip.text = ModelPresets.summaryFromSettings(settingsObj)

        if (ScreenCaptureService.isCapturing) {
            captureHintText.text = "多帧录屏已开启 · Windows 级零限流极速"
            captureHintText.setTextColor(COLOR_ACCENT)
        } else {
            captureHintText.text = "仅无障碍可用 · 开启「录屏」解锁零限流多帧极速 ›"
            captureHintText.setTextColor(COLOR_TEXT_DIM)
        }

        val state = vs?.optString("state", "idle") ?: "idle"
        lastVoiceState = state
        val level = (vs?.optDouble("level", VoiceForegroundService.currentLevel.toDouble()) ?: 0.0).toFloat()
        val pttSecs = vs?.optDouble("ptt_seconds", 0.0) ?: 0.0
        val trElapsed = vs?.optDouble("transcribe_elapsed_s", 0.0) ?: 0.0
        val trTimeout = vs?.optLong("transcribe_timeout_s", 28L) ?: 28L
        val canRetry = vs?.optBoolean("can_retry_transcribe", false) == true
        val liveReply = vs?.optString("live_reply_caption").orEmpty().trim()
        val lastTr = vs?.optString("last_transcript").orEmpty()
        val lastTrSeq = vs?.optLong("last_transcript_seq", 0L) ?: 0L
        val rustErr = vs?.let { if (it.isNull("last_error")) "" else it.optString("last_error", "") }.orEmpty()
        val svcErr = VoiceForegroundService.lastError
        val agentSt = AgentRunner.status
        val agentRunning = agentSt.state == AgentRunner.STATE_RUNNING

        if (lastTrSeq > 0L && lastTr.isNotBlank() && state != "transcribing" && state != "recording") {
            AgentRunner.onNewTranscript(applicationContext, lastTrSeq, lastTr)
        }

        val err = when {
            svcErr.isNotEmpty() -> svcErr
            rustErr.isNotEmpty() -> rustErr
            agentSt.state == AgentRunner.STATE_ERROR && agentSt.lastError.isNotEmpty() -> agentSt.lastError
            else -> ""
        }

        val isPtt = pttTouching || (VoiceForegroundService.isRunning && VoiceForegroundService.currentMode == VoiceForegroundService.MODE_PTT)
        val isOpen = VoiceForegroundService.isRunning && VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC
        val isMuted = isOpen && VoiceForegroundService.isMuted

        // 3. Status Pill
        val (stLabel, stColor) = when {
            !SayHandCore.isLoaded -> "核心未加载" to COLOR_FAIL
            isPtt -> "录音中 ${"%.1f".format(pttSecs)}s" to COLOR_FAIL
            state == "transcribing" -> "转写中 ${"%.0f".format(trElapsed)}/${trTimeout}s" to COLOR_PENDING
            agentRunning -> (if (agentSt.maxSteps > 0) "执行中 ${agentSt.step}/${agentSt.maxSteps}" else "执行中 第${agentSt.step}步") to COLOR_WARN
            state == "error" -> "转写失败" to COLOR_FAIL
            agentSt.state == AgentRunner.STATE_ERROR -> "执行失败" to COLOR_FAIL
            agentSt.state == AgentRunner.STATE_DONE -> "已完成" to COLOR_ACCENT
            state == "connecting" -> if (isMuted) "连接中（已静音）" to COLOR_WARN else "连接语音…" to COLOR_PENDING
            isOpen && isMuted -> "已静音" to COLOR_WARN
            isOpen && state == "listening" -> "实时聆听" to COLOR_ACCENT
            isOpen -> "本地拾音" to COLOR_WARN
            nextMissing != null -> "待授权 $readyCount/5" to COLOR_WARN
            else -> "已就绪" to COLOR_ACCENT
        }
        statusText.text = stLabel
        (statusDot.background as? GradientDrawable)?.setColor(stColor)

        // 4. Hero Text & Big Orb
        val (headline, hint, orbText, orbSub, orbFill, orbStroke) = when {
            isPtt -> Sextuple(
                "正在聆听…",
                "松开立即转写 · ${"%.1f".format(pttSecs)}s",
                "松开执行",
                "${"%.1f".format(pttSecs)}s",
                COLOR_ORB_REC,
                COLOR_FAIL,
            )
            state == "transcribing" -> Sextuple(
                "正在转写…",
                "已用 ${"%.1f".format(trElapsed)}s（${trTimeout}s 超时自动报错）",
                "转写中",
                "${"%.0f".format(trElapsed)}s",
                COLOR_ORB_BUSY,
                COLOR_PENDING,
            )
            agentRunning -> Sextuple(
                if (agentSt.maxSteps > 0) "自动执行中 ${agentSt.step}/${agentSt.maxSteps}" else "自动执行中（第 ${agentSt.step} 步）",
                agentSt.lastAction.ifBlank { agentSt.lastReason }.ifBlank { "截图并决策下一步…" },
                "第 ${agentSt.step} 步",
                "执行中",
                COLOR_ORB_OPEN,
                COLOR_WARN,
            )
            state == "error" -> Sextuple(
                "转写失败",
                if (canRetry) "可点下方「重试转写」或重新按住说话" else "请检查网络后重新按住说话",
                "按住说话",
                "重试录音",
                COLOR_ORB_REC,
                COLOR_FAIL,
            )
            isOpen -> Sextuple(
                when {
                    isMuted -> "已静音（会话保持）"
                    state == "listening" -> "实时聆听中"
                    else -> "本地拾音监听"
                },
                if (isMuted) "在悬浮球取消静音继续对话 · 点下方结束" else "点下方「停止常开」结束",
                if (isMuted) "已静音" else "聆听中",
                when {
                    isMuted -> "静音"
                    state == "listening" -> "Live"
                    else -> "本地"
                },
                COLOR_ORB_OPEN,
                COLOR_WARN,
            )
            !hasMic -> Sextuple(
                "先开启权限",
                "点击大按钮前往一步引导",
                "开启权限",
                "一步到位",
                COLOR_ORB_IDLE,
                COLOR_WARN,
            )
            else -> Sextuple(
                "按住说话",
                "松开转写并自动执行 · 悬浮球随时唤起",
                "按住说话",
                "松开执行",
                COLOR_ORB_IDLE,
                COLOR_ACCENT,
            )
        }
        heroTitle.text = headline
        heroHint.text = hint
        orbLabel.text = orbText
        orbSubLabel.text = orbSub
        orbSubLabel.setTextColor(orbStroke)
        (orbCore.background as? GradientDrawable)?.apply {
            setColor(orbFill)
            setStroke(dp(2), orbStroke)
        }
        orbRing.update(level = level, accent = orbStroke, active = isPtt || isOpen || agentRunning)

        // 5. Assistant reply / confirmation / error slot ONLY (never show user command transcripts or task text)
        val latestSub = SubtitleStore.snapshot().lastOrNull()
        val tr = when {
            agentSt.state == AgentRunner.STATE_DONE && agentSt.lastSummary.isNotBlank() -> "✓ ${agentSt.lastSummary}"
            liveReply.isNotEmpty() -> liveReply
            latestSub != null && (latestSub.kind == SubtitleStore.Kind.REPLY || latestSub.kind == SubtitleStore.Kind.CONFIRM) -> latestSub.text
            else -> ""
        }
        if (tr.isNotEmpty()) {
            transcriptText.text = tr
            transcriptText.visibility = View.VISIBLE
        } else {
            transcriptText.text = ""
            transcriptText.visibility = View.INVISIBLE
        }
        if (err.isNotEmpty()) {
            errorText.text = err
            errorText.visibility = View.VISIBLE
        } else {
            errorText.visibility = View.INVISIBLE
        }

        when {
            state == "transcribing" -> {
                contextActionKind = "cancel_transcribe"
                contextActionBtn.text = "取消转写"
                contextActionBtn.setTextColor(COLOR_FAIL)
                (contextActionBtn.background as? GradientDrawable)?.apply {
                    setColor(COLOR_FAIL_BG)
                    setStroke(dp(1), COLOR_FAIL)
                }
                contextActionBtn.visibility = View.VISIBLE
            }
            agentRunning -> {
                contextActionKind = "stop_agent"
                contextActionBtn.text = "停止执行"
                contextActionBtn.setTextColor(COLOR_WARN)
                (contextActionBtn.background as? GradientDrawable)?.apply {
                    setColor(COLOR_WARN_BG)
                    setStroke(dp(1), COLOR_WARN)
                }
                contextActionBtn.visibility = View.VISIBLE
            }
            state == "error" && canRetry -> {
                contextActionKind = "retry_transcribe"
                contextActionBtn.text = "重试转写"
                contextActionBtn.setTextColor(COLOR_ACCENT)
                (contextActionBtn.background as? GradientDrawable)?.apply {
                    setColor(COLOR_ACCENT_BG)
                    setStroke(dp(1), COLOR_ACCENT)
                }
                contextActionBtn.visibility = View.VISIBLE
            }
            else -> {
                contextActionKind = ""
                contextActionBtn.visibility = View.INVISIBLE
            }
        }

        // 6. Bottom Buttons
        val ballOn = FloatingBallService.isRunning
        ballToggleBtn.text = if (ballOn) "关闭悬浮球" else "开启悬浮球"
        ballToggleBtn.setTextColor(if (ballOn) COLOR_ACCENT else COLOR_TEXT_PRIMARY)
        ballToggleBtn.background = GradientDrawable().apply {
            setColor(if (ballOn) COLOR_ACCENT_BG else COLOR_CARD)
            setStroke(dp(1), if (ballOn) COLOR_ACCENT else COLOR_BORDER)
            cornerRadius = dp(14).toFloat()
        }

        openMicToggleBtn.text = when {
            isOpen -> "停止常开"
            openMicDispatching -> "启动中…"
            else -> "常开语音"
        }
        openMicToggleBtn.setTextColor(if (isOpen) COLOR_FAIL else COLOR_TEXT_PRIMARY)
        openMicToggleBtn.background = GradientDrawable().apply {
            setColor(if (isOpen) COLOR_FAIL_BG else COLOR_CARD)
            setStroke(dp(1), if (isOpen) COLOR_FAIL else COLOR_BORDER)
            cornerRadius = dp(14).toFloat()
        }
    }

    private fun spacer(heightDp: Int): View = View(this).apply {
        layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(heightDp))
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    private data class Sextuple<A, B, C, D, E, F>(
        val first: A,
        val second: B,
        val third: C,
        val fourth: D,
        val fifth: E,
        val sixth: F,
    )

    /** Subtle radial level ring around the Hold-to-Talk orb. */
    private class OrbRingView(context: Context) : View(context) {
        private var level = 0f
        private var active = false
        private var ringColor = COLOR_ACCENT

        private val outerPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = Color.argb(28, 52, 211, 153)
        }
        private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = 3f
            color = Color.argb(60, 52, 211, 153)
        }

        fun update(level: Float, accent: Int, active: Boolean) {
            this.level = level.coerceIn(0f, 1f)
            this.ringColor = accent
            this.active = active
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            val cx = width / 2f
            val cy = height / 2f
            val baseR = (minOf(width, height) / 2f) * 0.72f
            val maxExtra = (minOf(width, height) / 2f) - baseR - 6f
            val norm = sqrt(level.toDouble()).toFloat().coerceIn(0f, 1f)
            val r = baseR + if (active) (maxExtra * (0.22f + 0.78f * norm)) else 8f

            val rgb = ringColor and 0x00FFFFFF
            outerPaint.color = (if (active) 0x26000000 else 0x10000000) or rgb
            strokePaint.color = (if (active) 0x66000000 else 0x28000000) or rgb
            canvas.drawCircle(cx, cy, r, outerPaint)
            canvas.drawCircle(cx, cy, r, strokePaint)
        }
    }

    companion object {
        private const val TAG = "SayHandMain"
        private val COLOR_BG = SayHandTheme.BG
        private val COLOR_CARD = SayHandTheme.CARD
        private val COLOR_BORDER = SayHandTheme.BORDER
        private val COLOR_TEXT_PRIMARY = SayHandTheme.TEXT_PRIMARY
        private val COLOR_TEXT_MUTED = SayHandTheme.TEXT_MUTED
        private val COLOR_TEXT_DIM = SayHandTheme.TEXT_DIM
        private val COLOR_ACCENT = SayHandTheme.ACCENT
        private val COLOR_ACCENT_BG = SayHandTheme.ACCENT_BG
        private val COLOR_WARN = SayHandTheme.WARN
        private val COLOR_WARN_BG = SayHandTheme.WARN_BG
        private val COLOR_WARN_BORDER = SayHandTheme.WARN_BORDER
        private val COLOR_FAIL = SayHandTheme.FAIL
        private val COLOR_FAIL_BG = SayHandTheme.FAIL_BG
        private val COLOR_PENDING = SayHandTheme.INFO
        private val COLOR_ORB_IDLE = SayHandTheme.ORB_IDLE
        private val COLOR_ORB_REC = SayHandTheme.ORB_REC
        private val COLOR_ORB_BUSY = SayHandTheme.ORB_BUSY
        private val COLOR_ORB_OPEN = SayHandTheme.ORB_OPEN
    }
}
