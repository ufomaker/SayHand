package com.ufomaker.sayhand

import android.Manifest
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

/**
 * Dedicated permission & service guide page (A1/A2).
 */
class PermissionGuideActivity : Activity() {

    private lateinit var contentColumn: LinearLayout
    private var noticeMessage: String = ""
    private var noticeIsError: Boolean = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)

        val root = ScrollView(this).apply {
            setBackgroundColor(COLOR_BG)
            isFillViewport = true
        }
        contentColumn = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(20), dp(18), dp(20))
        }
        root.addView(contentColumn)
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }

        render()
    }

    override fun onResume() {
        super.onResume()
        SayHandCore.syncRuntimeState(this)
        render()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_MEDIA_PROJECTION) {
            if (resultCode == RESULT_OK && data != null) {
                val ok = ScreenCaptureService.start(this, resultCode, data)
                setNotice(
                    if (ok) "已启动屏幕采集前台服务，等待首帧写入" else ScreenCaptureService.lastError.ifEmpty { "屏幕采集启动失败" },
                    isError = !ok,
                )
            } else {
                setNotice("已取消屏幕采集授权（未启动录屏）", isError = true)
            }
            render()
        }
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
                    setNotice("已授予麦克风权限", isError = false)
                } else {
                    val permDenied = !shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)
                    setNotice(
                        if (permDenied) "麦克风权限被拒绝（不再询问），请点「打开应用信息」手动开启" else "麦克风权限未授予",
                        isError = true,
                    )
                }
            }
            REQ_POST_NOTIFICATIONS -> {
                if (granted) {
                    setNotice("已授予通知权限", isError = false)
                } else {
                    val permDenied = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                        !shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS)
                    setNotice(
                        if (permDenied) "通知权限被拒绝（不再询问），请点「通知设置」手动开启" else "通知权限未授予",
                        isError = true,
                    )
                }
            }
        }
        SayHandCore.syncRuntimeState(this)
        render()
    }

    private fun setNotice(msg: String, isError: Boolean) {
        noticeMessage = msg
        noticeIsError = isError
    }

    private fun runNavAction(result: Pair<Boolean, String>) {
        setNotice(result.second, isError = !result.first)
        render()
    }

    private fun render() {
        contentColumn.removeAllViews()

        val headerRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        headerRow.addView(TextView(this).apply {
            text = "权限引导"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 24f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        headerRow.addView(actionBtn("返回主界面", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { finish() })
        contentColumn.addView(headerRow)

        contentColumn.addView(TextView(this).apply {
            text = "SayHand 需要五项核心权限与后台保活设置，确保无障碍操控、录屏、悬浮球和后台语音稳定运行。"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(0, dp(6), 0, dp(10))
        })

        if (noticeMessage.isNotEmpty()) {
            contentColumn.addView(TextView(this).apply {
                text = noticeMessage
                setTextColor(if (noticeIsError) COLOR_FAIL else COLOR_ACCENT)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                setLineSpacing(dp(2).toFloat(), 1f)
                setPadding(dp(12), dp(9), dp(12), dp(9))
                background = GradientDrawable().apply {
                    setColor(if (noticeIsError) COLOR_FAIL_BG else COLOR_PASS_BG)
                    cornerRadius = dp(10).toFloat()
                }
                setOnClickListener {
                    noticeMessage = ""
                    render()
                }
            })
            contentColumn.addView(spacer(10))
        }

        // Step 1: Accessibility
        val a11yStatus = SayHandAccessibilityService.statusString(this)
        val a11yCard = card()
        a11yCard.addView(cardHeader(
            "1. 无障碍服务（点击 / 滑动 / 长按 / 输入）",
            SayHandAccessibilityService.displayLabel(a11yStatus),
            a11yStatus == SayHandAccessibilityService.STATUS_ENABLED,
        ))
        a11yCard.addView(bodyText(
            "开启步骤：\n" +
                "• 点击下方「打开无障碍设置」\n" +
                "• 进入「已下载的应用 / 更多已下载服务」→ 找到「SayHand 无障碍操控」\n" +
                "• 开启开关并确认系统授权"
        ))
        if (SayHandAccessibilityService.isRestrictedSettingsLikely()) {
            a11yCard.addView(spacer(6))
            a11yCard.addView(noteBox(
                "Android 13+ / 澎湃 OS 提示：侧载 APK 若提示「受限设置」，先点「打开应用信息」，" +
                    "在右上角菜单或底部开启「允许受限设置」，再回来开启无障碍开关。"
            ))
        }
        if (SayHandAccessibilityService.lastError.isNotEmpty()) {
            a11yCard.addView(spacer(6))
            a11yCard.addView(noteBox("最近无障碍异常：${SayHandAccessibilityService.lastError}"))
        }
        a11yCard.addView(spacer(10))
        val a11yBtns = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        a11yBtns.addView(
            actionBtn("打开无障碍设置", COLOR_ACCENT, Color.parseColor("#0B0F14")) {
                runNavAction(KeepAliveHelper.openAccessibilitySettings(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        a11yBtns.addView(
            actionBtn("打开应用信息", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNavAction(KeepAliveHelper.openAppDetails(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        a11yCard.addView(a11yBtns)
        contentColumn.addView(a11yCard)
        contentColumn.addView(spacer(12))

        // Step 2: MediaProjection
        val capturing = ScreenCaptureService.isCapturing
        val mpLabel = when {
            capturing -> "采集中"
            ScreenCaptureService.hasFrames -> "已采 ${ScreenCaptureService.framesCaptured} 帧"
            else -> "未授权"
        }
        val mpCard = card()
        mpCard.addView(cardHeader("2. 屏幕采集（MediaProjection）", mpLabel, capturing))
        mpCard.addView(bodyText(
            "Android 要求每次开启录屏时由用户手动确认（系统会显示前台通知）。\n" +
                "画面仅在本地转为 BGRA 写入核心 FrameStore，不会自动上传。"
        ))
        if (ScreenCaptureService.lastError.isNotEmpty()) {
            mpCard.addView(spacer(6))
            mpCard.addView(noteBox("最近错误：${ScreenCaptureService.lastError}"))
        }
        mpCard.addView(spacer(10))
        mpCard.addView(
            actionBtn(
                if (capturing) "停止屏幕采集" else "发起录屏授权并采集",
                if (capturing) COLOR_FAIL_BG else COLOR_ACCENT,
                if (capturing) COLOR_FAIL else Color.parseColor("#0B0F14"),
            ) {
                if (capturing) {
                    val ok = ScreenCaptureService.stop(this)
                    setNotice(
                        if (ok) "已停止屏幕采集" else ScreenCaptureService.lastError.ifEmpty { "停止屏幕采集失败" },
                        isError = !ok,
                    )
                    render()
                } else {
                    try {
                        val mpm = getSystemService(MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
                        @Suppress("DEPRECATION")
                        startActivityForResult(mpm.createScreenCaptureIntent(), REQ_MEDIA_PROJECTION)
                    } catch (t: Throwable) {
                        setNotice("无法发起系统录屏授权：${t.javaClass.simpleName}: ${t.message}", isError = true)
                        render()
                    }
                }
            },
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT),
        )
        contentColumn.addView(mpCard)
        contentColumn.addView(spacer(12))

        // Step 3: Overlay
        val canOverlay = Settings.canDrawOverlays(this)
        val ballRunning = FloatingBallService.isRunning
        val ovLabel = when {
            ballRunning -> "运行中"
            canOverlay -> "已授权"
            else -> "未授权"
        }
        val ovCard = card()
        ovCard.addView(cardHeader("3. 悬浮窗权限（悬浮小球）", ovLabel, canOverlay))
        ovCard.addView(bodyText(
            "授予「显示在其他应用上层」权限后，可启动可拖动、可点击展开状态的悬浮小球。"
        ))
        ovCard.addView(spacer(10))
        val ovBtns = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        ovBtns.addView(
            actionBtn("打开悬浮窗设置", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNavAction(KeepAliveHelper.openOverlaySettings(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        ovBtns.addView(
            actionBtn(
                if (ballRunning) "关闭悬浮球" else "开启悬浮球",
                if (ballRunning) COLOR_FAIL_BG else COLOR_ACCENT,
                if (ballRunning) COLOR_FAIL else Color.parseColor("#0B0F14"),
            ) {
                if (ballRunning) {
                    val ok = FloatingBallService.stop(this)
                    setNotice(if (ok) "已关闭悬浮球" else FloatingBallService.lastError, isError = !ok)
                    render()
                } else if (Settings.canDrawOverlays(this)) {
                    val ok = FloatingBallService.start(this)
                    setNotice(if (ok) "已开启悬浮球" else FloatingBallService.lastError, isError = !ok)
                    render()
                } else {
                    runNavAction(KeepAliveHelper.openOverlaySettings(this))
                }
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        ovCard.addView(ovBtns)
        contentColumn.addView(ovCard)
        contentColumn.addView(spacer(12))

        // Step 4: Microphone (A2)
        val hasMic = SayHandCore.hasRecordAudioPermission(this)
        val voiceRunning = VoiceForegroundService.isRunning
        val micLabel = when {
            voiceRunning -> "采集中"
            hasMic -> "已授权"
            else -> "未授权"
        }
        val micCard = card()
        micCard.addView(cardHeader("4. 麦克风权限（AudioRecord / 前台语音）", micLabel, hasMic))
        micCard.addView(bodyText(
            "用于按键说话（长按悬浮球）整段转写与常开实时语音（FOREGROUND_SERVICE_MICROPHONE）。\n" +
                "默认 16kHz / 可切 48kHz，音频帧经 JNI 送入 Rust 核心重采样为 24kHz。"
        ))
        if (VoiceForegroundService.lastError.isNotEmpty()) {
            micCard.addView(spacer(6))
            micCard.addView(noteBox("最近语音错误：${VoiceForegroundService.lastError}"))
        }
        micCard.addView(spacer(10))
        val micBtns = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        micBtns.addView(
            actionBtn(
                if (hasMic) "已授予麦克风权限" else "请求麦克风权限",
                if (hasMic) COLOR_PASS_BG else COLOR_ACCENT,
                if (hasMic) COLOR_ACCENT else Color.parseColor("#0B0F14"),
            ) {
                if (!hasMic) {
                    requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQ_RECORD_AUDIO)
                } else {
                    render()
                }
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.3f).apply { marginEnd = dp(8) },
        )
        micBtns.addView(
            actionBtn("打开应用信息", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNavAction(KeepAliveHelper.openAppDetails(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        micCard.addView(micBtns)
        contentColumn.addView(micCard)
        contentColumn.addView(spacer(12))

        // Step 5: Notifications (Android 13+ foreground service notification)
        val hasNotif = SayHandCore.hasNotificationsPermission(this)
        val notifCard = card()
        notifCard.addView(cardHeader(
            "5. 通知权限（前台服务状态条）",
            if (hasNotif) "已授权" else "未授权",
            hasNotif,
        ))
        notifCard.addView(bodyText(
            "Android 13+ 建议授予通知权限，以便麦克风与屏幕采集前台服务显示常驻状态及「停止」按钮。"
        ))
        notifCard.addView(spacer(10))
        notifCard.addView(
            actionBtn(
                if (hasNotif) "打开通知设置" else "请求通知权限",
                if (hasNotif) COLOR_PASS_BG else COLOR_ACCENT,
                if (hasNotif) COLOR_ACCENT else Color.parseColor("#0B0F14"),
            ) {
                if (!hasNotif && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_POST_NOTIFICATIONS)
                } else {
                    runNavAction(KeepAliveHelper.openNotificationSettings(this))
                }
            },
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT),
        )
        contentColumn.addView(notifCard)
        contentColumn.addView(spacer(12))

        // Step 6: Background keep-alive & HyperOS battery optimization
        val batteryExempt = KeepAliveHelper.isIgnoringBatteryOptimizations(this)
        val keepAliveCard = card()
        keepAliveCard.addView(cardHeader(
            "6. 后台保活与电量优化（澎湃 OS / MIUI）",
            if (batteryExempt) "已加白名单" else "受限制",
            batteryExempt,
        ))
        keepAliveCard.addView(bodyText(
            "当前设备：${KeepAliveHelper.describeDeviceRom()}\n" +
                "为防止后台语音、悬浮球或无障碍服务被系统冻结或回收，建议完成以下设置：\n" +
                "• 电池优化白名单：设为「无限制 / 不优化」\n" +
                "• 澎湃 OS 自启动：开启 SayHand 自启动\n" +
                "• 后台锁定：在最近任务卡片下拉 SayHand 加锁\n" +
                "• 后台弹出界面 / 后台录音：按需在应用权限中放行"
        ))
        if (!batteryExempt) {
            keepAliveCard.addView(spacer(6))
            keepAliveCard.addView(noteBox(
                "当前尚未加入系统电池优化白名单。息屏或切后台时，常开语音与悬浮球可能会被系统休眠。"
            ))
        }
        keepAliveCard.addView(spacer(10))

        val kaRow1 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        kaRow1.addView(
            actionBtn(
                if (batteryExempt) "查看电池优化列表" else "加入电池优化白名单",
                if (batteryExempt) COLOR_PASS_BG else COLOR_ACCENT,
                if (batteryExempt) COLOR_ACCENT else Color.parseColor("#0B0F14"),
            ) {
                runNavAction(KeepAliveHelper.openBatteryOptimizationWhitelist(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        kaRow1.addView(
            actionBtn("澎湃 OS 自启动", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNavAction(KeepAliveHelper.openHyperOsAutoStart(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        keepAliveCard.addView(kaRow1)
        keepAliveCard.addView(spacer(8))

        val kaRow2 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        kaRow2.addView(
            actionBtn("省电策略（无限制）", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNavAction(KeepAliveHelper.openHyperOsBatterySaver(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        kaRow2.addView(
            actionBtn("应用信息页", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNavAction(KeepAliveHelper.openAppDetails(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        keepAliveCard.addView(kaRow2)
        contentColumn.addView(keepAliveCard)
    }

    private fun card(): LinearLayout = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(16), dp(16), dp(16), dp(16))
        background = GradientDrawable().apply {
            setColor(COLOR_CARD)
            setStroke(dp(1), COLOR_BORDER)
            cornerRadius = dp(16).toFloat()
        }
    }

    private fun cardHeader(title: String, badge: String, ok: Boolean): View = LinearLayout(this).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(0, 0, 0, dp(8))
        addView(TextView(this@PermissionGuideActivity).apply {
            text = title
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        addView(TextView(this@PermissionGuideActivity).apply {
            text = badge
            setTextColor(if (ok) COLOR_ACCENT else COLOR_WARN)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(dp(10), dp(4), dp(10), dp(4))
            background = GradientDrawable().apply {
                setColor(if (ok) COLOR_PASS_BG else COLOR_WARN_BG)
                cornerRadius = dp(99).toFloat()
            }
        })
    }

    private fun bodyText(text: String): TextView = TextView(this).apply {
        this.text = text
        setTextColor(COLOR_TEXT_MUTED)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
        setLineSpacing(dp(2).toFloat(), 1f)
    }

    private fun noteBox(text: String): TextView = TextView(this).apply {
        this.text = text
        setTextColor(COLOR_WARN)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        setPadding(dp(10), dp(8), dp(10), dp(8))
        background = GradientDrawable().apply {
            setColor(COLOR_WARN_BG)
            cornerRadius = dp(8).toFloat()
        }
    }

    private fun actionBtn(label: String, bg: Int, fg: Int, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        setPadding(dp(12), dp(10), dp(12), dp(10))
        background = GradientDrawable().apply {
            setColor(bg)
            cornerRadius = dp(10).toFloat()
        }
        setOnClickListener { onClick() }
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
        private const val REQ_MEDIA_PROJECTION = 2001
        private const val REQ_RECORD_AUDIO = 2002
        private const val REQ_POST_NOTIFICATIONS = 2003

        private val COLOR_BG = Color.parseColor("#0B0F14")
        private val COLOR_CARD = Color.parseColor("#131A24")
        private val COLOR_BORDER = Color.parseColor("#243041")
        private val COLOR_CHIP_BG = Color.parseColor("#1E293B")
        private val COLOR_TEXT_PRIMARY = Color.parseColor("#F1F5F9")
        private val COLOR_TEXT_MUTED = Color.parseColor("#94A3B8")
        private val COLOR_ACCENT = Color.parseColor("#34D399")
        private val COLOR_PASS_BG = Color.parseColor("#0D2B22")
        private val COLOR_WARN = Color.parseColor("#FBBF24")
        private val COLOR_WARN_BG = Color.parseColor("#2E2411")
        private val COLOR_FAIL = Color.parseColor("#FB7185")
        private val COLOR_FAIL_BG = Color.parseColor("#33151B")
    }
}
