package com.ufomaker.sayhand

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.media.projection.MediaProjectionManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.sqrt

class MainActivity : Activity() {

    private lateinit var contentColumn: LinearLayout
    private val uiHandler = Handler(Looper.getMainLooper())

    // Lightweight live references updated by ticker without rebuilding the whole ScrollView
    private var voiceStatePill: TextView? = null
    private var voiceLevelBar: LevelBarView? = null
    private var voiceMetaLine: TextView? = null
    private var voiceTranscriptView: TextView? = null
    private var voiceErrorView: TextView? = null
    private var voicePttBtn: Button? = null
    private var voiceOpenMicBtn: Button? = null
    private var micRowBadge: TextView? = null
    private var micRowSubtitle: TextView? = null
    private var isResumed = false
    private var pttTouching = false
    private var pttToken: Long = 0L
    private var openMicDispatching = false
    private var pendingRender = false
    private var lastVoiceState = "idle"
    private var noticeMessage: String = ""
    private var noticeIsError: Boolean = false

    private val voiceStateListener: () -> Unit = {
        runOnUiThread {
            if (!isFinishing && !isDestroyed) {
                // Never rebuild the view tree on voice service transitions:
                // removeAllViews() detaches the pressed PTT button and dispatches ACTION_CANCEL immediately.
                if (VoiceForegroundService.isRunning || VoiceForegroundService.lastError.isNotEmpty()) {
                    openMicDispatching = false
                }
                updateVoiceViewsOnly()
                scheduleVoiceTickerIfNeeded()
            }
        }
    }

    private val stateListener: () -> Unit = {
        runOnUiThread {
            if (!isFinishing && !isDestroyed) {
                if (pttTouching) {
                    pendingRender = true
                    updateVoiceViewsOnly()
                } else {
                    renderDiagnostics()
                }
            }
        }
    }

    private val voiceTicker = object : Runnable {
        override fun run() {
            if (!isResumed || isFinishing || isDestroyed) return
            updateVoiceViewsOnly()
            if (pttTouching || VoiceForegroundService.isRunning || openMicDispatching || lastVoiceState == "transcribing" || lastVoiceState == "connecting") {
                uiHandler.postDelayed(this, 100L)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)

        val root = ScrollView(this).apply {
            setBackgroundColor(COLOR_BG)
            isFillViewport = true
        }

        contentColumn = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            val padH = dp(18)
            val padV = dp(20)
            setPadding(padH, padV, padH, padV)
        }

        root.addView(contentColumn)
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }

        SayHandAccessibilityService.onStateChanged = stateListener
        ScreenCaptureService.onStateChanged = stateListener
        FloatingBallService.onStateChanged = stateListener
        VoiceForegroundService.onStateChanged = voiceStateListener

