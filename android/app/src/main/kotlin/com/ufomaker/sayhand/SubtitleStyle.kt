package com.ufomaker.sayhand

import android.content.Context
import android.graphics.Color
import android.os.Handler
import android.os.Looper

/**
 * Shared persisted style configuration for [SubtitleOverlay], editable live from [SettingsActivity].
 * Defaults to a readable light frosted palette and "dialogue-only" visibility (auto-hides when idle).
 */
object SubtitleStyle {
    const val PREFS_NAME = "sayhand_subtitle"
    private const val KEY_FONT_SIZE_SP = "style_font_size_sp"
    private const val KEY_TEXT_COLOR = "style_text_color"
    private const val KEY_BG_COLOR = "style_bg_color"
    private const val KEY_BG_OPACITY = "style_bg_opacity"
    private const val KEY_ALWAYS_VISIBLE = "style_always_visible"
    private const val KEY_LIGHT_V2_MIGRATED = "style_light_v2_migrated"
    private const val KEY_DARK_V3_MIGRATED = "style_dark_v3_migrated"

    const val MIN_FONT_SIZE_SP = 10f
    const val MAX_FONT_SIZE_SP = 28f
    const val DEFAULT_FONT_SIZE_SP = 13f
    const val DEFAULT_TEXT_COLOR_HEX = "#F8FAFC"
    const val DEFAULT_BG_COLOR_HEX = "#111827"
    const val DEFAULT_BG_OPACITY = 95 // 0..100 (window alpha itself is capped at <=0.79 for touch-through)

    private const val LEGACY_TEXT_COLOR_HEX = "#F1F5F9"
    private const val LEGACY_BG_COLOR_HEX = "#0B1018"
    private const val LEGACY_BG_OPACITY = 55

    private const val PREV_LIGHT_TEXT_COLOR_HEX = "#0F172A"
    private const val PREV_LIGHT_BG_COLOR_HEX = "#FFFFFF"
    private const val PREV_LIGHT_BG_OPACITY = 85

    data class Config(
        val fontSizeSp: Float = DEFAULT_FONT_SIZE_SP,
        val textColorHex: String = DEFAULT_TEXT_COLOR_HEX,
        val bgColorHex: String = DEFAULT_BG_COLOR_HEX,
        val bgOpacity: Int = DEFAULT_BG_OPACITY,
        val alwaysVisible: Boolean = false,
    ) {
        val textColor: Int
            get() = parseHexColor(textColorHex, Color.parseColor(DEFAULT_TEXT_COLOR_HEX))

        val bgBaseColor: Int
            get() = parseHexColor(bgColorHex, Color.parseColor(DEFAULT_BG_COLOR_HEX))

        val isLightBackground: Boolean
            get() = SayHandTheme.isLightColor(bgBaseColor) && bgOpacity >= 30

        val bgArgb: Int
            get() {
                val base = bgBaseColor
                val alpha = ((bgOpacity.coerceIn(0, 100) / 100f) * 255f).toInt().coerceIn(0, 255)
                return Color.argb(alpha, Color.red(base), Color.green(base), Color.blue(base))
            }

        val borderArgb: Int
            get() {
                if (bgOpacity <= 3) return Color.TRANSPARENT
                val alpha = ((bgOpacity.coerceIn(0, 100) / 100f) * 110f).toInt().coerceIn(0, 130)
                return if (SayHandTheme.isLightColor(bgBaseColor)) {
                    Color.argb(alpha, 148, 163, 184)
                } else {
                    Color.argb(alpha, 203, 213, 225)
                }
            }

        val handleBgArgb: Int
            get() {
                val base = bgBaseColor
                val op = (bgOpacity.coerceIn(0, 100).coerceAtLeast(32)) / 100f
                val alpha = (op * 255f).toInt().coerceIn(0, 255)
                return Color.argb(alpha, Color.red(base), Color.green(base), Color.blue(base))
            }
    }

    val TEXT_COLOR_PRESETS: List<Pair<String, String>> = listOf(
        "深黑" to "#0F172A",
        "深蓝" to "#1E3A8A",
        "墨绿" to "#065F46",
        "纯白" to "#FFFFFF",
        "明黄" to "#FDE68A",
        "浅蓝" to "#93C5FD",
    )

    val BG_COLOR_PRESETS: List<Pair<String, String>> = listOf(
        "纯白" to "#FFFFFF",
        "雾灰" to "#F1F5F9",
        "浅蓝" to "#EFF6FF",
        "深蓝" to "#0F172A",
        "纯黑" to "#000000",
        "深紫" to "#1E1B4B",
    )

    private val mainHandler = Handler(Looper.getMainLooper())
    private val listeners = mutableSetOf<(Config) -> Unit>()

    @Volatile
    private var cached: Config? = null

