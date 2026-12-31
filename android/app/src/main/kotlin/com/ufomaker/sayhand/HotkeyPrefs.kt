package com.ufomaker.sayhand

import android.content.Context

/**
 * Persistent preference for customizable Android hardware voice hotkeys.
 * Values are cached in memory via `@Volatile` so `AccessibilityService.onKeyEvent`
 * can read the active mode with zero disk I/O latency.
 */
object HotkeyPrefs {
    private const val PREFS_NAME = "sayhand_hotkey"
    private const val KEY_MODE = "mode"

    enum class Mode(
        val id: String,
        val label: String,
        val description: String,
    ) {
        VOL_DOWN_HOLD(
            id = "vol_down_hold",
            label = "长按音量减",
            description = "短按照常减音量，长按说话、松开执行",
        ),
        VOL_UP_HOLD(
            id = "vol_up_hold",
            label = "长按音量加",
            description = "短按照常加音量，长按说话、松开执行",
        ),
        VOL_DOWN_DOUBLE(
            id = "vol_down_double",
            label = "双击音量减",
            description = "双击免按住说一句，单按照常减音量",
        ),
        HEADSET_HOLD(
            id = "headset_hold",
            label = "耳机线控键",
            description = "按住耳机键说话、松开执行",
        ),
        NONE(
            id = "none",
            label = "仅悬浮胶囊",
            description = "不使用实体键，仅长按悬浮胶囊或圆球",
        );

        companion object {
            fun fromId(raw: String?): Mode =
                entries.firstOrNull { it.id == raw } ?: VOL_DOWN_HOLD
        }
    }

    @Volatile
    private var cachedMode: Mode? = null

    fun getMode(context: Context): Mode {
        cachedMode?.let { return it }
        val appCtx = context.applicationContext ?: context
        val raw = appCtx
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_MODE, Mode.VOL_DOWN_HOLD.id)
        return Mode.fromId(raw).also { cachedMode = it }
    }

    fun setMode(context: Context, mode: Mode) {
        cachedMode = mode
        val appCtx = context.applicationContext ?: context
        appCtx
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_MODE, mode.id)
            .apply()
    }

    fun displayLabel(context: Context): String = getMode(context).label

    fun heroHint(context: Context): String = when (val mode = getMode(context)) {
        Mode.NONE -> "说完秒执行 · 顶部实时显示识别文字"
        else -> "${mode.label}或按住圆球说话 · 顶部实时上屏"
    }
}
