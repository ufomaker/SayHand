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
import android.os.Build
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
import android.widget.SeekBar
import android.widget.Switch
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONArray
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * SayHand Settings Page pruned to the 3 fastest/strongest main models
 * and 3 fastest/strongest voice pipelines (3 × 3 = 9 clean combinations):
 * - Main Model: ChatGPT Subscription / Official GPT API / Xiaoma GPT Gateway
 * - Voice Pipeline: Gemini Live + GPT Hybrid / Pure Gemini Live / Pure OpenAI GPT Live
 * - All keys encrypted via Android Keystore (AES-256-GCM) with show/hide & clear controls
 * - Suboptimal/latency-inflating switches (48kHz, twice, precise_click, MiniCPM omni) removed & locked off
 * - Collapsible advanced sections for Subtitle Style, Quota & Budget, and Rust Self-Check Diagnostics.
 */
class SettingsActivity : Activity() {

    private val uiHandler = Handler(Looper.getMainLooper())
    private var isResumed = false
    private var lastAuthUrl = ""

    // Top summary & status
    private lateinit var summaryPill: TextView
    private lateinit var overviewModelText: TextView
    private lateinit var overviewModelKeyBadge: TextView
    private lateinit var overviewVoiceText: TextView
    private lateinit var overviewVoiceKeyBadge: TextView
    private lateinit var overviewPermText: TextView
    private lateinit var statusBanner: TextView
    private lateinit var storageHint: TextView

    // Model preset cards
    private val modelCardMap = mutableMapOf<String, LinearLayout>()
    private val modelRadioMap = mutableMapOf<String, View>()
    private val modelBadgeMap = mutableMapOf<String, TextView>()
    private val modelSubTextMap = mutableMapOf<String, TextView>()
    private lateinit var modelUrlBox: LinearLayout
    private lateinit var modelSubBox: LinearLayout
    private lateinit var modelSubDetailText: TextView
    private lateinit var modelSubCancelBtn: Button
    private lateinit var modelSubCopyUrlBtn: Button
    private lateinit var modelSubLogoutBtn: Button
    private lateinit var modelKeyBox: LinearLayout
    private lateinit var providerUrlInput: EditText
    private lateinit var providerKeyLabel: TextView
    private lateinit var providerKeyInput: EditText
    private lateinit var providerKeyHint: TextView

    // Voice preset cards
    private val voiceCardMap = mutableMapOf<String, LinearLayout>()
    private val voiceRadioMap = mutableMapOf<String, View>()
    private val voiceBadgeMap = mutableMapOf<String, TextView>()
    private lateinit var voiceNoticeText: TextView
    private lateinit var voiceKeyLabel: TextView
    private lateinit var voiceKeyInput: EditText
    private lateinit var voiceKeyHint: TextView

    // Audio & proxy
    private lateinit var modePttBtn: Button
    private lateinit var modeOpenBtn: Button
    private lateinit var proxyInput: EditText

    // Collapsible sections
    private lateinit var quotaBody: LinearLayout
    private lateinit var quotaToggleArrow: TextView
    private lateinit var diagBody: LinearLayout
    private lateinit var diagToggleArrow: TextView
    private lateinit var diagContent: LinearLayout

    // Quota views
    private lateinit var quotaSourcePill: TextView
    private lateinit var quotaRealBalText: TextView
    private lateinit var quotaReasonText: TextView
    private lateinit var quotaBreakdownText: TextView
    private lateinit var quotaNoticeText: TextView
    private lateinit var quotaRefreshBtn: Button
    private lateinit var budgetDailyInput: EditText
    private lateinit var budgetTotalInput: EditText
    private lateinit var budgetSinceInput: EditText
    private lateinit var budgetRefreshInput: EditText
    private lateinit var showOnBallSwitch: Switch
    private lateinit var adminKeyInput: EditText
    private lateinit var adminKeyHint: TextView

    private data class KeySlotStatus(val has: Boolean, val mask: String, val tail: String)

    // Selected state
    private var selectedModelPreset = "chatgpt_plan"
    private var selectedVoicePreset = "gemini_live_hybrid"
    private var savedXiaomaUrl = ""
    private var selectedAuthMode = "chatgpt"
    private var selectedMode = "open_mic"
    private val keySlotMap = mutableMapOf<String, KeySlotStatus>()
    private var hasProviderKeyStored = false
    private var hasVoiceKeyStored = false
    private var hasAdminKeyStored = false
    private var showProviderKey = false
    private var showVoiceKey = false
    private var showAdminKey = false
    private var currentBillingUrl = URL_OPENAI_BILLING
    private var lastChatGptState = "idle"
    private var lastChatGptSignedIn = false
    private var lastChatGptEmail = ""
    private var lastChatGptExpiresIn = 0L
    private var lastChatGptError = ""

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
        SayHandTheme.applyLightSystemBars(this)