    fun parseHexColor(raw: String, fallback: Int): Int {
        val cleaned = raw.trim().let { if (it.startsWith("#")) it else "#$it" }
        return try {
            if (cleaned.length == 7 || cleaned.length == 9) Color.parseColor(cleaned) else fallback
        } catch (_: Throwable) {
            fallback
        }
    }

    fun normalizeHex(raw: String, fallback: String): String {
        val s = raw.trim().uppercase().let { if (it.startsWith("#")) it else "#$it" }
        return if (Regex("^#[0-9A-F]{6}$").matches(s)) s else fallback
    }

    fun load(context: Context): Config {
        cached?.let { return it }
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        var textHex = normalizeHex(prefs.getString(KEY_TEXT_COLOR, DEFAULT_TEXT_COLOR_HEX).orEmpty(), DEFAULT_TEXT_COLOR_HEX)
        var bgHex = normalizeHex(prefs.getString(KEY_BG_COLOR, DEFAULT_BG_COLOR_HEX).orEmpty(), DEFAULT_BG_COLOR_HEX)
        var bgOp = prefs.getInt(KEY_BG_OPACITY, DEFAULT_BG_OPACITY).coerceIn(0, 100)
        val fontSize = prefs.getFloat(KEY_FONT_SIZE_SP, DEFAULT_FONT_SIZE_SP).coerceIn(MIN_FONT_SIZE_SP, MAX_FONT_SIZE_SP)
        val alwaysVisible = prefs.getBoolean(KEY_ALWAYS_VISIBLE, false)

        // One-time gentle migration from untouched prior defaults to high-contrast dark slate card
        // (far more legible over bright white pages under Android 12+ 0.79f touch-through alpha cap).
        if (!prefs.getBoolean(KEY_DARK_V3_MIGRATED, false)) {
            val isUntouchedLegacy = textHex == LEGACY_TEXT_COLOR_HEX && bgHex == LEGACY_BG_COLOR_HEX && bgOp == LEGACY_BG_OPACITY
            val isUntouchedLight = textHex == PREV_LIGHT_TEXT_COLOR_HEX && bgHex == PREV_LIGHT_BG_COLOR_HEX && bgOp == PREV_LIGHT_BG_OPACITY
            if (isUntouchedLegacy || isUntouchedLight) {
                textHex = DEFAULT_TEXT_COLOR_HEX
                bgHex = DEFAULT_BG_COLOR_HEX
                bgOp = DEFAULT_BG_OPACITY
                prefs.edit()
                    .putString(KEY_TEXT_COLOR, textHex)
                    .putString(KEY_BG_COLOR, bgHex)
                    .putInt(KEY_BG_OPACITY, bgOp)
                    .putBoolean(KEY_LIGHT_V2_MIGRATED, true)
                    .putBoolean(KEY_DARK_V3_MIGRATED, true)
                    .apply()
            } else {
                prefs.edit()
                    .putBoolean(KEY_LIGHT_V2_MIGRATED, true)
                    .putBoolean(KEY_DARK_V3_MIGRATED, true)
                    .apply()
            }
        }

        val cfg = Config(
            fontSizeSp = fontSize,
            textColorHex = textHex,
            bgColorHex = bgHex,
            bgOpacity = bgOp,
            alwaysVisible = alwaysVisible,
        )
        cached = cfg
        return cfg
    }

    fun save(context: Context, next: Config): Config {
        val clean = Config(
            fontSizeSp = next.fontSizeSp.coerceIn(MIN_FONT_SIZE_SP, MAX_FONT_SIZE_SP),
            textColorHex = normalizeHex(next.textColorHex, DEFAULT_TEXT_COLOR_HEX),
            bgColorHex = normalizeHex(next.bgColorHex, DEFAULT_BG_COLOR_HEX),
            bgOpacity = next.bgOpacity.coerceIn(0, 100),
            alwaysVisible = next.alwaysVisible,
        )
        cached = clean
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit()
            .putFloat(KEY_FONT_SIZE_SP, clean.fontSizeSp)
            .putString(KEY_TEXT_COLOR, clean.textColorHex)
            .putString(KEY_BG_COLOR, clean.bgColorHex)
            .putInt(KEY_BG_OPACITY, clean.bgOpacity)
            .putBoolean(KEY_ALWAYS_VISIBLE, clean.alwaysVisible)
            .putBoolean(KEY_LIGHT_V2_MIGRATED, true)
            .putBoolean(KEY_DARK_V3_MIGRATED, true)
            .apply()
        val targets = synchronized(listeners) { listeners.toList() }
        if (targets.isNotEmpty()) {
            mainHandler.post {
                for (cb in targets) {
                    try {
                        cb(clean)
                    } catch (_: Throwable) {
                    }
                }
            }
        }
        return clean
    }

    fun reset(context: Context): Config = save(context, Config())

    fun addListener(listener: (Config) -> Unit) {
        synchronized(listeners) { listeners.add(listener) }
    }

    fun removeListener(listener: (Config) -> Unit) {
        synchronized(listeners) { listeners.remove(listener) }
    }
}
