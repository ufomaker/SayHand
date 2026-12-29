package com.ufomaker.sayhand

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.text.style.StyleSpan
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/**
 * Default-visible, semi-transparent, scrolling floating subtitle bar.
 *
 * Uses two synchronized `TYPE_APPLICATION_OVERLAY` windows so it is BOTH click-through AND draggable:
 * - [bodyView]: `FLAG_NOT_TOUCHABLE | FLAG_NOT_FOCUSABLE` — every tap, scroll, and IME press passes
 *   straight through the subtitle text to the app underneath.
 * - [handleView]: tiny translucent `⋮⋮` drag pill docked on the left edge — dragging moves both
 *   windows together and persists the position in `SharedPreferences`.
 */
class SubtitleOverlay(
    private val context: Context,
    private val windowManager: WindowManager,
) {
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private lateinit var bodyParams: WindowManager.LayoutParams
    private lateinit var handleParams: WindowManager.LayoutParams
    private lateinit var bodyView: LinearLayout
    private lateinit var scrollView: ScrollView
    private lateinit var textView: TextView
    private lateinit var handleView: TextView

    private var attached = false
    private var lastRenderedKey = ""
    private var bodyWidthPx = 0
    private var currentStyle: SubtitleStyle.Config = SubtitleStyle.Config()

    private val storeListener: (List<SubtitleStore.Entry>) -> Unit = { entries ->
        render(entries)
    }

    private val styleListener: (SubtitleStyle.Config) -> Unit = { style ->
        applyStyle(style)
    }

    fun show() {
        if (attached) return
        val (screenW, screenH, _) = SayHandCore.getScreenMetrics(context)
        val marginX = dp(MARGIN_X_DP)
        val handleW = dp(HANDLE_W_DP)
        val handleH = dp(HANDLE_H_DP)
        val gap = dp(HANDLE_GAP_DP)
        bodyWidthPx = (screenW - marginX * 2 - handleW - gap).coerceIn(dp(200), dp(520))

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
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = startX
            y = startY
        }

        bodyParams = WindowManager.LayoutParams(
            bodyWidthPx,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = startX + handleW + gap
            y = startY
        }

        handleView = buildHandleView()
        bodyView = buildBodyView()
        currentStyle = SubtitleStyle.load(context)

        try {
            windowManager.addView(bodyView, bodyParams)
            windowManager.addView(handleView, handleParams)
            attached = true
            SubtitleStyle.addListener(styleListener)
            SubtitleStore.addListener(storeListener)
            applyStyle(currentStyle)
            render(SubtitleStore.snapshot())
        } catch (t: Throwable) {
            Log.e(TAG, "subtitle overlay attach failed: ${t.javaClass.simpleName}: ${t.message}")
            detachSafe()
        }
    }

    fun hide() {
        SubtitleStyle.removeListener(styleListener)
        SubtitleStore.removeListener(storeListener)
        detachSafe()
    }

    private fun applyStyle(style: SubtitleStyle.Config) {
        currentStyle = style
        if (!attached) return
        if (::textView.isInitialized) {
            textView.setTextSize(TypedValue.COMPLEX_UNIT_SP, style.fontSizeSp)
            textView.setTextColor(style.textColor)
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
                setStroke(dp(1), if (style.bgOpacity <= 3) Color.parseColor("#4494A3B8") else style.borderArgb)
            }
            val isLight = (0.299 * Color.red(style.bgBaseColor) + 0.587 * Color.green(style.bgBaseColor) + 0.114 * Color.blue(style.bgBaseColor)) > 150.0 && style.bgOpacity >= 40
            handleView.setTextColor(if (isLight) Color.parseColor("#CC111827") else Color.parseColor("#CCF1F5F9"))
        }
        lastRenderedKey = ""
        render(SubtitleStore.snapshot())
    }

    private fun detachSafe() {
        attached = false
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

    @SuppressLint("ClickableViewAccessibility")
    private fun buildHandleView(): TextView = TextView(context).apply {
        text = "⋮⋮"
        gravity = Gravity.CENTER
        setTextColor(Color.parseColor("#CCF1F5F9"))
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        contentDescription = "拖动字幕条"
        background = GradientDrawable().apply {
            setColor(Color.parseColor("#8A0B1018"))
            setStroke(dp(1), Color.parseColor("#4D94A3B8"))
            cornerRadius = dp(9).toFloat()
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
                    downRawX = ev.rawX
                    downRawY = ev.rawY
                    startX = handleParams.x
                    startY = handleParams.y
                    dragging = true
                    (v.background as? GradientDrawable)?.setColor(Color.parseColor("#CC162030"))
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    if (!dragging) return@setOnTouchListener true
                    val (screenW, screenH, _) = SayHandCore.getScreenMetrics(context)
                    val gap = dp(HANDLE_GAP_DP)
                    val totalW = handleParams.width + gap + bodyWidthPx
                    val bodyH = bodyView.height.coerceAtLeast(dp(MIN_HEIGHT_DP))
                    val nx = (startX + (ev.rawX - downRawX).toInt()).coerceIn(0, (screenW - totalW).coerceAtLeast(0))
                    val ny = (startY + (ev.rawY - downRawY).toInt()).coerceIn(dp(24), (screenH - bodyH - dp(16)).coerceAtLeast(dp(24)))
                    handleParams.x = nx
                    handleParams.y = ny
                    bodyParams.x = nx + handleParams.width + gap
                    bodyParams.y = ny
                    safeUpdate()
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    dragging = false
                    (v.background as? GradientDrawable)?.setColor(currentStyle.handleBgArgb)
                    prefs.edit()
                        .putInt(KEY_X, handleParams.x)
                        .putInt(KEY_Y, handleParams.y)
                        .apply()
                    true
                }
                else -> false
            }
        }
    }

    private fun buildBodyView(): LinearLayout {
        val box = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(11), dp(7), dp(11), dp(7))
            background = GradientDrawable().apply {
                setColor(Color.parseColor("#880B1018"))
                setStroke(dp(1), Color.parseColor("#4494A3B8"))
                cornerRadius = dp(12).toFloat()
            }
        }

        textView = TextView(context).apply {
            setTextColor(COLOR_TEXT_BODY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setLineSpacing(dp(3).toFloat(), 1f)
            setShadowLayer(2.5f, 0f, 1f, Color.parseColor("#CC000000"))
        }

        scrollView = object : ScrollView(context) {
            override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
                val maxH = dp(MAX_BODY_HEIGHT_DP).coerceAtLeast((currentStyle.fontSizeSp * 6.5f * context.resources.displayMetrics.density).toInt())
                val hSpec = MeasureSpec.makeMeasureSpec(maxH, MeasureSpec.AT_MOST)
                super.onMeasure(widthMeasureSpec, hSpec)
            }
        }.apply {
            isVerticalScrollBarEnabled = false
            overScrollMode = View.OVER_SCROLL_NEVER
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
        if (!attached) return
        val recent = entries.takeLast(MAX_RENDERED_LINES)
        val key = recent.joinToString("|") { "${it.id}:${it.kind}:${it.isError}:${it.text}" }
        if (key == lastRenderedKey) return
        lastRenderedKey = key

        if (recent.isEmpty()) {
            val placeholder = SpannableStringBuilder("字幕  等待听到的语音或模型回复…")
            placeholder.setSpan(ForegroundColorSpan(COLOR_TAG_STATUS), 0, 2, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            placeholder.setSpan(StyleSpan(Typeface.BOLD), 0, 2, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            placeholder.setSpan(ForegroundColorSpan(COLOR_PLACEHOLDER), 2, placeholder.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            textView.text = placeholder
            return
        }

        val sb = SpannableStringBuilder()
        recent.forEachIndexed { idx, entry ->
            if (idx > 0) sb.append('\n')
            val tagStart = sb.length
            val label = "${entry.kind.tag}："
            sb.append(label)
            val tagColor = when {
                entry.isError -> COLOR_TAG_ERROR
                entry.kind == SubtitleStore.Kind.HEARD -> COLOR_TAG_HEARD
                entry.kind == SubtitleStore.Kind.REPLY -> COLOR_TAG_REPLY
                else -> COLOR_TAG_STATUS
            }
            sb.setSpan(ForegroundColorSpan(tagColor), tagStart, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            sb.setSpan(StyleSpan(Typeface.BOLD), tagStart, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)

            val bodyStart = sb.length
            sb.append(entry.text)
            val bodyColor = when {
                entry.isError -> COLOR_BODY_ERROR
                entry.kind == SubtitleStore.Kind.STATUS -> currentStyle.textColor
                else -> currentStyle.textColor
            }
            sb.setSpan(ForegroundColorSpan(bodyColor), bodyStart, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }
        textView.text = sb
        scrollView.post {
            if (attached) {
                scrollView.fullScroll(View.FOCUS_DOWN)
            }
        }
    }

    private fun safeUpdate() {
        if (!attached) return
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
        private const val HANDLE_W_DP = 24
        private const val HANDLE_H_DP = 32
        private const val HANDLE_GAP_DP = 5
        private const val MIN_HEIGHT_DP = 34
        private const val MAX_BODY_HEIGHT_DP = 96
        private const val DEFAULT_BOTTOM_OFFSET_DP = 165
        private const val MAX_RENDERED_LINES = 24

        private val COLOR_TEXT_BODY = Color.parseColor("#F1F5F9")
        private val COLOR_PLACEHOLDER = Color.parseColor("#B3CBD5E1")
        private val COLOR_TAG_HEARD = Color.parseColor("#93C5FD")
        private val COLOR_TAG_REPLY = Color.parseColor("#FDE68A")
        private val COLOR_TAG_STATUS = Color.parseColor("#CBD5E1")
        private val COLOR_TAG_ERROR = Color.parseColor("#FDA4AF")
        private val COLOR_BODY_ERROR = Color.parseColor("#FFE4E6")
        private val COLOR_BODY_STATUS = Color.parseColor("#E2E8F0")
    }
}
