package com.ufomaker.sayhand

import android.app.Activity
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.text.InputType
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONObject

/**
 * SayHand A2 Settings Activity.
 * Stores provider/model/live_url/keys in app-private `settings.json` (plaintext in A2; A3 -> Android Keystore).
 * Main model defaults to an editable Xiaoma gateway address (left blank until configured);
 * voice endpoints default to official OpenAI (`https://api.openai.com/v1`).
 */
class SettingsActivity : Activity() {

    private lateinit var providerUrlInput: EditText
    private lateinit var providerModelInput: EditText
    private lateinit var providerKeyInput: EditText
    private lateinit var liveUrlInput: EditText
    private lateinit var liveModelInput: EditText
    private lateinit var transcribeUrlInput: EditText
    private lateinit var transcribeModelInput: EditText
    private lateinit var voiceKeyInput: EditText
    private lateinit var proxyInput: EditText
    private lateinit var statusBanner: TextView

    private lateinit var rate16kBtn: Button
    private lateinit var rate48kBtn: Button
    private lateinit var modePttBtn: Button
    private lateinit var modeOpenBtn: Button

    private var selectedRate = 16000
    private var selectedMode = "ptt"
    private var showProviderKey = false
    private var showVoiceKey = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)

        val root = ScrollView(this).apply {
            setBackgroundColor(COLOR_BG)
            isFillViewport = true
        }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(20), dp(18), dp(28))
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
            text = "设置"
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 24f)
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        header.addView(pillBtn("返回", COLOR_CHIP_BG, COLOR_TEXT_PRIMARY) { finish() })
        column.addView(header)
        column.addView(spacer(10))

        // Honest A2 plaintext warning
        column.addView(noteBox(
            "A2 阶段说明：API Key 暂以明文保存在应用私有目录（settings.json，仅本应用可读，禁止备份），" +
                "A3 将迁移至 Android Keystore 加密存储。默认主模型走小马网关（地址可改，当前留空待填），语音走官方 OpenAI。",
            COLOR_WARN,
            COLOR_WARN_BG,
        ))
        column.addView(spacer(12))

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
        column.addView(spacer(6))

        // Card 1: Main model provider (Xiaoma gateway default editable)
        val providerCard = card()
        providerCard.addView(sectionTitle("主模型（小马网关，可改）"))
        providerCard.addView(spacer(8))
        providerUrlInput = labeledInput(
            providerCard,
            "Provider 地址",
            "小马网关地址，例如 https://your-gateway.example/v1（留空待填）",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        providerModelInput = labeledInput(
            providerCard,
            "主模型名称",
            "gpt-6.1-terra",
            InputType.TYPE_CLASS_TEXT,
        )
        providerKeyInput = secretInput(
            providerCard,
            "主模型 API Key（明文存私有目录，A3 迁 Keystore）",
            "留空表示暂不填写",
            isVisible = { showProviderKey },
            onToggle = {
                showProviderKey = !showProviderKey
                applyPasswordToggle(providerKeyInput, showProviderKey)
            },
        )
        column.addView(providerCard)
        column.addView(spacer(12))

        // Card 2: Voice endpoints (official OpenAI by default)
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
        voiceKeyInput = secretInput(
            voiceCard,
            "语音官方 API Key（独立于网关 Key，防误发）",
            "留空则仅本地采集与电平检测",
            isVisible = { showVoiceKey },
            onToggle = {
                showVoiceKey = !showVoiceKey
                applyPasswordToggle(voiceKeyInput, showVoiceKey)
            },
        )
        column.addView(voiceCard)
        column.addView(spacer(12))

        // Card 3: AudioRecord & Mode & Proxy
        val audioCard = card()
        audioCard.addView(sectionTitle("音频采集与网络"))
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
            "HTTP 代理（可选）",
            "留空直连，或 http://127.0.0.1:7890",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        column.addView(audioCard)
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
            pillBtn("清空已存 Key", COLOR_FAIL_BG, COLOR_FAIL) { clearKeys() },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
        )
        column.addView(subRow)

        loadSettings()
    }

    private fun loadSettings() {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法读取设置", isError = true)
            return
        }
        try {
            SayHandCore.nativeInit(filesDir.absolutePath)
            val obj = JSONObject(SayHandCore.nativeLoadSettingsForEdit())
            providerUrlInput.setText(obj.optString("provider_url", ""))
            providerModelInput.setText(obj.optString("provider_model", "gpt-6.1-terra"))
            providerKeyInput.setText(obj.optString("provider_key", ""))
            liveUrlInput.setText(obj.optString("live_url", "https://api.openai.com/v1"))
            liveModelInput.setText(obj.optString("live_model", "gpt-live-1.2"))
            transcribeUrlInput.setText(obj.optString("transcribe_url", "https://api.openai.com/v1"))
            transcribeModelInput.setText(obj.optString("transcribe_model", "gpt-transcribe"))
            voiceKeyInput.setText(obj.optString("voice_key", ""))
            proxyInput.setText(obj.optString("proxy", ""))
            selectedRate = if (obj.optInt("sample_rate", 16000) == 48000) 48000 else 16000
            selectedMode = if (obj.optString("voice_mode", "ptt") == "open_mic") "open_mic" else "ptt"
            updateChoiceStyles()
        } catch (t: Throwable) {
            showStatus("读取设置失败：${t.message}", isError = true)
        }
    }

    private fun saveSettings() {
        if (!SayHandCore.isLoaded) {
            showStatus("Rust 核心未加载，无法保存设置", isError = true)
            return
        }
        val payload = JSONObject().apply {
            put("provider_url", providerUrlInput.text.toString().trim())
            put("provider_model", providerModelInput.text.toString().trim())
            put("provider_key", providerKeyInput.text.toString().trim())
            put("live_url", liveUrlInput.text.toString().trim())
            put("live_model", liveModelInput.text.toString().trim())
            put("transcribe_url", transcribeUrlInput.text.toString().trim())
            put("transcribe_model", transcribeModelInput.text.toString().trim())
            put("voice_key", voiceKeyInput.text.toString().trim())
            put("sample_rate", selectedRate)
            put("voice_mode", selectedMode)
            put("proxy", proxyInput.text.toString().trim())
        }
        try {
            val res = JSONObject(SayHandCore.nativeSaveSettings(payload.toString()))
            if (res.optBoolean("ok", false)) {
                showStatus("已保存到应用私有目录 settings.json（采样率 ${selectedRate}Hz）", isError = false)
            } else {
                showStatus("保存失败：${res.optString("error", "未知错误")}", isError = true)
            }
        } catch (t: Throwable) {
            showStatus("保存异常：${t.message}", isError = true)
        }
    }

    private fun resetDefaults() {
        providerUrlInput.setText("")
        providerModelInput.setText("gpt-6.1-terra")
        liveUrlInput.setText("https://api.openai.com/v1")
        liveModelInput.setText("gpt-live-1.2")
        transcribeUrlInput.setText("https://api.openai.com/v1")
        transcribeModelInput.setText("gpt-transcribe")
        proxyInput.setText("")
        selectedRate = 16000
        selectedMode = "ptt"
        updateChoiceStyles()
        showStatus("已填入默认值（语音走官方 OpenAI，主模型留空待填小马网关）；点击「保存设置」生效", isError = false)
    }

    private fun clearKeys() {
        providerKeyInput.setText("")
        voiceKeyInput.setText("")
        if (SayHandCore.isLoaded) {
            try {
                val res = JSONObject(SayHandCore.nativeClearKeys())
                if (res.optBoolean("ok", false)) {
                    showStatus("已清空本地保存的 Key", isError = false)
                } else {
                    showStatus("清空失败：${res.optString("error")}", isError = true)
                }
            } catch (t: Throwable) {
                showStatus("清空异常：${t.message}", isError = true)
            }
        }
    }

    private fun showStatus(msg: String, isError: Boolean) {
        statusBanner.text = msg
        statusBanner.setTextColor(if (isError) COLOR_FAIL else COLOR_ACCENT)
        (statusBanner.background as? GradientDrawable)?.setColor(if (isError) COLOR_FAIL_BG else COLOR_PASS_BG)
        statusBanner.visibility = View.VISIBLE
    }

    private fun updateChoiceStyles() {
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

    private fun secretInput(
        parent: LinearLayout,
        label: String,
        hintText: String,
        isVisible: () -> Boolean,
        onToggle: () -> Unit,
    ): EditText {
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
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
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
            val pos = edit.text.length
            edit.setSelection(pos)
            // Keep label concise
            isVisible()
        }.apply {
            minWidth = dp(58)
            minimumWidth = dp(58)
            setPadding(dp(10), dp(10), dp(10), dp(10))
        }
        row.addView(edit, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
        row.addView(toggleBtn)
        parent.addView(row)
        parent.addView(spacer(4))
        return edit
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
        private val COLOR_BG = Color.parseColor("#0B0F14")
        private val COLOR_CARD = Color.parseColor("#131A24")
        private val COLOR_INPUT_BG = Color.parseColor("#0D131C")
        private val COLOR_BORDER = Color.parseColor("#243041")
        private val COLOR_CHIP_BG = Color.parseColor("#1E293B")
        private val COLOR_TEXT_PRIMARY = Color.parseColor("#F1F5F9")
        private val COLOR_TEXT_MUTED = Color.parseColor("#94A3B8")
        private val COLOR_TEXT_DIM = Color.parseColor("#64748B")
        private val COLOR_ACCENT = Color.parseColor("#34D399")
        private val COLOR_PASS_BG = Color.parseColor("#0D2B22")
        private val COLOR_WARN = Color.parseColor("#FBBF24")
        private val COLOR_WARN_BG = Color.parseColor("#2E2411")
        private val COLOR_FAIL = Color.parseColor("#FB7185")
        private val COLOR_FAIL_BG = Color.parseColor("#33151B")
    }
}
