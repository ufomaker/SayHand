package com.ufomaker.sayhand

import org.json.JSONObject

/**
 * Shared model & voice presets pruned to the 3 fastest/strongest main models
 * and 3 fastest/strongest voice pipelines (3 × 3 = 9 clean combinations).
 * Keeps MainActivity, FloatingBallService, and SettingsActivity labels in sync.
 */
object ModelPresets {
    const val OPENAI_URL = "https://api.openai.com/v1"
    private const val DEEPSEEK_URL = "https://api.deepseek.com"
    const val GEMINI_LIVE_URL = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
    const val GEMINI_LIVE_MODEL = "gemini-live"
    const val GEMINI_LIVE_HYBRID_MODEL = "gemini-live-hybrid"
    const val XIAOMA_DEFAULT_HINT = "http://192.168.x.x:3425/v1"

    data class ModelPreset(
        val id: String,
        val label: String,
        val shortLabel: String,
        val defaultModel: String,
        val fixedUrl: String?, // null = editable (xiaoma)
        val subtitle: String,
    )

    data class VoicePreset(
        val id: String,
        val label: String,
        val shortLabel: String,
        val defaultLiveUrl: String,
        val defaultLiveModel: String,
        val defaultTranscribeUrl: String,
        val defaultTranscribeModel: String,
        val defaultVoiceMode: String,
        val subtitle: String,
    )

    val MODELS = listOf(
        ModelPreset(
            id = "chatgpt_plan",
            label = "ChatGPT 订阅",
            shortLabel = "ChatGPT",
            defaultModel = "gpt-6.1-terra",
            fixedUrl = OPENAI_URL,
            subtitle = "推荐 · 订阅额度 · 免 Key",
        ),
        ModelPreset(
            id = "official_gpt",
            label = "官方 GPT（API）",
            shortLabel = "官方 GPT",
            defaultModel = "gpt-6.1-terra",
            fixedUrl = OPENAI_URL,
            subtitle = "gpt-6.1-terra · 官方 API",
        ),
        ModelPreset(
            id = "xiaoma_gpt",
            label = "GPT（小马网关）",
            shortLabel = "GPT（小马）",
            defaultModel = "codex/gpt-6.1-terra",
            fixedUrl = null,
            subtitle = "codex/gpt-6.1-terra · Mac 局域网/Tailnet",
        ),
    )

    val VOICES = listOf(
        VoicePreset(
            id = "gemini_live_hybrid",
            label = "Gemini+GPT 混合（推荐）",
            shortLabel = "Gemini+GPT",
            defaultLiveUrl = GEMINI_LIVE_URL,
            defaultLiveModel = GEMINI_LIVE_HYBRID_MODEL,
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "0.5–1.2s 看屏直执 · 难处交 GPT",
        ),
        VoicePreset(
            id = "gemini_live",
            label = "纯 Gemini Live（极速）",
            shortLabel = "Gemini Live",
            defaultLiveUrl = GEMINI_LIVE_URL,
            defaultLiveModel = GEMINI_LIVE_MODEL,
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "单模型音视频直执 · Gemini Key",
        ),
        VoicePreset(
            id = "gpt_live",
            label = "纯 OpenAI 实时语音",
            shortLabel = "实时 GPT",
            defaultLiveUrl = OPENAI_URL,
            defaultLiveModel = "gpt-live-1.2",
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "gpt-live-1.2 · 复用 OpenAI Key",
        ),
    )

    fun sameUrl(a: String, b: String): Boolean =
        a.trim().trimEnd('/').equals(b.trim().trimEnd('/'), ignoreCase = true)

    fun detectModelPreset(url: String, model: String, authMode: String = "api_key"): String {
        if (authMode.equals("chatgpt", ignoreCase = true)) {
            return "chatgpt_plan"
        }
        val m = model.trim()
        val u = url.trim()
        return when {
            sameUrl(u, OPENAI_URL) -> "official_gpt"
            m == "codex/gpt-6.1-terra" || (u.isNotEmpty() && !sameUrl(u, OPENAI_URL) && !sameUrl(u, DEEPSEEK_URL)) -> "xiaoma_gpt"
            else -> "official_gpt"
        }
    }

    fun detectVoicePreset(
        liveUrl: String,
        liveModel: String,
        transcribeUrl: String,
        transcribeModel: String,
    ): String {
        val lm = liveModel.trim()
        val tm = transcribeModel.trim()
        return when {
            lm.equals(GEMINI_LIVE_HYBRID_MODEL, ignoreCase = true) ||
                (lm.startsWith("gemini-", ignoreCase = true) && lm.contains("-hybrid", ignoreCase = true)) -> "gemini_live_hybrid"
            lm.equals(GEMINI_LIVE_MODEL, ignoreCase = true) ||
                liveUrl.contains("generativelanguage.googleapis.com", ignoreCase = true) -> "gemini_live"
            sameUrl(liveUrl, OPENAI_URL) && (lm == "gpt-live-1.2" || tm == "gpt-transcribe") -> "gpt_live"
            lm.startsWith("minicpm", ignoreCase = true) ||
                liveUrl.contains("modelbest", ignoreCase = true) -> "gemini_live_hybrid"
            else -> "gpt_live"
        }
    }

    fun modelShortLabel(presetId: String, @Suppress("UNUSED_PARAMETER") fallbackModel: String = ""): String =
        MODELS.firstOrNull { it.id == presetId }?.shortLabel ?: MODELS.first().shortLabel

    fun voiceShortLabel(presetId: String): String =
        VOICES.firstOrNull { it.id == presetId }?.shortLabel ?: VOICES.first().shortLabel

    fun summaryFromSettings(obj: JSONObject?): String {
        if (obj == null) return "未配置模型"
        val authMode = obj.optString("auth_mode", "api_key")
        val pUrl = obj.optString("provider_url", "")
        val pModel = obj.optString("provider_model", "")
        val lUrl = obj.optString("live_url", OPENAI_URL)
        val lModel = obj.optString("live_model", "")
        val tUrl = obj.optString("transcribe_url", OPENAI_URL)
        val tModel = obj.optString("transcribe_model", "")
        val mId = detectModelPreset(pUrl, pModel, authMode)
        val vId = detectVoicePreset(lUrl, lModel, tUrl, tModel)
        val vLabel = voiceShortLabel(vId)
        return if (authMode.equals("chatgpt", ignoreCase = true)) {
            "订阅 · ChatGPT · $vLabel"
        } else {
            "API · ${modelShortLabel(mId, pModel)} · $vLabel"
        }
    }

    fun modelById(id: String): ModelPreset =
        MODELS.firstOrNull { it.id == id } ?: MODELS.first()

    fun voiceById(id: String): VoicePreset =
        VOICES.firstOrNull { it.id == id } ?: VOICES.first()
}
