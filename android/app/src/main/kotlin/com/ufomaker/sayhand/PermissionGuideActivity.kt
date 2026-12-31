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
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat

/**
 * PhoneDive-styled `Step X of 4` permission setup screen (`media_1798675228417_ec683d92.jpg`),
 * preserving 100% of existing SayHand permission flows, MediaProjection accelerator,
 * restricted-settings notice, ADB auto-restore toggle, and HyperOS keep-alive shortcuts.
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
        val step1Text: String,
        val step2Text: String,
        val granted: Boolean,
        val ctaLabel: String,
        val schematicLabel: String,
        val schematicToggleLabel: String,
        val schematicConfirmLabel: String,
        val onAction: () -> Unit,
    )

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        SayHandTheme.applyLightSystemBars(this)

        val root = ScrollView(this).apply {
            background = SayHandTheme.phoneDiveBackgroundDrawable()
            isFillViewport = true
        }
        contentColumn = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(14), dp(18), dp(28))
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
                    if (ok) "已启动屏幕采集加速" else ScreenCaptureService.lastError.ifEmpty { "屏幕采集启动失败" },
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
                title = "开启麦克风权限",
                subtitle = "用于极速实时语音识别与按住说话",
                step1Text = "1. 点击下方按钮，在系统弹窗中选择「允许」。",
                step2Text = "2. 开启后说话文字会在顶部实时上屏。",
                granted = hasMic,
                ctaLabel = "授权麦克风",
                schematicLabel = "麦克风权限",
                schematicToggleLabel = "允许 SayHand 录音",
                schematicConfirmLabel = "仅在使用中允许",
                onAction = {
                    if (!hasMic) {
                        requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQ_RECORD_AUDIO)
                    } else {
                        runNav(KeepAliveHelper.openAppDetails(this))
                    }
                },
            ),
            StepItem(
                id = "overlay",
                title = "开启悬浮窗权限",
                subtitle = "在顶部和右侧边缘展示实时文字与动态胶囊",
                step1Text = "1. 在系统列表找到「SayHand」并打开开关。",
                step2Text = "2. 完成后自动返回本页继续下一步。",
                granted = hasOverlay,
                ctaLabel = "打开悬浮窗设置",
                schematicLabel = "显示在其他应用上层",
                schematicToggleLabel = "允许显示悬浮窗",
                schematicConfirmLabel = "返回 SayHand",
                onAction = {
                    if (!hasOverlay) {
                        runNav(KeepAliveHelper.openOverlaySettings(this))
                    } else if (!FloatingBallService.isRunning) {
                        val ok = FloatingBallService.start(this)
                        setNotice(if (ok) "悬浮胶囊已启动" else FloatingBallService.lastError, isError = !ok)
                        render()
                    }
                },
            ),
            StepItem(
                id = "a11y",
                title = "开启手机操控（无障碍）",
                subtitle = "用于点击、滑动、长按与输入文字",
                step1Text = "1. 在已下载服务中点「SayHand 无障碍操控」并开启。",
                step2Text = "2. 弹窗点击「允许」后自动回到 SayHand。",
                granted = hasA11y,
                ctaLabel = "打开无障碍设置",
                schematicLabel = "SayHand 无障碍操控",
                schematicToggleLabel = "使用 SayHand 操控",
                schematicConfirmLabel = "允许",
                onAction = {
                    val res = KeepAliveHelper.openAccessibilitySettings(this)
                    if (res.first) awaitingA11yReturn = true
                    runNav(res)
                },
            ),
            StepItem(
                id = "keepalive",
                title = "开启后台保活与通知",
                subtitle = "防止系统冻结实时语音与悬浮胶囊",
                step1Text = "1. 将 SayHand 设为电池优化「无限制」。",
                step2Text = "2. 如需常驻状态条，同时授权通知权限。",
                granted = hasBattery && hasNotif,
                ctaLabel = if (!hasBattery) "设置电池无限制" else "授权通知权限",
                schematicLabel = "省电策略",
                schematicToggleLabel = "后台无限制运行",
                schematicConfirmLabel = "允许",
                onAction = {
                    if (!hasBattery) {
                        runNav(KeepAliveHelper.openBatteryOptimizationWhitelist(this))
                    } else if (!hasNotif && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_POST_NOTIFICATIONS)
                    } else {
                        runNav(KeepAliveHelper.openNotificationSettings(this))
                    }
                },
            ),
        )

        val doneCount = steps.count { it.granted }
        val activeIdx = steps.indexOfFirst { !it.granted }
        val activeStep = if (activeIdx >= 0) steps[activeIdx] else null

        // PhoneDive top bar
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(2), 0, dp(2), dp(12))
        }
        header.addView(TextView(this).apply {
            text = "SayHand"
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 20f)
            typeface = Typeface.DEFAULT_BOLD
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        val badge = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = SayHandTheme.pillDrawable(SayHandTheme.CARD_GLASS, SayHandTheme.CARD_BORDER, 2)
            setPadding(dp(10), dp(5), dp(12), dp(5))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(8) }
        }
        badge.addView(View(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(if (activeStep == null) SayHandTheme.EMERALD else SayHandTheme.FAIL)
            }
            layoutParams = LinearLayout.LayoutParams(dp(7), dp(7)).apply { marginEnd = dp(6) }
        })
        badge.addView(TextView(this).apply {
            text = if (activeStep == null) "已就绪" else "设置中"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
        })
        header.addView(badge)
        header.addView(pillBtn("完成", SayHandTheme.CARD_GLASS, SayHandTheme.PRIMARY_BLUE) { finish() })
        contentColumn.addView(header)

        // Main PhoneDive Step X of 4 Card
        val mainCard = card(dp(22).toFloat())
        val heroRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val iconCircle = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(44), dp(44)).apply { marginEnd = dp(12) }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(Color.parseColor("#E6F1FF"))
            }
            addView(TextView(this@PermissionGuideActivity).apply {
                text = if (activeStep == null) "✓" else "✈"
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 19f)
                setTextColor(if (activeStep == null) SayHandTheme.EMERALD else SayHandTheme.PRIMARY_BLUE)
                gravity = Gravity.CENTER
                layoutParams = FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
            })
        }
        val heroTexts = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        heroTexts.addView(TextView(this).apply {
            text = if (activeStep == null) "SayHand 已准备就绪" else "设置 SayHand"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 19f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
        })
        heroTexts.addView(TextView(this).apply {
            text = if (activeStep == null) "全部 4 项核心权限已开启" else "第 ${activeIdx + 1} 步，共 4 步"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(SayHandTheme.TEXT_DIM)
        })
        heroRow.addView(iconCircle)
        heroRow.addView(heroTexts)
        mainCard.addView(heroRow)
        mainCard.addView(spacer(14))

        // 4-segment progress bar
        val progRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(5))
        }
        steps.forEachIndexed { i, st ->
            progRow.addView(View(this).apply {
                background = SayHandTheme.roundedRect(
                    when {
                        st.granted -> SayHandTheme.EMERALD
                        i == activeIdx -> SayHandTheme.PRIMARY_BLUE
                        else -> Color.parseColor("#DCE4EE")
                    },
                    dp(99).toFloat(),
                )
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, 1f).apply {
                    if (i < steps.lastIndex) marginEnd = dp(6)
                }
            })
        }
        mainCard.addView(progRow)
        mainCard.addView(spacer(14))

        // Collapsed completed rows above
        steps.filter { it.granted }.forEach { done ->
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(2), dp(6), dp(2), dp(6))
            }
            row.addView(TextView(this).apply {
                text = "✓"
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(SayHandTheme.EMERALD)
                layoutParams = LinearLayout.LayoutParams(dp(22), LinearLayout.LayoutParams.WRAP_CONTENT)
            })
            row.addView(TextView(this).apply {
                text = done.title
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
                setTextColor(SayHandTheme.EMERALD)
            })
            mainCard.addView(row)
        }

        if (activeStep != null) {
            mainCard.addView(spacer(8))
            val inset = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                background = SayHandTheme.roundedRect(Color.parseColor("#F8FBFF"), dp(18).toFloat(), SayHandTheme.CARD_BORDER, 2)
                setPadding(dp(16), dp(15), dp(16), dp(16))
            }
            inset.addView(TextView(this).apply {
                text = activeStep.title
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(SayHandTheme.TEXT_PRIMARY)
            })
            inset.addView(TextView(this).apply {
                text = "${activeStep.step1Text}\n${activeStep.step2Text}"
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
                setTextColor(SayHandTheme.TEXT_MUTED)
                setLineSpacing(dp(3).toFloat(), 1f)
                setPadding(0, dp(6), 0, dp(14))
            })

            val ctaBtn = Button(this).apply {
                text = activeStep.ctaLabel
                isAllCaps = false
                setTextColor(Color.WHITE)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
                typeface = Typeface.DEFAULT_BOLD
                background = SayHandTheme.primaryBluePillDrawable()
                setPadding(dp(16), dp(13), dp(16), dp(13))
                elevation = dp(4).toFloat()
                setOnClickListener { activeStep.onAction() }
            }
            inset.addView(ctaBtn, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
            inset.addView(spacer(14))

            // PhoneDive-style mini schematic visual with orange ① / ② callout badges
            inset.addView(buildSchematicCard(activeStep))

            if (activeStep.id == "a11y" && SayHandAccessibilityService.isRestrictedSettingsLikely()) {
                inset.addView(spacer(10))
                inset.addView(TextView(this).apply {
                    text = "开关灰置受限？点此先去「应用信息」解除受限"
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
                    typeface = Typeface.DEFAULT_BOLD
                    setTextColor(SayHandTheme.PRIMARY_BLUE)
                    gravity = Gravity.CENTER
                    setPadding(0, dp(6), 0, dp(2))
                    setOnClickListener { runNav(KeepAliveHelper.openAppDetails(this@PermissionGuideActivity)) }
                })
            }
            mainCard.addView(inset)
        } else {
            mainCard.addView(spacer(12))
            val startBtn = Button(this).apply {
                text = if (!FloatingBallService.isRunning) "完成并启动悬浮胶囊" else "完成并返回"
                isAllCaps = false
                setTextColor(Color.WHITE)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
                typeface = Typeface.DEFAULT_BOLD
                background = SayHandTheme.primaryBluePillDrawable()
                setPadding(dp(16), dp(13), dp(16), dp(13))
                setOnClickListener {
                    if (!FloatingBallService.isRunning && hasOverlay) {
                        FloatingBallService.start(this@PermissionGuideActivity)
                    }
                    finish()
                }
            }
            mainCard.addView(startBtn, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        }

        // Remaining pending steps preview
        steps.drop(if (activeIdx >= 0) activeIdx + 1 else steps.size).forEach { pending ->
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(4), dp(10), dp(4), dp(2))
            }
            row.addView(View(this).apply {
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(Color.parseColor("#CBD5E1"))
                }
                layoutParams = LinearLayout.LayoutParams(dp(7), dp(7)).apply { marginEnd = dp(10) }
            })
            row.addView(TextView(this).apply {
                text = pending.title
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
                setTextColor(SayHandTheme.TEXT_DIM)
            })
            mainCard.addView(row)
        }

        contentColumn.addView(mainCard)

        if (noticeMessage.isNotEmpty()) {
            contentColumn.addView(spacer(10))
            contentColumn.addView(TextView(this).apply {
                text = noticeMessage
                setTextColor(if (noticeIsError) SayHandTheme.FAIL else SayHandTheme.EMERALD)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
                setPadding(dp(14), dp(10), dp(14), dp(10))
                background = SayHandTheme.roundedRect(
                    if (noticeIsError) SayHandTheme.FAIL_BG else SayHandTheme.ACCENT_BG,
                    dp(14).toFloat(),
                    if (noticeIsError) SayHandTheme.FAIL_BORDER else SayHandTheme.ACCENT_BORDER,
                    1,
                )
                setOnClickListener {
                    noticeMessage = ""
                    render()
                }
            })
        }

        contentColumn.addView(spacer(12))

        // Secondary card: Optional MediaProjection accelerator
        val capCard = card(dp(20).toFloat())
        val capRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val capTextCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(10) }
        }
        capTextCol.addView(TextView(this).apply {
            text = "屏幕采集加速（可选）"
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.DEFAULT_BOLD
        })
        capTextCol.addView(TextView(this).apply {
            text = if (capturing) "正在采集 · 帧数 ${ScreenCaptureService.framesCaptured}" else "消除无障碍截图间隔，看屏反应更快"
            setTextColor(SayHandTheme.TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(2), 0, 0)
        })
        capRow.addView(capTextCol)
        capRow.addView(pillBtn(
            label = if (capturing) "停止" else "授权",
            bg = if (capturing) SayHandTheme.FAIL_BG else SayHandTheme.TRACK_BG,
            fg = if (capturing) SayHandTheme.FAIL else SayHandTheme.TEXT_PRIMARY,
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

        // Accessibility Upgrade Persistence & HyperOS Keep-Alive Card
        val a11yFixCard = card(dp(20).toFloat())
        val sig = SignatureInfoHelper.current(this)
        val hasSecurePerm = SayHandAccessibilityService.hasWriteSecureSettings(this)
        val autoRestoreOn = SayHandAccessibilityService.isAutoRestoreEnabled(this)

        a11yFixCard.addView(TextView(this).apply {
            text = "高级保持与保活 · ${KeepAliveHelper.describeDeviceRom()}"
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.DEFAULT_BOLD
        })
        a11yFixCard.addView(TextView(this).apply {
            text = "签名：${sig.trackLabel}（${sig.sha256Short}…）· targetSdk ${sig.targetSdk}"
            setTextColor(SayHandTheme.TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            setPadding(0, dp(3), 0, dp(10))
        })

        val autoRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(8), dp(12), dp(8))
            background = SayHandTheme.roundedRect(SayHandTheme.INPUT_BG, dp(12).toFloat(), SayHandTheme.CARD_BORDER, 1)
        }
        val autoTextCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) }
        }
        autoTextCol.addView(TextView(this).apply {
            text = "覆盖安装后自动恢复无障碍"
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.DEFAULT_BOLD
        })
        autoTextCol.addView(TextView(this).apply {
            text = if (hasSecurePerm) "已获 WRITE_SECURE_SETTINGS 授权" else "需电脑执行一次 ADB 授权命令"
            setTextColor(if (hasSecurePerm) SayHandTheme.EMERALD else SayHandTheme.TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        })
        autoRow.addView(autoTextCol)
        autoRow.addView(Switch(this).apply {
            isChecked = autoRestoreOn
            setOnCheckedChangeListener { _, checked ->
                SayHandAccessibilityService.setAutoRestoreEnabled(this@PermissionGuideActivity, checked)
            }
        })
        a11yFixCard.addView(autoRow)
        a11yFixCard.addView(spacer(10))

        val fixBtnRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        if (!hasA11y && hasSecurePerm) {
            fixBtnRow.addView(
                pillBtn("一键恢复", SayHandTheme.EMERALD, Color.WHITE) {
                    val (ok, msg) = SayHandAccessibilityService.tryRestoreIfAuthorized(this)
                    setNotice(msg, isError = !ok)
                    render()
                },
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) },
            )
        }
        fixBtnRow.addView(
            pillBtn("复制授权", SayHandTheme.TRACK_BG, SayHandTheme.TEXT_PRIMARY) {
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
            pillBtn("自启动", SayHandTheme.TRACK_BG, SayHandTheme.TEXT_PRIMARY) {
                runNav(KeepAliveHelper.openHyperOsAutoStart(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) },
        )
        fixBtnRow.addView(
            pillBtn("省电策略", SayHandTheme.TRACK_BG, SayHandTheme.TEXT_PRIMARY) {
                runNav(KeepAliveHelper.openHyperOsBatterySaver(this))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        a11yFixCard.addView(fixBtnRow)
        contentColumn.addView(a11yFixCard)
    }

    /** PhoneDive-style schematic mock card with orange ① / ② callout badges. */
    private fun buildSchematicCard(step: StepItem): View {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = SayHandTheme.roundedRect(Color.parseColor("#EEF2F7"), dp(16).toFloat())
            setPadding(dp(12), dp(12), dp(12), dp(12))
        }
        box.addView(TextView(this).apply {
            text = step.schematicLabel
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            setPadding(dp(4), 0, 0, dp(10))
        })

        // Row ①: Highlighted toggle box
        val row1 = FrameLayout(this)
        val toggleBox = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = SayHandTheme.roundedRect(Color.parseColor("#E3ECFF"), dp(12).toFloat(), SayHandTheme.ORANGE_CALLOUT, 3)
            setPadding(dp(14), dp(10), dp(14), dp(10))
            layoutParams = FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT).apply {
                topMargin = dp(8)
                marginEnd = dp(6)
            }
        }
        toggleBox.addView(TextView(this).apply {
            text = step.schematicToggleLabel
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        toggleBox.addView(FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(40), dp(22))
            background = SayHandTheme.pillDrawable(Color.parseColor("#94A3B8"))
            addView(View(this@PermissionGuideActivity).apply {
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(Color.WHITE)
                }
                layoutParams = FrameLayout.LayoutParams(dp(16), dp(16), Gravity.END or Gravity.CENTER_VERTICAL).apply {
                    marginEnd = dp(3)
                }
            })
        })
        row1.addView(toggleBox)
        row1.addView(calloutBadge("1"))
        box.addView(row1)
        box.addView(spacer(6))

        // Row ②: Highlighted Allow button
        val row2 = FrameLayout(this)
        val allowBox = TextView(this).apply {
            text = step.schematicConfirmLabel
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.PRIMARY_BLUE)
            gravity = Gravity.CENTER
            background = SayHandTheme.roundedRect(Color.WHITE, dp(10).toFloat(), SayHandTheme.ORANGE_CALLOUT, 3)
            setPadding(0, dp(9), 0, dp(9))
            layoutParams = FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT).apply {
                topMargin = dp(8)
                marginEnd = dp(6)
            }
        }
        row2.addView(allowBox)
        row2.addView(calloutBadge("2"))
        box.addView(row2)
        return box
    }

    private fun calloutBadge(num: String): TextView = TextView(this).apply {
        text = num
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f)
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(Color.WHITE)
        gravity = Gravity.CENTER
        background = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(SayHandTheme.ORANGE_CALLOUT)
        }
        layoutParams = FrameLayout.LayoutParams(dp(20), dp(20), Gravity.TOP or Gravity.END)
    }

    private fun card(radiusPx: Float): LinearLayout = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(16), dp(16), dp(16), dp(16))
        background = SayHandTheme.cardDrawable(radiusPx)
        elevation = dp(4).toFloat()
    }

    private fun pillBtn(label: String, bg: Int, fg: Int, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.DEFAULT_BOLD
        minWidth = dp(58)
        minimumWidth = dp(58)
        minHeight = dp(34)
        minimumHeight = dp(34)
        setPadding(dp(12), dp(6), dp(12), dp(6))
        background = SayHandTheme.pillDrawable(bg, if (bg == SayHandTheme.CARD_GLASS) SayHandTheme.CARD_BORDER else Color.TRANSPARENT, 1)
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
    }
}
