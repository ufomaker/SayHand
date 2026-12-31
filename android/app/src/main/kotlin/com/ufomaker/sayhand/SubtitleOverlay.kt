package com.ufomaker.sayhand

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextUtils
import android.text.style.ForegroundColorSpan
import android.text.style.StyleSpan
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import kotlin.math.hypot

/**
 * Click-through, light-themed floating subtitle bar for user-facing dialogue ONLY.
 *
 * Key guarantees:
 * 1. **True touch-through on Android 12–16 / HyperOS**:
 *    [bodyView] uses `FLAG_NOT_TOUCHABLE | FLAG_NOT_FOCUSABLE | FLAG_NOT_TOUCH_MODAL` AND sets
 *    `WindowManager.LayoutParams.alpha = SayHandTheme.maxTouchThroughAlpha(context)` (`<= 0.79f`),
 *    so InputDispatcher never drops touches passing through the subtitle area as "untrusted".
 * 2. **Minimal interactive region**:
 *    Only the tiny `22×28dp` translucent drag pill [handleView] accepts touch events:
 *    drag to reposition (persisted in SharedPreferences), short tap to dismiss until next message.
 * 3. **Quiet when idle**:
 *    By default (`alwaysVisible = false`), both windows are completely detached from `WindowManager`
 *    when there is no conversation text, and auto-hide [IDLE_HIDE_MS] after the last update.
 */
