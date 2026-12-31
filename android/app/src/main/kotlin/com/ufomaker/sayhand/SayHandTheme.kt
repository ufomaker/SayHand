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
 * PhoneDive-inspired visual design system & shared overlay helpers for SayHand Android.
 * Features atmospheric pastel gradient canvas, luminous frosted white 22dp cards,
 * vibrant electric-blue pill CTAs, and crisp dark dynamic overlays.
 */
object SayHandTheme {
    // PhoneDive brand & surfaces
    val PRIMARY_BLUE = Color.parseColor("#1A73E8")
    val PRIMARY_BLUE_DARK = Color.parseColor("#1557B0")
    val CARD_GLASS = Color.parseColor("#F5FFFFFF")
    val CARD_BORDER = Color.parseColor("#E6EEF8")
    val TRACK_BG = Color.parseColor("#EDF2F7")
    val DARK_PILL = Color.parseColor("#EC141822")
    val AMBER = Color.parseColor("#F59E0B")
    val EMERALD = Color.parseColor("#10B981")
    val ORANGE_CALLOUT = Color.parseColor("#F97316")

    // Surfaces & borders
    val BG = Color.parseColor("#F2F7FF")
    val CARD = Color.parseColor("#FFFFFF")
    val SUBTLE = Color.parseColor("#EDF3FA")
    val INPUT_BG = Color.parseColor("#F8FAFC")
    val ACTIVE_CARD = Color.parseColor("#ECFDF5")
    val BORDER = Color.parseColor("#E2ECF8")
    val BORDER_STRONG = Color.parseColor("#CBD5E1")

    // Typography
    val TEXT_PRIMARY = Color.parseColor("#0F172A")
    val TEXT_MUTED = Color.parseColor("#475569")
    val TEXT_DIM = Color.parseColor("#64748B")

    // Semantic accents
    val ACCENT = EMERALD
    val ACCENT_BG = Color.parseColor("#ECFDF5")
    val ACCENT_BORDER = Color.parseColor("#A7F3D0")
    val ON_ACCENT = Color.WHITE

    val INFO = PRIMARY_BLUE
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

    // Floating ball & panel translucent fills
    val BALL_FILL = DARK_PILL
    val PANEL_FILL = Color.parseColor("#F0141822")
    val TOOLTIP_BG = Color.parseColor("#F5FEF2F2")

    fun applyLightSystemBars(activity: Activity) {
        val window = activity.window ?: return
        @Suppress("DEPRECATION")
        window.statusBarColor = Color.TRANSPARENT
        @Suppress("DEPRECATION")
        window.navigationBarColor = Color.TRANSPARENT
        val ctrl = WindowCompat.getInsetsController(window, window.decorView)
        ctrl.isAppearanceLightStatusBars = true
        ctrl.isAppearanceLightNavigationBars = true
    }

    /** PhoneDive soft pastel diagonal backdrop (#DCEEFF -> #F4F8FF -> #FFF2EC). */
    fun phoneDiveBackgroundDrawable(): Drawable = GradientDrawable(
        GradientDrawable.Orientation.TL_BR,
        intArrayOf(
            Color.parseColor("#DCEEFF"),
            Color.parseColor("#F4F8FF"),
            Color.parseColor("#FFF2EC"),
        ),
    )

    fun cardDrawable(radiusPx: Float, fill: Int = CARD_GLASS, strokeColor: Int = CARD_BORDER, strokeWidthPx: Int = 2): GradientDrawable =
        roundedRect(fill, radiusPx, strokeColor, strokeWidthPx)

    fun pillDrawable(fill: Int, strokeColor: Int = Color.TRANSPARENT, strokeWidthPx: Int = 0): GradientDrawable =
        roundedRect(fill, 9999f, strokeColor, strokeWidthPx)

    fun primaryBluePillDrawable(): Drawable = GradientDrawable(
        GradientDrawable.Orientation.LEFT_RIGHT,
        intArrayOf(PRIMARY_BLUE, Color.parseColor("#2563EB")),
    ).apply {
        cornerRadius = 9999f
    }

    /**
     * Maximum window alpha allowed by Android 12+ (API 31+) InputDispatcher for
     * `FLAG_NOT_TOUCHABLE` `TYPE_APPLICATION_OVERLAY` windows to pass touches through.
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
