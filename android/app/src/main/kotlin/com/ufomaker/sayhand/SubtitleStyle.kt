package com.ufomaker.sayhand

import android.content.Context
import android.graphics.Color
import android.os.Handler
import android.os.Looper

/**
 * Shared persisted style configuration for [SubtitleOverlay], editable live from [SettingsActivity].
 */
object SubtitleStyle {
    const val PREFS_NAME = "sayhand_subtitle"
    private const val KEY_FONT_SIZE_SP = "style_font_size_sp"
    private const val KEY_TEXT_COLOR = "style_text_color"
    private const val KEY_BG_COLOR = "style_bg_color"
    private const val KEY_BG_OPACITY = "style_bg_opacity"

    const val MIN_FONT_SIZE_SP = 10f
    const val MAX_FONT_SIZE_SP = 28f
    const val DEFAULT_FONT_SIZE_SP = 12.5f
    const val DEFAULT_TEXT_COLOR_HEX = "#F1F5F9"
    const val DEFAULT_BG_COLOR_HEX = "#0B1018"
    const val DEFAULT_BG_OPACITY = 55 // 0..100

    data class Config(
        val fontSizeSp: Float = DEFAULT_FONT_SIZE_SP,
        val textColorHex: String = DEFAULT_TEXT_COLOR_HEX,
        val bgColorHex: String = DEFAULT_BG_COLOR_HEX,
        val bgOpacity: Int = DEFAULT_BG_OPACITY,
    ) {
        val textColor: Int
            get() = parseHexColor(textColorHex, Color.parseColor(DEFAULT_TEXT_COLOR_HEX))

        val bgBaseColor: Int
            get() = parseHexColor(bgColorHex, Color.parseColor(DEFAULT_BG_COLOR_HEX))

        val bgArgb: Int
            get() {
                val base = bgBaseColor
                val alpha = ((bgOpacity.coerceIn(0, 100) / 100f) * 255f).toInt().coerceIn(0, 255)
                return Color.argb(alpha, Color.red(base), Color.green(base), Color.blue(base))
            }

        val borderArgb: Int
            get() {
                if (bgOpacity <= 3) return Color.TRANSPARENT
                val alpha = ((bgOpacity.coerceIn(0, 100) / 100f) * 90f).toInt().coerceIn(0, 110)
                val base = bgBaseColor
                val isLight = (0.299 * Color.red(base) + 0.587 * Color.green(base) + 0.114 * Color.blue(base)) > 150.0
                return if (isLight) {
                    Color.argb(alpha, 15, 23, 42)
                } else {
                    Color.argb(alpha, 148, 163, 184)
                }
            }

        val handleBgArgb: Int
            get() {
                val base = bgBaseColor
                val op = (bgOpacity.coerceIn(0, 100).coerceAtLeast(18)) / 100f
                val alpha = (op * 255f).toInt().coerceIn(0, 255)
                return Color.argb(alpha, Color.red(base), Color.green(base), Color.blue(base))
            }
    }

    val TEXT_COLOR_PRESETS: List<Pair<String, String>> = listOf(
        "白" to "#F1F5F9",
        "黄" to "#FDE68A",
        "蓝" to "#93C5FD",
        "绿" to "#6EE7B7",
        "粉" to "#FBCFE8",
        "黑" to "#111827",
    )

    val BG_COLOR_PRESETS: List<Pair<String, String>> = listOf(
        "深蓝" to "#0B1018",
        "纯黑" to "#000000",
        "灰蓝" to "#1E293B",
        "纯白" to "#FFFFFF",
        "深紫" to "#1E1B4B",
        "墨绿" to "#064E3B",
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
        val cfg = Config(
            fontSizeSp = prefs.getFloat(KEY_FONT_SIZE_SP, DEFAULT_FONT_SIZE_SP).coerceIn(MIN_FONT_SIZE_SP, MAX_FONT_SIZE_SP),
            textColorHex = normalizeHex(prefs.getString(KEY_TEXT_COLOR, DEFAULT_TEXT_COLOR_HEX).orEmpty(), DEFAULT_TEXT_COLOR_HEX),
            bgColorHex = normalizeHex(prefs.getString(KEY_BG_COLOR, DEFAULT_BG_COLOR_HEX).orEmpty(), DEFAULT_BG_COLOR_HEX),
            bgOpacity = prefs.getInt(KEY_BG_OPACITY, DEFAULT_BG_OPACITY).coerceIn(0, 100),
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
        )
        cached = clean
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit()
            .putFloat(KEY_FONT_SIZE_SP, clean.fontSizeSp)
            .putString(KEY_TEXT_COLOR, clean.textColorHex)
            .putString(KEY_BG_COLOR, clean.bgColorHex)
            .putInt(KEY_BG_OPACITY, clean.bgOpacity)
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
