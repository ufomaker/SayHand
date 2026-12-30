package com.ufomaker.sayhand

import org.json.JSONObject

/**
 * Shared model & voice presets mirroring the Mac desktop settings picker (`c137339`).
 * Keeps MainActivity, FloatingBallService, and SettingsActivity labels in sync.
 */
object ModelPresets {
    const val OPENAI_URL = "https://api.openai.com/v1"
    const val DEEPSEEK_URL = "https://api.deepseek.com"
    const val MINICPM_URL = "wss://api.modelbest.cn/v1/realtime"
    const val MINICPM_MODEL = "minicpm-o-5.5"
    const val MINICPM_OMNI_MODEL = "minicpm-o-5.5-omni"
    const val MINICPM_HYBRID_MODEL = "minicpm-o-5.5-hybrid"
    const val GEMINI_LIVE_URL = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
    const val GEMINI_LIVE_MODEL = "gemini-live"
    const val GEMINI_LIVE_HYBRID_MODEL = "gemini-live-hybrid"
    const val XIAOMA_DEFAULT_HINT = "http://192.168.x.x:3425/v1"

    data class ModelPreset(
        val id: String,
        val label: String,
        val shortLabel: String,
        val defaultModel: String,
        val fixedUrl: String?, // null = editable (xiaoma / custom)
        val subtitle: String,
    )

    data class VoicePreset(
        val id: String,
        val label: String,
        val shortLabel: String,
        val defaultLiveUrl: String?, // null = follows xiaoma/custom editable
        val defaultLiveModel: String,
        val defaultTranscribeUrl: String?,
        val defaultTranscribeModel: String,
        val defaultVoiceMode: String,
        val subtitle: String,
    )

    val MODELS = listOf(
        ModelPreset(
            id = "xiaoma_gpt",
            label = "GPT（小马）",
            shortLabel = "GPT（小马）",
            defaultModel = "codex/gpt-6.1-terra",
            fixedUrl = null,
            subtitle = "codex/gpt-6.1-terra · 经小马网关",
        ),
        ModelPreset(
            id = "xiaoma_ds",
            label = "DeepSeek（小马）",
            shortLabel = "DeepSeek（小马）",
            defaultModel = "auto/deepseek-v4.1-flash",
            fixedUrl = null,
            subtitle = "auto/deepseek-v4.1-flash · 经小马网关",
        ),
        ModelPreset(
            id = "chatgpt_plan",
            label = "ChatGPT 订阅",
            shortLabel = "ChatGPT",
            defaultModel = "gpt-6.1-terra",
            fixedUrl = OPENAI_URL,
            subtitle = "走订阅额度 · 免 Key",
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
            id = "official_ds",
            label = "官方 DeepSeek",
            shortLabel = "官方 DeepSeek",
            defaultModel = "deepseek-flash",
            fixedUrl = DEEPSEEK_URL,
            subtitle = "deepseek-flash · api.deepseek.com",
        ),
        ModelPreset(
            id = "custom",
            label = "自定义",
            shortLabel = "自定义",
            defaultModel = "",
            fixedUrl = null,
            subtitle = "自定义地址 + 模型名 + Key",
        ),
    )

