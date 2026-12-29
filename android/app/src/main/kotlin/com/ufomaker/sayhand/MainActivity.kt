package com.ufomaker.sayhand

import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.media.projection.MediaProjectionManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.util.TypedValue
import android.view.Gravity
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

class MainActivity : Activity() {

    private lateinit var contentColumn: LinearLayout

    private val stateListener: () -> Unit = {
        runOnUiThread {
            if (!isFinishing && !isDestroyed) {
                renderDiagnostics()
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

        renderDiagnostics()
    }

    override fun onResume() {
        super.onResume()
        renderDiagnostics()
    }

    override fun onDestroy() {
        if (SayHandAccessibilityService.onStateChanged === stateListener) {
            SayHandAccessibilityService.onStateChanged = null
        }
        if (ScreenCaptureService.onStateChanged === stateListener) {
            ScreenCaptureService.onStateChanged = null
        }
        if (FloatingBallService.onStateChanged === stateListener) {
            FloatingBallService.onStateChanged = null
        }
        super.onDestroy()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_MEDIA_PROJECTION && resultCode == RESULT_OK && data != null) {
            ScreenCaptureService.start(this, resultCode, data)
            renderDiagnostics()
        }
    }

    private fun requestMediaProjection() {
        val mpm = getSystemService(MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
        @Suppress("DEPRECATION")
        startActivityForResult(mpm.createScreenCaptureIntent(), REQ_MEDIA_PROJECTION)
    }

    private fun renderDiagnostics() {
        contentColumn.removeAllViews()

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
        val milestoneBadge = pill("A1 手脚", COLOR_ACCENT_BG, COLOR_ACCENT_TEXT)
        headerRow.addView(title)
        headerRow.addView(milestoneBadge)
        contentColumn.addView(headerRow)

        val subtitle = TextView(this).apply {
            text = "Android 壳 · ${BuildConfig.APPLICATION_ID}"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(0, dp(4), 0, dp(16))
        }
        contentColumn.addView(subtitle)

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

        // Card 1: A1 Permissions & Hands/Feet status
        val permCard = card()
        val permHeader = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        permHeader.addView(sectionTitle("A1 权限与手脚").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        val a11yStatus = SayHandAccessibilityService.statusString(this)
        val canOverlay = Settings.canDrawOverlays(this)
        val ballRunning = FloatingBallService.isRunning
        val capturing = ScreenCaptureService.isCapturing
        val readyCount = listOf(
            a11yStatus == SayHandAccessibilityService.STATUS_ENABLED,
            capturing || ScreenCaptureService.hasFrames,
            canOverlay,
        ).count { it }
        permHeader.addView(
            pill(
                "就绪 $readyCount/3",
                if (readyCount == 3) COLOR_PASS_BG else COLOR_PENDING_BG,
                if (readyCount == 3) COLOR_PASS_TEXT else COLOR_PENDING_TEXT,
            )
        )
        permCard.addView(permHeader)
        permCard.addView(spacer(8))

        // Row 1: Accessibility
        permCard.addView(
            permissionRow(
                title = "无障碍服务",
                subtitle = "点击 / 滑动 / 长按 / ACTION_SET_TEXT",
                badgeText = SayHandAccessibilityService.displayLabel(a11yStatus),
                badgeOk = a11yStatus == SayHandAccessibilityService.STATUS_ENABLED,
                btnLabel = if (a11yStatus == SayHandAccessibilityService.STATUS_ENABLED) "设置" else "去开启",
                onClick = { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) },
            )
        )
        permCard.addView(divider())

        // Row 2: MediaProjection capture
        val mpDetail = when {
            capturing && ScreenCaptureService.hasFrames ->
                "帧缓存 ${ScreenCaptureService.framesCaptured} 帧 · ${ScreenCaptureService.captureWidth}×${ScreenCaptureService.captureHeight}"
            capturing -> "前台采集已启动，等待首帧到达"
            ScreenCaptureService.hasFrames ->
                "已停止 · 已保留 ${ScreenCaptureService.framesCaptured} 帧"
            ScreenCaptureService.lastError.isNotEmpty() ->
                "最近错误：${ScreenCaptureService.lastError}"
            else -> "VirtualDisplay → RGBA 转 BGRA 写入 FrameStore"
        }
        val mpBadge = when {
            capturing -> "采集中"
            ScreenCaptureService.hasFrames -> "已有帧"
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
                        ScreenCaptureService.stop(this)
                        renderDiagnostics()
                    } else {
                        requestMediaProjection()
                    }
                },
            )
        )
        permCard.addView(divider())

        // Row 3: Overlay + Floating Ball
        val ovBadge = when {
            ballRunning -> "运行中"
            canOverlay -> "已授权"
            else -> "未授权"
        }
        val ovDetail = when {
            ballRunning -> "悬浮小球已开启，可拖动、点击展开/收起"
            canOverlay -> "权限已授予，点击右侧启动悬浮小球"
            else -> "TYPE_APPLICATION_OVERLAY 悬浮小球权限"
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
                        ballRunning -> FloatingBallService.stop(this)
                        canOverlay -> FloatingBallService.start(this)
                        else -> startActivity(
                            Intent(
                                Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                                Uri.parse("package:$packageName"),
                            )
                        )
                    }
                    renderDiagnostics()
                },
            )
        )
        permCard.addView(spacer(10))

        val guideBtn = Button(this).apply {
            text = "打开权限引导页"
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

        // Card 2: Version & core library status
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
        }

        contentColumn.addView(statusCard)
        contentColumn.addView(spacer(14))

        // Card 3: Self-check results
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
            text = "里程碑说明：A1 已实现无障碍手势/文本输入、MediaProjection→FrameStore 采集与可拖动悬浮球（WAIT=待授权/待真机运行）；A2 语音前台保活，A3 Keystore 与设置页。"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(4), dp(12), dp(4), dp(8))
        }
        contentColumn.addView(footnote)
    }

    private fun permissionRow(
        title: String,
        subtitle: String,
        badgeText: String,
        badgeOk: Boolean,
        btnLabel: String,
        onClick: () -> Unit,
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
        titleRow.addView(
            pill(
                badgeText,
                if (badgeOk) COLOR_PASS_BG else COLOR_PENDING_BG,
                if (badgeOk) COLOR_PASS_TEXT else COLOR_PENDING_TEXT,
            )
        )
        left.addView(titleRow)
        left.addView(TextView(this@MainActivity).apply {
            text = subtitle
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(3), 0, 0)
        })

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

    companion object {
        private const val REQ_MEDIA_PROJECTION = 1001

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
