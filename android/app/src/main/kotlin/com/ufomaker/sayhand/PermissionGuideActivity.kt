package com.ufomaker.sayhand

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat

/**
 * One-tap sequential Permission & Keep-Alive Guide (inspired by algolia/voice-overlay-android
 * and buddy-android's setup checklist).
 *
 * A single prominent primary CTA always jumps directly to the FIRST missing core permission,
 * advancing automatically as the user returns.
 */
class PermissionGuideActivity : Activity() {

    private lateinit var contentColumn: LinearLayout
    private var noticeMessage: String = ""
    private var noticeIsError: Boolean = false
    private var awaitingA11yReturn: Boolean = false

    private data class StepItem(
        val id: String,
        val title: String,
        val subtitle: String,
        val granted: Boolean,
        val actionLabel: String,
        val onAction: () -> Unit,
    )

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        SayHandTheme.applyLightSystemBars(this)

        val root = ScrollView(this).apply {
            setBackgroundColor(COLOR_BG)
            isFillViewport = true
        }
        contentColumn = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(16), dp(18), dp(28))
        }
        root.addView(contentColumn)
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            v.setPadding(bars.left + dp(18), bars.top + dp(16), bars.right + dp(18), bars.bottom + dp(24))
            insets
        }

        render()
    }

    override fun onResume() {
        super.onResume()
        SayHandCore.syncRuntimeState(this)
        if (awaitingA11yReturn) {
            awaitingA11yReturn = false
            val st = SayHandAccessibilityService.statusString(this)
            when (st) {
                SayHandAccessibilityService.STATUS_ENABLED ->
                    setNotice("无障碍服务已连接就绪", isError = false)
                SayHandAccessibilityService.STATUS_ENABLED_NOT_BOUND ->
                    setNotice("无障碍开关已打开，系统正在绑定服务（通常 1~5 秒内自动就绪）", isError = false)
                else -> if (SayHandAccessibilityService.isRestrictedSettingsLikely()) {
                    setNotice(
                        "从无障碍设置返回仍未开启：若开关灰置/受限，请先点下方「应用信息」→ 右上角 ⋮ →「允许受限设置」，再回来开启无障碍。",
                        isError = true,
                    )
                }
            }
        }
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
                    if (ok) "已启动屏幕采集" else ScreenCaptureService.lastError.ifEmpty { "屏幕采集启动失败" },
                    isError = !ok,
                )
            } else {
                setNotice("已取消屏幕采集授权", isError = true)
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
                    setNotice("麦克风已开启，自动进入下一步", isError = false)
                } else {
                    val permDenied = !shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)
                    setNotice(
                        if (permDenied) "麦克风被永久拒绝，请在「应用信息」中手动开启" else "麦克风权限未授予",
                        isError = true,
                    )
                }
            }
            REQ_POST_NOTIFICATIONS -> {
                if (granted) {
                    setNotice("通知权限已开启", isError = false)
                } else {
                    val permDenied = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                        !shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS)
                    setNotice(
                        if (permDenied) "通知权限被拒绝，请在「通知设置」中开启" else "通知权限未授予",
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

    private fun runNav(result: Pair<Boolean, String>) {
        setNotice(result.second, isError = !result.first)
        render()
    }

    private fun render() {
        contentColumn.removeAllViews()

        val hasMic = SayHandCore.hasRecordAudioPermission(this)
        val hasNotif = SayHandCore.hasNotificationsPermission(this)
        val hasOverlay = Settings.canDrawOverlays(this)
        val hasA11y = SayHandAccessibilityService.statusString(this) == SayHandAccessibilityService.STATUS_ENABLED
        val hasBattery = KeepAliveHelper.isIgnoringBatteryOptimizations(this)
        val capturing = ScreenCaptureService.isCapturing

        val steps = listOf(
            StepItem(
                id = "mic",
                title = "麦克风权限",
                subtitle = "按住说话与常开语音拾音",
                granted = hasMic,
                actionLabel = if (hasMic) "已开启" else "授权",
                onAction = {
                    if (!hasMic) {
                        requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQ_RECORD_AUDIO)
                    } else {
                        runNav(KeepAliveHelper.openAppDetails(this))
                    }
                },
            ),
            StepItem(
                id = "notif",
                title = "通知权限",
                subtitle = "后台录音与录屏常驻状态条",
                granted = hasNotif,
                actionLabel = if (hasNotif) "已开启" else "授权",
                onAction = {
                    if (!hasNotif && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_POST_NOTIFICATIONS)
                    } else {
                        runNav(KeepAliveHelper.openNotificationSettings(this))
                    }
                },
            ),
            StepItem(
                id = "overlay",
                title = "悬浮窗权限",
                subtitle = "跨应用悬浮球长按说话",
                granted = hasOverlay,
                actionLabel = if (hasOverlay) (if (FloatingBallService.isRunning) "已启动" else "开球") else "去开启",
                onAction = {
                    if (!hasOverlay) {
                        runNav(KeepAliveHelper.openOverlaySettings(this))
                    } else if (!FloatingBallService.isRunning) {
                        val ok = FloatingBallService.start(this)
                        setNotice(if (ok) "悬浮球已启动" else FloatingBallService.lastError, isError = !ok)
                        render()
                    }
                },
            ),
            StepItem(
                id = "a11y",
                title = "无障碍服务",
                subtitle = if (SayHandAccessibilityService.isRestrictedSettingsLikely()) {
                    "侧载若受限：先点底部「应用信息」→ 允许受限设置"
                } else {
                    "点击、滑动、长按与输入操控"
                },
                granted = hasA11y,
                actionLabel = if (hasA11y) "已开启" else "去开启",
                onAction = {
                    val res = KeepAliveHelper.openAccessibilitySettings(this)
                    if (res.first) awaitingA11yReturn = true
                    runNav(res)
                },
            ),
            StepItem(
                id = "battery",
                title = "电池优化白名单",
                subtitle = "防止后台语音与悬浮球被冻结",
                granted = hasBattery,
                actionLabel = if (hasBattery) "无限制" else "加白名单",
                onAction = { runNav(KeepAliveHelper.openBatteryOptimizationWhitelist(this)) },
            ),
        )

        val doneCount = steps.count { it.granted }
        val total = steps.size
        val nextStep = steps.firstOrNull { !it.granted }

        // Header
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        header.addView(TextView(this).apply {
            text = "权限引导"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 24f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        header.addView(pillBtn("返回", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { finish() })
        contentColumn.addView(header)
        contentColumn.addView(spacer(14))

        // Top One-Tap Progress Card
        val heroCard = card()
        val progTop = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        progTop.addView(TextView(this).apply {
            text = if (nextStep == null) "全部核心权限已就绪" else "还差 ${total - doneCount} 项，点一下直达"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        progTop.addView(TextView(this).apply {
            text = "$doneCount / $total"
            setTextColor(if (nextStep == null) COLOR_ACCENT else COLOR_WARN)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        heroCard.addView(progTop)
        heroCard.addView(spacer(10))

        // Progress Bar
        val track = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            background = GradientDrawable().apply {
                setColor(COLOR_CHIP_BG)
                cornerRadius = dp(99).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(8))
        }
        if (doneCount > 0) {
            track.addView(View(this).apply {
                background = GradientDrawable().apply {
                    setColor(COLOR_ACCENT)
                    cornerRadius = dp(99).toFloat()
                }
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, doneCount.toFloat())
            })
        }
        if (doneCount < total) {
            track.addView(View(this).apply {
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, (total - doneCount).toFloat())
            })
        }
        heroCard.addView(track)
        heroCard.addView(spacer(14))

        val primaryLabel = if (nextStep != null) {
            "下一步：开启${nextStep.title}"
        } else if (!FloatingBallService.isRunning) {
            "完成并启动悬浮球"
        } else {
            "完成并返回主界面"
        }
        val primaryBtn = Button(this).apply {
            text = primaryLabel
            isAllCaps = false
            setTextColor(SayHandTheme.ON_ACCENT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(dp(16), dp(13), dp(16), dp(13))
            background = GradientDrawable().apply {
                setColor(COLOR_ACCENT)
                cornerRadius = dp(12).toFloat()
            }
            setOnClickListener {
                if (nextStep != null) {
                    nextStep.onAction()
                } else {
                    if (!FloatingBallService.isRunning && hasOverlay) {
                        FloatingBallService.start(this@PermissionGuideActivity)
                    }
                    finish()
                }
            }
        }
        heroCard.addView(
            primaryBtn,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT),
        )
        contentColumn.addView(heroCard)

        if (noticeMessage.isNotEmpty()) {
            contentColumn.addView(spacer(10))
            contentColumn.addView(TextView(this).apply {
                text = noticeMessage
                setTextColor(if (noticeIsError) COLOR_FAIL else COLOR_ACCENT)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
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
        }

        contentColumn.addView(spacer(12))

        // Compact Checklist Card
        val listCard = card()
        steps.forEachIndexed { idx, item ->
            val isNext = nextStep?.id == item.id
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(0, dp(10), 0, dp(10))
            }
            val dot = View(this).apply {
                layoutParams = LinearLayout.LayoutParams(dp(10), dp(10)).apply { marginEnd = dp(12) }
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(when {
                        item.granted -> COLOR_ACCENT
                        isNext -> COLOR_WARN
                        else -> COLOR_BORDER
                    })
                }
            }
            val textCol = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                    marginEnd = dp(10)
                }
            }
            textCol.addView(TextView(this).apply {
                text = item.title
                setTextColor(COLOR_TEXT_PRIMARY)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
                typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            })
            textCol.addView(TextView(this).apply {
                text = item.subtitle
                setTextColor(COLOR_TEXT_MUTED)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                setPadding(0, dp(2), 0, 0)
            })
            val btn = pillBtn(
                label = item.actionLabel,
                bg = when {
                    item.granted -> COLOR_PASS_BG
                    isNext -> COLOR_WARN_BG
                    else -> COLOR_CHIP_BG
                },
                fg = when {
                    item.granted -> COLOR_ACCENT
                    isNext -> COLOR_WARN
                    else -> COLOR_TEXT_PRIMARY
                },
                onClick = item.onAction,
            )
            row.addView(dot)
            row.addView(textCol)
            row.addView(btn)
            listCard.addView(row)
            if (idx < steps.lastIndex) listCard.addView(divider())
        }
        contentColumn.addView(listCard)
        contentColumn.addView(spacer(12))

        // Optional: Screen Capture (per-session system prompt)
        val capCard = card()
        val capRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val capTextCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(10)
            }
        }
        capTextCol.addView(TextView(this).apply {
            text = "屏幕采集（按需开启）"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        capTextCol.addView(TextView(this).apply {
            text = if (capturing) "正在采集 · 帧数 ${ScreenCaptureService.framesCaptured}" else "仅在看屏任务时由系统弹窗确认"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(2), 0, 0)
        })
        capRow.addView(capTextCol)
        capRow.addView(pillBtn(
            label = if (capturing) "停止" else "授权",
            bg = if (capturing) COLOR_FAIL_BG else COLOR_CHIP_BG,
            fg = if (capturing) COLOR_FAIL else COLOR_TEXT_PRIMARY,
        ) {
            if (capturing) {
                val ok = ScreenCaptureService.stop(this)
                setNotice(if (ok) "已停止屏幕采集" else ScreenCaptureService.lastError, isError = !ok)
                render()
            } else {
                try {
                    val mpm = getSystemService(MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
                    @Suppress("DEPRECATION")
                    startActivityForResult(mpm.createScreenCaptureIntent(), REQ_MEDIA_PROJECTION)
                } catch (t: Throwable) {
                    setNotice("无法发起录屏授权：${t.message}", isError = true)
                    render()
                }
            }
        })
        capCard.addView(capRow)
        contentColumn.addView(capCard)
        contentColumn.addView(spacer(12))

        // Accessibility Upgrade Persistence & Restricted Settings Card
        val a11yFixCard = card()
        val sig = SignatureInfoHelper.current(this)
        val hasSecurePerm = SayHandAccessibilityService.hasWriteSecureSettings(this)
        val autoRestoreOn = SayHandAccessibilityService.isAutoRestoreEnabled(this)

        a11yFixCard.addView(TextView(this).apply {
            text = "覆盖安装后无障碍保持 / 受限设置引导"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        a11yFixCard.addView(TextView(this).apply {
            text = "当前：${sig.trackLabel}（SHA-256 ${sig.sha256Short}…）· targetSdk ${sig.targetSdk}\n" +
                "若侧载更新后无障碍被系统关闭或开关灰置：\n" +
                "① 点「应用信息」→ 右上角 ⋮ →「允许受限设置」\n" +
                "② 再点「无障碍设置」→ 开启「SayHand 无障碍操控」\n" +
                "提示：切勿混装 Debug 与 Release（签名不同会强制卸载清数据）。"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setLineSpacing(dp(3).toFloat(), 1f)
            setPadding(0, dp(6), 0, dp(10))
        })

        val autoRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(10), dp(8), dp(10), dp(8))
            background = GradientDrawable().apply {
                setColor(SayHandTheme.INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
        }
        val autoTextCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) }
        }
        autoTextCol.addView(TextView(this).apply {
            text = "升级后自动恢复无障碍（可选）"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        autoTextCol.addView(TextView(this).apply {
            text = if (hasSecurePerm) {
                "已获 WRITE_SECURE_SETTINGS 授权，覆盖安装后可自动补开"
            } else {
                "需电脑执行一次 ADB 授权命令；未授权时仅弹提醒通知"
            }
            setTextColor(if (hasSecurePerm) COLOR_ACCENT else COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        })
        val autoSw = Switch(this).apply {
            isChecked = autoRestoreOn
            setOnCheckedChangeListener { _, checked ->
                SayHandAccessibilityService.setAutoRestoreEnabled(this@PermissionGuideActivity, checked)
            }
        }
        autoRow.addView(autoTextCol)
        autoRow.addView(autoSw)
        a11yFixCard.addView(autoRow)
        a11yFixCard.addView(spacer(8))

        val fixBtnRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        if (!hasA11y && hasSecurePerm) {
            fixBtnRow.addView(
                pillBtn("一键恢复", COLOR_ACCENT, SayHandTheme.ON_ACCENT) {
                    val (ok, msg) = SayHandAccessibilityService.tryRestoreIfAuthorized(this)
                    setNotice(msg, isError = !ok)
                    render()
                },
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) },
            )
        }
        fixBtnRow.addView(
            pillBtn("复制授权命令", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                cm.setPrimaryClip(
                    ClipData.newPlainText(
                        "SayHand Secure Settings Grant",
                        SayHandAccessibilityService.ADB_GRANT_SECURE_SETTINGS_CMD,
                    ),
                )
                setNotice("已复制 ADB 一次性授权命令", isError = false)
                render()
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) },
        )
        fixBtnRow.addView(
            pillBtn("应用信息", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNav(KeepAliveHelper.openAppDetails(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        a11yFixCard.addView(fixBtnRow)
        contentColumn.addView(a11yFixCard)
        contentColumn.addView(spacer(12))

        // Compact Device Keep-Alive Shortcuts (HyperOS / MIUI)
        val kaCard = card()
        kaCard.addView(TextView(this).apply {
            text = "后台保活快捷入口 · ${KeepAliveHelper.describeDeviceRom()}"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, 0, 0, dp(10))
        })
        val kaRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        kaRow.addView(
            pillBtn("自启动", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNav(KeepAliveHelper.openHyperOsAutoStart(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) },
        )
        kaRow.addView(
            pillBtn("省电无限制", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNav(KeepAliveHelper.openHyperOsBatterySaver(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) },
        )
        kaRow.addView(
            pillBtn("应用信息", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                runNav(KeepAliveHelper.openAppDetails(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        kaCard.addView(kaRow)
        contentColumn.addView(kaCard)
    }

    private fun card(): LinearLayout = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(16), dp(15), dp(16), dp(15))
        background = GradientDrawable().apply {
            setColor(COLOR_CARD)
            setStroke(dp(1), COLOR_BORDER)
            cornerRadius = dp(16).toFloat()
        }
    }

    private fun pillBtn(label: String, bg: Int, fg: Int, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        minWidth = dp(64)
        minimumWidth = dp(64)
        minHeight = dp(34)
        minimumHeight = dp(34)
        setPadding(dp(12), dp(6), dp(12), dp(6))
        background = GradientDrawable().apply {
            setColor(bg)
            cornerRadius = dp(10).toFloat()
        }
        setOnClickListener { onClick() }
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
        private const val REQ_MEDIA_PROJECTION = 2001
        private const val REQ_RECORD_AUDIO = 2002
        private const val REQ_POST_NOTIFICATIONS = 2003

        private val COLOR_BG = SayHandTheme.BG
        private val COLOR_CARD = SayHandTheme.CARD
        private val COLOR_BORDER = SayHandTheme.BORDER
        private val COLOR_CHIP_BG = SayHandTheme.SUBTLE
        private val COLOR_TEXT_PRIMARY = SayHandTheme.TEXT_PRIMARY
        private val COLOR_TEXT_MUTED = SayHandTheme.TEXT_MUTED
        private val COLOR_ACCENT = SayHandTheme.ACCENT
        private val COLOR_PASS_BG = SayHandTheme.ACCENT_BG
        private val COLOR_WARN = SayHandTheme.WARN
        private val COLOR_WARN_BG = SayHandTheme.WARN_BG
        private val COLOR_FAIL = SayHandTheme.FAIL
        private val COLOR_FAIL_BG = SayHandTheme.FAIL_BG
    }
}