class SubtitleOverlay(
    private val context: Context,
    private val windowManager: WindowManager,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val touchSlop = maxOf(ViewConfiguration.get(context).scaledTouchSlop, dp(8))

    private lateinit var bodyParams: WindowManager.LayoutParams
    private lateinit var handleParams: WindowManager.LayoutParams
    private lateinit var bodyView: LinearLayout
    private lateinit var scrollView: ScrollView
    private lateinit var textView: TextView
    private lateinit var handleView: TextView

    private var active = false
    private var windowsAttached = false
    private var dismissedUntilNextEntry = false
    private var lastRenderedKey = ""
    private var lastEntryId = 0L
    private var lastEntryRevision = 0L
    private var bodyWidthPx = 0
    private var currentStyle: SubtitleStyle.Config = SubtitleStyle.Config()

    private val autoHideRunnable = Runnable {
        if (!active || currentStyle.alwaysVisible) return@Runnable
        dismissedUntilNextEntry = true
        detachWindows()
        SubtitleStore.clear()
    }

    private val storeListener: (List<SubtitleStore.Entry>) -> Unit = { entries ->
        onEntriesUpdated(entries)
    }

    private val styleListener: (SubtitleStyle.Config) -> Unit = { style ->
        currentStyle = style
        if (active) {
            if (style.alwaysVisible) {
                dismissedUntilNextEntry = false
                mainHandler.removeCallbacks(autoHideRunnable)
                attachWindowsIfNeeded()
                applyStyle(style)
                render(SubtitleStore.snapshot())
            } else {
                val entries = SubtitleStore.snapshot()
                if (entries.isEmpty() || dismissedUntilNextEntry) {
                    detachWindows()
                } else {
                    attachWindowsIfNeeded()
                    applyStyle(style)
                    render(entries)
                    scheduleAutoHide(entries.lastOrNull())
                }
            }
        }
    }

    fun show() {
        if (active) return
        active = true
        prepareViewsAndParams()
        currentStyle = SubtitleStyle.load(context)
        SubtitleStyle.addListener(styleListener)
        SubtitleStore.addListener(storeListener)
        val snap = SubtitleStore.snapshot()
        if (currentStyle.alwaysVisible || snap.isNotEmpty()) {
            dismissedUntilNextEntry = false
            attachWindowsIfNeeded()
            applyStyle(currentStyle)
            render(snap)
            if (!currentStyle.alwaysVisible && snap.isNotEmpty()) {
                scheduleAutoHide(snap.lastOrNull())
            }
        }
    }

    fun hide() {
        active = false
        mainHandler.removeCallbacks(autoHideRunnable)
        SubtitleStyle.removeListener(styleListener)
        SubtitleStore.removeListener(storeListener)
        detachWindows()
    }

    fun onScreenSizeChanged() {
        if (!active || !::handleParams.isInitialized || !::bodyParams.isInitialized) return
        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(context)
        val marginX = dp(MARGIN_X_DP)
        val handleW = dp(HANDLE_W_DP)
        val gap = dp(HANDLE_GAP_DP)
        bodyWidthPx = (screenW - marginX * 2 - handleW - gap).coerceIn(dp(200), dp(480))
        val totalW = handleW + gap + bodyWidthPx
        val nx = handleParams.x.coerceIn(0, (screenW - totalW).coerceAtLeast(0))
        val bodyH = if (::bodyView.isInitialized && bodyView.height > 0) bodyView.height else dp(MIN_HEIGHT_DP)
        val ny = handleParams.y.coerceIn(dp(28), (screenH - bodyH - dp(24)).coerceAtLeast(dp(28)))
        handleParams.x = nx
        handleParams.y = ny
        bodyParams.width = bodyWidthPx
        bodyParams.x = nx + handleW + gap
        bodyParams.y = ny
        safeUpdate()
    }

    private fun prepareViewsAndParams() {
        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(context)
        val marginX = dp(MARGIN_X_DP)
        val handleW = dp(HANDLE_W_DP)
        val handleH = dp(HANDLE_H_DP)
        val gap = dp(HANDLE_GAP_DP)
        bodyWidthPx = (screenW - marginX * 2 - handleW - gap).coerceIn(dp(200), dp(480))

        val defaultX = marginX
        val defaultY = (screenH - dp(DEFAULT_BOTTOM_OFFSET_DP)).coerceAtLeast(dp(80))
        val savedX = prefs.getInt(KEY_X, defaultX)
        val savedY = prefs.getInt(KEY_Y, defaultY)
        val totalW = handleW + gap + bodyWidthPx
        val startX = savedX.coerceIn(0, (screenW - totalW).coerceAtLeast(0))
        val startY = savedY.coerceIn(dp(28), (screenH - dp(MIN_HEIGHT_DP) - dp(24)).coerceAtLeast(dp(28)))

        handleParams = WindowManager.LayoutParams(
            handleW,
            handleH,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = startX
            y = startY
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                setFitInsetsTypes(0)
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        }

        bodyParams = WindowManager.LayoutParams(
            bodyWidthPx,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = startX + handleW + gap
            y = startY
            // Critical Android 12+ / HyperOS fix: keep <= maximumObscuringOpacityForTouch
            // so touches landing on the subtitle text always pass through cleanly.
            alpha = SayHandTheme.maxTouchThroughAlpha(context)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                setFitInsetsTypes(0)
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        }

        handleView = buildHandleView()
        bodyView = buildBodyView().apply {
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        }
    }

    private fun attachWindowsIfNeeded() {
        if (windowsAttached || !active) return
        try {
            if (!::bodyView.isInitialized || !::handleView.isInitialized) {
                prepareViewsAndParams()
            }
            // Refresh max touch-through alpha in case system settings changed.
            bodyParams.alpha = SayHandTheme.maxTouchThroughAlpha(context)
            windowManager.addView(bodyView, bodyParams)
            windowManager.addView(handleView, handleParams)
            windowsAttached = true
            applyStyle(currentStyle)
        } catch (t: Throwable) {
            Log.e(TAG, "subtitle overlay attach failed: ${t.javaClass.simpleName}: ${t.message}")
            detachWindows()
        }
    }

    private fun detachWindows() {
        windowsAttached = false
        mainHandler.removeCallbacks(autoHideRunnable)
        if (::handleView.isInitialized && handleView.isAttachedToWindow) {
            try {
                windowManager.removeView(handleView)
            } catch (_: Throwable) {
            }
        }
        if (::bodyView.isInitialized && bodyView.isAttachedToWindow) {
            try {
                windowManager.removeView(bodyView)
            } catch (_: Throwable) {
            }
        }
    }

    private fun onEntriesUpdated(entries: List<SubtitleStore.Entry>) {
        if (!active) return
        val newest = entries.lastOrNull()
        val newestId = newest?.id ?: 0L
        val newestRev = newest?.revision ?: 0L
        if (entries.isEmpty()) {
            lastEntryId = 0L
            lastEntryRevision = 0L
            lastRenderedKey = ""
            if (currentStyle.alwaysVisible) {
                attachWindowsIfNeeded()
                render(entries)
            } else {
                detachWindows()
            }
            return
        }

        if (newestId != lastEntryId || newestRev != lastEntryRevision) {
            lastEntryId = newestId
            lastEntryRevision = newestRev
            dismissedUntilNextEntry = false
        }
        if (dismissedUntilNextEntry && !currentStyle.alwaysVisible) {
            return
        }
        attachWindowsIfNeeded()
        render(entries)
        if (!currentStyle.alwaysVisible) {
            scheduleAutoHide(newest)
        }
    }

    private fun scheduleAutoHide(entry: SubtitleStore.Entry?) {
        mainHandler.removeCallbacks(autoHideRunnable)
        val delayMs = when {
            entry == null -> IDLE_HIDE_REPLY_MS
            entry.isError || entry.kind == SubtitleStore.Kind.ERROR || entry.kind == SubtitleStore.Kind.CONFIRM -> IDLE_HIDE_ALERT_MS
            else -> IDLE_HIDE_REPLY_MS
        }
        mainHandler.postDelayed(autoHideRunnable, delayMs)
    }

    private fun applyStyle(style: SubtitleStyle.Config) {
        currentStyle = style
        if (!windowsAttached) return
        val lightBg = style.isLightBackground
        if (::textView.isInitialized) {
            textView.setTextSize(TypedValue.COMPLEX_UNIT_SP, style.fontSizeSp)
            textView.setTextColor(style.textColor)
            val shadowColor = if (lightBg) Color.parseColor("#88FFFFFF") else Color.parseColor("#CC000000")
            textView.setShadowLayer(if (style.bgOpacity <= 10) 3.5f else 1.5f, 0f, 1f, shadowColor)
        }
        if (::bodyView.isInitialized) {
            (bodyView.background as? GradientDrawable)?.apply {
                setColor(style.bgArgb)
                setStroke(if (style.bgOpacity <= 3) 0 else dp(1), style.borderArgb)
            }
        }
        if (::handleView.isInitialized) {
            (handleView.background as? GradientDrawable)?.apply {
                setColor(style.handleBgArgb)
                setStroke(dp(1), if (style.bgOpacity <= 3) Color.parseColor("#6694A3B8") else style.borderArgb)
            }
            handleView.setTextColor(
                if (lightBg) Color.parseColor("#CC334155") else Color.parseColor("#CCF1F5F9"),
            )
        }
        lastRenderedKey = ""
        render(SubtitleStore.snapshot())
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun buildHandleView(): TextView = TextView(context).apply {
        text = "⋮⋮"
        gravity = Gravity.CENTER
        setTextColor(Color.parseColor("#CC334155"))
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        contentDescription = "拖动字幕条，轻点收起"
        background = GradientDrawable().apply {
            setColor(Color.parseColor("#D9FFFFFF"))
            setStroke(dp(1), Color.parseColor("#99CBD5E1"))
            cornerRadius = dp(8).toFloat()
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ ->
                if (v.width > 0 && v.height > 0) {
                    v.systemGestureExclusionRects = listOf(android.graphics.Rect(0, 0, v.width, v.height))
                }
            }
        }

        var downRawX = 0f
        var downRawY = 0f
        var startX = 0
        var startY = 0
        var dragging = false

        setOnTouchListener { v, ev ->
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    mainHandler.removeCallbacks(autoHideRunnable)
                    downRawX = ev.rawX
                    downRawY = ev.rawY
                    startX = handleParams.x
                    startY = handleParams.y
                    dragging = false
                    (v.background as? GradientDrawable)?.setColor(
                        if (currentStyle.isLightBackground) Color.parseColor("#F0E2E8F0") else Color.parseColor("#CC1E293B"),
                    )
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = ev.rawX - downRawX
                    val dy = ev.rawY - downRawY
                    if (!dragging && hypot(dx.toDouble(), dy.toDouble()) > touchSlop) {
                        dragging = true
                    }
                    if (!dragging) return@setOnTouchListener true
                    val (screenW, screenH, _) = SayHandCore.getScreenMetrics(context)
                    val gap = dp(HANDLE_GAP_DP)
                    val totalW = handleParams.width + gap + bodyWidthPx
                    val bodyH = bodyView.height.coerceAtLeast(dp(MIN_HEIGHT_DP))
                    val nx = (startX + dx.toInt()).coerceIn(0, (screenW - totalW).coerceAtLeast(0))
                    val ny = (startY + dy.toInt()).coerceIn(dp(24), (screenH - bodyH - dp(16)).coerceAtLeast(dp(24)))
                    handleParams.x = nx
                    handleParams.y = ny
                    bodyParams.x = nx + handleParams.width + gap
                    bodyParams.y = ny
                    safeUpdate()
                    true
                }
                MotionEvent.ACTION_UP -> {
                    (v.background as? GradientDrawable)?.setColor(currentStyle.handleBgArgb)
                    if (dragging) {
                        prefs.edit()
                            .putInt(KEY_X, handleParams.x)
                            .putInt(KEY_Y, handleParams.y)
                            .apply()
                        if (!currentStyle.alwaysVisible) scheduleAutoHide(SubtitleStore.snapshot().lastOrNull())
                    } else if (!currentStyle.alwaysVisible) {
                        // Quick tap on the minimal handle hides and clears the current message.
                        dismissedUntilNextEntry = true
                        detachWindows()
                        SubtitleStore.clear()
                    }
                    dragging = false
                    true
                }
                MotionEvent.ACTION_CANCEL -> {
                    dragging = false
                    (v.background as? GradientDrawable)?.setColor(currentStyle.handleBgArgb)
                    if (!currentStyle.alwaysVisible) scheduleAutoHide(SubtitleStore.snapshot().lastOrNull())
                    true
                }
                else -> false
            }
        }
    }

    private fun buildBodyView(): LinearLayout {
        val box = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            isClickable = false
            isFocusable = false
            isLongClickable = false
            setPadding(dp(12), dp(8), dp(12), dp(8))
            background = GradientDrawable().apply {
                setColor(Color.parseColor("#F2111827"))
                setStroke(dp(1), Color.parseColor("#40FFFFFF"))
                cornerRadius = dp(12).toFloat()
            }
        }

        textView = TextView(context).apply {
            isClickable = false
            isFocusable = false
            isLongClickable = false
            maxLines = 6
            ellipsize = TextUtils.TruncateAt.END
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, SubtitleStyle.DEFAULT_FONT_SIZE_SP)
            setLineSpacing(dp(3).toFloat(), 1f)
            setShadowLayer(1.5f, 0f, 1f, Color.parseColor("#88FFFFFF"))
        }

        scrollView = object : ScrollView(context) {
            override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
                val maxH = dp(MAX_BODY_HEIGHT_DP).coerceAtLeast((currentStyle.fontSizeSp * 6.0f * context.resources.displayMetrics.density).toInt())
                val hSpec = MeasureSpec.makeMeasureSpec(maxH, MeasureSpec.AT_MOST)
                super.onMeasure(widthMeasureSpec, hSpec)
            }
        }.apply {
            isVerticalScrollBarEnabled = false
            overScrollMode = View.OVER_SCROLL_NEVER
            isClickable = false
            isFocusable = false
            isFocusableInTouchMode = false
            addView(
                textView,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                ),
            )
        }

        box.addView(
            scrollView,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ),
        )
        return box
    }

    private fun render(entries: List<SubtitleStore.Entry>) {
        if (!windowsAttached) return
        val current = entries.lastOrNull()
        val key = if (current == null) {
            "empty"
        } else {
            "${current.id}:${current.revision}:${current.kind}:${current.isError}:${current.text}"
        }
        if (key == lastRenderedKey) return
        lastRenderedKey = key

        val lightBg = currentStyle.isLightBackground
        val tagReply = if (lightBg) Color.parseColor("#047857") else Color.parseColor("#4ADE80")
        val tagConfirm = if (lightBg) Color.parseColor("#B45309") else Color.parseColor("#FDE68A")
        val bodyError = if (lightBg) Color.parseColor("#991B1B") else Color.parseColor("#FFE4E6")
        val placeholderColor = if (lightBg) Color.parseColor("#64748B") else Color.parseColor("#CBD5E1")

        if (current == null) {
            val placeholder = SpannableStringBuilder("字幕  仅显示当前一条（当前常驻）")
            placeholder.setSpan(ForegroundColorSpan(tagReply), 0, 2, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            placeholder.setSpan(StyleSpan(Typeface.BOLD), 0, 2, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            placeholder.setSpan(ForegroundColorSpan(placeholderColor), 2, placeholder.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            textView.text = placeholder
            return
        }

        val sb = SpannableStringBuilder()
        if (current.kind == SubtitleStore.Kind.CONFIRM && !current.isError) {
            val prefix = "需确认 · "
            sb.append(prefix)
            sb.setSpan(ForegroundColorSpan(tagConfirm), 0, prefix.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            sb.setSpan(StyleSpan(Typeface.BOLD), 0, prefix.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            val bodyStart = sb.length
            sb.append(current.text)
            sb.setSpan(ForegroundColorSpan(currentStyle.textColor), bodyStart, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        } else if (current.kind == SubtitleStore.Kind.REPLY && !current.isError) {
            val prefix = "AI 回复 · "
            sb.append(prefix)
            sb.setSpan(ForegroundColorSpan(tagReply), 0, prefix.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            sb.setSpan(StyleSpan(Typeface.BOLD), 0, prefix.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            val bodyStart = sb.length
            sb.append(current.text)
            sb.setSpan(ForegroundColorSpan(currentStyle.textColor), bodyStart, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        } else {
            sb.append(current.text)
            val bodyColor = if (current.isError || current.kind == SubtitleStore.Kind.ERROR) {
                bodyError
            } else {
                currentStyle.textColor
            }
            sb.setSpan(ForegroundColorSpan(bodyColor), 0, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }
        textView.text = sb
        scrollView.post {
            if (windowsAttached) {
                scrollView.scrollTo(0, 0)
            }
        }
    }

    private fun safeUpdate() {
        if (!windowsAttached) return
        if (handleView.isAttachedToWindow) {
            try {
                windowManager.updateViewLayout(handleView, handleParams)
            } catch (_: Throwable) {
            }
        }
        if (bodyView.isAttachedToWindow) {
            try {
                windowManager.updateViewLayout(bodyView, bodyParams)
            } catch (_: Throwable) {
            }
        }
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        context.resources.displayMetrics,
    ).toInt()

    companion object {
        private const val TAG = "SayHandSubtitle"
        private const val PREFS_NAME = "sayhand_subtitle"
        private const val KEY_X = "subtitle_x"
        private const val KEY_Y = "subtitle_y"
        private const val MARGIN_X_DP = 10
        private const val HANDLE_W_DP = 22
        private const val HANDLE_H_DP = 28
        private const val HANDLE_GAP_DP = 5
        private const val MIN_HEIGHT_DP = 32
        private const val MAX_BODY_HEIGHT_DP = 160
        private const val DEFAULT_BOTTOM_OFFSET_DP = 165
        private const val IDLE_HIDE_REPLY_MS = 18_000L
        private const val IDLE_HIDE_ALERT_MS = 18_000L
    }
}
