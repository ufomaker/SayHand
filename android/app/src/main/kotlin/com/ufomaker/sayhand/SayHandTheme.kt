package com.ufomaker.sayhand

import android.app.Activity
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.hardware.input.InputManager
import android.os.Build
import androidx.core.view.WindowCompat

/**
 * Unified light-theme palette and shared overlay/UI helpers for SayHand Android.
 */
object SayHandTheme {
    // Surfaces & borders
    val BG = Color.parseColor("#F5F7FA")
    val CARD = Color.parseColor("#FFFFFF")
    val SUBTLE = Color.parseColor("#F1F5F9")
    val INPUT_BG = Color.parseColor("#F8FAFC")
    val ACTIVE_CARD = Color.parseColor("#ECFDF5")
    val BORDER = Color.parseColor("#E2E8F0")
    val BORDER_STRONG = Color.parseColor("#CBD5E1")

    // Typography
    val TEXT_PRIMARY = Color.parseColor("#0F172A")
    val TEXT_MUTED = Color.parseColor("#475569")
    val TEXT_DIM = Color.parseColor("#64748B")

    // Semantic accents (WCAG AA readable on light surfaces)
    val ACCENT = Color.parseColor("#059669")
    val ACCENT_BG = Color.parseColor("#ECFDF5")
    val ACCENT_BORDER = Color.parseColor("#A7F3D0")
    val ON_ACCENT = Color.WHITE

    val INFO = Color.parseColor("#2563EB")
    val INFO_BG = Color.parseColor("#EFF6FF")
    val INFO_BORDER = Color.parseColor("#BFDBFE")

    val WARN = Color.parseColor("#B45309")
    val WARN_BG = Color.parseColor("#FFFBEB")
    val WARN_BORDER = Color.parseColor("#FDE68A")

    val FAIL = Color.parseColor("#DC2626")
    val FAIL_BG = Color.parseColor("#FEF2F2")
    val FAIL_BORDER = Color.parseColor("#FECACA")

    // Hold-to-talk orb fills
    val ORB_IDLE = Color.parseColor("#FFFFFF")
    val ORB_REC = Color.parseColor("#FEF2F2")
    val ORB_BUSY = Color.parseColor("#EFF6FF")
    val ORB_OPEN = Color.parseColor("#FFFBEB")

    // Floating ball & panel translucent light fills
    val BALL_FILL = Color.parseColor("#F2FFFFFF")
    val PANEL_FILL = Color.parseColor("#F7FFFFFF")
    val TOOLTIP_BG = Color.parseColor("#F5FEF2F2")

    fun applyLightSystemBars(activity: Activity) {
        val window = activity.window ?: return
        @Suppress("DEPRECATION")
        window.statusBarColor = BG
        @Suppress("DEPRECATION")
        window.navigationBarColor = BG
        val ctrl = WindowCompat.getInsetsController(window, window.decorView)
        ctrl.isAppearanceLightStatusBars = true
        ctrl.isAppearanceLightNavigationBars = true
    }

    /**
     * Maximum window alpha allowed by Android 12+ (API 31+) InputDispatcher for
     * `FLAG_NOT_TOUCHABLE` `TYPE_APPLICATION_OVERLAY` windows to pass touches through
     * to underlying apps without triggering "untrusted touch" blocking.
     *
     * Uses `InputManager.getMaximumObscuringOpacityForTouch()` capped at `0.79f`
     * so even OEM strict-less-than comparisons (`< 0.8f`) always pass touches through.
     */
    fun maxTouchThroughAlpha(context: Context): Float {
        val sysMax = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                context.getSystemService(InputManager::class.java)?.maximumObscuringOpacityForTouch ?: 0.8f
            } catch (_: Throwable) {
                0.8f
            }
        } else {
            0.8f
        }
        return (sysMax - 0.01f).coerceIn(0.15f, 0.79f)
    }

    fun isLightColor(color: Int): Boolean {
        val lum = 0.299 * Color.red(color) + 0.587 * Color.green(color) + 0.114 * Color.blue(color)
        return lum > 150.0
    }

    fun roundedRect(fill: Int, radiusPx: Float, strokeColor: Int = Color.TRANSPARENT, strokeWidthPx: Int = 0): GradientDrawable =
        GradientDrawable().apply {
            setColor(fill)
            cornerRadius = radiusPx
            if (strokeWidthPx > 0 && strokeColor != Color.TRANSPARENT) {
                setStroke(strokeWidthPx, strokeColor)
            }
        }

    /** Subtle light checkerboard drawable for subtitle transparency preview. */
    fun checkerboardDrawable(cellPx: Int): Drawable = object : Drawable() {
        private val lightPaint = Paint().apply { color = Color.parseColor("#E2E8F0") }
        private val darkPaint = Paint().apply { color = Color.parseColor("#CBD5E1") }
        private val size = cellPx.coerceAtLeast(8)

        override fun draw(canvas: Canvas) {
            val b = bounds
            var y = b.top
            var row = 0
            while (y < b.bottom) {
                var x = b.left
                var col = row and 1
                while (x < b.right) {
                    val paint = if ((col and 1) == 0) lightPaint else darkPaint
                    canvas.drawRect(
                        x.toFloat(),
                        y.toFloat(),
                        (x + size).coerceAtMost(b.right).toFloat(),
                        (y + size).coerceAtMost(b.bottom).toFloat(),
                        paint,
                    )
                    x += size
                    col++
                }
                y += size
                row++
            }
        }

        override fun setAlpha(alpha: Int) {
            lightPaint.alpha = alpha
            darkPaint.alpha = alpha
        }

        override fun setColorFilter(colorFilter: ColorFilter?) {
            lightPaint.colorFilter = colorFilter
            darkPaint.colorFilter = colorFilter
        }

        @Deprecated("Deprecated in Java")
        override fun getOpacity(): Int = PixelFormat.OPAQUE
    }
}
