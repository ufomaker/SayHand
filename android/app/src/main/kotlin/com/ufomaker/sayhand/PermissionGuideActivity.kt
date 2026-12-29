package com.ufomaker.sayhand

import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.media.projection.MediaProjectionManager
import android.net.Uri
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
 * Dedicated permission & accessibility service guide page (A1).
 */
class PermissionGuideActivity : Activity() {

    private lateinit var contentColumn: LinearLayout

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
        if (requestCode == REQ_MEDIA_PROJECTION && resultCode == RESULT_OK && data != null) {
            ScreenCaptureService.start(this, resultCode, data)
            render()
        }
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
            text = "SayHand A1 手脚需要三项系统权限：无障碍操控、屏幕采集（MediaProjection）和悬浮窗。"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(0, dp(6), 0, dp(14))
        })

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
        a11yCard.addView(spacer(10))
        val a11yBtns = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        a11yBtns.addView(
            actionBtn("打开无障碍设置", COLOR_ACCENT, Color.parseColor("#0B0F14")) {
                startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        a11yBtns.addView(
            actionBtn("打开应用信息", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                    data = Uri.parse("package:$packageName")
                })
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
                    ScreenCaptureService.stop(this)
                    render()
                } else {
                    val mpm = getSystemService(MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
                    @Suppress("DEPRECATION")
                    startActivityForResult(mpm.createScreenCaptureIntent(), REQ_MEDIA_PROJECTION)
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
                startActivity(
                    Intent(
                        Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                        Uri.parse("package:$packageName"),
                    )
                )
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
                    FloatingBallService.stop(this)
                } else if (Settings.canDrawOverlays(this)) {
                    FloatingBallService.start(this)
                } else {
                    startActivity(
                        Intent(
                            Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                            Uri.parse("package:$packageName"),
                        )
                    )
                }
                render()
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        ovCard.addView(ovBtns)
        contentColumn.addView(ovCard)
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
