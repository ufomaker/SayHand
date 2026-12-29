package com.ufomaker.sayhand

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * SayHand A3 Settings & Account Activity:
 * - Secret keys (`provider_key`, `voice_key`, `admin_key`) are encrypted via Android Keystore (AES-256-GCM).
 * - Legacy A2 plaintext keys inside `settings.json` are migrated automatically on core init.
 * - Integrates ChatGPT subscription OAuth (reusing core PKCE + loopback + RS256 JWKS flow).
 * - Integrates honest quota & budget display (reusing core `crate::quota`).
 */
class SettingsActivity : Activity() {

    private val uiHandler = Handler(Looper.getMainLooper())
    private var isResumed = false
    private var lastAuthUrl = ""

    // Banners
    private lateinit var storageBanner: TextView
    private lateinit var statusBanner: TextView

    // Auth / Account views
    private lateinit var authApiKeyBtn: Button
    private lateinit var authChatGptBtn: Button
    private lateinit var acctStatusPill: TextView
    private lateinit var acctDetailText: TextView
    private lateinit var acctLoginBtn: Button
    private lateinit var acctSwitchBtn: Button
    private lateinit var acctCancelBtn: Button
    private lateinit var acctLogoutBtn: Button
    private lateinit var acctCopyUrlBtn: Button
    private lateinit var acctUsageBtn: Button

    // Main model & voice inputs
    private lateinit var providerUrlInput: EditText
    private lateinit var providerModelInput: EditText
    private lateinit var providerKeyInput: EditText
    private lateinit var providerKeyHint: TextView
    private lateinit var twiceSwitch: Switch

    private lateinit var liveUrlInput: EditText
    private lateinit var liveModelInput: EditText
    private lateinit var transcribeUrlInput: EditText
    private lateinit var transcribeModelInput: EditText
    private lateinit var voiceKeyInput: EditText
    private lateinit var voiceKeyHint: TextView

    // Audio & proxy
    private lateinit var rate16kBtn: Button
    private lateinit var rate48kBtn: Button
    private lateinit var modePttBtn: Button
    private lateinit var modeOpenBtn: Button
    private lateinit var proxyInput: EditText

    // Quota & budget
    private lateinit var quotaSourcePill: TextView
    private lateinit var quotaRealBalText: TextView
    private lateinit var quotaReasonText: TextView
    private lateinit var quotaBreakdownText: TextView
    private lateinit var quotaNoticeText: TextView
    private lateinit var quotaRefreshBtn: Button
    private lateinit var quotaBillingBtn: Button
    private lateinit var budgetTotalInput: EditText
    private lateinit var budgetSinceInput: EditText
    private lateinit var budgetRefreshInput: EditText
    private lateinit var showOnBallSwitch: Switch
    private lateinit var adminKeyInput: EditText
    private lateinit var adminKeyHint: TextView

    private var selectedAuthMode = "api_key"
    private var selectedRate = 16000
    private var selectedMode = "ptt"
    private var showProviderKey = false
    private var showVoiceKey = false
    private var showAdminKey = false
    private var currentBillingUrl = URL_OPENAI_BILLING

    private val pollTicker = object : Runnable {
        override fun run() {
            if (!isResumed || isFinishing || isDestroyed) return
            val oauthWaiting = refreshAccountViews()
            val quotaRefreshing = refreshQuotaViews()
            if (oauthWaiting || quotaRefreshing) {
                uiHandler.postDelayed(this, 600L)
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
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(20), dp(18), dp(32))
        }
        root.addView(column)
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }

