package com.ufomaker.sayhand

import android.content.Context
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.provider.Settings
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.TextView

/**
 * Top-center PhoneDive / Agent-VScreen transient overlay:
 * 1. Compact black `Paused` pill in the top notch/status zone when the user takes over or stops.
 * 2. Real-time streaming user speech pill directly below the status bar showing every word as
 *    you speak (red live dot) and flipping to a green ✓ confirmation briefly when finalized.
 */
class TopStatusOverlay(
    private val context: Context,
    private val windowManager: WindowManager,
) {
    private var rootView: LinearLayout? = null
    private var pausedPill: TextView? = null
    private var speechPill: LinearLayout? = null
    private var speechDot: View? = null
    private var speechCheck: TextView? = null
    private var speechText: TextView? = null
    private var cloudHeardText: String = ""
    private var attached = false

    private val speechListener: (LiveSpeechStore.Snapshot) -> Unit = { snap ->
        render(snap)
    }

    fun show() {
        if (attached || !Settings.canDrawOverlays(context)) return
        val maxAlpha = SayHandTheme.maxTouchThroughAlpha(context)

        val root = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(dp(20), dp(6), dp(20), 0)
        }

        val paused = TextView(context).apply {
            text = "Paused"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.WHITE)
            background = SayHandTheme.roundedRect(Color.parseColor("#EB11141B"), dp(999).toFloat(), Color.parseColor("#33FFFFFF"), 1)
            setPadding(dp(14), dp(4), dp(14), dp(4))
            visibility = View.GONE
        }

        val sPill = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = SayHandTheme.roundedRect(Color.parseColor("#EB141822"), dp(999).toFloat(), Color.parseColor("#33FFFFFF"), 1)
            setPadding(dp(12), dp(6), dp(14), dp(6))
            visibility = View.GONE
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(6) }
        }
        val sDot = View(context).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(SayHandTheme.FAIL)
            }
            layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { marginEnd = dp(8) }
        }
        val sCheck = TextView(context).apply {
            text = "✓"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.EMERALD)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(6) }
            visibility = View.GONE
        }
        val sText = TextView(context).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(Color.WHITE)
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
            maxWidth = (SayHandCore.getScreenMetrics(context).first * 0.80f).toInt()
        }
        sPill.addView(sDot)
        sPill.addView(sCheck)
        sPill.addView(sText)

        root.addView(paused)
        root.addView(sPill)

        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
            y = statusBarTopInset()
            alpha = maxAlpha
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                setFitInsetsTypes(0)
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        }

        try {
            windowManager.addView(root, params)
            rootView = root
            pausedPill = paused
            speechPill = sPill
            speechDot = sDot
            speechCheck = sCheck
            speechText = sText
            attached = true
            LiveSpeechStore.addListener(speechListener)
        } catch (_: Throwable) {
        }
    }

    fun updateCloudHeard(text: String) {
        val cleaned = text.trim()
        if (cleaned == cloudHeardText) return
        cloudHeardText = cleaned
        render(LiveSpeechStore.snapshot())
    }

    fun hide() {
        LiveSpeechStore.removeListener(speechListener)
        val view = rootView
        rootView = null
        attached = false
        if (view != null) {
            try {
                windowManager.removeView(view)
            } catch (_: Throwable) {
            }
        }
    }

    private fun render(snap: LiveSpeechStore.Snapshot) {
        val pPill = pausedPill ?: return
        val sPill = speechPill ?: return
        val sDot = speechDot ?: return
        val sCheck = speechCheck ?: return
        val sText = speechText ?: return

        pPill.visibility = if (snap.isPausedVisible) View.VISIBLE else View.GONE

        val showLocal = snap.isSpeechVisible
        val showCloud = !showLocal && snap.engineMode == LiveSpeechStore.ENGINE_CLOUD_ASR && cloudHeardText.isNotEmpty()
        if (showLocal) {
            sPill.visibility = View.VISIBLE
            sText.text = snap.partialText
            if (snap.isFinalConfirmed) {
                sDot.visibility = View.GONE
                sCheck.visibility = View.VISIBLE
            } else {
                sDot.visibility = View.VISIBLE
                sCheck.visibility = View.GONE
            }
        } else if (showCloud) {
            sPill.visibility = View.VISIBLE
            sText.text = cloudHeardText
            sDot.visibility = if (snap.isListening) View.VISIBLE else View.GONE
            sCheck.visibility = if (snap.isListening) View.GONE else View.VISIBLE
        } else {
            sPill.visibility = View.GONE
        }
    }

    private fun statusBarTopInset(): Int {
        val resId = context.resources.getIdentifier("status_bar_height", "dimen", "android")
        val bar = if (resId > 0) context.resources.getDimensionPixelSize(resId) else dp(28)
        return (bar - dp(22)).coerceAtLeast(dp(6))
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        context.resources.displayMetrics,
    ).toInt()
}
