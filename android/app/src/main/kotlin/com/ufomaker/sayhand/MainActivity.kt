package com.ufomaker.sayhand

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.text.TextUtils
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
 * PhoneDive-styled SayHand Android home screen powered by the shared Rust v0.3.0 core
 * and instant streaming Android SpeechRecognizer ([LiveSpeechStore]).
 */
class MainActivity : Activity() {

    private val uiHandler = Handler(Looper.getMainLooper())

    private lateinit var statusDot: View
    private lateinit var statusText: TextView
    private lateinit var setupCard: LinearLayout
    private lateinit var setupProgressTrack: LinearLayout
    private lateinit var setupSubtitle: TextView
    private lateinit var modelChip: TextView
    private lateinit var engineChip: TextView
    private lateinit var liveSpeechBar: LinearLayout
    private lateinit var liveSpeechDot: View
    private lateinit var liveSpeechCheck: TextView
    private lateinit var liveSpeechText: TextView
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
    private lateinit var ballToggleBtn: Button
    private lateinit var openMicToggleBtn: Button

    private var isResumed = false
    private var pttTouching = false
    private var lastLiveMode = false
    private var lastBusy = false

    private val speechListener: (LiveSpeechStore.Snapshot) -> Unit = { snap ->
        if (!isFinishing && !isDestroyed) {
            renderLiveSpeech(snap)
        }
    }