        val root = ScrollView(this).apply {
            setBackgroundColor(COLOR_BG)
            isFillViewport = true
        }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(16), dp(18), dp(36))
        }
        root.addView(column)
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            v.setPadding(bars.left + dp(18), bars.top + dp(16), bars.right + dp(18), bars.bottom + dp(28))
            insets
        }

        // Header
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val titleCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        titleCol.addView(TextView(this).apply {
            text = "设置"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 26f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        titleCol.addView(TextView(this).apply {
            text = "v${BuildConfig.VERSION_NAME} · 浅色简洁版"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        })
        header.addView(titleCol)
        header.addView(pillBtn("返回", COLOR_CARD, COLOR_TEXT_PRIMARY, borderColor = COLOR_BORDER) { finish() })
        column.addView(header)
        column.addView(spacer(14))

        // Top Overview Card: Active Model, Voice, and Key Tails at a glance
        val overviewCard = card()
        overviewCard.addView(TextView(this).apply {
            text = "当前配置总览"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(0, 0, 0, dp(8))
        })

        val ovModelRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        ovModelRow.addView(TextView(this).apply {
            text = "主模型"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            layoutParams = LinearLayout.LayoutParams(dp(60), LinearLayout.LayoutParams.WRAP_CONTENT)
        })
        overviewModelText = TextView(this).apply {
            text = "加载中…"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            isSingleLine = true
            ellipsize = android.text.TextUtils.TruncateAt.END
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(8)
            }
        }
        overviewModelKeyBadge = statusPill("—", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
        ovModelRow.addView(overviewModelText)
        ovModelRow.addView(overviewModelKeyBadge)
        overviewCard.addView(ovModelRow)

        overviewCard.addView(spacer(7))

        val ovVoiceRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        ovVoiceRow.addView(TextView(this).apply {
            text = "语音链路"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            layoutParams = LinearLayout.LayoutParams(dp(60), LinearLayout.LayoutParams.WRAP_CONTENT)
        })
        overviewVoiceText = TextView(this).apply {
            text = "加载中…"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            isSingleLine = true
            ellipsize = android.text.TextUtils.TruncateAt.END
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(8)
            }
        }
        overviewVoiceKeyBadge = statusPill("—", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
        ovVoiceRow.addView(overviewVoiceText)
        ovVoiceRow.addView(overviewVoiceKeyBadge)
        overviewCard.addView(ovVoiceRow)

        overviewCard.addView(spacer(9))
        overviewCard.addView(View(this).apply {
            setBackgroundColor(COLOR_BORDER)
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(1))
        })
        overviewCard.addView(spacer(8))

        val ovPermRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setOnClickListener { startActivity(Intent(this@SettingsActivity, PermissionGuideActivity::class.java)) }
        }
        overviewPermText = TextView(this).apply {
            text = "权限检测中…"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            isSingleLine = true
            ellipsize = android.text.TextUtils.TruncateAt.END
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(8)
            }
        }
        ovPermRow.addView(overviewPermText)
        ovPermRow.addView(TextView(this).apply {
            text = "权限引导 →"
            isSingleLine = true
            setTextColor(COLOR_ACCENT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        overviewCard.addView(ovPermRow)
        column.addView(overviewCard)
        column.addView(spacer(8))

        // Compact single-line summary pill (kept in sync with overview)
        summaryPill = TextView(this).apply {
            text = "当前：加载中…"
            visibility = View.GONE
            setTextColor(COLOR_ACCENT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(dp(12), dp(8), dp(12), dp(8))
            background = GradientDrawable().apply {
                setColor(COLOR_PASS_BG)
                setStroke(dp(1), SayHandTheme.ACCENT_BORDER)
                cornerRadius = dp(10).toFloat()
            }
        }
        column.addView(summaryPill, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))

        statusBanner = TextView(this).apply {
            visibility = View.GONE
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setPadding(dp(12), dp(9), dp(12), dp(9))
            background = GradientDrawable().apply {
                setColor(COLOR_PASS_BG)
                setStroke(dp(1), SayHandTheme.ACCENT_BORDER)
                cornerRadius = dp(10).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(4); bottomMargin = dp(4) }
            setOnClickListener { visibility = View.GONE }
        }
        column.addView(statusBanner)
        column.addView(spacer(16))

        column.addView(groupLabel("模型与语音"))

        // ===== Section 1: Main Model Picker (3 fastest/strongest) =====
        val modelCard = card()
        modelCard.addView(sectionTitle("主模型"))
        modelCard.addView(TextView(this).apply {
            text = "3 选 1：优先推荐 ChatGPT 订阅（免 Key）"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(2), 0, dp(10))
        })

        var idx = 0
        while (idx < ModelPresets.MODELS.size) {
            val preset = ModelPresets.MODELS[idx]
            if (preset.id == "chatgpt_plan" && idx + 1 < ModelPresets.MODELS.size && ModelPresets.MODELS[idx + 1].id == "official_gpt") {
                val official = ModelPresets.MODELS[idx + 1]
                val pairRow = LinearLayout(this).apply {
                    orientation = LinearLayout.HORIZONTAL
                    isBaselineAligned = false
                }
                val subCard = buildParallelRadioCard(
                    title = preset.label,
                    subtitle = preset.subtitle,
                    onClick = { selectModelPreset(preset.id) },
                    onCreated = { cardView, dotView, badgeView, subView ->
                        modelCardMap[preset.id] = cardView
                        modelRadioMap[preset.id] = dotView
                        modelBadgeMap[preset.id] = badgeView
                        modelSubTextMap[preset.id] = subView
                    },
                )
                val apiCard = buildParallelRadioCard(
                    title = official.label,
                    subtitle = official.subtitle,
                    onClick = { selectModelPreset(official.id) },
                    onCreated = { cardView, dotView, badgeView, subView ->
                        modelCardMap[official.id] = cardView
                        modelRadioMap[official.id] = dotView
                        modelBadgeMap[official.id] = badgeView
                        modelSubTextMap[official.id] = subView
                    },
                )
                pairRow.addView(subCard, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, 1f).apply { marginEnd = dp(7) })
                pairRow.addView(apiCard, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, 1f))
                modelCard.addView(pairRow)
                modelCard.addView(spacer(7))
                idx += 2
                continue
            }
            val rowCard = buildRadioCard(
                title = preset.label,
                subtitle = preset.subtitle,
                onClick = { selectModelPreset(preset.id) },
                onCreated = { cardView, dotView, badgeView ->
                    modelCardMap[preset.id] = cardView
                    modelRadioMap[preset.id] = dotView
                    modelBadgeMap[preset.id] = badgeView
                },
            )
            modelCard.addView(rowCard)
            modelCard.addView(spacer(7))
            idx += 1
        }

        // Inline ChatGPT subscription box (shown when chatgpt_plan is selected)
        modelSubBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding(dp(12), dp(11), dp(12), dp(11))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(10).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(6) }
        }
        modelSubDetailText = TextView(this).apply {
            text = "走 ChatGPT 订阅额度（无需 API Key），点击「保存并应用」切换生效。"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        }
        modelSubBox.addView(modelSubDetailText)
        modelSubBox.addView(spacer(8))
        val subAcctRow1 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        subAcctRow1.addView(
            pillBtn("ChatGPT 登录", COLOR_ACCENT_BG, COLOR_ACCENT) { startChatGptLogin(false) },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.2f).apply { marginEnd = dp(8) },
        )
        subAcctRow1.addView(
            pillBtn("换号登录", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { startChatGptLogin(true) },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        modelSubBox.addView(subAcctRow1)
        modelSubBox.addView(spacer(6))
        val subAcctRow2 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        modelSubCancelBtn = pillBtn("取消", COLOR_WARN_BG, COLOR_WARN) { cancelChatGptLogin() }.apply { visibility = View.GONE }
        modelSubCopyUrlBtn = pillBtn("复制链接", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { copyLastAuthUrl() }.apply { visibility = View.GONE }
        modelSubLogoutBtn = pillBtn("退出", COLOR_FAIL_BG, COLOR_FAIL) { logoutChatGpt() }.apply { visibility = View.GONE }
        val modelSubUsageBtn = pillBtn("用量 ↗", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { openExternalUrl(URL_CHATGPT_USAGE) }
        subAcctRow2.addView(modelSubCancelBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) })
        subAcctRow2.addView(modelSubCopyUrlBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) })
        subAcctRow2.addView(modelSubLogoutBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(6) })
        subAcctRow2.addView(modelSubUsageBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        modelSubBox.addView(subAcctRow2)
        modelCard.addView(modelSubBox)

        // Editable gateway URL (shown only for Xiaoma)
        modelUrlBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        providerUrlInput = labeledInput(
            modelUrlBox,
            "网关 / 接口地址 (URL)",
            "例如 ${ModelPresets.XIAOMA_DEFAULT_HINT}（Mac 小马局域网/Tailnet 地址）",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        modelCard.addView(modelUrlBox)

        modelKeyBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val (pKeyLabel, pKeyEdit, pKeyHintView) = secretInputWithClear(
            modelKeyBox,
            "主模型 API Key（按预设独立 Keystore）",
            "输入新 Key 覆盖当前预设，留空保留原值",
            isVisible = { showProviderKey },
            onToggle = {
                showProviderKey = !showProviderKey
                applyPasswordToggle(providerKeyInput, showProviderKey)
            },
            onClear = {
                val slot = presetKeySlot(selectedModelPreset)
                clearSingleKey(slot, slotLabel(slot))
            },
        )
        providerKeyLabel = pKeyLabel
        providerKeyInput = pKeyEdit
        providerKeyHint = pKeyHintView
        modelCard.addView(modelKeyBox)
        column.addView(modelCard)
        column.addView(spacer(12))

        // ===== Section 2: Voice Pipeline Picker (3 fastest/strongest) =====
        val voiceCard = card()
        voiceCard.addView(sectionTitle("语音链路"))
        voiceCard.addView(TextView(this).apply {
            text = "3 选 1：推荐 Gemini Live + GPT 混合，0.5–1.2s 极速看屏"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(2), 0, dp(10))
        })

        for (preset in ModelPresets.VOICES) {
            val rowCard = buildRadioCard(
                title = preset.label,
                subtitle = preset.subtitle,
                onClick = { selectVoicePreset(preset.id) },
                onCreated = { cardView, dotView, badgeView ->
                    voiceCardMap[preset.id] = cardView
                    voiceRadioMap[preset.id] = dotView
                    voiceBadgeMap[preset.id] = badgeView
                },
            )
            voiceCard.addView(rowCard)
            voiceCard.addView(spacer(7))
        }

        voiceNoticeText = TextView(this).apply {
            visibility = View.GONE
            setTextColor(COLOR_WARN)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(10), dp(8), dp(10), dp(8))
            background = GradientDrawable().apply {
                setColor(COLOR_WARN_BG)
                cornerRadius = dp(8).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(8) }
        }
        voiceCard.addView(voiceNoticeText)

        val (vKeyLabel, vKeyEdit, vKeyHintView) = secretInputWithClear(
            voiceCard,
            "语音 API Key（独立 Keystore，可选；留空自动复用同源预设 Key）",
            "输入新 Key 覆盖，留空保留原值",
            isVisible = { showVoiceKey },
            onToggle = {
                showVoiceKey = !showVoiceKey
                applyPasswordToggle(voiceKeyInput, showVoiceKey)
            },
            onClear = {
                val vSlot = voiceKeySlot(selectedVoicePreset)
                if (vSlot != null) clearSingleKey(vSlot, slotLabel(vSlot))
                else showStatus("当前语音通道直接复用主模型预设 Key", isError = false)
            },
        )
        voiceKeyLabel = vKeyLabel
        voiceKeyInput = vKeyEdit
        voiceKeyHint = vKeyHintView
        column.addView(voiceCard)
        column.addView(spacer(12))

        // ===== Section 3: Audio & Preferences =====
        column.addView(groupLabel("音频与网络"))
        val audioCard = card()
        audioCard.addView(sectionTitle("音频与偏好"))
        audioCard.addView(spacer(8))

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

        audioCard.addView(fieldLabel("常开语音单次时长上限（防忘关耗额度）"))
        val limitRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        val limitBtns = mutableMapOf<Int, Button>()
        fun styleLimitBtns(activeMins: Int) {
            for ((mins, btn) in limitBtns) {
                val active = mins == activeMins
                btn.setTextColor(if (active) COLOR_ACCENT else COLOR_TEXT_MUTED)
                btn.background = GradientDrawable().apply {
                    setColor(if (active) COLOR_ACCENT_BG else COLOR_CHIP_BG)
                    setStroke(dp(1), if (active) COLOR_ACCENT else COLOR_BORDER)
                    cornerRadius = dp(10).toFloat()
                }
            }
        }
        val curLimit = SessionLimit.getMinutes(this)
        for ((idx, mins) in SessionLimit.CHOICES.withIndex()) {
            val btn = choiceBtn("${mins} 分钟") {
                SessionLimit.setMinutes(this, mins)
                styleLimitBtns(mins)
                showStatus("常开语音单次上限已设为 ${mins} 分钟", isError = false)
            }
            limitBtns[mins] = btn
            limitRow.addView(
                btn,
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                    if (idx < SessionLimit.CHOICES.lastIndex) marginEnd = dp(6)
                },
            )
        }
        styleLimitBtns(curLimit)
        audioCard.addView(limitRow)
        audioCard.addView(spacer(10))

        proxyInput = labeledInput(
            audioCard,
            "HTTP 代理（留空直连，或填 none 强制直连）",
            "例如 http://127.0.0.1:7890",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        column.addView(audioCard)
        column.addView(spacer(16))

        // Primary Save Action (right below audio & network for fast access)
        val saveBtn = pillBtn("保存并应用", COLOR_ACCENT, SayHandTheme.ON_ACCENT) { saveSettings() }.apply {
            setPadding(dp(16), dp(14), dp(16), dp(14))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            elevation = dp(2).toFloat()
        }
        column.addView(saveBtn, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        column.addView(spacer(8))

        val subRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        subRow.addView(
            pillBtn("恢复默认", COLOR_CARD, COLOR_TEXT_PRIMARY, borderColor = COLOR_BORDER) { resetDefaults() },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        subRow.addView(
            pillBtn("清空全部 Key", COLOR_FAIL_BG, COLOR_FAIL, borderColor = SayHandTheme.FAIL_BORDER) { clearAllKeys() },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        column.addView(subRow)
        column.addView(spacer(18))

        column.addView(groupLabel("权限、样式与高级工具"))

        // ===== Shortcut Row: Permission Guide =====
        val permShortcut = card().apply {
            setOnClickListener { startActivity(Intent(this@SettingsActivity, PermissionGuideActivity::class.java)) }
        }
        val permRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        permRow.addView(TextView(this).apply {
            text = "权限与后台保活引导"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        permRow.addView(TextView(this).apply {
            text = "前往 →"
            setTextColor(COLOR_ACCENT)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
        })
        permShortcut.addView(permRow)
        column.addView(permShortcut)
        column.addView(spacer(10))

        // ===== Collapsible Advanced 1: Subtitle Overlay Style & Screen Demo (Skydive Parity) =====
        val (subtitleCard, subtitleBody, _) = collapsibleCard("悬浮字幕与屏幕标注", false)
        subtitleBody.addView(buildSubtitleStyleCardContent())
        column.addView(subtitleCard)
        column.addView(spacer(10))

        // ===== Collapsible Advanced 2: Quota & Budget =====
        val (quotaCard, qBody, qArrow) = collapsibleCard("额度与预算", false)
        quotaBody = qBody
        quotaToggleArrow = qArrow
        val qHeader = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        qHeader.addView(fieldLabel("官方真实余额").apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        quotaSourcePill = statusPill("未连接", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
        qHeader.addView(quotaSourcePill)
        quotaBody.addView(qHeader)
        quotaRealBalText = TextView(this).apply {
            text = "读取中…"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 17f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            setPadding(0, dp(2), 0, dp(2))
        }
        quotaBody.addView(quotaRealBalText)
        quotaReasonText = TextView(this).apply {
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        }
        quotaBody.addView(quotaReasonText)
        quotaBody.addView(spacer(6))
        quotaBreakdownText = TextView(this).apply {
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
        }
        quotaBody.addView(quotaBreakdownText)
        quotaNoticeText = TextView(this).apply {
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(0, dp(4), 0, dp(8))
        }
        quotaBody.addView(quotaNoticeText)

        val qBtnRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        quotaRefreshBtn = pillBtn("立即刷新", COLOR_ACCENT_BG, COLOR_ACCENT) { triggerQuotaRefresh() }
        val qBillBtn = pillBtn("官方账单 ↗", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { openExternalUrl(currentBillingUrl) }
        qBtnRow.addView(quotaRefreshBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        qBtnRow.addView(qBillBtn, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        quotaBody.addView(qBtnRow)
        quotaBody.addView(spacer(10))

        budgetDailyInput = labeledInput(quotaBody, "每日上限 (USD，0=不限)", "例如 3.00", InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL)
        budgetTotalInput = labeledInput(quotaBody, "总预算 (USD，0=不限)", "例如 20.00", InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL)
        quotaBody.addView(fieldLabel("起始日期 (YYYY-MM-DD)"))
        val sinceRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        budgetSinceInput = EditText(this).apply {
            hint = "留空或 2026-12-29"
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
        sinceRow.addView(budgetSinceInput, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        sinceRow.addView(pillBtn("今日起", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            budgetSinceInput.setText(SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date()))
        })
        quotaBody.addView(sinceRow)
        quotaBody.addView(spacer(10))
        budgetRefreshInput = labeledInput(quotaBody, "自动刷新间隔 (秒，0=关闭)", "300", InputType.TYPE_CLASS_NUMBER)
        showOnBallSwitch = switchRow(quotaBody, "悬浮球显示额度", "展开悬浮球面板时展示", true)
        quotaBody.addView(spacer(8))
        val (_, aKeyEdit, aKeyHintView) = secretInputWithClear(
            quotaBody,
            "OpenAI Admin Key（选填，同步官方 Costs）",
            "sk-admin-...",
            isVisible = { showAdminKey },
            onToggle = {
                showAdminKey = !showAdminKey
                applyPasswordToggle(adminKeyInput, showAdminKey)
            },
            onClear = { clearSingleKey("admin_key", "Admin Key") },
        )
        adminKeyInput = aKeyEdit
        adminKeyHint = aKeyHintView
        column.addView(quotaCard)
        column.addView(spacer(10))

        // ===== Collapsible Advanced 3: Rust Core Diagnostics =====
        val (diagCard, dBody, dArrow) = collapsibleCard(
            title = "核心自检与版本诊断",
            initiallyOpen = false,
            onExpand = { renderDiagnostics() },
        )
        diagBody = dBody
        diagToggleArrow = dArrow
        diagContent = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        diagBody.addView(diagContent)
        column.addView(diagCard)
        column.addView(spacer(10))

        storageHint = TextView(this).apply {
            text = "Keystore AES-256-GCM 加密存储 · v${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            gravity = Gravity.CENTER
            setPadding(dp(4), dp(6), dp(4), dp(4))
        }
        column.addView(storageHint)

        loadSettings()
    }

    override fun onResume() {
        super.onResume()
        isResumed = true
        updateOverviewPermRow()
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
            return
        }
        try {
            SayHandCore.ensureInitializedAndSeeded(this)
            val obj = JSONObject(SayHandCore.nativeLoadSettingsForEdit())
            applyLoadedSettings(obj)
            refreshAccountViews()
            refreshQuotaViews()
        } catch (t: Throwable) {
            showStatus("读取设置失败：${t.message}", isError = true)
        }
    }

    private fun applyLoadedSettings(obj: JSONObject) {
        val pUrl = obj.optString("provider_url", "")
        val pModel = obj.optString("provider_model", "gpt-6.1-terra")
        val lUrl = obj.optString("live_url", ModelPresets.OPENAI_URL)
        val lModel = obj.optString("live_model", ModelPresets.GEMINI_LIVE_HYBRID_MODEL)
        val tUrl = obj.optString("transcribe_url", ModelPresets.OPENAI_URL)
        val tModel = obj.optString("transcribe_model", "gpt-transcribe")

        val rememberedXiaoma = obj.optString("xiaoma_url", "")
        if (rememberedXiaoma.isNotBlank()) {
            savedXiaomaUrl = rememberedXiaoma
        } else if (pUrl.isNotBlank() && !ModelPresets.sameUrl(pUrl, ModelPresets.OPENAI_URL) && !pUrl.contains("deepseek.com", ignoreCase = true)) {
            savedXiaomaUrl = pUrl
        }
        providerUrlInput.setText(if (ModelPresets.sameUrl(pUrl, ModelPresets.OPENAI_URL) || pUrl.contains("deepseek.com", ignoreCase = true)) savedXiaomaUrl else pUrl)

        selectedAuthMode = if (obj.optString("auth_mode", "api_key") == "chatgpt") "chatgpt" else "api_key"
        selectedModelPreset = ModelPresets.detectModelPreset(pUrl, pModel, selectedAuthMode)
        selectedVoicePreset = ModelPresets.detectVoicePreset(lUrl, lModel, tUrl, tModel)
        proxyInput.setText(obj.optString("proxy", ""))
        selectedMode = if (obj.optString("voice_mode", "open_mic") == "ptt") "ptt" else "open_mic"

        val dailyUsd = obj.optDouble("budget_daily_usd", 0.0)
        budgetDailyInput.setText(if (dailyUsd > 0.0) String.format(Locale.US, "%.2f", dailyUsd) else "")
        val totalUsd = obj.optDouble("budget_total_usd", 0.0)
        budgetTotalInput.setText(if (totalUsd > 0.0) String.format(Locale.US, "%.2f", totalUsd) else "")
        budgetSinceInput.setText(obj.optString("budget_since", ""))
        budgetRefreshInput.setText(obj.optLong("budget_refresh_s", 300L).toString())
        showOnBallSwitch.isChecked = obj.optBoolean("show_on_ball", true)

        keySlotMap.clear()
        val keysObj = obj.optJSONObject("keys")
        if (keysObj != null) {
            val it = keysObj.keys()
            while (it.hasNext()) {
                val slot = it.next()
                val item = keysObj.optJSONObject(slot) ?: continue
                keySlotMap[slot] = KeySlotStatus(
                    has = item.optBoolean("has", false),
                    mask = item.optString("mask", ""),
                    tail = item.optString("tail", ""),
                )
            }
        }
        hasProviderKeyStored = obj.optBoolean("has_provider_key", false)
        hasVoiceKeyStored = obj.optBoolean("has_voice_key", false)
        hasAdminKeyStored = obj.optBoolean("has_admin_key", false)

        updateAdminKeyHint(obj.optString("admin_key_tail", ""), obj.optString("admin_key_mask", ""))

        providerKeyInput.setText("")
        voiceKeyInput.setText("")
        adminKeyInput.setText("")

        val storage = obj.optString("storage", "unknown")
        val hasPlain = obj.optBoolean("plaintext_keys_on_disk", false)
        storageHint.text = if (hasPlain || storage.contains("error")) {
            "存储异常 ($storage) · v${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})"
        } else {
            "Keystore AES-256-GCM 加密 · settings.json 无明文 · v${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})"
        }
        storageHint.setTextColor(if (hasPlain || storage.contains("error")) COLOR_FAIL else COLOR_TEXT_DIM)

        updatePresetViews()
        updateChoiceStyles()
        updateSummaryPill()
    }

    private fun selectModelPreset(id: String) {
        // Remember user's custom Xiaoma URL while switching presets
        val curUrl = providerUrlInput.text.toString().trim()
        if (curUrl.isNotBlank() && !ModelPresets.sameUrl(curUrl, ModelPresets.OPENAI_URL) && !curUrl.contains("deepseek.com", ignoreCase = true)) {
            savedXiaomaUrl = curUrl
        }
        selectedModelPreset = id
        // Never carry unsaved key text across presets.
        providerKeyInput.setText("")
        when (id) {
            "chatgpt_plan" -> {
                selectedAuthMode = "chatgpt"
            }
            "xiaoma_gpt" -> {
                selectedAuthMode = "api_key"
                providerUrlInput.setText(savedXiaomaUrl)
            }
            "official_gpt" -> {
                selectedAuthMode = "api_key"
            }
        }
        updatePresetViews()
        updateChoiceStyles()
        updateSummaryPill()
    }

    private fun selectVoicePreset(id: String) {
        selectedVoicePreset = id
        // Never carry unsaved voice key text across voice providers.
        voiceKeyInput.setText("")
        voiceNoticeText.visibility = View.GONE
        selectedMode = "open_mic"
        when (id) {
            "gemini_live_hybrid" -> {
                voiceNoticeText.text = "推荐：Gemini 0.5~1.2s 实时看屏直执，多步或密集界面自动交 GPT 高清精点（需 Gemini API Key + 无障碍权限）。"
                voiceNoticeText.visibility = View.VISIBLE
            }
            "gemini_live" -> {
                voiceNoticeText.text = "极限极速：100% 单模型实时音视频直执，不升级 GPT（需 Gemini API Key + 无障碍权限）。"
                voiceNoticeText.visibility = View.VISIBLE
            }
            "gpt_live" -> {
                voiceNoticeText.visibility = View.GONE
            }
        }
        updatePresetViews()
        updateChoiceStyles()
        updateSummaryPill()
    }

    private fun updatePresetViews() {
        for (preset in ModelPresets.MODELS) {
            val active = preset.id == selectedModelPreset
            styleRadioCard(modelCardMap[preset.id], modelRadioMap[preset.id], active)
            val badge = modelBadgeMap[preset.id] ?: continue
            if (preset.id == "chatgpt_plan") {
                val (bText, bBg, bFg) = chatGptBadgeStyle()
                badge.text = bText
                badge.setTextColor(bFg)
                (badge.background as? GradientDrawable)?.setColor(bBg)
                modelSubTextMap[preset.id]?.text = chatGptCardSubtitle()
                continue
            }
            val slot = presetKeySlot(preset.id)
            val st = keySlotMap[slot]
            val (bText, bBg, bFg) = when {
                st != null && st.has -> {
                    val tailTxt = st.tail.ifBlank { "****" }
                    Triple("已存 $tailTxt", COLOR_PASS_BG, COLOR_ACCENT)
                }
                active -> Triple("待填 Key", COLOR_WARN_BG, COLOR_WARN)
                else -> Triple("未存", COLOR_CHIP_BG, COLOR_TEXT_DIM)
            }
            badge.text = bText
            badge.setTextColor(bFg)
            (badge.background as? GradientDrawable)?.setColor(bBg)
        }
        val isSubscription = selectedModelPreset == "chatgpt_plan" || selectedAuthMode == "chatgpt"
        val activeSlot = presetKeySlot(selectedModelPreset)
        val activeSlotSt = keySlotMap[activeSlot]
        providerKeyLabel.text = "${slotLabel(activeSlot)}（独立 Keystore）"
        updateKeyHint(providerKeyHint, activeSlotSt?.has == true, activeSlotSt?.tail.orEmpty(), activeSlotSt?.mask.orEmpty())
        hasProviderKeyStored = activeSlotSt?.has == true

        modelSubBox.visibility = if (isSubscription) View.VISIBLE else View.GONE
        modelKeyBox.visibility = if (isSubscription) View.GONE else View.VISIBLE
        modelUrlBox.visibility = if (selectedModelPreset == "xiaoma_gpt") View.VISIBLE else View.GONE

        for (preset in ModelPresets.VOICES) {
            val active = preset.id == selectedVoicePreset
            styleRadioCard(voiceCardMap[preset.id], voiceRadioMap[preset.id], active)
            val badge = voiceBadgeMap[preset.id] ?: continue
            val (bText, bBg, bFg) = when (preset.id) {
                "gemini_live", "gemini_live_hybrid" -> {
                    val dedicated = keySlotMap["gemini_key"]
                    when {
                        dedicated?.has == true -> Triple("已存 ${dedicated.tail}", COLOR_PASS_BG, COLOR_ACCENT)
                        active -> Triple("待填 Key", COLOR_WARN_BG, COLOR_WARN)
                        else -> Triple("未存", COLOR_CHIP_BG, COLOR_TEXT_DIM)
                    }
                }
                "gpt_live" -> {
                    val dedicated = keySlotMap["voice_openai_key"]
                    val fallback = keySlotMap["official_openai_key"]
                    when {
                        dedicated?.has == true -> Triple("已存 ${dedicated.tail}", COLOR_PASS_BG, COLOR_ACCENT)
                        fallback?.has == true -> Triple("复用 ${fallback.tail}", COLOR_PASS_BG, COLOR_ACCENT)
                        active -> Triple("待填 Key", COLOR_WARN_BG, COLOR_WARN)
                        else -> Triple("未存", COLOR_CHIP_BG, COLOR_TEXT_DIM)
                    }
                }
                else -> Triple(if (active) "已选" else "未选", COLOR_CHIP_BG, if (active) COLOR_ACCENT else COLOR_TEXT_DIM)
            }
            badge.text = bText
            badge.setTextColor(bFg)
            (badge.background as? GradientDrawable)?.setColor(bBg)
        }
        val vSlot = voiceKeySlot(selectedVoicePreset)
        if (vSlot != null) {
            val dedicated = keySlotMap[vSlot]
            val fallbackSlot = if (vSlot == "voice_openai_key") "official_openai_key" else null
            val fallback = fallbackSlot?.let { keySlotMap[it] }
            voiceKeyLabel.text = if (fallbackSlot == null) {
                "${slotLabel(vSlot)}（独立 Keystore）"
            } else {
                "${slotLabel(vSlot)}（独立 Keystore，可选）"
            }
            voiceKeyInput.isEnabled = true
            when {
                dedicated?.has == true -> updateKeyHint(voiceKeyHint, true, dedicated.tail, dedicated.mask)
                fallbackSlot != null && fallback?.has == true -> {
                    voiceKeyHint.text = "留空将自动复用${slotLabel(fallbackSlot)}（${fallback.tail}）"
                    voiceKeyHint.setTextColor(COLOR_ACCENT)
                }
                else -> updateKeyHint(voiceKeyHint, false, "", "")
            }
        }
    }

    private fun updateSummaryPill() {
        val vLabel = ModelPresets.voiceShortLabel(selectedVoicePreset)
        val vSlot = voiceKeySlot(selectedVoicePreset)
        val vSt = vSlot?.let { keySlotMap[it] }
        val vFallbackSlot = if (vSlot == "voice_openai_key") "official_openai_key" else null
        val vFallbackSt = vFallbackSlot?.let { keySlotMap[it] }
        val vTailRaw = when {
            vSt?.has == true && vSt.tail.isNotBlank() -> vSt.tail
            vFallbackSt?.has == true && vFallbackSt.tail.isNotBlank() -> "复用 ${vFallbackSt.tail}"
            else -> ""
        }
        val isSub = selectedAuthMode == "chatgpt" || selectedModelPreset == "chatgpt_plan"
        val mLabel = if (isSub) {
            "ChatGPT 订阅"
        } else {
            ModelPresets.modelShortLabel(selectedModelPreset, "")
        }
        val mKeySt = keySlotMap[presetKeySlot(selectedModelPreset)]

        if (::overviewModelText.isInitialized) {
            overviewModelText.text = mLabel
            if (isSub) {
                val (stLabel, bBg, bFg) = chatGptBadgeStyle()
                overviewModelKeyBadge.text = stLabel
                overviewModelKeyBadge.setTextColor(bFg)
                (overviewModelKeyBadge.background as? GradientDrawable)?.setColor(bBg)
            } else if (mKeySt?.has == true) {
                overviewModelKeyBadge.text = "Key ${mKeySt.tail.ifBlank { "已存" }}"
                overviewModelKeyBadge.setTextColor(COLOR_ACCENT)
                (overviewModelKeyBadge.background as? GradientDrawable)?.setColor(COLOR_PASS_BG)
            } else {
                overviewModelKeyBadge.text = "未存 Key"
                overviewModelKeyBadge.setTextColor(COLOR_WARN)
                (overviewModelKeyBadge.background as? GradientDrawable)?.setColor(COLOR_WARN_BG)
            }
        }
        if (::overviewVoiceText.isInitialized) {
            overviewVoiceText.text = vLabel
            if (vTailRaw.isNotEmpty()) {
                overviewVoiceKeyBadge.text = if (vTailRaw.startsWith("复用")) vTailRaw else "Key $vTailRaw"
                overviewVoiceKeyBadge.setTextColor(COLOR_ACCENT)
                (overviewVoiceKeyBadge.background as? GradientDrawable)?.setColor(COLOR_PASS_BG)
            } else {
                overviewVoiceKeyBadge.text = "未存 Key"
                overviewVoiceKeyBadge.setTextColor(COLOR_WARN)
                (overviewVoiceKeyBadge.background as? GradientDrawable)?.setColor(COLOR_WARN_BG)
            }
        }
        updateOverviewPermRow()

        summaryPill.text = if (isSub) {
            val stLabel = chatGptBadgeStyle().first
            "当前：订阅 · ChatGPT（$stLabel） · $vLabel"
        } else {
            val tailLabel = if (mKeySt != null && mKeySt.has && mKeySt.tail.isNotBlank()) mKeySt.tail else "未存 Key"
            "当前：API · $mLabel（$tailLabel） · $vLabel"
        }
    }

    private fun updateOverviewPermRow() {
        if (!::overviewPermText.isInitialized) return
        val a11yOk = SayHandAccessibilityService.statusString(this) == SayHandAccessibilityService.STATUS_ENABLED
        val ovOk = android.provider.Settings.canDrawOverlays(this)
        val micOk = SayHandCore.hasRecordAudioPermission(this)
        overviewPermText.text = "无障碍${if (a11yOk) "✓" else "✗"} · 悬浮窗${if (ovOk) "✓" else "✗"} · 麦克风${if (micOk) "✓" else "✗"}"
        overviewPermText.setTextColor(if (a11yOk && ovOk && micOk) COLOR_TEXT_MUTED else COLOR_WARN)
    }

    private fun chatGptBadgeStyle(): Triple<String, Int, Int> = when (lastChatGptState) {
        "waiting_browser" -> Triple("等待授权", COLOR_WARN_BG, COLOR_WARN)
        "signed_in" -> Triple("已登录", COLOR_PASS_BG, COLOR_ACCENT)
        "error" -> Triple("异常", COLOR_FAIL_BG, COLOR_FAIL)
        else -> Triple("未登录", COLOR_CHIP_BG, COLOR_TEXT_MUTED)
    }

    private fun chatGptCardSubtitle(): String = when (lastChatGptState) {
        "waiting_browser" -> "请在浏览器完成授权"
        "signed_in" -> lastChatGptEmail.ifBlank { "订阅已连接 · 免 Key" }
        "error" -> "登录异常 · 点此查看"
        else -> "走订阅额度 · 免 Key"
    }

    private fun saveSettings() {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法保存设置", isError = true)
            return
        }
        val dailyStr = budgetDailyInput.text.toString().trim()
        val dailyVal = if (dailyStr.isEmpty()) 0.0 else {
            val parsed = dailyStr.toDoubleOrNull()
            if (parsed == null || !parsed.isFinite() || parsed < 0.0) {
                showStatus("每日上限金额无效，请输入非负数字或留空", isError = true)
                return
            }
            parsed
        }
        val totalStr = budgetTotalInput.text.toString().trim()
        val totalVal = if (totalStr.isEmpty()) 0.0 else {
            val parsed = totalStr.toDoubleOrNull()
            if (parsed == null || !parsed.isFinite() || parsed < 0.0) {
                showStatus("总预算金额无效，请输入非负数字或留空", isError = true)
                return
            }
            parsed
        }
        val refreshStr = budgetRefreshInput.text.toString().trim()
        val refreshVal = if (refreshStr.isEmpty()) 300L else {
            val parsed = refreshStr.toLongOrNull()
            if (parsed == null || (parsed != 0L && parsed !in 30L..3600L)) {
                showStatus("自动刷新间隔须为 0 或 30~3600 秒", isError = true)
                return
            }
            parsed
        }

        val isSub = selectedModelPreset == "chatgpt_plan" || selectedAuthMode == "chatgpt"
        val resolvedAuthMode = if (isSub) "chatgpt" else "api_key"
        val modelPreset = ModelPresets.modelById(selectedModelPreset)
        val voicePreset = ModelPresets.voiceById(selectedVoicePreset)
        val resolvedProviderUrl = modelPreset.fixedUrl ?: providerUrlInput.text.toString().trim()
        val resolvedProviderModel = modelPreset.defaultModel
        if (selectedModelPreset == "xiaoma_gpt") {
            savedXiaomaUrl = resolvedProviderUrl
        }

        val payload = JSONObject().apply {
            put("provider_url", resolvedProviderUrl)
            put("provider_model", resolvedProviderModel)
            if (savedXiaomaUrl.isNotBlank()) put("xiaoma_url", savedXiaomaUrl)
            put("auth_mode", resolvedAuthMode)
            put("twice", false)
            put("precise_click", false)
            put("live_url", voicePreset.defaultLiveUrl)
            put("live_model", voicePreset.defaultLiveModel)
            put("transcribe_url", voicePreset.defaultTranscribeUrl)
            put("transcribe_model", voicePreset.defaultTranscribeModel)
            put("sample_rate", 16000)
            put("voice_mode", selectedMode)
            put("proxy", proxyInput.text.toString().trim())
            put("budget_daily_usd", dailyVal)
            put("budget_total_usd", totalVal)
            put("budget_since", budgetSinceInput.text.toString().trim())
            put("budget_refresh_s", refreshVal)
            put("show_on_ball", showOnBallSwitch.isChecked)
            put("minicpm_omni_enabled", false)

            // Route any entered key strictly to its own isolated Keystore slot.
            if (!isSub) {
                val pSlot = presetKeySlot(selectedModelPreset)
                val pKey = providerKeyInput.text.toString().trim()
                if (pKey.isNotEmpty()) put(pSlot, pKey)
            }
            val vSlot = voiceKeySlot(selectedVoicePreset)
            val vKey = voiceKeyInput.text.toString().trim()
            if (vSlot != null && vKey.isNotEmpty()) put(vSlot, vKey)
            val aKey = adminKeyInput.text.toString().trim()
            if (aKey.isNotEmpty()) put("admin_key", aKey)
        }
        try {
            val res = JSONObject(SayHandCore.nativeSaveSettings(payload.toString()))
            if (res.optBoolean("ok", false)) {
                val updated = res.optJSONObject("settings")
                if (updated != null) applyLoadedSettings(updated)
                refreshQuotaViews()
                showStatus("已保存并应用（Keystore 加密）", isError = false)
            } else {
                showStatus("保存失败：${res.optString("error", "未知错误")}", isError = true)
            }
        } catch (t: Throwable) {
            showStatus("保存异常：${t.message}", isError = true)
        }
    }

    private fun renderDiagnostics() {
        diagContent.removeAllViews()
        if (!SayHandCore.isLoaded) {
            diagContent.addView(TextView(this).apply {
                text = "libsayhand.so 未加载：${SayHandCore.loadError?.message}"
                setTextColor(COLOR_FAIL)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                typeface = Typeface.MONOSPACE
            })
            return
        }
        try {
            val info = JSONObject(SayHandCore.nativeCoreInfo())
            val check = JSONObject(SayHandCore.nativeSelfCheck())
            val sig = SignatureInfoHelper.current(this)
            val secureGranted = SayHandAccessibilityService.hasWriteSecureSettings(this)
            val summary = check.optJSONObject("summary")
            diagContent.addView(TextView(this).apply {
                text = "App v${sig.versionName} (code ${sig.versionCode}) · targetSdk ${sig.targetSdk}\n" +
                    "包名：${sig.packageName}\n" +
                    "签名：${sig.trackLabel}\n" +
                    "SHA-256：${sig.sha256Short}…\n" +
                    "WRITE_SECURE_SETTINGS：${if (secureGranted) "已授权（支持升级自动恢复无障碍）" else "未授权（升级后发通知提醒）"}\n" +
                    "Rust v${info.optString("core_version")} · ${info.optString("target_os")}/${info.optString("target_arch")} · ${info.optString("tls_backend")}\n" +
                    "Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})"
                setTextColor(COLOR_TEXT_MUTED)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
                typeface = Typeface.MONOSPACE
                setLineSpacing(dp(2).toFloat(), 1f)
                setPadding(0, 0, 0, dp(8))
            })
            if (summary != null) {
                diagContent.addView(TextView(this).apply {
                    text = "自检汇总：PASS ${summary.optInt("pass")} · WAIT ${summary.optInt("pending")} · STUB ${summary.optInt("stub")} · FAIL ${summary.optInt("fail")}"
                    setTextColor(if (check.optBoolean("ok", false)) COLOR_ACCENT else COLOR_FAIL)
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                    typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
                    setPadding(0, 0, 0, dp(8))
                })
            }
            val checks: JSONArray? = check.optJSONArray("checks")
            if (checks != null) {
                for (i in 0 until checks.length()) {
                    val item = checks.getJSONObject(i)
                    val st = item.optString("status")
                    val c = when (st) {
                        "pass" -> COLOR_ACCENT
                        "pending" -> COLOR_PENDING
                        "stub" -> COLOR_WARN
                        else -> COLOR_FAIL
                    }
                    diagContent.addView(TextView(this).apply {
                        text = "[${st.uppercase(Locale.US)}] ${item.optString("label")} — ${item.optString("detail")}"
                        setTextColor(c)
                        setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
                        typeface = Typeface.MONOSPACE
                        setPadding(0, dp(3), 0, dp(3))
                    })
                }
            }
            diagContent.addView(spacer(8))
            diagContent.addView(pillBtn("重新自检", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                SayHandCore.syncRuntimeState(this)
                renderDiagnostics()
            })
        } catch (t: Throwable) {
            diagContent.addView(TextView(this).apply {
                text = "自检异常：${t.javaClass.simpleName}: ${t.message}"
                setTextColor(COLOR_FAIL)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            })
        }
    }

    private fun startChatGptLogin(fresh: Boolean) {
        if (!SayHandCore.isLoaded) return
        try {
            val res = JSONObject(SayHandCore.nativeStartChatGptLogin(fresh))
            if (!res.optBoolean("ok", false)) {
                showStatus("启动 ChatGPT 登录失败：${res.optString("error")}", isError = true)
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
                showStatus(if (opened) "已打开浏览器完成授权" else "请点「复制链接」手动打开", isError = !opened)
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
            showStatus("已取消登录", isError = false)
        } catch (t: Throwable) {
            showStatus("取消异常：${t.message}", isError = true)
        }
    }

    private fun logoutChatGpt() {
        if (!SayHandCore.isLoaded) return
        try {
            val res = JSONObject(SayHandCore.nativeChatGptLogout())
            showStatus(if (res.optBoolean("ok", false)) "已退出 ChatGPT 登录" else "退出失败：${res.optString("error")}", isError = !res.optBoolean("ok", false))
            refreshAccountViews()
            refreshQuotaViews()
        } catch (t: Throwable) {
            showStatus("退出异常：${t.message}", isError = true)
        }
    }

    private fun copyLastAuthUrl() {
        if (lastAuthUrl.isEmpty()) return
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("SayHand ChatGPT Login", lastAuthUrl))
        showStatus("已复制登录链接", isError = false)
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
            lastChatGptState = state
            lastChatGptSignedIn = signedIn
            lastChatGptEmail = email
            lastChatGptExpiresIn = expiresIn
            lastChatGptError = err

            val (pillText, bg, fg) = chatGptBadgeStyle()
            val detailMsg = when (state) {
                "waiting_browser" -> "等待浏览器回调 http://127.0.0.1/auth/callback ..."
                "signed_in" -> "账号：${email.ifEmpty { "ChatGPT" }} · 剩余 ${expiresIn / 60} 分钟"
                "error" -> "异常：$err"
                else -> "未登录。点选保存后将走 ChatGPT 订阅额度（无需 API Key），可直接在此登录。"
            }
            modelSubDetailText.text = detailMsg
            modelSubCancelBtn.visibility = if (state == "waiting_browser") View.VISIBLE else View.GONE
            modelSubCopyUrlBtn.visibility = if (state == "waiting_browser" && lastAuthUrl.isNotEmpty()) View.VISIBLE else View.GONE
            modelSubLogoutBtn.visibility = if (signedIn) View.VISIBLE else View.GONE

            modelBadgeMap["chatgpt_plan"]?.let { subBadge ->
                subBadge.text = pillText
                subBadge.setTextColor(fg)
                (subBadge.background as? GradientDrawable)?.setColor(bg)
            }
            modelSubTextMap["chatgpt_plan"]?.text = chatGptCardSubtitle()
            updateSummaryPill()
            state == "waiting_browser"
        } catch (_: Throwable) {
            false
        }
    }

    private fun triggerQuotaRefresh() {
        if (!SayHandCore.isLoaded) return
        try {
            SayHandCore.nativeRefreshQuota()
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
            val sourceLabel = q.optString("source_label", "未连接")
            val realAvail = q.optBoolean("real_balance_available", false)
            val realText = q.optString("real_balance_text", "无法获取")
            val realReason = if (q.isNull("real_balance_reason")) "" else q.optString("real_balance_reason", "")
            val refreshing = q.optBoolean("refreshing", false)
            val hasTotal = !q.isNull("total")
            val total = q.optDouble("total", 0.0)
            val localUsed = q.optDouble("local_used", 0.0)
            val todayUsed = q.optDouble("today_used", 0.0)
            val overBudget = q.optBoolean("over_budget", false)
            val overAmount = q.optDouble("over_amount", 0.0)
            val hasRem = !q.isNull("remaining")
            val remaining = q.optDouble("remaining", 0.0)
            val notice = if (q.isNull("notice")) "" else q.optString("notice", "")
            val lastErr = if (q.isNull("last_error")) "" else q.optString("last_error", "")

            currentBillingUrl = when (provider) {
                "deepseek" -> URL_DEEPSEEK_USAGE
                "chatgpt_plan" -> URL_CHATGPT_USAGE
                else -> URL_OPENAI_BILLING
            }
            quotaSourcePill.text = if (refreshing) "刷新中…" else sourceLabel
            quotaRealBalText.text = realText
            quotaRealBalText.setTextColor(if (realAvail) COLOR_ACCENT else if (provider == "none") COLOR_TEXT_MUTED else COLOR_WARN)
            quotaReasonText.text = if (lastErr.isNotEmpty()) "$realReason\n$lastErr" else realReason
            val lines = mutableListOf<String>()
            if (hasTotal) lines.add("总预算：$${String.format(Locale.US, "%.2f", total)}")
            lines.add("本地已用：$${String.format(Locale.US, "%.4f", localUsed)}（今日 $${String.format(Locale.US, "%.4f", todayUsed)}）")
            if (hasTotal && !realAvail) {
                if (overBudget) lines.add("估算超支：$${String.format(Locale.US, "%.2f", overAmount)}")
                else if (hasRem) lines.add("估算剩余：$${String.format(Locale.US, "%.2f", remaining)}")
            }
            quotaBreakdownText.text = lines.joinToString("\n")
            quotaNoticeText.text = notice
            quotaRefreshBtn.isEnabled = !refreshing
            refreshing
        } catch (_: Throwable) {
            false
        }
    }

    private fun openExternalUrl(url: String): Boolean {
        return try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
            true
        } catch (_: ActivityNotFoundException) {
            showStatus("未找到浏览器：$url", isError = true)
            false
        } catch (t: Throwable) {
            showStatus("打开失败：${t.message}", isError = true)
            false
        }
    }

    private fun resetDefaults() {
        val defaultXiaomaUrl = BuildConfig.DEFAULT_XIAOMA_URL.trim()
        savedXiaomaUrl = defaultXiaomaUrl
        providerUrlInput.setText(defaultXiaomaUrl)
        selectedModelPreset = "chatgpt_plan"
        selectedVoicePreset = "gemini_live_hybrid"
        selectedAuthMode = "chatgpt"
        proxyInput.setText("")
        selectedMode = "open_mic"
        voiceNoticeText.visibility = View.GONE
        updatePresetViews()
        updateChoiceStyles()
        updateSummaryPill()
        showStatus("已恢复为推荐组合（ChatGPT 订阅 + Gemini+GPT），点击「保存并应用」生效", isError = false)
    }

    private fun clearSingleKey(name: String, label: String) {
        if (!SayHandCore.isLoaded) return
        try {
            val res = JSONObject(SayHandCore.nativeClearKey(name))
            if (res.optBoolean("ok", false)) {
                applyLoadedSettings(JSONObject(SayHandCore.nativeLoadSettingsForEdit()))
                refreshQuotaViews()
                showStatus("已清除 $label", isError = false)
            } else {
                showStatus("清除失败：${res.optString("error")}", isError = true)
            }
        } catch (t: Throwable) {
            showStatus("清除异常：${t.message}", isError = true)
        }
    }

    private fun clearAllKeys() {
        if (!SayHandCore.isLoaded) return
        try {
            val res = JSONObject(SayHandCore.nativeClearKeys())
            if (res.optBoolean("ok", false)) {
                applyLoadedSettings(JSONObject(SayHandCore.nativeLoadSettingsForEdit()))
                refreshQuotaViews()
                showStatus("已清空全部 Key", isError = false)
            } else {
                showStatus("清空失败：${res.optString("error")}", isError = true)
            }
        } catch (t: Throwable) {
            showStatus("清空异常：${t.message}", isError = true)
        }
    }

    private fun updateAdminKeyHint(tail: String, mask: String) {
        updateKeyHint(adminKeyHint, hasAdminKeyStored, tail, mask)
    }

    private fun updateKeyHint(view: TextView, hasKey: Boolean, tail: String, mask: String) {
        if (hasKey) {
            val shown = tail.ifBlank { mask }
            view.text = "已独立加密保存（尾号 $shown），留空保留"
            view.setTextColor(COLOR_ACCENT)
        } else {
            view.text = "未保存（输入后点底部「保存并应用」）"
            view.setTextColor(COLOR_TEXT_DIM)
        }
    }

    private fun presetKeySlot(presetId: String): String = when (presetId) {
        "xiaoma_gpt" -> "xiaoma_key"
        else -> "official_openai_key"
    }

    private fun voiceKeySlot(voiceId: String): String? = when (voiceId) {
        "gemini_live", "gemini_live_hybrid" -> "gemini_key"
        "gpt_live" -> "voice_openai_key"
        else -> null
    }

    private fun slotLabel(slot: String): String = when (slot) {
        "xiaoma_key" -> "小马网关 API Key"
        "official_openai_key" -> "官方 OpenAI API Key"
        "voice_openai_key" -> "官方 OpenAI 语音 Key"
        "gemini_key" -> "Gemini API Key"
        "admin_key" -> "OpenAI Admin Key"
        else -> "API Key"
    }

    private fun showStatus(msg: String, isError: Boolean) {
        statusBanner.text = msg
        statusBanner.setTextColor(if (isError) COLOR_FAIL else COLOR_ACCENT)
        (statusBanner.background as? GradientDrawable)?.setColor(if (isError) COLOR_FAIL_BG else COLOR_PASS_BG)
        statusBanner.visibility = View.VISIBLE
    }

    private fun updateChoiceStyles() {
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

    private fun buildRadioCard(
        title: String,
        subtitle: String,
        onClick: () -> Unit,
        onCreated: (cardView: LinearLayout, dotView: View, badgeView: TextView) -> Unit,
    ): LinearLayout {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(11), dp(12), dp(11))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(12).toFloat()
            }
            setOnClickListener { onClick() }
        }
        val radioDot = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(16), dp(16)).apply { marginEnd = dp(11) }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(Color.TRANSPARENT)
                setStroke(dp(2), COLOR_TEXT_DIM)
            }
        }
        val col = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(8)
            }
        }
        col.addView(TextView(this).apply {
            text = title
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        })
        col.addView(TextView(this).apply {
            text = subtitle
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            typeface = Typeface.MONOSPACE
            maxLines = 2
            ellipsize = android.text.TextUtils.TruncateAt.END
            setPadding(0, dp(2), 0, 0)
        })
        val badge = statusPill("选择", COLOR_CHIP_BG, COLOR_TEXT_DIM)
        row.addView(radioDot)
        row.addView(col)
        row.addView(badge)
        onCreated(row, radioDot, badge)
        return row
    }

    private fun buildParallelRadioCard(
        title: String,
        subtitle: String,
        onClick: () -> Unit,
        onCreated: (cardView: LinearLayout, dotView: View, badgeView: TextView, subView: TextView) -> Unit,
    ): LinearLayout {
        val cardBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(11), dp(11), dp(11), dp(11))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(12).toFloat()
            }
            setOnClickListener { onClick() }
        }
        val topRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val radioDot = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(15), dp(15)).apply { marginEnd = dp(8) }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(Color.TRANSPARENT)
                setStroke(dp(2), COLOR_TEXT_DIM)
            }
        }
        val dotSpacer = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(0, 0, 1f)
        }
        val badge = statusPill("选择", COLOR_CHIP_BG, COLOR_TEXT_DIM).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f)
            setPadding(dp(7), dp(3), dp(7), dp(3))
            isSingleLine = true
        }
        topRow.addView(radioDot)
        topRow.addView(dotSpacer)
        topRow.addView(badge)
        cardBox.addView(topRow)
        cardBox.addView(spacer(7))
        cardBox.addView(TextView(this).apply {
            text = title
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            maxLines = 1
        })
        val subView = TextView(this).apply {
            text = subtitle
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f)
            typeface = Typeface.MONOSPACE
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            setPadding(0, dp(3), 0, 0)
        }
        cardBox.addView(subView)
        onCreated(cardBox, radioDot, badge, subView)
        return cardBox
    }

    private fun buildSubtitleStyleCardContent(): LinearLayout {
        val styleCard = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        styleCard.addView(TextView(this).apply {
            text = "实时调整透明字幕的字体大小、颜色、背景透明度与颜色，改完立即生效"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, 0, 0, dp(10))
        })

        var cfg = SubtitleStyle.load(this)

        // Live preview box
        val previewBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(9), dp(12), dp(9))
            background = GradientDrawable().apply {
                cornerRadius = dp(12).toFloat()
            }
        }
        val previewLine = TextView(this).apply {
            text = "答：已为你标出右上角设置图标\n需确认：请确认是否继续"
            setLineSpacing(dp(3).toFloat(), 1f)
        }
        previewBox.addView(previewLine)
        // Subtle checkerboard backing so both white and dark translucent previews are unmistakably visible.
        val previewFrame = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(12), dp(12), dp(12))
            background = SayHandTheme.checkerboardDrawable(dp(8))
        }
        previewFrame.addView(previewBox, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        styleCard.addView(previewFrame)
        styleCard.addView(spacer(10))

        val alwaysVisibleSwitch = switchRow(
            styleCard,
            "常驻显示字幕框",
            "关闭（推荐）：仅在模型回复、需确认或报错时显示；执行步骤不刷屏",
            cfg.alwaysVisible,
        )
        styleCard.addView(spacer(10))

        val fontSizeLabel = fieldLabel("")
        val fontSizeSeek = SeekBar(this).apply {
            max = ((SubtitleStyle.MAX_FONT_SIZE_SP - SubtitleStyle.MIN_FONT_SIZE_SP) * 2).toInt()
        }
        val opacityLabel = fieldLabel("")
        val opacitySeek = SeekBar(this).apply {
            max = 100
        }
        val textHexInput = EditText(this).apply {
            hint = SubtitleStyle.DEFAULT_TEXT_COLOR_HEX
            isSingleLine = true
            setTextColor(COLOR_TEXT_PRIMARY)
            setHintTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
            setPadding(dp(10), dp(7), dp(10), dp(7))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(8).toFloat()
            }
        }
        val bgHexInput = EditText(this).apply {
            hint = SubtitleStyle.DEFAULT_BG_COLOR_HEX
            isSingleLine = true
            setTextColor(COLOR_TEXT_PRIMARY)
            setHintTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
            setPadding(dp(10), dp(7), dp(10), dp(7))
            background = GradientDrawable().apply {
                setColor(COLOR_INPUT_BG)
                setStroke(dp(1), COLOR_BORDER)
                cornerRadius = dp(8).toFloat()
            }
        }

        val textSwatches = mutableMapOf<String, View>()
        val bgSwatches = mutableMapOf<String, View>()

        fun refreshPreview() {
            fontSizeLabel.text = "字体大小：${"%.1f".format(cfg.fontSizeSp)} sp"
            opacityLabel.text = "背景透明度：${cfg.bgOpacity}%（窗口为保穿透上限 79%）"
            previewLine.setTextSize(TypedValue.COMPLEX_UNIT_SP, cfg.fontSizeSp)
            previewLine.setTextColor(cfg.textColor)
            val shadowColor = if (cfg.isLightBackground) Color.parseColor("#88FFFFFF") else Color.parseColor("#CC000000")
            previewLine.setShadowLayer(if (cfg.bgOpacity <= 10) 3.5f else 1.5f, 0f, 1f, shadowColor)
            (previewBox.background as? GradientDrawable)?.apply {
                setColor(cfg.bgArgb)
                setStroke(if (cfg.bgOpacity <= 3) 0 else dp(1), cfg.borderArgb)
            }
            for ((hex, v) in textSwatches) {
                val selected = hex.equals(cfg.textColorHex, ignoreCase = true)
                (v.background as? GradientDrawable)?.setStroke(
                    dp(if (selected) 3 else 1),
                    if (selected) COLOR_ACCENT else COLOR_BORDER,
                )
            }
            for ((hex, v) in bgSwatches) {
                val selected = hex.equals(cfg.bgColorHex, ignoreCase = true)
                (v.background as? GradientDrawable)?.setStroke(
                    dp(if (selected) 3 else 1),
                    if (selected) COLOR_ACCENT else COLOR_BORDER,
                )
            }
        }

        fun commitStyle(next: SubtitleStyle.Config, syncInputs: Boolean = false) {
            cfg = SubtitleStyle.save(this, next)
            if (syncInputs) {
                fontSizeSeek.progress = ((cfg.fontSizeSp - SubtitleStyle.MIN_FONT_SIZE_SP) * 2).toInt()
                opacitySeek.progress = cfg.bgOpacity
                textHexInput.setText(cfg.textColorHex)
                bgHexInput.setText(cfg.bgColorHex)
                alwaysVisibleSwitch.isChecked = cfg.alwaysVisible
            }
            refreshPreview()
        }

        alwaysVisibleSwitch.setOnCheckedChangeListener { _, checked ->
            commitStyle(cfg.copy(alwaysVisible = checked))
        }

        fontSizeSeek.progress = ((cfg.fontSizeSp - SubtitleStyle.MIN_FONT_SIZE_SP) * 2).toInt()
        fontSizeSeek.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(seekBar: SeekBar?, progress: Int, fromUser: Boolean) {
                if (!fromUser) return
                val sp = SubtitleStyle.MIN_FONT_SIZE_SP + progress * 0.5f
                commitStyle(cfg.copy(fontSizeSp = sp))
            }
            override fun onStartTrackingTouch(seekBar: SeekBar?) {}
            override fun onStopTrackingTouch(seekBar: SeekBar?) {}
        })
        styleCard.addView(fontSizeLabel)
        styleCard.addView(fontSizeSeek, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        styleCard.addView(spacer(6))

        opacitySeek.progress = cfg.bgOpacity
        opacitySeek.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(seekBar: SeekBar?, progress: Int, fromUser: Boolean) {
                if (!fromUser) return
                commitStyle(cfg.copy(bgOpacity = progress))
            }
            override fun onStartTrackingTouch(seekBar: SeekBar?) {}
            override fun onStopTrackingTouch(seekBar: SeekBar?) {}
        })
        styleCard.addView(opacityLabel)
        styleCard.addView(opacitySeek, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        styleCard.addView(spacer(8))

        // Text color swatches + hex
        styleCard.addView(fieldLabel("字体颜色"))
        val textSwatchRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        for ((label, hex) in SubtitleStyle.TEXT_COLOR_PRESETS) {
            val dot = View(this).apply {
                contentDescription = label
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(Color.parseColor(hex))
                    setStroke(dp(1), COLOR_BORDER)
                }
                setOnClickListener {
                    textHexInput.setText(hex)
                    commitStyle(cfg.copy(textColorHex = hex))
                }
            }
            textSwatches[hex] = dot
            textSwatchRow.addView(dot, LinearLayout.LayoutParams(dp(28), dp(28)).apply { marginEnd = dp(8) })
        }
        styleCard.addView(textSwatchRow)
        styleCard.addView(spacer(6))
        val textHexRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
        textHexInput.setText(cfg.textColorHex)
        textHexRow.addView(textHexInput, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        textHexRow.addView(pillBtn("应用字色", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            val norm = SubtitleStyle.normalizeHex(textHexInput.text.toString(), cfg.textColorHex)
            textHexInput.setText(norm)
            commitStyle(cfg.copy(textColorHex = norm))
        })
        styleCard.addView(textHexRow)
        styleCard.addView(spacer(8))

        // Background color swatches + hex
        styleCard.addView(fieldLabel("背景颜色"))
        val bgSwatchRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        for ((label, hex) in SubtitleStyle.BG_COLOR_PRESETS) {
            val dot = View(this).apply {
                contentDescription = label
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(Color.parseColor(hex))
                    setStroke(dp(1), COLOR_BORDER)
                }
                setOnClickListener {
                    bgHexInput.setText(hex)
                    commitStyle(cfg.copy(bgColorHex = hex))
                }
            }
            bgSwatches[hex] = dot
            bgSwatchRow.addView(dot, LinearLayout.LayoutParams(dp(28), dp(28)).apply { marginEnd = dp(8) })
        }
        styleCard.addView(bgSwatchRow)
        styleCard.addView(spacer(6))
        val bgHexRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
        bgHexInput.setText(cfg.bgColorHex)
        bgHexRow.addView(bgHexInput, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        bgHexRow.addView(pillBtn("应用底色", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
            val norm = SubtitleStyle.normalizeHex(bgHexInput.text.toString(), cfg.bgColorHex)
            bgHexInput.setText(norm)
            commitStyle(cfg.copy(bgColorHex = norm))
        })
        styleCard.addView(bgHexRow)
        styleCard.addView(spacer(10))

        // Action row: Reset style / Demo pointer & circle
        val actRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        actRow.addView(
            pillBtn("恢复字幕默认", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) {
                commitStyle(SubtitleStyle.reset(this), syncInputs = true)
                showStatus("已恢复字幕默认样式", isError = false)
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) },
        )
        actRow.addView(
            pillBtn("演示指针 & 画圈", COLOR_ACCENT_BG, COLOR_ACCENT) {
                if (!android.provider.Settings.canDrawOverlays(this)) {
                    showStatus("请先开启悬浮窗权限再演示", isError = true)
                } else {
                    if (!FloatingBallService.isRunning) FloatingBallService.start(this)
                    uiHandler.postDelayed({
                        AnnotationOverlay.active?.runDemoCircle()
                        PointerOverlay.active?.runDemo()
                    }, if (FloatingBallService.isRunning) 80L else 350L)
                    showStatus("正在屏幕演示指针移动与紫圈标注", isError = false)
                }
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.2f),
        )
        styleCard.addView(actRow)

        refreshPreview()
        return styleCard
    }

    private fun styleRadioCard(cardView: LinearLayout?, dotView: View?, active: Boolean) {
        (cardView?.background as? GradientDrawable)?.apply {
            setColor(if (active) COLOR_ACTIVE_CARD else COLOR_INPUT_BG)
            setStroke(dp(if (active) 2 else 1), if (active) COLOR_ACCENT else COLOR_BORDER)
        }
        (dotView?.background as? GradientDrawable)?.apply {
            setColor(if (active) COLOR_ACCENT else Color.TRANSPARENT)
            setStroke(dp(2), if (active) COLOR_ACCENT else COLOR_TEXT_DIM)
        }
    }

    private fun collapsibleCard(
        title: String,
        initiallyOpen: Boolean,
        onExpand: (() -> Unit)? = null,
    ): Triple<LinearLayout, LinearLayout, TextView> {
        val wrapper = card()
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        header.addView(TextView(this).apply {
            text = title
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        val arrow = TextView(this).apply {
            text = if (initiallyOpen) "收起 ▲" else "展开 ▼"
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        }
        header.addView(arrow)
        val body = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = if (initiallyOpen) View.VISIBLE else View.GONE
            setPadding(0, dp(12), 0, 0)
        }
        header.setOnClickListener {
            val open = body.visibility != View.VISIBLE
            body.visibility = if (open) View.VISIBLE else View.GONE
            arrow.text = if (open) "收起 ▲" else "展开 ▼"
            if (open) onExpand?.invoke()
        }
        wrapper.addView(header)
        wrapper.addView(body)
        return Triple(wrapper, body, arrow)
    }

    private fun switchRow(parent: LinearLayout, title: String, subtitle: String, initial: Boolean): Switch {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(9), dp(12), dp(9))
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
        })
        val sw = Switch(this).apply { isChecked = initial }
        row.addView(textCol)
        row.addView(sw)
        parent.addView(row)
        return sw
    }

    private fun labeledInput(parent: LinearLayout, label: String, hintText: String, type: Int): EditText {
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
    ): Triple<TextView, EditText, TextView> {
        val lbl = fieldLabel(label)
        parent.addView(lbl)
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
            text = "未保存"
            setTextColor(COLOR_TEXT_DIM)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(dp(2), dp(4), 0, dp(2))
        }
        parent.addView(hintView)
        return Triple(lbl, edit, hintView)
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
        setPadding(dp(16), dp(15), dp(16), dp(15))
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

    private fun groupLabel(text: String): TextView = TextView(this).apply {
        this.text = text
        setTextColor(COLOR_TEXT_DIM)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        setPadding(dp(4), 0, dp(4), dp(8))
    }

    private fun statusPill(label: String, bg: Int, fg: Int): TextView = TextView(this).apply {
        text = label
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        setPadding(dp(9), dp(4), dp(9), dp(4))
        background = GradientDrawable().apply {
            setColor(bg)
            cornerRadius = dp(99).toFloat()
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

    private fun pillBtn(label: String, bg: Int, fg: Int, borderColor: Int = Color.TRANSPARENT, onClick: () -> Unit): Button = Button(this).apply {
        text = label
        isAllCaps = false
        setTextColor(fg)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        minHeight = dp(38)
        minimumHeight = dp(38)
        setPadding(dp(12), dp(8), dp(12), dp(8))
        background = GradientDrawable().apply {
            setColor(bg)
            if (borderColor != Color.TRANSPARENT) {
                setStroke(dp(1), borderColor)
            }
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

        private val COLOR_BG = SayHandTheme.BG
        private val COLOR_CARD = SayHandTheme.CARD
        private val COLOR_ACTIVE_CARD = SayHandTheme.ACTIVE_CARD
        private val COLOR_INPUT_BG = SayHandTheme.INPUT_BG
        private val COLOR_BORDER = SayHandTheme.BORDER
        private val COLOR_CHIP_BG = SayHandTheme.SUBTLE
        private val COLOR_TEXT_PRIMARY = SayHandTheme.TEXT_PRIMARY
        private val COLOR_TEXT_MUTED = SayHandTheme.TEXT_MUTED
        private val COLOR_TEXT_DIM = SayHandTheme.TEXT_DIM
        private val COLOR_ACCENT = SayHandTheme.ACCENT
        private val COLOR_ACCENT_BG = SayHandTheme.ACCENT_BG
        private val COLOR_PASS_BG = SayHandTheme.ACCENT_BG
        private val COLOR_PENDING = SayHandTheme.INFO
        private val COLOR_WARN = SayHandTheme.WARN
        private val COLOR_WARN_BG = SayHandTheme.WARN_BG
        private val COLOR_FAIL = SayHandTheme.FAIL
        private val COLOR_FAIL_BG = SayHandTheme.FAIL_BG
    }
}