        // Header
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        header.addView(TextView(this).apply {
            text = "设置与账号 · v${BuildConfig.VERSION_NAME}"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 22f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        header.addView(pillBtn("返回", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { finish() })
        column.addView(header)
        column.addView(spacer(10))

        // Keystore security banner (updated dynamically from core storage_info)
        storageBanner = noteBox(
            "正在检查 Android Keystore 存储状态...",
            COLOR_ACCENT,
            COLOR_PASS_BG,
        )
        column.addView(storageBanner)
        column.addView(spacer(8))

        statusBanner = TextView(this).apply {
            visibility = View.GONE
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(12), dp(8), dp(12), dp(8))
            background = GradientDrawable().apply {
                setColor(COLOR_PASS_BG)
                cornerRadius = dp(8).toFloat()
            }
        }
        column.addView(statusBanner)
        column.addView(spacer(10))

        // Card 1: Account & Auth Mode (ChatGPT OAuth + API Key)
        val acctCard = card()
        val acctHeader = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        acctHeader.addView(sectionTitle("账号与认证").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        acctStatusPill = statusPill("未登录", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
        acctHeader.addView(acctStatusPill)
        acctCard.addView(acctHeader)
        acctCard.addView(spacer(8))

        acctCard.addView(fieldLabel("主模型认证方式"))
        val authRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        authApiKeyBtn = choiceBtn("API Key") {
            selectedAuthMode = "api_key"
            updateChoiceStyles()
        }
        authChatGptBtn = choiceBtn("ChatGPT 订阅") {
            selectedAuthMode = "chatgpt"
            updateChoiceStyles()
        }
        authRow.addView(authApiKeyBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        authRow.addView(authChatGptBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        acctCard.addView(authRow)
        acctCard.addView(spacer(8))

        acctDetailText = TextView(this).apply {
            text = "复用核心 OAuth PKCE + 本地回调（127.0.0.1）+ RS256 校验，令牌加密存入 Keystore。"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setLineSpacing(dp(2).toFloat(), 1f)
        }
        acctCard.addView(acctDetailText)
        acctCard.addView(spacer(8))

        val acctBtnRow1 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        acctLoginBtn = pillBtn("ChatGPT 登录", COLOR_ACCENT_BG, COLOR_ACCENT) { startChatGptLogin(false) }
        acctSwitchBtn = pillBtn("换号登录", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { startChatGptLogin(true) }
        acctBtnRow1.addView(acctLoginBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.2f).apply { marginEnd = dp(8) })
        acctBtnRow1.addView(acctSwitchBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        acctCard.addView(acctBtnRow1)
        acctCard.addView(spacer(6))

        val acctBtnRow2 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        acctCancelBtn = pillBtn("取消登录", COLOR_WARN_BG, COLOR_WARN) { cancelChatGptLogin() }.apply {
            visibility = View.GONE
        }
        acctCopyUrlBtn = pillBtn("复制登录链接", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { copyLastAuthUrl() }.apply {
            visibility = View.GONE
        }
        acctLogoutBtn = pillBtn("退出登录", COLOR_FAIL_BG, COLOR_FAIL) { logoutChatGpt() }.apply {
            visibility = View.GONE
        }
        acctUsageBtn = pillBtn("订阅用量 ↗", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { openExternalUrl(URL_CHATGPT_USAGE) }
        acctBtnRow2.addView(acctCancelBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) })
        acctBtnRow2.addView(acctCopyUrlBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) })
        acctBtnRow2.addView(acctLogoutBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) })
        acctBtnRow2.addView(acctUsageBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        acctCard.addView(acctBtnRow2)
        column.addView(acctCard)
        column.addView(spacer(12))

        // Card 2: Main model provider
        val providerCard = card()
        providerCard.addView(sectionTitle("主模型（小马网关，可改）"))
        providerCard.addView(spacer(8))
        providerUrlInput = labeledInput(
            providerCard,
            "Provider 地址",
            "例如 https://your-gateway.example/v1（留空待填）",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        providerModelInput = labeledInput(
            providerCard,
            "主模型名称",
            "gpt-6.1-terra",
            InputType.TYPE_CLASS_TEXT,
        )
        val (pKeyEdit, pKeyHintView) = secretInputWithClear(
            providerCard,
            "主模型 API Key（Android Keystore 加密存储）",
            "输入新 Key 覆盖，留空保持原值",
            isVisible = { showProviderKey },
            onToggle = {
                showProviderKey = !showProviderKey
                applyPasswordToggle(providerKeyInput, showProviderKey)
            },
            onClear = { clearSingleKey("provider_key", "主模型 API Key") },
        )
        providerKeyInput = pKeyEdit
        providerKeyHint = pKeyHintView

        providerCard.addView(spacer(8))
        twiceSwitch = switchRow(
            providerCard,
            "双发竞速 (twice)",
            "带截图请求同时发两次，取先返回的结果（花费约 2 倍，适合慢节点/DeepSeek）",
            false,
        )
        column.addView(providerCard)
        column.addView(spacer(12))

        // Card 3: Voice endpoints
        val voiceCard = card()
        voiceCard.addView(sectionTitle("语音链路（默认走官方 OpenAI）"))
        voiceCard.addView(spacer(8))
        liveUrlInput = labeledInput(
            voiceCard,
            "实时语音 Live 地址 (live_url)",
            "https://api.openai.com/v1",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        liveModelInput = labeledInput(
            voiceCard,
            "实时语音模型（留空则走 Gate + 转写）",
            "gpt-live-1.2",
            InputType.TYPE_CLASS_TEXT,
        )
        transcribeUrlInput = labeledInput(
            voiceCard,
            "整段转写地址 (transcribe_url)",
            "https://api.openai.com/v1",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        transcribeModelInput = labeledInput(
            voiceCard,
            "转写模型",
            "gpt-transcribe",
            InputType.TYPE_CLASS_TEXT,
        )
        val (vKeyEdit, vKeyHintView) = secretInputWithClear(
            voiceCard,
            "语音官方 API Key（独立于网关 Key，防误发）",
            "输入新 Key 覆盖，留空保持原值",
            isVisible = { showVoiceKey },
            onToggle = {
                showVoiceKey = !showVoiceKey
                applyPasswordToggle(voiceKeyInput, showVoiceKey)
            },
            onClear = { clearSingleKey("voice_key", "语音 API Key") },
        )
        voiceKeyInput = vKeyEdit
        voiceKeyHint = vKeyHintView
        column.addView(voiceCard)
        column.addView(spacer(12))

        // Card 4: Audio & Proxy
        val audioCard = card()
        audioCard.addView(sectionTitle("音频采集与网络代理"))
        audioCard.addView(spacer(8))

        audioCard.addView(fieldLabel("AudioRecord 采样率（核心自动重采样至 24kHz）"))
        val rateRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        rate16kBtn = choiceBtn("16000 Hz（省流量）") {
            selectedRate = 16000
            updateChoiceStyles()
        }
        rate48kBtn = choiceBtn("48000 Hz（高保真）") {
            selectedRate = 48000
            updateChoiceStyles()
        }
        rateRow.addView(rate16kBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        rateRow.addView(rate48kBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        audioCard.addView(rateRow)
        audioCard.addView(spacer(10))

        audioCard.addView(fieldLabel("默认语音模式"))
        val modeRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        modePttBtn = choiceBtn("按键说话 (PTT)") {
            selectedMode = "ptt"
            updateChoiceStyles()
        }
        modeOpenBtn = choiceBtn("常开实时语音") {
            selectedMode = "open_mic"
            updateChoiceStyles()
        }
        modeRow.addView(modePttBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        modeRow.addView(modeOpenBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        audioCard.addView(modeRow)
        audioCard.addView(spacer(10))

        proxyInput = labeledInput(
            audioCard,
            "HTTP 代理地址（留空直连，或填 none 强制直连）",
            "例如 http://127.0.0.1:7890",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        column.addView(audioCard)
        column.addView(spacer(12))

        // Card 5: Quota & Budget
        val quotaCard = card()
        val quotaHeader = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        quotaHeader.addView(sectionTitle("额度与预算").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        quotaSourcePill = statusPill("未连接账号", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
        quotaHeader.addView(quotaSourcePill)
        quotaCard.addView(quotaHeader)
        quotaCard.addView(spacer(8))

        val balBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
        }
        balBox.addView(TextView(this).apply {
            text = "官方真实余额（含赠送额度）"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        })
        quotaRealBalText = TextView(this).apply {
            text = "读取中..."
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(0, dp(2), 0, dp(2))
        }
        balBox.addView(quotaRealBalText)
        quotaReasonText = TextView(this).apply {
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setLineSpacing(dp(2).toFloat(), 1f)
        }
        balBox.addView(quotaReasonText)
        quotaCard.addView(balBox)
        quotaCard.addView(spacer(8))

        quotaBreakdownText = TextView(this).apply {
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
            setLineSpacing(dp(3).toFloat(), 1f)
        }
        quotaCard.addView(quotaBreakdownText)
        quotaCard.addView(spacer(6))

        quotaNoticeText = TextView(this).apply {
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setLineSpacing(dp(2).toFloat(), 1f)
        }
        quotaCard.addView(quotaNoticeText)
        quotaCard.addView(spacer(8))

        val quotaBtnRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        quotaRefreshBtn = pillBtn("立即刷新额度", COLOR_ACCENT_BG, COLOR_ACCENT) { triggerQuotaRefresh() }
        quotaBillingBtn = pillBtn("官方账单 ↗", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { openExternalUrl(currentBillingUrl) }
        quotaBtnRow.addView(quotaRefreshBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.2f).apply { marginEnd = dp(8) })
        quotaBtnRow.addView(quotaBillingBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        quotaCard.addView(quotaBtnRow)
        quotaCard.addView(spacer(12))

        budgetTotalInput = labeledInput(
            quotaCard,
            "总预算金额 (USD，0=未设置；用于估算剩余)",
            "例如 20.00",
            InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL,
        )

        quotaCard.addView(fieldLabel("预算统计起始日期 (YYYY-MM-DD，留空为全部/当月)"))
        val sinceRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        budgetSinceInput = EditText(this).apply {
            hint = "留空或 2026-12-29"
            inputType = InputType.TYPE_CLASS_TEXT
            isSingleLine = true
            setTextColor(COLOR_TEXT_PRIMARY)
            setHintTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.MONOSPACE
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(8).toFloat()
            }
        }
        val todayBtn = pillBtn("今日起", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            budgetSinceInput.setText(SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date()))
        }
        sinceRow.addView(budgetSinceInput, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        sinceRow.addView(todayBtn)
        quotaCard.addView(sinceRow)
        quotaCard.addView(spacer(10))

        budgetRefreshInput = labeledInput(
            quotaCard,
            "自动刷新间隔 (秒，0=关闭，范围 30~3600)",
            "300",
            InputType.TYPE_CLASS_NUMBER,
        )
        showOnBallSwitch = switchRow(
            quotaCard,
            "悬浮球显示额度摘要",
            "展开悬浮球面板时同步展示预算估算/真实余额",
            true,
        )
        quotaCard.addView(spacer(8))

        val (aKeyEdit, aKeyHintView) = secretInputWithClear(
            quotaCard,
            "OpenAI Admin Key（选填，sk-admin-... 用于同步官方 Costs）",
            "输入新 Admin Key 覆盖，留空保持原值",
            isVisible = { showAdminKey },
            onToggle = {
                showAdminKey = !showAdminKey
                applyPasswordToggle(adminKeyInput, showAdminKey)
            },
            onClear = { clearSingleKey("admin_key", "OpenAI Admin Key") },
        )
        adminKeyInput = aKeyEdit
        adminKeyHint = aKeyHintView

        column.addView(quotaCard)
        column.addView(spacer(16))

        // Action buttons
        val saveBtn = pillBtn("保存设置", COLOR_ACCENT, Color.parseColor("#0B0F14")) { saveSettings() }.apply {
            setPadding(dp(16), dp(14), dp(16), dp(14))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
        }
        column.addView(saveBtn, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        column.addView(spacer(10))

        val subRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        subRow.addView(
            pillBtn("恢复默认地址", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { resetDefaults() },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        subRow.addView(
            pillBtn("清空全部 Key", COLOR_FAIL_BG, COLOR_FAIL) { clearAllKeys() },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        column.addView(subRow)

        loadSettings()
    }

    override fun onResume() {
        super.onResume()
        isResumed = true
        val oauthWaiting = refreshAccountViews()
        val quotaRefreshing = refreshQuotaViews()
        if (oauthWaiting || quotaRefreshing) {
            uiHandler.removeCallbacks(pollTicker)
            uiHandler.postDelayed(pollTicker, 500L)
        }
    }

    override fun onPause() {
        isResumed = false
        uiHandler.removeCallbacks(pollTicker)
        super.onPause()
    }

    private fun loadSettings() {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法读取设置", isError = true)
            updateStorageBanner("core_not_loaded", false, "Rust 核心未加载", true)
            return
        }
        try {
            SayHandCore.nativeInit(filesDir.absolutePath)
            val obj = JSONObject(SayHandCore.nativeLoadSettingsForEdit())
            applyLoadedSettings(obj)
            refreshAccountViews()
            refreshQuotaViews()
        } catch (t: Throwable) {
            showStatus("读取设置失败：${t.message}", isError = true)
        }
    }

    private fun applyLoadedSettings(obj: JSONObject) {
        providerUrlInput.setText(obj.optString("provider_url", ""))
        providerModelInput.setText(obj.optString("provider_model", "gpt-6.1-terra"))
        selectedAuthMode = if (obj.optString("auth_mode", "api_key") == "chatgpt") "chatgpt" else "api_key"
        twiceSwitch.isChecked = obj.optBoolean("twice", false)
        liveUrlInput.setText(obj.optString("live_url", "https://api.openai.com/v1"))
        liveModelInput.setText(obj.optString("live_model", "gpt-live-1.2"))
        transcribeUrlInput.setText(obj.optString("transcribe_url", "https://api.openai.com/v1"))
        transcribeModelInput.setText(obj.optString("transcribe_model", "gpt-transcribe"))
        proxyInput.setText(obj.optString("proxy", ""))
        selectedRate = if (obj.optInt("sample_rate", 16000) == 48000) 48000 else 16000
        selectedMode = if (obj.optString("voice_mode", "ptt") == "open_mic") "open_mic" else "ptt"

        val totalUsd = obj.optDouble("budget_total_usd", 0.0)
        budgetTotalInput.setText(if (totalUsd > 0.0) String.format(Locale.US, "%.2f", totalUsd) else "")
        budgetSinceInput.setText(obj.optString("budget_since", ""))
        budgetRefreshInput.setText(obj.optLong("budget_refresh_s", 300L).toString())
        showOnBallSwitch.isChecked = obj.optBoolean("show_on_ball", true)

        updateKeyHint(providerKeyHint, obj.optBoolean("has_provider_key", false), obj.optString("provider_key_mask", ""))
        updateKeyHint(voiceKeyHint, obj.optBoolean("has_voice_key", false), obj.optString("voice_key_mask", ""))
        updateKeyHint(adminKeyHint, obj.optBoolean("has_admin_key", false), obj.optString("admin_key_mask", ""))

        // Clear password input boxes so raw keys never sit exposed in view state.
        providerKeyInput.setText("")
        voiceKeyInput.setText("")
        adminKeyInput.setText("")

        updateStorageBanner(
            obj.optString("storage", "unknown"),
            obj.optBoolean("migrated_from_a2", false),
            obj.optString("migration_note", ""),
            obj.optBoolean("plaintext_keys_on_disk", false),
        )
        updateChoiceStyles()
    }

    private fun updateKeyHint(view: TextView, hasKey: Boolean, mask: String) {
        if (hasKey) {
            view.text = "当前状态：已用 Keystore 加密保存（$mask），留空保存将保留原 Key"
            view.setTextColor(COLOR_ACCENT)
        } else {
            view.text = "当前状态：未保存"
            view.setTextColor(COLOR_TEXT_DIM)
        }
    }

    private fun updateStorageBanner(mode: String, migrated: Boolean, note: String, hasPlaintext: Boolean) {
        when {
            hasPlaintext || mode.contains("error") || mode == "keystore_not_initialized" -> {
                storageBanner.text = "存储状态异常（$mode）：${note.ifEmpty { "请检查 Android Keystore 可用性" }}"
                storageBanner.setTextColor(COLOR_FAIL)
                (storageBanner.background as? GradientDrawable)?.setColor(COLOR_FAIL_BG)
            }
            migrated -> {
                storageBanner.text = "已迁移至 Android Keystore（AES-256-GCM）：$note"
                storageBanner.setTextColor(COLOR_ACCENT)
                (storageBanner.background as? GradientDrawable)?.setColor(COLOR_PASS_BG)
            }
            else -> {
                storageBanner.text = "安全存储：全部 API Key 与 OAuth 令牌均通过 Android Keystore（AES-256-GCM）加密存储，settings.json 不含明文 Key。"
                storageBanner.setTextColor(COLOR_ACCENT)
                (storageBanner.background as? GradientDrawable)?.setColor(COLOR_PASS_BG)
            }
        }
    }

    private fun saveSettings() {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法保存设置", isError = true)
            return
        }
        val totalStr = budgetTotalInput.text.toString().trim()
        val totalVal = if (totalStr.isEmpty()) {
            0.0
        } else {
            val parsed = totalStr.toDoubleOrNull()
            if (parsed == null || !parsed.isFinite() || parsed < 0.0) {
                showStatus("总预算金额无效，请输入非负数字（例如 20.00）或留空", isError = true)
                return
            }
            parsed
        }
        val refreshStr = budgetRefreshInput.text.toString().trim()
        val refreshVal = if (refreshStr.isEmpty()) {
            300L
        } else {
            val parsed = refreshStr.toLongOrNull()
            if (parsed == null || (parsed != 0L && parsed !in 30L..3600L)) {
                showStatus("自动刷新间隔无效，请输入 0（关闭）或 30~3600 之间的整数秒", isError = true)
                return
            }
            parsed
        }
        val payload = JSONObject().apply {
            put("provider_url", providerUrlInput.text.toString().trim())
            put("provider_model", providerModelInput.text.toString().trim())
            put("auth_mode", selectedAuthMode)
            put("twice", twiceSwitch.isChecked)
            put("live_url", liveUrlInput.text.toString().trim())
            put("live_model", liveModelInput.text.toString().trim())
            put("transcribe_url", transcribeUrlInput.text.toString().trim())
            put("transcribe_model", transcribeModelInput.text.toString().trim())
            put("sample_rate", selectedRate)
            put("voice_mode", selectedMode)
            put("proxy", proxyInput.text.toString().trim())
            put("budget_total_usd", totalVal)
            put("budget_since", budgetSinceInput.text.toString().trim())
            put("budget_refresh_s", refreshVal)
            put("show_on_ball", showOnBallSwitch.isChecked)

            // Only include key fields when user typed a new value (blank preserves stored secret).
            val pKey = providerKeyInput.text.toString().trim()
            if (pKey.isNotEmpty()) put("provider_key", pKey)
            val vKey = voiceKeyInput.text.toString().trim()
            if (vKey.isNotEmpty()) put("voice_key", vKey)
            val aKey = adminKeyInput.text.toString().trim()
            if (aKey.isNotEmpty()) put("admin_key", aKey)
        }
        try {
            val res = JSONObject(SayHandCore.nativeSaveSettings(payload.toString()))
            if (res.optBoolean("ok", false)) {
                val updated = res.optJSONObject("settings")
                if (updated != null) {
                    applyLoadedSettings(updated)
                }
                refreshQuotaViews()
                showStatus("已保存设置（Keystore 加密，twice=${if (twiceSwitch.isChecked) "开" else "关"}，采样率 ${selectedRate}Hz）", isError = false)
            } else {
                showStatus("保存失败：${res.optString("error", "未知错误")}", isError = true)
            }
        } catch (t: Throwable) {
            showStatus("保存异常：${t.message}", isError = true)
        }
    }

    private fun startChatGptLogin(fresh: Boolean) {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法启动登录", isError = true)
            return
        }
        try {
            val res = JSONObject(SayHandCore.nativeStartChatGptLogin(fresh))
            if (!res.optBoolean("ok", false)) {
                showStatus("启动 ChatGPT 登录失败：${res.optString("error", "未知错误")}", isError = true)
                refreshAccountViews()
                return
            }
            val url = res.optString("url", "")
            lastAuthUrl = url
            refreshAccountViews()
            uiHandler.removeCallbacks(pollTicker)
            uiHandler.postDelayed(pollTicker, 600L)
            if (url.isNotEmpty()) {
                val opened = openExternalUrl(url)
                if (opened) {
                    showStatus("已打开系统浏览器，请在网页完成授权后返回本页（回调 127.0.0.1）", isError = false)
                } else {
                    showStatus("未找到系统浏览器，请点击「复制登录链接」手动打开", isError = true)
                }
            }
        } catch (t: Throwable) {
            showStatus("启动登录异常：${t.message}", isError = true)
        }
    }

    private fun cancelChatGptLogin() {
        if (!SayHandCore.isLoaded) return
        try {
            SayHandCore.nativeCancelChatGptLogin()
            lastAuthUrl = ""
            refreshAccountViews()
            showStatus("已取消 ChatGPT 登录", isError = false)
        } catch (t: Throwable) {
            showStatus("取消登录异常：${t.message}", isError = true)
        }
    }

    private fun logoutChatGpt() {
        if (!SayHandCore.isLoaded) return
        try {
            val res = JSONObject(SayHandCore.nativeChatGptLogout())
            if (res.optBoolean("ok", false)) {
                showStatus("已退出 ChatGPT 登录并清除本地令牌", isError = false)
            } else {
                showStatus("退出登录失败：${res.optString("error")}", isError = true)
            }
            refreshAccountViews()
            refreshQuotaViews()
        } catch (t: Throwable) {
            showStatus("退出登录异常：${t.message}", isError = true)
        }
    }

    private fun copyLastAuthUrl() {
        if (lastAuthUrl.isEmpty()) return
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("SayHand ChatGPT Login", lastAuthUrl))
        showStatus("已复制登录链接到剪贴板", isError = false)
    }

    private fun refreshAccountViews(): Boolean {
        if (!SayHandCore.isLoaded) return false
        return try {
            val st = JSONObject(SayHandCore.nativeChatGptStatus())
            val state = st.optString("state", "idle")
            val signedIn = st.optBoolean("signed_in", false)
            val email = st.optString("email", "")
            val expiresIn = st.optLong("expires_in_s", 0L)
            val err = st.optString("error", "")
            val url = st.optString("auth_url", "")
            if (url.isNotEmpty()) lastAuthUrl = url

            val (pillText, bg, fg) = when (state) {
                "waiting_browser" -> Triple("等待授权", COLOR_WARN_BG, COLOR_WARN)
                "signed_in" -> Triple("已登录", COLOR_PASS_BG, COLOR_ACCENT)
                "error" -> Triple("异常", COLOR_FAIL_BG, COLOR_FAIL)
                "cancelled" -> Triple("已取消", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
                else -> Triple("未登录", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
            }
            acctStatusPill.text = pillText
            acctStatusPill.setTextColor(fg)
            (acctStatusPill.background as? GradientDrawable)?.setColor(bg)

            acctDetailText.text = when (state) {
                "waiting_browser" -> "已在浏览器发起 OAuth PKCE 登录，等待本地回调 http://127.0.0.1/auth/callback ..."
                "signed_in" -> "当前账号：${if (email.isEmpty()) "ChatGPT" else email} · 令牌剩余 ${expiresIn / 60} 分钟（到期自动续期）"
                "error" -> "登录异常：$err"
                else -> "复用核心 OAuth PKCE + 本地回调（127.0.0.1）+ RS256 校验，令牌加密存入 Keystore。"
            }
            acctCancelBtn.visibility = if (state == "waiting_browser") View.VISIBLE else View.GONE
            acctCopyUrlBtn.visibility = if (state == "waiting_browser" && lastAuthUrl.isNotEmpty()) View.VISIBLE else View.GONE
            acctLogoutBtn.visibility = if (signedIn) View.VISIBLE else View.GONE
            state == "waiting_browser"
        } catch (t: Throwable) {
            acctStatusPill.text = "读取异常"
            acctStatusPill.setTextColor(COLOR_FAIL)
            (acctStatusPill.background as? GradientDrawable)?.setColor(COLOR_FAIL_BG)
            acctDetailText.text = "读取账号状态失败：${t.javaClass.simpleName}: ${t.message}"
            false
        }
    }

    private fun triggerQuotaRefresh() {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法刷新额度", isError = true)
            return
        }
        try {
            SayHandCore.nativeRefreshQuota()
            showStatus("已发起额度刷新...", isError = false)
            refreshQuotaViews()
            uiHandler.removeCallbacks(pollTicker)
            uiHandler.postDelayed(pollTicker, 350L)
        } catch (t: Throwable) {
            showStatus("刷新额度异常：${t.message}", isError = true)
        }
    }

    private fun refreshQuotaViews(): Boolean {
        if (!SayHandCore.isLoaded) return false
        return try {
            val q = JSONObject(SayHandCore.nativeQuotaStatus())
            val provider = q.optString("provider", "none")
            val sourceLabel = q.optString("source_label", "未连接账号")
            val realAvail = q.optBoolean("real_balance_available", false)
            val realText = q.optString("real_balance_text", "无法获取")
            val realReason = if (q.isNull("real_balance_reason")) "" else q.optString("real_balance_reason", "")
            val refreshing = q.optBoolean("refreshing", false)
            val hasTotal = !q.isNull("total")
            val total = q.optDouble("total", 0.0)
            val hasOfficial = !q.isNull("official_used")
            val officialUsed = q.optDouble("official_used", 0.0)
            val localUsed = q.optDouble("local_used", 0.0)
            val todayUsed = q.optDouble("today_used", 0.0)
            val overBudget = q.optBoolean("over_budget", false)
            val overAmount = q.optDouble("over_amount", 0.0)
            val hasRem = !q.isNull("remaining")
            val remaining = q.optDouble("remaining", 0.0)
            val updatedAt = if (q.isNull("updated_at")) "" else q.optString("updated_at", "")
            val notice = if (q.isNull("notice")) "" else q.optString("notice", "")
            val lastErr = if (q.isNull("last_error")) "" else q.optString("last_error", "")

            currentBillingUrl = when (provider) {
                "deepseek" -> URL_DEEPSEEK_USAGE
                "chatgpt_plan" -> URL_CHATGPT_USAGE
                else -> URL_OPENAI_BILLING
            }

            quotaSourcePill.text = if (refreshing) "刷新中..." else sourceLabel
            val (sbg, sfg) = when {
                overBudget -> COLOR_FAIL_BG to COLOR_FAIL
                realAvail -> COLOR_PASS_BG to COLOR_ACCENT
                provider == "chatgpt_plan" -> COLOR_PENDING_BG to COLOR_PENDING
                else -> COLOR_CHIP_BG to COLOR_TEXT_MUTED
            }
            quotaSourcePill.setTextColor(sfg)
            (quotaSourcePill.background as? GradientDrawable)?.setColor(sbg)

            quotaRealBalText.text = realText
            quotaRealBalText.setTextColor(if (realAvail) COLOR_ACCENT else if (provider == "none") COLOR_TEXT_MUTED else COLOR_WARN)
            quotaReasonText.text = if (lastErr.isNotEmpty()) "$realReason\n最近网络错误：$lastErr" else realReason

            val lines = mutableListOf<String>()
            if (hasTotal) lines.add("总预算：$${String.format(Locale.US, "%.2f", total)}")
            if (hasOfficial) lines.add("官方已用 (Costs，延迟)：$${String.format(Locale.US, "%.2f", officialUsed)}")
            lines.add("本地已用：$${String.format(Locale.US, "%.4f", localUsed)}（今日 $${String.format(Locale.US, "%.4f", todayUsed)}）")
            if (hasTotal && !realAvail) {
                if (overBudget) {
                    lines.add("剩余（预算估算）：超支 $${String.format(Locale.US, "%.2f", overAmount)}")
                } else if (hasRem) {
                    lines.add("剩余（预算估算）：$${String.format(Locale.US, "%.2f", remaining)}")
                }
            }
            if (updatedAt.isNotEmpty()) lines.add("最近刷新：$updatedAt")
            quotaBreakdownText.text = lines.joinToString("\n")
            quotaNoticeText.text = notice
            quotaRefreshBtn.isEnabled = !refreshing
            quotaRefreshBtn.text = if (refreshing) "刷新中..." else "立即刷新额度"
            refreshing
        } catch (t: Throwable) {
            quotaSourcePill.text = "读取异常"
            quotaSourcePill.setTextColor(COLOR_FAIL)
            (quotaSourcePill.background as? GradientDrawable)?.setColor(COLOR_FAIL_BG)
            quotaRealBalText.text = "无法读取"
            quotaRealBalText.setTextColor(COLOR_FAIL)
            quotaReasonText.text = "读取额度状态失败：${t.javaClass.simpleName}: ${t.message}"
            quotaRefreshBtn.isEnabled = true
            quotaRefreshBtn.text = "立即刷新额度"
            false
        }
    }

    private fun openExternalUrl(url: String): Boolean {
        return try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
            true
        } catch (_: ActivityNotFoundException) {
            showStatus("未找到可打开网页的浏览器应用：$url", isError = true)
            false
        } catch (t: Throwable) {
            showStatus("打开链接失败：${t.javaClass.simpleName}: ${t.message}", isError = true)
            false
        }
    }

    private fun resetDefaults() {
        providerUrlInput.setText("")
        providerModelInput.setText("gpt-6.1-terra")
        selectedAuthMode = "api_key"
        twiceSwitch.isChecked = false
        liveUrlInput.setText("https://api.openai.com/v1")
        liveModelInput.setText("gpt-live-1.2")
        transcribeUrlInput.setText("https://api.openai.com/v1")
        transcribeModelInput.setText("gpt-transcribe")
        proxyInput.setText("")
        selectedRate = 16000
        selectedMode = "ptt"
        updateChoiceStyles()
        showStatus("已填入默认值（语音走官方 OpenAI，主模型留空待填小马网关，twice 关闭）；点击「保存设置」生效", isError = false)
    }

    private fun clearSingleKey(name: String, label: String) {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法清除 $label", isError = true)
            return
        }
        try {
            val res = JSONObject(SayHandCore.nativeClearKey(name))
            if (res.optBoolean("ok", false)) {
                val latest = JSONObject(SayHandCore.nativeLoadSettingsForEdit())
                applyLoadedSettings(latest)
                refreshQuotaViews()
                showStatus("已清除 $label（Keystore 密文文件已删除）", isError = false)
            } else {
                showStatus("清除失败：${res.optString("error")}", isError = true)
            }
        } catch (t: Throwable) {
            showStatus("清除异常：${t.message}", isError = true)
        }
    }

    private fun clearAllKeys() {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法清空 Key", isError = true)
            return
        }
        try {
            val res = JSONObject(SayHandCore.nativeClearKeys())
            if (res.optBoolean("ok", false)) {
                val latest = JSONObject(SayHandCore.nativeLoadSettingsForEdit())
                applyLoadedSettings(latest)
                refreshQuotaViews()
                showStatus("已清空全部已存 Key（Keystore 密文文件已删除）", isError = false)
            } else {
                showStatus("清空失败：${res.optString("error")}", isError = true)
            }
        } catch (t: Throwable) {
            showStatus("清空异常：${t.message}", isError = true)
        }
    }

    private fun showStatus(msg: String, isError: Boolean) {
        statusBanner.text = msg
        statusBanner.setTextColor(if (isError) COLOR_FAIL else COLOR_ACCENT)
        (statusBanner.background as? GradientDrawable)?.setColor(if (isError) COLOR_FAIL_BG else COLOR_PASS_BG)
        statusBanner.visibility = View.VISIBLE
    }

    private fun updateChoiceStyles() {
        styleChoice(authApiKeyBtn, selectedAuthMode == "api_key")
        styleChoice(authChatGptBtn, selectedAuthMode == "chatgpt")
        styleChoice(rate16kBtn, selectedRate == 16000)
        styleChoice(rate48kBtn, selectedRate == 48000)
        styleChoice(modePttBtn, selectedMode == "ptt")
        styleChoice(modeOpenBtn, selectedMode == "open_mic")
    }

    private fun styleChoice(btn: Button, selected: Boolean) {
        btn.setTextColor(if (selected) COLOR_ACCENT else COLOR_TEXT_MUTED)
        btn.background = GradientDrawable().apply {
            setColor(if (selected) COLOR_PASS_BG else COLOR_CHIP_BG)
            setStroke(dp(1), if (selected) COLOR_ACCENT else COLOR_BORDER)
            cornerRadius = dp(10).toFloat()
        }
    }

    private fun switchRow(
        parent: LinearLayout,
        title: String,
        subtitle: String,
        initial: Boolean,
    ): Switch {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(10), dp(8), dp(10), dp(8))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
        }
        val textCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(10)
            }
        }
        textCol.addView(TextView(this).apply {
            text = title
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        textCol.addView(TextView(this).apply {
            text = subtitle
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(0, dp(2), 0, 0)
        })
        val sw = Switch(this).apply {
            isChecked = initial
        }
        row.addView(textCol)
        row.addView(sw)
        parent.addView(row)
        return sw
    }

    private fun labeledInput(
        parent: LinearLayout,
        label: String,
        hintText: String,
        type: Int,
    ): EditText {
        parent.addView(fieldLabel(label))
        val edit = EditText(this).apply {
            hint = hintText
            inputType = type
            isSingleLine = true
            setTextColor(COLOR_TEXT_PRIMARY)
            setHintTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.MONOSPACE
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(8).toFloat()
            }
        }
        parent.addView(edit, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        parent.addView(spacer(10))
        return edit
    }

    private fun secretInputWithClear(
        parent: LinearLayout,
        label: String,
        hintText: String,
        isVisible: () -> Boolean,
        onToggle: () -> Unit,
        onClear: () -> Unit,
    ): Pair<EditText, TextView> {
        parent.addView(fieldLabel(label))
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val edit = EditText(this).apply {
            hint = hintText
            isSingleLine = true
            setTextColor(COLOR_TEXT_PRIMARY)
            setHintTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(8).toFloat()
            }
        }
        applyPasswordToggle(edit, false)
        val toggleBtn = pillBtn("显/隐", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            onToggle()
            edit.setSelection(edit.text.length)
            isVisible()
        }.apply {
            minWidth = dp(52)
            minimumWidth = dp(52)
            setPadding(dp(8), dp(10), dp(8), dp(10))
        }
        val clearBtn = pillBtn("清除", COLOR_FAIL_BG, COLOR_FAIL) { onClear() }.apply {
            minWidth = dp(48)
            minimumWidth = dp(48)
            setPadding(dp(8), dp(10), dp(8), dp(10))
        }
        row.addView(edit, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) })
        row.addView(toggleBtn, LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply { marginEnd = dp(6) })
        row.addView(clearBtn)
        parent.addView(row)
        val hintView = TextView(this).apply {
            text = "当前状态：未保存"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(dp(2), dp(4), 0, dp(4))
        }
        parent.addView(hintView)
        return edit to hintView
    }

    private fun applyPasswordToggle(edit: EditText, visible: Boolean) {
        edit.inputType = if (visible) {
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        } else {
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        }
        edit.typeface = Typeface.MONOSPACE
    }

    private fun fieldLabel(text: String): TextView = TextView(this).apply {
        this.text = text
        setTextColor(COLOR_TEXT_MUTED)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        setPadding(0, 0, 0, dp(4))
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

    private fun sectionTitle(text: String): TextView = TextView(this).apply {
        this.text = text
        setTextColor(COLOR_TEXT_PRIMARY)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
    }

    private fun statusPill(label: String, bg: Int, fg: Int): TextView = TextView(this).apply {
        text = label
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        setPadding(dp(10), dp(4), dp(10), dp(4))
        background = GradientDrawable().apply {
            setColor(bg)
            cornerRadius = dp(99).toFloat()
        }
    }

    private fun noteBox(text: String, fg: Int, bg: Int): TextView = TextView(this).apply {
        this.text = text
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        setLineSpacing(dp(2).toFloat(), 1f)
        setPadding(dp(12), dp(10), dp(12), dp(10))
        background = GradientDrawable().apply {
            setColor(bg)
            cornerRadius = dp(10).toFloat()
        }
    }

    private fun choiceBtn(label: String, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        minHeight = dp(38)
        minimumHeight = dp(38)
        setPadding(dp(8), dp(8), dp(8), dp(8))
        setOnClickListener { onClick() }
    }

    private fun pillBtn(label: String, bg: Int, fg: Int, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        minHeight = dp(36)
        minimumHeight = dp(36)
        setPadding(dp(10), dp(8), dp(10), dp(8))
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
        private const val URL_CHATGPT_USAGE = "https://chatgpt.com/settings/usage"
        private const val URL_OPENAI_BILLING = "https://platform.openai.com/settings/organization/billing/overview"
        private const val URL_DEEPSEEK_USAGE = "https://platform.deepseek.com/usage"

        private val COLOR_BG = Color.parseColor("#0B0F14")
        private val COLOR_CARD = Color.parseColor("#131A24")
        private val COLOR_INPUT_BG = Color.parseColor("#0D131C")
        private val COLOR_BORDER = Color.parseColor("#243041")
        private val COLOR_CHIP_BG = Color.parseColor("#1E293B")
        private val COLOR_TEXT_PRIMARY = Color.parseColor("#F1F5F9")
        private val COLOR_TEXT_MUTED = Color.parseColor("#94A3B8")
        private val COLOR_TEXT_DIM = Color.parseColor("#64748B")
        private val COLOR_ACCENT = Color.parseColor("#34D399")
        private val COLOR_ACCENT_BG = Color.parseColor("#0D2B22")
        private val COLOR_PASS_BG = Color.parseColor("#0D2B22")
        private val COLOR_PENDING = Color.parseColor("#60A5FA")
        private val COLOR_PENDING_BG = Color.parseColor("#14263C")
        private val COLOR_WARN = Color.parseColor("#FBBF24")
        private val COLOR_WARN_BG = Color.parseColor("#2E2411")
        private val COLOR_FAIL = Color.parseColor("#FB7185")
        private val COLOR_FAIL_BG = Color.parseColor("#33151B")
    }
}