    private val ticker = object : Runnable {
        override fun run() {
            if (!isResumed || isFinishing || isDestroyed) return
            drainSubtitles()
            updateAllState()
            uiHandler.postDelayed(this, if (pttTouching || VoiceForegroundService.isRunning || lastBusy) 80L else 220L)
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
                LiveSpeechStore.triggerPaused("takeover")
            }
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = SayHandTheme.phoneDiveBackgroundDrawable()
            setPadding(dp(18), dp(12), dp(18), dp(18))
        }
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            v.setPadding(bars.left + dp(18), bars.top + dp(12), bars.right + dp(18), bars.bottom + dp(18))
            insets
        }

        // Top PhoneDive header bar
        val topBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(2), dp(2), dp(2), dp(10))
        }
        val logo = BrandIconView(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(26), dp(26)).apply { marginEnd = dp(8) }
        }
        val titleCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        titleCol.addView(TextView(this).apply {
            text = "SayHand"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 20f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
        })
        titleCol.addView(TextView(this).apply {
            text = "v${BuildConfig.VERSION_NAME} · 极速流式"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f)
            setTextColor(SayHandTheme.TEXT_DIM)
        })

        val statusPill = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = SayHandTheme.pillDrawable(SayHandTheme.CARD_GLASS, SayHandTheme.CARD_BORDER, 2)
            setPadding(dp(11), dp(6), dp(12), dp(6))
            elevation = dp(2).toFloat()
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(8) }
            setOnClickListener {
                startActivity(Intent(this@MainActivity, PermissionGuideActivity::class.java))
            }
        }
        statusDot = View(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.EMERALD)
            }
            layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { marginEnd = dp(6) }
        }
        statusText = TextView(this).apply {
            text = "启动中…"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
        }
        statusPill.addView(statusDot)
        statusPill.addView(statusText)

        val gearBtn = TextView(this).apply {
            text = "⚙"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            gravity = Gravity.CENTER
            background = SayHandTheme.pillDrawable(SayHandTheme.CARD_GLASS, SayHandTheme.CARD_BORDER, 2)
            elevation = dp(2).toFloat()
            layoutParams = LinearLayout.LayoutParams(dp(38), dp(38))
            setOnClickListener { startActivity(Intent(this@MainActivity, SettingsActivity::class.java)) }
        }
        topBar.addView(logo)
        topBar.addView(titleCol)
        topBar.addView(statusPill)
        topBar.addView(gearBtn)
        root.addView(topBar)

        // Setup progress card (shown when core permissions are missing)
        setupCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = SayHandTheme.cardDrawable(dp(22).toFloat())
            setPadding(dp(16), dp(14), dp(16), dp(14))
            elevation = dp(4).toFloat()
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(12) }
            visibility = View.GONE
        }
        val setupTop = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        setupTop.addView(TextView(this).apply {
            text = "完成设置"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        val setupGoBtn = TextView(this).apply {
            text = "继续设置 →"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.WHITE)
            background = SayHandTheme.primaryBluePillDrawable()
            setPadding(dp(14), dp(7), dp(14), dp(7))
            setOnClickListener { startActivity(Intent(this@MainActivity, PermissionGuideActivity::class.java)) }
        }
        setupTop.addView(setupGoBtn)
        setupCard.addView(setupTop)
        setupProgressTrack = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(5),
            ).apply { topMargin = dp(10); bottomMargin = dp(8) }
        }
        setupCard.addView(setupProgressTrack)
        setupSubtitle = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.TEXT_MUTED)
        }
        setupCard.addView(setupSubtitle)
        root.addView(setupCard)

        // Luminous central PhoneDive control card
        val centerCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            background = SayHandTheme.cardDrawable(dp(24).toFloat())
            setPadding(dp(18), dp(16), dp(18), dp(20))
            elevation = dp(6).toFloat()
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f,
            )
        }

        // Chips row inside center card
        val chipsRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            )
        }
        modelChip = TextView(this).apply {
            text = "—"
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            setTextColor(SayHandTheme.TEXT_MUTED)
            background = SayHandTheme.pillDrawable(SayHandTheme.TRACK_BG)
            setPadding(dp(11), dp(5), dp(11), dp(5))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(8) }
            setOnClickListener { startActivity(Intent(this@MainActivity, SettingsActivity::class.java)) }
        }
        engineChip = TextView(this).apply {
            text = "极速流式识别"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            setTextColor(SayHandTheme.PRIMARY_BLUE)
            background = SayHandTheme.pillDrawable(SayHandTheme.INFO_BG, SayHandTheme.INFO_BORDER, 1)
            setPadding(dp(11), dp(5), dp(11), dp(5))
        }
        chipsRow.addView(modelChip)
        chipsRow.addView(engineChip)
        centerCard.addView(chipsRow)

        // Real-time live speech bar (shows words immediately as you speak)
        liveSpeechBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = SayHandTheme.roundedRect(Color.parseColor("#F0F6FF"), dp(16).toFloat(), SayHandTheme.INFO_BORDER, 2)
            setPadding(dp(14), dp(9), dp(14), dp(9))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(16) }
            visibility = View.INVISIBLE
        }
        liveSpeechDot = View(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.FAIL)
            }
            layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { marginEnd = dp(8) }
        }
        liveSpeechCheck = TextView(this).apply {
            text = "✓"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.EMERALD)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(6) }
            visibility = View.GONE
        }
        liveSpeechText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        liveSpeechBar.addView(liveSpeechDot)
        liveSpeechBar.addView(liveSpeechCheck)
        liveSpeechBar.addView(liveSpeechText)
        centerCard.addView(liveSpeechBar)

        val orbStage = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f,
            )
        }
        heroTitle = TextView(this).apply {
            text = "按住说话，即时上屏"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 19f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            gravity = Gravity.CENTER
        }
        heroHint = TextView(this).apply {
            text = "说完秒执行 · 顶部实时显示识别文字"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.TEXT_DIM)
            gravity = Gravity.CENTER
            setPadding(0, dp(4), 0, dp(18))
        }
        val orbContainer = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(188), dp(188))
        }
        orbRing = OrbRingView(this)
        orbCore = FrameLayout(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.ORB_IDLE)
                setStroke(dp(3), SayHandTheme.PRIMARY_BLUE)
            }
            layoutParams = FrameLayout.LayoutParams(dp(136), dp(136), Gravity.CENTER)
            elevation = dp(8).toFloat()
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
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 21f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.PRIMARY_BLUE)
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
            ellipsize = TextUtils.TruncateAt.END
            setPadding(dp(12), dp(14), dp(12), 0)
            visibility = View.GONE
        }
        errorText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(SayHandTheme.FAIL)
            gravity = Gravity.CENTER
            maxLines = 3
            setPadding(dp(12), dp(8), dp(12), 0)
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
            isAllCaps = false
            setTextColor(Color.WHITE)
            background = SayHandTheme.primaryBluePillDrawable()
            setPadding(dp(20), dp(8), dp(20), dp(8))
            setOnClickListener {
                SayHandCore.nativeSendConfirm(true)
                SubtitleStore.clear()
            }
        }
        val noBtn = Button(this).apply {
            text = "拒绝"
            isAllCaps = false
            setTextColor(SayHandTheme.FAIL)
            background = SayHandTheme.pillDrawable(SayHandTheme.FAIL_BG, SayHandTheme.FAIL_BORDER, 1)
            setPadding(dp(20), dp(8), dp(20), dp(8))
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
            isAllCaps = false
            setTextColor(Color.WHITE)
            background = SayHandTheme.pillDrawable(SayHandTheme.EMERALD)
            setPadding(dp(22), dp(8), dp(22), dp(8))
            visibility = View.GONE
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(12) }
            setOnClickListener {
                SayHandCore.nativeSendStop()
                LiveSpeechStore.triggerPaused("manual_stop")
                SubtitleStore.clear()
            }
        }

        orbStage.addView(heroTitle)
        orbStage.addView(heroHint)
        orbStage.addView(orbContainer)
        orbStage.addView(replyText)
        orbStage.addView(errorText)
        orbStage.addView(confirmRow)
        orbStage.addView(stopBtn)
        centerCard.addView(orbStage)
        root.addView(centerCard)

        // Bottom PhoneDive pill control bar
        val bottomTrack = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = SayHandTheme.cardDrawable(dp(999).toFloat())
            setPadding(dp(6), dp(6), dp(6), dp(6))
            elevation = dp(4).toFloat()
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(12) }
        }
        val textCmdBtn = makeBottomPill("输入指令", active = false) { promptTextCommand() }
        ballToggleBtn = makeBottomPill("悬浮胶囊", active = true) { toggleFloatingBall() }
        openMicToggleBtn = makeBottomPill("常开语音", active = false) { toggleOpenMic() }
        bottomTrack.addView(textCmdBtn, LinearLayout.LayoutParams(0, dp(42), 1f).apply { marginEnd = dp(6) })
        bottomTrack.addView(ballToggleBtn, LinearLayout.LayoutParams(0, dp(42), 1f).apply { marginEnd = dp(6) })
        bottomTrack.addView(openMicToggleBtn, LinearLayout.LayoutParams(0, dp(42), 1f))
        root.addView(bottomTrack)
    }

    private fun makeBottomPill(label: String, active: Boolean, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(if (active) Color.WHITE else SayHandTheme.TEXT_PRIMARY)
        background = if (active) SayHandTheme.primaryBluePillDrawable() else SayHandTheme.pillDrawable(SayHandTheme.TRACK_BG)
        setOnClickListener { onClick() }
    }

    private fun renderLiveSpeech(snap: LiveSpeechStore.Snapshot) {
        engineChip.text = if (snap.engineMode == LiveSpeechStore.ENGINE_CLOUD_ASR) "云端转写" else VoiceForegroundService.activeEngineLabel
        if (snap.isSpeechVisible) {
            liveSpeechBar.visibility = View.VISIBLE
            liveSpeechText.text = snap.partialText
            if (snap.isFinalConfirmed) {
                liveSpeechDot.visibility = View.GONE
                liveSpeechCheck.visibility = View.VISIBLE
            } else {
                liveSpeechDot.visibility = View.VISIBLE
                liveSpeechCheck.visibility = View.GONE
            }
        } else {
            liveSpeechBar.visibility = View.INVISIBLE
        }
    }

    private fun promptTextCommand() {
        val input = EditText(this).apply {
            hint = "例如：打开高德地图搜附近医院"
            setSingleLine(false)
            maxLines = 3
        }
        AlertDialog.Builder(this)
            .setTitle("输入指令")
            .setView(input)
            .setPositiveButton("发送") { _, _ ->
                val txt = input.text?.toString()?.trim().orEmpty()
                if (txt.isNotEmpty()) {
                    SubtitleStore.clear()
                    LiveSpeechStore.onFinal(txt)
                    if (Settings.canDrawOverlays(this) && !FloatingBallService.isRunning) {
                        FloatingBallService.start(this)
                    }
                    if (!AppLauncher.tryHandleLocalFastCommand(this, txt) && SayHandCore.isLoaded) {
                        SayHandCore.nativeSendText(txt)
                    }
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
        LiveSpeechStore.addListener(speechListener)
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
        LiveSpeechStore.removeListener(speechListener)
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
        val micOk = SayHandCore.hasRecordAudioPermission(this)
        val overlayOk = Settings.canDrawOverlays(this)
        val a11yOk = SayHandAccessibilityService.statusString(this) == SayHandAccessibilityService.STATUS_ENABLED
        val batteryOk = KeepAliveHelper.isIgnoringBatteryOptimizations(this)
        val doneList = listOf(micOk, overlayOk, a11yOk, batteryOk)
        val doneCount = doneList.count { it }
        if (doneCount == 4) {
            setupCard.visibility = View.GONE
        } else {
            setupCard.visibility = View.VISIBLE
            setupSubtitle.text = "第 ${doneCount + 1} 步，共 4 步 · 完成后即可免动手语音控屏"
            setupProgressTrack.removeAllViews()
            doneList.forEachIndexed { idx, ok ->
                val seg = View(this).apply {
                    background = SayHandTheme.roundedRect(
                        when {
                            ok -> SayHandTheme.EMERALD
                            idx == doneList.indexOfFirst { !it } -> SayHandTheme.PRIMARY_BLUE
                            else -> Color.parseColor("#DCE4EE")
                        },
                        dp(99).toFloat(),
                    )
                    layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, 1f).apply {
                        if (idx < 3) marginEnd = dp(6)
                    }
                }
                setupProgressTrack.addView(seg)
            }
        }

        val ballOn = FloatingBallService.isRunning
        ballToggleBtn.text = if (ballOn) "关闭胶囊" else "悬浮胶囊"
        ballToggleBtn.setTextColor(if (ballOn) Color.WHITE else SayHandTheme.TEXT_PRIMARY)
        ballToggleBtn.background = if (ballOn) SayHandTheme.primaryBluePillDrawable() else SayHandTheme.pillDrawable(SayHandTheme.TRACK_BG)

        val openMicOn = VoiceForegroundService.isRunning && VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC
        openMicToggleBtn.text = if (openMicOn) "停止常开" else "常开语音"
        openMicToggleBtn.setTextColor(if (openMicOn) Color.WHITE else SayHandTheme.TEXT_PRIMARY)
        openMicToggleBtn.background = if (openMicOn) SayHandTheme.pillDrawable(SayHandTheme.AMBER) else SayHandTheme.pillDrawable(SayHandTheme.TRACK_BG)

        val st = if (SayHandCore.isLoaded) {
            try { JSONObject(SayHandCore.nativeAgentStatus()) } catch (_: Throwable) { JSONObject() }
        } else {
            JSONObject()
        }
        val engine = st.optString("engine", "off")
        val phase = st.optString("phase", "idle")
        val barStop = st.optBoolean("bar_stop", false)
        val actionLabel = st.optString("action_label", "").ifBlank { st.optString("bar_text", "") }
        val question = st.optString("question", "").takeUnless { it == "null" }.orEmpty()
        val reply = st.optString("reply_text", "")
        val trouble = st.optString("trouble_text", "")
        val engineText = st.optString("engine_text", "")
        lastLiveMode = st.optBoolean("live", false) || openMicOn
        lastBusy = barStop || question.isNotEmpty() || phase == "acting" || phase == "thinking"

        modelChip.text = if (SayHandCore.isLoaded) SayHandCore.nativeModelSummary() else "未加载"
        heroHint.text = HotkeyPrefs.heroHint(this)

        val dotColor: Int
        statusText.text = when {
            !SayHandCore.isLoaded -> { dotColor = SayHandTheme.FAIL; "未加载" }
            pttTouching || LiveSpeechStore.snapshot().isListening -> { dotColor = SayHandTheme.FAIL; "聆听中" }
            phase == "acting" -> { dotColor = SayHandTheme.EMERALD; "执行中" }
            phase == "thinking" || barStop -> { dotColor = SayHandTheme.AMBER; "思考中" }
            doneCount < 4 -> { dotColor = SayHandTheme.FAIL; "待设置" }
            engine == "trouble" -> { dotColor = SayHandTheme.FAIL; "需检查" }
            engine == "starting" -> { dotColor = SayHandTheme.AMBER; "连接中" }
            engine == "on" -> { dotColor = SayHandTheme.EMERALD; "已就绪" }
            else -> { dotColor = SayHandTheme.AMBER; "待连接" }
        }
        (statusDot.background as? GradientDrawable)?.setColor(dotColor)

        val orbStroke: Int
        val orbBg: Int
        when {
            pttTouching || LiveSpeechStore.snapshot().isListening -> { orbBg = SayHandTheme.ORB_REC; orbStroke = SayHandTheme.FAIL }
            phase == "acting" -> { orbBg = SayHandTheme.ACCENT_BG; orbStroke = SayHandTheme.EMERALD }
            phase == "thinking" || barStop -> { orbBg = SayHandTheme.ORB_OPEN; orbStroke = SayHandTheme.AMBER }
            else -> { orbBg = SayHandTheme.ORB_IDLE; orbStroke = SayHandTheme.PRIMARY_BLUE }
        }
        (orbCore.background as? GradientDrawable)?.apply {
            setColor(orbBg)
            setStroke(dp(3), orbStroke)
        }
        orbLabel.setTextColor(orbStroke)
        orbLabel.text = when {
            pttTouching -> "松开"
            phase == "acting" -> "执行"
            phase == "thinking" -> "思考"
            else -> "按住"
        }
        orbSubLabel.text = when {
            pttTouching -> "执行"
            phase == "acting" -> actionLabel.take(6).ifBlank { "中" }
            phase == "thinking" -> "中…"
            else -> "说话"
        }
        orbRing.level = LiveSpeechStore.snapshot().rmsLevel.coerceAtLeast(
            if (VoiceForegroundService.isRunning) VoiceForegroundService.lastLevel else 0f,
        )
        orbRing.ringColor = orbStroke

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
        stopBtn.visibility = if (barStop || phase == "acting" || phase == "thinking") View.VISIBLE else View.GONE
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    /** Subtle PhoneDive-style paper-plane glyph badge. */
    private class BrandIconView(context: android.content.Context) : View(context) {
        private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.parseColor("#E6F1FF") }
        private val bluePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = SayHandTheme.PRIMARY_BLUE }
        private val orangePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = SayHandTheme.ORANGE_CALLOUT }
        private val p1 = Path()
        private val p2 = Path()

        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            canvas.drawCircle(w / 2f, h / 2f, minOf(w, h) / 2f, bgPaint)
            p1.reset()
            p1.moveTo(w * 0.18f, h * 0.48f)
            p1.lineTo(w * 0.80f, h * 0.24f)
            p1.lineTo(w * 0.56f, h * 0.78f)
            p1.lineTo(w * 0.45f, h * 0.56f)
            p1.close()
            canvas.drawPath(p1, bluePaint)
            p2.reset()
            p2.moveTo(w * 0.45f, h * 0.56f)
            p2.lineTo(w * 0.80f, h * 0.24f)
            p2.lineTo(w * 0.56f, h * 0.78f)
            p2.close()
            canvas.drawPath(p2, orangePaint)
        }
    }

    private class OrbRingView(context: android.content.Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = 7f
        }
        var ringColor: Int = SayHandTheme.PRIMARY_BLUE
        var level: Float = 0f
            set(value) {
                field = value.coerceIn(0f, 1f)
                invalidate()
            }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            if (level <= 0.02f) return
            val cx = width / 2f
            val cy = height / 2f
            val baseR = minOf(width, height) * 0.37f
            val r = baseR + level * (minOf(width, height) * 0.12f)
            paint.color = Color.argb(
                (65 + (level * 130).toInt()).coerceIn(0, 210),
                Color.red(ringColor),
                Color.green(ringColor),
                Color.blue(ringColor),
            )
            canvas.drawCircle(cx, cy, r, paint)
        }
    }
}