    val VOICES = listOf(
        VoicePreset(
            id = "gemini_live_hybrid",
            label = "Gemini Live + GPT 混合（极速推荐）",
            shortLabel = "Gemini+GPT混合",
            defaultLiveUrl = GEMINI_LIVE_URL,
            defaultLiveModel = GEMINI_LIVE_HYBRID_MODEL,
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "0.5–1.2s 全双工实时看屏直执，难处/小目标升级 GPT 高清精修 · Gemini API Key",
        ),
        VoicePreset(
            id = "gemini_live",
            label = "Gemini Live 实时看屏",
            shortLabel = "Gemini Live",
            defaultLiveUrl = GEMINI_LIVE_URL,
            defaultLiveModel = GEMINI_LIVE_MODEL,
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "0.5–1.2s 全双工音视频直执（不经 GPT）· Gemini API Key",
        ),
        VoicePreset(
            id = "minicpm",
            label = "MiniCPM-o 5.5 音频",
            shortLabel = "MiniCPM 音频",
            defaultLiveUrl = MINICPM_URL,
            defaultLiveModel = MINICPM_MODEL,
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "0.30 积分/分钟 · 纯音频默认 · api.modelbest.cn",
        ),
        VoicePreset(
            id = "minicpm_omni",
            label = "MiniCPM-o 5.5 omni 看屏",
            shortLabel = "MiniCPM omni",
            defaultLiveUrl = MINICPM_URL,
            defaultLiveModel = MINICPM_OMNI_MODEL,
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "0.45 积分/分钟 · 直接看屏执行（不经 GPT）· api.modelbest.cn",
        ),
        VoicePreset(
            id = "minicpm_hybrid",
            label = "MiniCPM omni + GPT 混合",
            shortLabel = "omni+GPT混合",
            defaultLiveUrl = MINICPM_URL,
            defaultLiveModel = MINICPM_HYBRID_MODEL,
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "0.45 积分/分钟 + GPT 按需 · 简单直执，难处/无变化升级 GPT 高清精修",
        ),
        VoicePreset(
            id = "gpt_live",
            label = "实时语音 GPT",
            shortLabel = "实时 GPT",
            defaultLiveUrl = OPENAI_URL,
            defaultLiveModel = "gpt-live-1.2",
            defaultTranscribeUrl = OPENAI_URL,
            defaultTranscribeModel = "gpt-transcribe",
            defaultVoiceMode = "open_mic",
            subtitle = "gpt-live-1.2 · 官方 OpenAI Key",
        ),
        VoicePreset(
            id = "deepseek_open",
            label = "DeepSeek 常开",
            shortLabel = "DS 常开",
            defaultLiveUrl = DEEPSEEK_URL,
            defaultLiveModel = "asr",
            defaultTranscribeUrl = DEEPSEEK_URL,
            defaultTranscribeModel = "asr",
            defaultVoiceMode = "open_mic",
            subtitle = "asr · 官方 DeepSeek Key",
        ),
        VoicePreset(
            id = "ptt_xiaoma",
            label = "按键转写（小马）",
            shortLabel = "按键转写",
            defaultLiveUrl = null,
            defaultLiveModel = "",
            defaultTranscribeUrl = null,
            defaultTranscribeModel = "codex/codex-transcribe",
            defaultVoiceMode = "ptt",
            subtitle = "codex-transcribe · 按住说话",
        ),
        VoicePreset(
            id = "custom_voice",
            label = "自定义语音",
            shortLabel = "自定义语音",
            defaultLiveUrl = null,
            defaultLiveModel = "",
            defaultTranscribeUrl = null,
            defaultTranscribeModel = "",
            defaultVoiceMode = "ptt",
            subtitle = "自定义 Live / 转写地址与模型",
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
            sameUrl(u, OPENAI_URL) && m == "gpt-6.1-terra" -> "official_gpt"
            sameUrl(u, DEEPSEEK_URL) && (m == "deepseek-flash" || m == "deepseek-chat") -> "official_ds"
            m == "codex/gpt-6.1-terra" && !sameUrl(u, OPENAI_URL) && !sameUrl(u, DEEPSEEK_URL) -> "xiaoma_gpt"
            m == "auto/deepseek-v4.1-flash" && !sameUrl(u, OPENAI_URL) && !sameUrl(u, DEEPSEEK_URL) -> "xiaoma_ds"
            u.isEmpty() && m == "gpt-6.1-terra" -> "xiaoma_gpt"
            else -> "custom"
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
            lm.equals(MINICPM_HYBRID_MODEL, ignoreCase = true) -> "minicpm_hybrid"
            lm.equals(MINICPM_OMNI_MODEL, ignoreCase = true) -> "minicpm_omni"
            lm.equals(MINICPM_MODEL, ignoreCase = true) || liveUrl.contains("modelbest", ignoreCase = true) -> "minicpm"
            sameUrl(liveUrl, DEEPSEEK_URL) || sameUrl(transcribeUrl, DEEPSEEK_URL) -> "deepseek_open"
            tm == "codex/codex-transcribe" || (lm.isEmpty() && !sameUrl(transcribeUrl, OPENAI_URL) && transcribeUrl.isNotBlank()) -> "ptt_xiaoma"
            sameUrl(liveUrl, OPENAI_URL) && (lm == "gpt-live-1.2" || tm == "gpt-transcribe") -> "gpt_live"
            else -> "custom_voice"
        }
    }

    fun modelShortLabel(presetId: String, fallbackModel: String): String =
        MODELS.firstOrNull { it.id == presetId }?.let {
            if (it.id == "custom" && fallbackModel.isNotBlank()) fallbackModel.trim() else it.shortLabel
        } ?: fallbackModel.ifBlank { "未配置" }

    fun voiceShortLabel(presetId: String): String =
        VOICES.firstOrNull { it.id == presetId }?.shortLabel ?: "自定义语音"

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