        renderDiagnostics()
    }

    override fun onResume() {
        super.onResume()
        isResumed = true
        renderDiagnostics()
        scheduleVoiceTickerIfNeeded()
    }

    override fun onPause() {
        isResumed = false
        if (pttTouching) {
            val tok = pttToken
            pttTouching = false
            pttToken = 0L
            VoiceForegroundService.stopPtt(this, tok)
        }
        uiHandler.removeCallbacks(voiceTicker)
        super.onPause()
    }

    override fun onDestroy() {
        uiHandler.removeCallbacks(voiceTicker)
        if (pttTouching) {
            val tok = pttToken
            pttTouching = false
            pttToken = 0L
            VoiceForegroundService.stopPtt(this, tok)
        }
        if (SayHandAccessibilityService.onStateChanged === stateListener) {
            SayHandAccessibilityService.onStateChanged = null
        }
        if (ScreenCaptureService.onStateChanged === stateListener) {
            ScreenCaptureService.onStateChanged = null
        }
        if (FloatingBallService.onStateChanged === stateListener) {
            FloatingBallService.onStateChanged = null
        }
        if (VoiceForegroundService.onStateChanged === voiceStateListener) {
            VoiceForegroundService.onStateChanged = null
        }
        super.onDestroy()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        val granted = grantResults.isNotEmpty() &&
            grantResults[0] == android.content.pm.PackageManager.PERMISSION_GRANTED
        when (requestCode) {
            REQ_RECORD_AUDIO -> {
                if (granted) {
                    setNotice("已授予麦克风权限，可以使用按住说话与常开语音", isError = false)
                } else {
                    val permanentlyDenied = !shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)
                    val msg = if (permanentlyDenied) {
                        "麦克风权限被拒绝（不再询问），请点击「权限引导」→「打开应用信息」手动开启"
                    } else {
                        "麦克风权限未授予，无法使用按住说话与常开语音"
                    }
                    setNotice(msg, isError = true)
                }
            }
            REQ_POST_NOTIFICATIONS -> {
                if (granted) {
                    setNotice("已授予通知权限，前台服务状态栏与停止按钮可正常显示", isError = false)
                } else {
                    val permanentlyDenied = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                        !shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS)
                    val msg = if (permanentlyDenied) {
                        "通知权限被拒绝（不再询问），请在应用信息页开启以显示录屏/语音常驻通知"
                    } else {
                        "通知权限未授予，前台服务通知可能无法显示"
                    }
                    setNotice(msg, isError = true)
                }
            }
        }
        SayHandCore.syncRuntimeState(this)
        renderDiagnostics()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_MEDIA_PROJECTION) {
            if (resultCode == RESULT_OK && data != null) {
                val ok = ScreenCaptureService.start(this, resultCode, data)
                if (ok) {
                    setNotice("已发起屏幕采集前台服务，等待首帧写入", isError = false)
                } else {
                    setNotice(ScreenCaptureService.lastError.ifEmpty { "屏幕采集启动失败" }, isError = true)
                }
            } else {
                setNotice("已取消屏幕采集授权（未启动录屏）", isError = true)
            }
            renderDiagnostics()
        }
    }

    private fun setNotice(msg: String, isError: Boolean) {
        noticeMessage = msg
        noticeIsError = isError
    }

    private fun requestMediaProjection() {
        try {
            val mpm = getSystemService(MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
            @Suppress("DEPRECATION")
            startActivityForResult(mpm.createScreenCaptureIntent(), REQ_MEDIA_PROJECTION)
        } catch (t: Throwable) {
            setNotice("无法拉起系统录屏授权弹窗：${t.javaClass.simpleName}: ${t.message}", isError = true)
            renderDiagnostics()
        }
    }

    private fun scheduleVoiceTickerIfNeeded() {
        uiHandler.removeCallbacks(voiceTicker)
        if (isResumed && (pttTouching || VoiceForegroundService.isRunning || openMicDispatching || lastVoiceState == "transcribing" || lastVoiceState == "connecting")) {
            uiHandler.postDelayed(voiceTicker, 100L)
        }
    }

    private fun renderDiagnostics() {
        contentColumn.removeAllViews()
        micRowBadge = null
        micRowSubtitle = null

        // Header
        val headerRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val title = TextView(this).apply {
            text = "SayHand"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 28f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        val settingsTopBtn = Button(this).apply {
            text = "设置"
            isAllCaps = false
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            minWidth = dp(58)
            minimumWidth = dp(58)
            minHeight = dp(32)
            minimumHeight = dp(32)
            setPadding(dp(10), dp(4), dp(10), dp(4))
            background = GradientDrawable().apply {
                setColor(COLOR_CHIP_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(99).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(8) }
            setOnClickListener { startActivity(Intent(this@MainActivity, SettingsActivity::class.java)) }
        }
        val milestoneBadge = pill("v${BuildConfig.VERSION_NAME} · A4", COLOR_ACCENT_BG, COLOR_ACCENT_TEXT)
        headerRow.addView(title)
        headerRow.addView(settingsTopBtn)
        headerRow.addView(milestoneBadge)
        contentColumn.addView(headerRow)

        val subtitle = TextView(this).apply {
            text = "Android v${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE}) · ${BuildConfig.APPLICATION_ID}"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(0, dp(4), 0, dp(12))
        }
        contentColumn.addView(subtitle)

        if (noticeMessage.isNotEmpty()) {
            val banner = TextView(this).apply {
                text = noticeMessage
                setTextColor(if (noticeIsError) COLOR_FAIL_TEXT else COLOR_PASS_TEXT)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                setLineSpacing(dp(2).toFloat(), 1f)
                setPadding(dp(12), dp(9), dp(12), dp(9))
                background = GradientDrawable().apply {
                    setColor(if (noticeIsError) COLOR_FAIL_BG else COLOR_PASS_BG)
                    setStroke(dp(1), if (noticeIsError) COLOR_FAIL_TEXT else COLOR_PASS_TEXT)
                    cornerRadius = dp(10).toFloat()
                }
                setOnClickListener {
                    noticeMessage = ""
                    renderDiagnostics()
                }
            }
            contentColumn.addView(banner)
            contentColumn.addView(spacer(10))
        }

        // Core initialization & live status sync
        var coreInfoJson: JSONObject? = null
        var selfCheckJson: JSONObject? = null
        var runtimeErr: String? = null

        if (SayHandCore.isLoaded) {
            try {
                val initRaw = SayHandCore.nativeInit(filesDir.absolutePath)
                coreInfoJson = JSONObject(initRaw)
                SayHandCore.syncRuntimeState(this)
                val checkRaw = SayHandCore.nativeSelfCheck()
                selfCheckJson = JSONObject(checkRaw)
            } catch (t: Throwable) {
                runtimeErr = "${t.javaClass.simpleName}: ${t.message}"
            }
        }

        val coreVersion = coreInfoJson?.optString("core_version").takeUnless { it.isNullOrBlank() } ?: "未知"
        val coreArch = coreInfoJson?.optString("target_arch").takeUnless { it.isNullOrBlank() } ?: "未知"
        val coreOs = coreInfoJson?.optString("target_os").takeUnless { it.isNullOrBlank() } ?: "未知"
        val tlsBackend = coreInfoJson?.optString("tls_backend").takeUnless { it.isNullOrBlank() } ?: "未知"

        // Card 1: A2 Voice status & live level meter
        contentColumn.addView(buildVoiceCard(selfCheckJson?.optJSONObject("settings")))
        contentColumn.addView(spacer(14))

        // Card 1.5: A3 Account, Keystore & Quota summary
        contentColumn.addView(
            buildAccountQuotaCard(
                selfCheckJson?.optJSONObject("settings"),
                selfCheckJson?.optJSONObject("account"),
                selfCheckJson?.optJSONObject("quota"),
            )
        )
        contentColumn.addView(spacer(14))

        // Card 2: A1/A2 Permissions & Services status
        val permCard = card()
        val permHeader = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        permHeader.addView(sectionTitle("权限与手脚").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        val a11yStatus = SayHandAccessibilityService.statusString(this)
        val canOverlay = Settings.canDrawOverlays(this)
        val ballRunning = FloatingBallService.isRunning
        val capturing = ScreenCaptureService.isCapturing
        val hasMic = SayHandCore.hasRecordAudioPermission(this)
        val hasNotif = SayHandCore.hasNotificationsPermission(this)
        val batteryExempt = KeepAliveHelper.isIgnoringBatteryOptimizations(this)
        val readyCount = listOf(
            a11yStatus == SayHandAccessibilityService.STATUS_ENABLED,
            capturing || ScreenCaptureService.hasFrames,
            canOverlay,
            hasMic,
            hasNotif,
            batteryExempt,
        ).count { it }
        permHeader.addView(
            pill(
                "就绪 $readyCount/6",
                if (readyCount == 6) COLOR_PASS_BG else COLOR_PENDING_BG,
                if (readyCount == 6) COLOR_PASS_TEXT else COLOR_PENDING_TEXT,
            )
        )
        permCard.addView(permHeader)
        permCard.addView(spacer(8))

        val a11yErr = SayHandAccessibilityService.lastError
        val a11ySub = if (a11yErr.isNotEmpty()) {
            "点击 / 滑动 / 长按 / 输入 · 异常：$a11yErr"
        } else {
            "点击 / 滑动 / 长按 / ACTION_SET_TEXT"
        }
        permCard.addView(
            permissionRow(
                title = "无障碍服务",
                subtitle = a11ySub,
                badgeText = SayHandAccessibilityService.displayLabel(a11yStatus),
                badgeOk = a11yStatus == SayHandAccessibilityService.STATUS_ENABLED,
                btnLabel = if (a11yStatus == SayHandAccessibilityService.STATUS_ENABLED) "设置" else "去开启",
                onClick = {
                    val res = KeepAliveHelper.openAccessibilitySettings(this)
                    if (!res.first) {
                        setNotice(res.second, isError = true)
                        renderDiagnostics()
                    }
                },
            )
        )
        permCard.addView(divider())

        val mpBaseDetail = when {
            capturing && ScreenCaptureService.hasFrames ->
                "帧缓存 ${ScreenCaptureService.framesCaptured} 帧 · ${ScreenCaptureService.captureWidth}×${ScreenCaptureService.captureHeight}"
            capturing -> "前台采集已启动，等待首帧到达"
            ScreenCaptureService.hasFrames ->
                "已停止 · 已保留 ${ScreenCaptureService.framesCaptured} 帧"
            else -> "VirtualDisplay → RGBA 转 BGRA 写入 FrameStore"
        }
        val mpDetail = if (ScreenCaptureService.lastError.isNotEmpty()) {
            "$mpBaseDetail\n异常：${ScreenCaptureService.lastError}"
        } else {
            mpBaseDetail
        }
        val mpBadge = when {
            capturing -> "采集中"
            ScreenCaptureService.hasFrames -> "已有帧"
            ScreenCaptureService.lastError.isNotEmpty() -> "异常"
            else -> "未授权"
        }
        permCard.addView(
            permissionRow(
                title = "屏幕采集 (MediaProjection)",
                subtitle = mpDetail,
                badgeText = mpBadge,
                badgeOk = capturing || ScreenCaptureService.hasFrames,
                btnLabel = if (capturing) "停止" else "授权采集",
                onClick = {
                    if (capturing) {
                        val ok = ScreenCaptureService.stop(this)
                        setNotice(
                            if (ok) "已停止屏幕采集" else ScreenCaptureService.lastError.ifEmpty { "停止屏幕采集失败" },
                            isError = !ok,
                        )
                        renderDiagnostics()
                    } else {
                        requestMediaProjection()
                    }
                },
            )
        )
        permCard.addView(divider())

        val ovBadge = when {
            ballRunning -> "运行中"
            FloatingBallService.lastError.isNotEmpty() -> "异常"
            canOverlay -> "已授权"
            else -> "未授权"
        }
        val ovBaseDetail = when {
            ballRunning -> "悬浮球运行中（拖动 / 短按展开 / 长按说话）"
            canOverlay -> "权限已授予，点击右侧启动悬浮小球"
            else -> "TYPE_APPLICATION_OVERLAY 悬浮小球权限"
        }
        val ovDetail = if (FloatingBallService.lastError.isNotEmpty()) {
            "$ovBaseDetail\n异常：${FloatingBallService.lastError}"
        } else {
            ovBaseDetail
        }
        val ovBtn = when {
            ballRunning -> "关闭球"
            canOverlay -> "开悬浮球"
            else -> "去授权"
        }
        permCard.addView(
            permissionRow(
                title = "悬浮窗权限 / 悬浮球",
                subtitle = ovDetail,
                badgeText = ovBadge,
                badgeOk = canOverlay,
                btnLabel = ovBtn,
                onClick = {
                    when {
                        ballRunning -> {
                            val ok = FloatingBallService.stop(this)
                            if (!ok) setNotice(FloatingBallService.lastError, isError = true)
                        }
                        canOverlay -> {
                            val ok = FloatingBallService.start(this)
                            setNotice(
                                if (ok) "已启动悬浮球" else FloatingBallService.lastError,
                                isError = !ok,
                            )
                        }
                        else -> {
                            val res = KeepAliveHelper.openOverlaySettings(this)
                            if (!res.first) setNotice(res.second, isError = true)
                        }
                    }
                    renderDiagnostics()
                },
            )
        )
        permCard.addView(divider())

        permCard.addView(
            permissionRow(
                title = "麦克风权限 (RECORD_AUDIO)",
                subtitle = if (VoiceForegroundService.isRunning) {
                    "前台服务运行中 · ${VoiceForegroundService.activeSampleRate} Hz"
                } else {
                    "AudioRecord 16k/48k · microphone 前台服务保活"
                },
                badgeText = when {
                    VoiceForegroundService.isRunning -> "采集中"
                    hasMic -> "已授权"
                    else -> "未授权"
                },
                badgeOk = hasMic,
                btnLabel = if (hasMic) "已授权" else "授权",
                onClick = {
                    if (!hasMic) {
                        requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQ_RECORD_AUDIO)
                    } else {
                        startActivity(Intent(this, PermissionGuideActivity::class.java))
                    }
                },
                onViewsCreated = { badge, sub ->
                    micRowBadge = badge
                    micRowSubtitle = sub
                },
            )
        )
        permCard.addView(divider())

        permCard.addView(
            permissionRow(
                title = "通知权限 (POST_NOTIFICATIONS)",
                subtitle = "显示录屏与麦克风前台保活状态条（含停止按钮）",
                badgeText = if (hasNotif) "已授权" else "未授权",
                badgeOk = hasNotif,
                btnLabel = if (hasNotif) "通知设置" else "授权",
                onClick = {
                    if (!hasNotif && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_POST_NOTIFICATIONS)
                    } else {
                        val res = KeepAliveHelper.openNotificationSettings(this)
                        if (!res.first) {
                            setNotice(res.second, isError = true)
                            renderDiagnostics()
                        }
                    }
                },
            )
        )
        permCard.addView(divider())

        permCard.addView(
            permissionRow(
                title = "电池优化与后台保活",
                subtitle = if (batteryExempt) {
                    "已加入白名单 · 澎湃 OS 建议同时开启自启动并锁定后台"
                } else {
                    "建议设为「无限制」并开启自启动，防后台杀语音/悬浮球"
                },
                badgeText = if (batteryExempt) "白名单" else "受限制",
                badgeOk = batteryExempt,
                btnLabel = if (batteryExempt) "保活设置" else "加白名单",
                onClick = {
                    val res = if (batteryExempt) {
                        KeepAliveHelper.openHyperOsAutoStart(this)
                    } else {
                        KeepAliveHelper.openBatteryOptimizationWhitelist(this)
                    }
                    setNotice(res.second, isError = !res.first)
                    renderDiagnostics()
                },
            )
        )
        permCard.addView(spacer(10))

        val guideBtn = Button(this).apply {
            text = "打开权限与保活引导页"
            isAllCaps = false
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            background = GradientDrawable().apply {
                setColor(COLOR_CHIP_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
            setPadding(dp(12), dp(10), dp(12), dp(10))
            setOnClickListener {
                startActivity(Intent(this@MainActivity, PermissionGuideActivity::class.java))
            }
        }
        permCard.addView(
            guideBtn,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT),
        )

        contentColumn.addView(permCard)
        contentColumn.addView(spacer(14))

        // Card 3: Version & core library status
        val statusCard = card()
        val statusTitleRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        statusTitleRow.addView(sectionTitle("核心库与版本").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        val loadOk = SayHandCore.isLoaded && runtimeErr == null
        statusTitleRow.addView(
            if (loadOk) pill("核心已加载", COLOR_PASS_BG, COLOR_PASS_TEXT)
            else pill("加载失败", COLOR_FAIL_BG, COLOR_FAIL_TEXT)
        )
        statusCard.addView(statusTitleRow)
        statusCard.addView(spacer(10))

        statusCard.addView(kvRow("App 版本", "${BuildConfig.VERSION_NAME} (code ${BuildConfig.VERSION_CODE})"))
        statusCard.addView(kvRow("包名", BuildConfig.APPLICATION_ID))
        statusCard.addView(kvRow("Rust 核心版本", if (loadOk) "v$coreVersion (sayhand)" else "未加载"))
        statusCard.addView(kvRow("目标架构 / TLS", if (loadOk) "$coreOs / $coreArch · $tlsBackend" else "-"))
        statusCard.addView(kvRow("运行设备", "Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT}) · ${Build.SUPPORTED_ABIS.joinToString()}"))

        if (!SayHandCore.isLoaded) {
            val err = SayHandCore.loadError
            statusCard.addView(spacer(8))
            statusCard.addView(monoNote("libsayhand.so 加载失败：\n${err?.javaClass?.simpleName}: ${err?.message}", COLOR_FAIL_TEXT))
        } else if (runtimeErr != null) {
            statusCard.addView(spacer(8))
            statusCard.addView(monoNote("JNI 调用异常：\n$runtimeErr", COLOR_FAIL_TEXT))
        } else if (SayHandCore.lastSyncError.isNotEmpty()) {
            statusCard.addView(spacer(8))
            statusCard.addView(monoNote("状态同步异常：\n${SayHandCore.lastSyncError}", COLOR_STUB_TEXT))
        }

        contentColumn.addView(statusCard)
        contentColumn.addView(spacer(14))

        // Card 4: Self-check results
        val checkCard = card()
        val summary = selfCheckJson?.optJSONObject("summary")
        val pass = summary?.optInt("pass") ?: 0
        val pending = summary?.optInt("pending") ?: 0
        val stub = summary?.optInt("stub") ?: 0
        val fail = summary?.optInt("fail") ?: 0
        val overallOk = selfCheckJson?.optBoolean("ok", false) == true

        val checkHeader = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        checkHeader.addView(sectionTitle("核心自检结果").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        if (selfCheckJson != null) {
            val badgeText = if (overallOk) {
                if (pending > 0) "PASS $pass · WAIT $pending · STUB $stub"
                else "PASS $pass · STUB $stub"
            } else {
                "FAIL $fail · PASS $pass"
            }
            checkHeader.addView(
                pill(
                    badgeText,
                    if (overallOk) COLOR_PASS_BG else COLOR_FAIL_BG,
                    if (overallOk) COLOR_PASS_TEXT else COLOR_FAIL_TEXT,
                )
            )
        }
        checkCard.addView(checkHeader)
        checkCard.addView(spacer(10))

        val checks: JSONArray? = selfCheckJson?.optJSONArray("checks")
        if (checks == null || checks.length() == 0) {
            checkCard.addView(
                TextView(this).apply {
                    text = "无法执行 Rust 核心自检，请先确认 libsayhand.so 已正确打包为 arm64-v8a。"
                    setTextColor(COLOR_TEXT_MUTED)
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
                }
            )
        } else {
            for (i in 0 until checks.length()) {
                val item = checks.getJSONObject(i)
                val status = item.optString("status")
                val label = item.optString("label")
                val detail = item.optString("detail")
                checkCard.addView(checkRow(label, detail, status))
                if (i < checks.length() - 1) {
                    checkCard.addView(divider())
                }
            }
        }

        contentColumn.addView(checkCard)
        contentColumn.addView(spacer(16))

        // Refresh button
        val refreshBtn = Button(this).apply {
            text = "重新运行核心自检"
            isAllCaps = false
            setTextColor(Color.parseColor("#0B0F14"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            background = GradientDrawable().apply {
                setColor(COLOR_ACCENT_TEXT)
                cornerRadius = dp(12).toFloat()
            }
            setPadding(dp(16), dp(14), dp(16), dp(14))
            setOnClickListener { renderDiagnostics() }
        }
        contentColumn.addView(
            refreshBtn,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT),
        )

        val footnote = TextView(this).apply {
            text = "SayHand Android v${BuildConfig.VERSION_NAME} (A4)：已完成权限与澎湃 OS 保活引导、前景服务通知规范、全链路异常提示、Keystore 密钥加密、ChatGPT OAuth 与额度查询。"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(4), dp(12), dp(4), dp(8))
        }
        contentColumn.addView(footnote)

        updateVoiceViewsOnly()
        scheduleVoiceTickerIfNeeded()
    }

    private fun buildVoiceCard(settingsJson: JSONObject?): View {
        val voiceCard = card()
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        header.addView(sectionTitle("A2 语音与电平").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        val stPill = pill("空闲", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
        voiceStatePill = stPill
        header.addView(stPill)
        voiceCard.addView(header)
        voiceCard.addView(spacer(10))

        val bar = LevelBarView(this)
        voiceLevelBar = bar
        voiceCard.addView(
            bar,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(22)),
        )
        voiceCard.addView(spacer(8))

        val meta = TextView(this).apply {
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
        }
        voiceMetaLine = meta
        voiceCard.addView(meta)

        val provUrl = settingsJson?.optString("provider_url").orEmpty()
        val hasVoiceKey = settingsJson?.optBoolean("has_voice_key", false) == true
        val liveUrl = settingsJson?.optString("live_url", "https://api.openai.com/v1").orEmpty()
        voiceCard.addView(TextView(this).apply {
            text = "主模型：${if (provUrl.isEmpty()) "待填小马网关" else provUrl} · 语音：$liveUrl · Key：${if (hasVoiceKey) "已填" else "未填（仅本地电平）"}"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(0, dp(3), 0, 0)
        })

        voiceCard.addView(spacer(8))

        val transcriptBox = TextView(this).apply {
            text = "转写/实时字幕：暂无"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(10), dp(8), dp(10), dp(8))
            background = GradientDrawable().apply {
                setColor(Color.parseColor("#0D131C"))
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(8).toFloat()
            }
        }
        voiceTranscriptView = transcriptBox
        voiceCard.addView(transcriptBox)

        val errView = TextView(this).apply {
            visibility = View.GONE
            setTextColor(COLOR_STUB_TEXT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(10), dp(6), dp(10), dp(6))
            background = GradientDrawable().apply {
                setColor(COLOR_STUB_BG)
                cornerRadius = dp(8).toFloat()
            }
        }
        voiceErrorView = errView
        voiceCard.addView(spacer(10))

        // Voice controls: Hold-to-talk + Always-on toggle + Settings
        val row = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }

        val pttBtn = Button(this).apply {
            text = "按住说话"
            isAllCaps = false
            setTextColor(COLOR_ACCENT_TEXT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            background = GradientDrawable().apply {
                setColor(COLOR_ACCENT_BG)
                setStroke(dp(1), COLOR_ACCENT_TEXT)
                cornerRadius = dp(10).toFloat()
            }
            setPadding(dp(8), dp(10), dp(8), dp(10))
            setOnTouchListener { v, event ->
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        v.parent?.requestDisallowInterceptTouchEvent(true)
                        if (!SayHandCore.hasRecordAudioPermission(this@MainActivity)) {
                            v.parent?.requestDisallowInterceptTouchEvent(false)
                            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQ_RECORD_AUDIO)
                        } else {
                            val token = VoiceForegroundService.startPtt(this@MainActivity)
                            Log.i("SayHandVoice", "MainActivity PTT ACTION_DOWN token=$token prevMode=${VoiceForegroundService.currentMode} prevRunning=${VoiceForegroundService.isRunning}")
                            if (token != 0L) {
                                pttTouching = true
                                pttToken = token
                                v.isPressed = true
                                text = "松开转写"
                                scheduleVoiceTickerIfNeeded()
                            } else {
                                pttTouching = false
                                pttToken = 0L
                                v.isPressed = false
                                text = "按住说话"
                                v.parent?.requestDisallowInterceptTouchEvent(false)
                            }
                            updateVoiceViewsOnly()
                        }
                        true
                    }
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                        v.parent?.requestDisallowInterceptTouchEvent(false)
                        if (pttTouching) {
                            val tok = pttToken
                            pttTouching = false
                            pttToken = 0L
                            v.isPressed = false
                            text = "按住说话"
                            Log.i("SayHandVoice", "MainActivity PTT ${if (event.actionMasked == MotionEvent.ACTION_CANCEL) "ACTION_CANCEL" else "ACTION_UP"} token=$tok")
                            VoiceForegroundService.stopPtt(this@MainActivity, tok)
                        }
                        if (pendingRender) {
                            pendingRender = false
                            renderDiagnostics()
                        } else {
                            updateVoiceViewsOnly()
                            scheduleVoiceTickerIfNeeded()
                        }
                        true
                    }
                    else -> false
                }
            }
        }
        voicePttBtn = pttBtn

        val openBtn = Button(this).apply {
            text = "常开语音"
            isAllCaps = false
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            background = GradientDrawable().apply {
                setColor(COLOR_CHIP_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
            setPadding(dp(8), dp(10), dp(8), dp(10))
            setOnClickListener {
                val runningOpen = VoiceForegroundService.isRunning &&
                    VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC
                if (runningOpen) {
                    openMicDispatching = false
                    VoiceForegroundService.stop(this@MainActivity)
                } else if (!SayHandCore.hasRecordAudioPermission(this@MainActivity)) {
                    openMicDispatching = false
                    requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQ_RECORD_AUDIO)
                } else {
                    openMicDispatching = true
                    val ok = VoiceForegroundService.startOpenMic(this@MainActivity)
                    if (!ok) {
                        openMicDispatching = false
                    }
                }
                scheduleVoiceTickerIfNeeded()
                updateVoiceViewsOnly()
            }
        }
        voiceOpenMicBtn = openBtn

        val cfgBtn = Button(this).apply {
            text = "配置"
            isAllCaps = false
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            background = GradientDrawable().apply {
                setColor(COLOR_CHIP_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
            setPadding(dp(8), dp(10), dp(8), dp(10))
            setOnClickListener { startActivity(Intent(this@MainActivity, SettingsActivity::class.java)) }
        }

        row.addView(pttBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.25f).apply { marginEnd = dp(8) })
        row.addView(openBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.25f).apply { marginEnd = dp(8) })
        row.addView(cfgBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 0.8f))
        voiceCard.addView(row)
        // Place error box below the button row so showing/clearing errors never shifts buttons under the thumb.
        voiceCard.addView(spacer(8))
        voiceCard.addView(errView)
        return voiceCard
    }

    private fun buildAccountQuotaCard(
        settingsJson: JSONObject?,
        accountJson: JSONObject?,
        quotaJson: JSONObject?,
    ): View {
        val acctCard = card()
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        header.addView(sectionTitle("A3 账号与额度").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        val storageMode = settingsJson?.optString("storage", "unknown").orEmpty()
        val hasPlain = settingsJson?.optBoolean("plaintext_keys_on_disk", false) == true
        val ksOk = storageMode == "android_keystore_aes_gcm" && !hasPlain
        header.addView(
            pill(
                if (ksOk) "Keystore 已加密" else "存储待检查",
                if (ksOk) COLOR_PASS_BG else COLOR_FAIL_BG,
                if (ksOk) COLOR_PASS_TEXT else COLOR_FAIL_TEXT,
            )
        )
        acctCard.addView(header)
        acctCard.addView(spacer(8))

        val signedIn = accountJson?.optBoolean("signed_in", false) == true
        val email = accountJson?.optString("email", "").orEmpty()
        val authMode = settingsJson?.optString("auth_mode", "api_key").orEmpty()
        val twice = settingsJson?.optBoolean("twice", false) == true
        val proxy = settingsJson?.optString("proxy", "").orEmpty()
        acctCard.addView(kvRow("认证方式", if (authMode == "chatgpt") "ChatGPT 订阅" else "API Key"))
        acctCard.addView(kvRow("ChatGPT 账号", if (signedIn) (if (email.isEmpty()) "已登录" else email) else "未登录"))
        acctCard.addView(kvRow("双发 / 代理", "twice=${if (twice) "开" else "关"} · ${if (proxy.isEmpty()) "直连/系统" else proxy}"))

        val sourceLabel = quotaJson?.optNonNullString("source_label", "未连接账号").orEmpty()
        val realBal = quotaJson?.optNonNullString("real_balance_text", "无法获取").orEmpty()
        val ballText = quotaJson?.optJSONObject("ball")?.optNonNullString("text", "").orEmpty()
        val acctErr = accountJson?.optNonNullString("error", "").orEmpty()
        val quotaErr = quotaJson?.optNonNullString("last_error", "").orEmpty()
        acctCard.addView(kvRow("官方真实余额", realBal))
        acctCard.addView(kvRow("额度来源", if (ballText.isNotEmpty()) "$sourceLabel ($ballText)" else sourceLabel))
        if (acctErr.isNotEmpty()) {
            acctCard.addView(spacer(4))
            acctCard.addView(monoNote("账号异常：$acctErr", COLOR_FAIL_TEXT))
        }
        if (quotaErr.isNotEmpty()) {
            acctCard.addView(spacer(4))
            acctCard.addView(monoNote("额度异常：$quotaErr", COLOR_STUB_TEXT))
        }

        acctCard.addView(spacer(10))
        val row = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        val refreshQuotaBtn = Button(this).apply {
            text = "刷新额度"
            isAllCaps = false
            setTextColor(COLOR_ACCENT_TEXT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            background = GradientDrawable().apply {
                setColor(COLOR_ACCENT_BG)
                setStroke(dp(1), COLOR_ACCENT_TEXT)
                cornerRadius = dp(10).toFloat()
            }
            setPadding(dp(10), dp(8), dp(10), dp(8))
            setOnClickListener {
                if (!SayHandCore.isLoaded) {
                    setNotice("Rust 核心未加载，无法刷新额度", isError = true)
                    renderDiagnostics()
                    return@setOnClickListener
                }
                try {
                    SayHandCore.nativeRefreshQuota()
                    setNotice("已发起额度刷新，稍候更新状态", isError = false)
                    renderDiagnostics()
                    uiHandler.postDelayed({ if (!isFinishing && !isDestroyed) renderDiagnostics() }, 1200L)
                } catch (t: Throwable) {
                    setNotice("刷新额度异常：${t.javaClass.simpleName}: ${t.message}", isError = true)
                    renderDiagnostics()
                }
            }
        }
        val manageBtn = Button(this).apply {
            text = "账号与设置"
            isAllCaps = false
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            background = GradientDrawable().apply {
                setColor(COLOR_CHIP_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
            setPadding(dp(10), dp(8), dp(10), dp(8))
            setOnClickListener { startActivity(Intent(this@MainActivity, SettingsActivity::class.java)) }
        }
        row.addView(refreshQuotaBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        row.addView(manageBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        acctCard.addView(row)
        return acctCard
    }

    private fun updateVoiceViewsOnly() {
        val pillView = voiceStatePill ?: return
        val barView = voiceLevelBar ?: return
        val metaView = voiceMetaLine ?: return
        val trView = voiceTranscriptView ?: return
        val errView = voiceErrorView ?: return
        val openBtn = voiceOpenMicBtn ?: return

        val vs = if (SayHandCore.isLoaded) {
            try {
                JSONObject(SayHandCore.nativeVoiceStatus())
            } catch (_: Throwable) {
                null
            }
        } else {
            null
        }

        val state = vs?.optString("state", "idle") ?: "idle"
        lastVoiceState = state
        val level = (vs?.optDouble("level", VoiceForegroundService.currentLevel.toDouble()) ?: 0.0).toFloat()
        val db = vs?.optInt("db", -100) ?: -100
        val rate = vs?.optInt("sample_rate", VoiceForegroundService.activeSampleRate) ?: 16000
        val frames = vs?.optLong("frames_in", 0L) ?: 0L
        val chunks = vs?.optLong("chunks_24k", 0L) ?: 0L
        val voiceActive = vs?.optBoolean("voice_active", false) == true
        val pttSecs = vs?.optDouble("ptt_seconds", 0.0) ?: 0.0
        val caption = vs?.optString("live_caption").orEmpty()
        val lastTranscript = vs?.optString("last_transcript").orEmpty()
        val rustErr = vs?.optNonNullString("last_error", "").orEmpty()
        val svcErr = VoiceForegroundService.lastError
        val err = when {
            svcErr.isNotEmpty() -> svcErr
            else -> rustErr
        }

        val (pillLabel, pillBg, pillFg) = when (state) {
            "recording" -> Triple("录音中 ${"%.1f".format(pttSecs)}s", COLOR_FAIL_BG, COLOR_FAIL_TEXT)
            "transcribing" -> Triple("转写中", COLOR_PENDING_BG, COLOR_PENDING_TEXT)
            "connecting" -> Triple("连接 Live", COLOR_PENDING_BG, COLOR_PENDING_TEXT)
            "listening" -> Triple("实时聆听", COLOR_PASS_BG, COLOR_PASS_TEXT)
            "listening_local" -> Triple("本地监听", COLOR_STUB_BG, COLOR_STUB_TEXT)
            "error" -> Triple("异常", COLOR_FAIL_BG, COLOR_FAIL_TEXT)
            else -> Triple("空闲", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
        }
        pillView.text = pillLabel
        pillView.setTextColor(pillFg)
        (pillView.background as? GradientDrawable)?.setColor(pillBg)

        barView.update(level, db, voiceActive)
        metaView.text = "${rate / 1000}kHz · FGS=${if (VoiceForegroundService.isRunning) "ON" else "OFF"} · 帧=$frames · 24k块=$chunks"

        val displayText = when {
            caption.isNotEmpty() -> "实时字幕：$caption"
            lastTranscript.isNotEmpty() -> "最近转写：$lastTranscript"
            else -> "转写/实时字幕：暂无"
        }
        trView.text = displayText

        if (err.isNotEmpty()) {
            errView.text = err
            errView.visibility = View.VISIBLE
        } else {
            errView.visibility = View.GONE
        }

        val openRunning = VoiceForegroundService.isRunning &&
            VoiceForegroundService.currentMode == VoiceForegroundService.MODE_OPEN_MIC
        openBtn.text = when {
            openRunning -> "停止常开"
            openMicDispatching -> "启动中..."
            else -> "常开语音"
        }
        openBtn.setTextColor(if (openRunning) COLOR_FAIL_TEXT else COLOR_TEXT_PRIMARY)
        (openBtn.background as? GradientDrawable)?.apply {
            setColor(if (openRunning) COLOR_FAIL_BG else COLOR_CHIP_BG)
            setStroke(dp(1), if (openRunning) COLOR_FAIL_TEXT else COLOR_BORDER)
        }

        val hasMic = SayHandCore.hasRecordAudioPermission(this)
        micRowBadge?.text = when {
            VoiceForegroundService.isRunning -> "采集中"
            hasMic -> "已授权"
            else -> "未授权"
        }
        micRowSubtitle?.text = if (VoiceForegroundService.isRunning) {
            "前台服务运行中 · ${VoiceForegroundService.activeSampleRate} Hz"
        } else {
            "AudioRecord 16k/48k · microphone 前台服务保活"
        }
        if (!pttTouching) {
            voicePttBtn?.text = "按住说话"
        }
    }

    private fun permissionRow(
        title: String,
        subtitle: String,
        badgeText: String,
        badgeOk: Boolean,
        btnLabel: String,
        onClick: () -> Unit,
        onViewsCreated: ((badge: TextView, subtitleView: TextView) -> Unit)? = null,
    ): View = LinearLayout(this).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(0, dp(10), 0, dp(10))

        val left = LinearLayout(this@MainActivity).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(10)
            }
        }
        val titleRow = LinearLayout(this@MainActivity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        titleRow.addView(TextView(this@MainActivity).apply {
            text = title
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
                marginEnd = dp(8)
            }
        })
        val badgeView = pill(
            badgeText,
            if (badgeOk) COLOR_PASS_BG else COLOR_PENDING_BG,
            if (badgeOk) COLOR_PASS_TEXT else COLOR_PENDING_TEXT,
        )
        titleRow.addView(badgeView)
        left.addView(titleRow)
        val subtitleView = TextView(this@MainActivity).apply {
            text = subtitle
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(3), 0, 0)
        }
        left.addView(subtitleView)
        onViewsCreated?.invoke(badgeView, subtitleView)

        val btn = Button(this@MainActivity).apply {
            text = btnLabel
            isAllCaps = false
            setTextColor(COLOR_ACCENT_TEXT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            minWidth = dp(76)
            minimumWidth = dp(76)
            minHeight = dp(36)
            minimumHeight = dp(36)
            setPadding(dp(12), dp(6), dp(12), dp(6))
            background = GradientDrawable().apply {
                setColor(COLOR_ACCENT_BG)
                setStroke(dp(1), COLOR_ACCENT_TEXT)
                cornerRadius = dp(10).toFloat()
            }
            setOnClickListener { onClick() }
        }

        addView(left)
        addView(btn)
    }

    private fun card(): LinearLayout = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val pad = dp(16)
        setPadding(pad, pad, pad, pad)
        background = GradientDrawable().apply {
            setColor(COLOR_CARD)
            setStroke(dp(1), COLOR_BORDER)
            cornerRadius = dp(16).toFloat()
        }
    }

    private fun sectionTitle(text: String): TextView = TextView(this).apply {
        this.text = text
        setTextColor(COLOR_TEXT_PRIMARY)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
    }

    private fun pill(label: String, bgColor: Int, fgColor: Int): TextView = TextView(this).apply {
        text = label
        setTextColor(fgColor)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        setPadding(dp(10), dp(4), dp(10), dp(4))
        background = GradientDrawable().apply {
            setColor(bgColor)
            cornerRadius = dp(99).toFloat()
        }
    }

    private fun kvRow(key: String, value: String): View = LinearLayout(this).apply {
        orientation = LinearLayout.HORIZONTAL
        setPadding(0, dp(4), 0, dp(4))
        val k = TextView(this@MainActivity).apply {
            text = key
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            layoutParams = LinearLayout.LayoutParams(dp(116), LinearLayout.LayoutParams.WRAP_CONTENT)
        }
        val v = TextView(this@MainActivity).apply {
            text = value
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.MONOSPACE
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        addView(k)
        addView(v)
    }

    private fun checkRow(label: String, detail: String, status: String): View = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(0, dp(9), 0, dp(9))
        val top = LinearLayout(this@MainActivity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val nameView = TextView(this@MainActivity).apply {
            text = label
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        val (badgeText, bg, fg) = when (status) {
            "pass" -> Triple("PASS", COLOR_PASS_BG, COLOR_PASS_TEXT)
            "pending" -> Triple("WAIT", COLOR_PENDING_BG, COLOR_PENDING_TEXT)
            "stub" -> Triple("STUB", COLOR_STUB_BG, COLOR_STUB_TEXT)
            else -> Triple("FAIL", COLOR_FAIL_BG, COLOR_FAIL_TEXT)
        }
        top.addView(nameView)
        top.addView(pill(badgeText, bg, fg))

        val detailView = TextView(this@MainActivity).apply {
            text = detail
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
            setPadding(0, dp(4), 0, 0)
        }
        addView(top)
        addView(detailView)
    }

    private fun monoNote(text: String, color: Int): TextView = TextView(this).apply {
        this.text = text
        setTextColor(color)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.MONOSPACE
        setPadding(dp(10), dp(8), dp(10), dp(8))
        background = GradientDrawable().apply {
            setColor(COLOR_FAIL_BG)
            cornerRadius = dp(8).toFloat()
        }
    }

    private fun divider(): View = View(this).apply {
        setBackgroundColor(COLOR_BORDER)
        layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(1))
    }

    private fun spacer(heightDp: Int): View = View(this).apply {
        layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(heightDp))
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    /** Compact Canvas level meter matching core `level_meter::db` scale (-72..0 dB). */
    private class LevelBarView(context: Context) : View(context) {
        private var level = 0f
        private var db = -100
        private var voiced = false
        private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.parseColor("#0D131C") }
        private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = COLOR_BORDER
            style = Paint.Style.STROKE
            strokeWidth = 2f
        }
        private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = COLOR_ACCENT_TEXT }
        private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = COLOR_TEXT_PRIMARY
            textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 11f, context.resources.displayMetrics)
            typeface = Typeface.MONOSPACE
            textAlign = Paint.Align.RIGHT
        }

        fun update(newLevel: Float, newDb: Int, isVoiced: Boolean) {
            level = newLevel.coerceIn(0f, 1f)
            db = newDb
            voiced = isVoiced
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            val r = h / 2f
            canvas.drawRoundRect(0f, 0f, w, h, r, r, bgPaint)

            // Use perceptual sqrt mapping for smooth visual response alongside dB readout
            val norm = sqrt(level.toDouble()).toFloat().coerceIn(0f, 1f)
            if (norm > 0.01f) {
                fillPaint.color = when {
                    level > 0.85f -> COLOR_FAIL_TEXT
                    voiced -> COLOR_ACCENT_TEXT
                    else -> COLOR_PENDING_TEXT
                }
                val fw = (w * norm).coerceAtLeast(r)
                canvas.drawRoundRect(0f, 0f, fw, h, r, r, fillPaint)
            }
            canvas.drawRoundRect(1f, 1f, w - 1f, h - 1f, r, r, borderPaint)

            val label = if (level < 0.00005f) "静音" else "${db} dB"
            val fm = textPaint.fontMetrics
            val baseline = h / 2f - (fm.ascent + fm.descent) / 2f
            canvas.drawText(label, w - r, baseline, textPaint)
        }
    }

    companion object {
        private fun JSONObject.optNonNullString(key: String, fallback: String = ""): String =
            if (isNull(key)) fallback else optString(key, fallback)

        private const val REQ_MEDIA_PROJECTION = 1001
        private const val REQ_RECORD_AUDIO = 1002
        private const val REQ_POST_NOTIFICATIONS = 1003

        private val COLOR_BG = Color.parseColor("#0B0F14")
        private val COLOR_CARD = Color.parseColor("#131A24")
        private val COLOR_BORDER = Color.parseColor("#243041")
        private val COLOR_CHIP_BG = Color.parseColor("#1E293B")
        private val COLOR_TEXT_PRIMARY = Color.parseColor("#F1F5F9")
        private val COLOR_TEXT_MUTED = Color.parseColor("#94A3B8")
        private val COLOR_TEXT_DIM = Color.parseColor("#64748B")
        private val COLOR_ACCENT_BG = Color.parseColor("#0F2D24")
        private val COLOR_ACCENT_TEXT = Color.parseColor("#34D399")
        private val COLOR_PASS_BG = Color.parseColor("#0D2B22")
        private val COLOR_PASS_TEXT = Color.parseColor("#34D399")
        private val COLOR_PENDING_BG = Color.parseColor("#14263C")
        private val COLOR_PENDING_TEXT = Color.parseColor("#60A5FA")
        private val COLOR_STUB_BG = Color.parseColor("#2E2411")
        private val COLOR_STUB_TEXT = Color.parseColor("#FBBF24")
        private val COLOR_FAIL_BG = Color.parseColor("#33151B")
        private val COLOR_FAIL_TEXT = Color.parseColor("#FB7185")
    }
}
