package com.ufomaker.sayhand

import android.app.Activity
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Bundle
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

        renderDiagnostics()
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
        val milestoneBadge = pill("A0 骨架", COLOR_ACCENT_BG, COLOR_ACCENT_TEXT)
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

        // Core initialization
        var coreInfoJson: JSONObject? = null
        var selfCheckJson: JSONObject? = null
        var runtimeErr: String? = null

        if (SayHandCore.isLoaded) {
            try {
                val initRaw = SayHandCore.nativeInit(filesDir.absolutePath)
                coreInfoJson = JSONObject(initRaw)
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

        // Card 1: Version & core library status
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

        // Card 2: Self-check results
        val checkCard = card()
        val summary = selfCheckJson?.optJSONObject("summary")
        val pass = summary?.optInt("pass") ?: 0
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
            val badgeText = if (overallOk) "PASS $pass · STUB $stub" else "FAIL $fail · PASS $pass"
            checkHeader.addView(
                pill(
                    badgeText,
                    if (overallOk) COLOR_PASS_BG else COLOR_FAIL_BG,
                    if (overallOk) COLOR_PASS_TEXT else COLOR_FAIL_TEXT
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
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
        )

        val footnote = TextView(this).apply {
            text = "里程碑说明：A0 仅完成安卓工程壳与 Rust 核心 JNI 接入；A1 无障碍/截图/悬浮球，A2 语音前台保活，A3 Keystore 与设置页。"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(4), dp(12), dp(4), dp(8))
        }
        contentColumn.addView(footnote)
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
        resources.displayMetrics
    ).toInt()

    companion object {
        private val COLOR_BG = Color.parseColor("#0B0F14")
        private val COLOR_CARD = Color.parseColor("#131A24")
        private val COLOR_BORDER = Color.parseColor("#243041")
        private val COLOR_TEXT_PRIMARY = Color.parseColor("#F1F5F9")
        private val COLOR_TEXT_MUTED = Color.parseColor("#94A3B8")
        private val COLOR_TEXT_DIM = Color.parseColor("#64748B")
        private val COLOR_ACCENT_BG = Color.parseColor("#0F2D24")
        private val COLOR_ACCENT_TEXT = Color.parseColor("#34D399")
        private val COLOR_PASS_BG = Color.parseColor("#0D2B22")
        private val COLOR_PASS_TEXT = Color.parseColor("#34D399")
        private val COLOR_STUB_BG = Color.parseColor("#2E2411")
        private val COLOR_STUB_TEXT = Color.parseColor("#FBBF24")
        private val COLOR_FAIL_BG = Color.parseColor("#33151B")
        private val COLOR_FAIL_TEXT = Color.parseColor("#FB7185")
    }
}
