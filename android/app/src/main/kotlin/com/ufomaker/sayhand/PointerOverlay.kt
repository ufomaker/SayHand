package com.ufomaker.sayhand

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.Shader
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import kotlin.math.hypot
import kotlin.math.sin

/**
 * Skydive-style animated AI finger/pointer overlay on Android.
 *
 * Strictly click-through (`FLAG_NOT_TOUCHABLE | FLAG_NOT_FOCUSABLE`) and full-screen
 * (`TYPE_APPLICATION_OVERLAY | FLAG_LAYOUT_IN_SCREEN`). Zero idle CPU usage: only schedules
 * animation frames while gliding, pulsing, swiping, or fading out.
 */
class PointerOverlay(
    private val context: Context,
    private val windowManager: WindowManager,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val canvasView = PointerView(context)
    private var attached = false

    fun show() {
        if (attached) return
        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = 0
            y = 0
            alpha = SayHandTheme.maxTouchThroughAlpha(context)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                setFitInsetsTypes(0)
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        try {
            // Stay GONE when idle and invisible to accessibility trees (adapted from Joyride SkydiveOverlays).
            canvasView.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            canvasView.visibility = View.GONE
            windowManager.addView(canvasView, params)
            attached = true
            active = this
        } catch (t: Throwable) {
            Log.e(TAG, "pointer overlay attach failed: ${t.javaClass.simpleName}: ${t.message}")
            detachSafe()
        }
    }

    fun hide() {
        if (active === this) active = null
        mainHandler.removeCallbacksAndMessages(null)
        detachSafe()
    }

    private fun detachSafe() {
        attached = false
        if (canvasView.isAttachedToWindow) {
            try {
                windowManager.removeView(canvasView)
            } catch (_: Throwable) {
            }
        }
    }

    fun moveTo(x: Float, y: Float, durationMs: Long = 0L, onArrived: (() -> Unit)? = null) {
        mainHandler.post {
            if (!attached) {
                onArrived?.invoke()
                return@post
            }
            canvasView.startMove(x, y, durationMs, onArrived)
        }
    }

    fun tapAt(x: Float, y: Float, onReady: (() -> Unit)? = null) {
        mainHandler.post {
            if (!attached) {
                onReady?.invoke()
                return@post
            }
            canvasView.startMove(x, y, durationMs = 0L) {
                canvasView.triggerRipple(isLongPress = false, holdMs = 0L)
                onReady?.invoke()
            }
        }
    }

    fun longPressAt(x: Float, y: Float, durationMs: Long, onReady: (() -> Unit)? = null) {
        mainHandler.post {
            if (!attached) {
                onReady?.invoke()
                return@post
            }
            canvasView.startMove(x, y, durationMs = 0L) {
                canvasView.triggerRipple(isLongPress = true, holdMs = durationMs)
                onReady?.invoke()
            }
        }
    }

    fun swipe(x1: Float, y1: Float, x2: Float, y2: Float, durationMs: Long, onStart: (() -> Unit)? = null) {
        mainHandler.post {
            if (!attached) {
                onStart?.invoke()
                return@post
            }
            canvasView.startMove(x1, y1, durationMs = 0L) {
                canvasView.startSwipeTrail(x1, y1, x2, y2, durationMs)
                onStart?.invoke()
            }
        }
    }

    fun hideLater(delayMs: Long = IDLE_HIDE_MS) {
        mainHandler.post {
            if (attached) canvasView.scheduleFadeOut(delayMs)
        }
    }

    fun runDemo() {
        mainHandler.post {
            if (!attached) return@post
            val (sw, sh, _) = SayHandCore.getScreenMetrics(context)
            val p1x = sw * 0.28f
            val p1y = sh * 0.36f
            val p2x = sw * 0.72f
            val p2y = sh * 0.56f
            canvasView.startMove(p1x, p1y, 480L) {
                canvasView.triggerRipple(isLongPress = false, holdMs = 0L)
                mainHandler.postDelayed({
                    if (!attached) return@postDelayed
                    canvasView.startSwipeTrail(p1x, p1y, p2x, p2y, 620L)
                    mainHandler.postDelayed({
                        if (!attached) return@postDelayed
                        canvasView.triggerRipple(isLongPress = false, holdMs = 0L)
                        canvasView.scheduleFadeOut(1800L)
                    }, 680L)
                }, 420L)
            }
        }
    }

    private inner class PointerView(ctx: Context) : View(ctx) {
        private val density = ctx.resources.displayMetrics.density
        private val arrowPath = Path()
        private val haloPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
        private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
        private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val ripplePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
        }
        private val trailPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
        }

        private var curX = -1f
        private var curY = -1f
        private var pointerAlpha = 0f
        private var visible = false

        // Move animation
        private var moveStartMs = 0L
        private var moveDurMs = 0L
        private var fromX = 0f
        private var fromY = 0f
        private var toX = 0f
        private var toY = 0f
        private var bendDir = 1f
        private var moving = false
        private var moveCallback: (() -> Unit)? = null

        // Ripple / press animation
        private var rippleStartMs = 0L
        private var rippleDurMs = 460L
        private var rippleActive = false
        private var rippleIsLong = false
        private var rippleX = 0f
        private var rippleY = 0f

        // Swipe trail animation
        private var trailStartMs = 0L
        private var trailDurMs = 350L
        private var trailFadeMs = 520L
        private var trailActive = false
        private var tx1 = 0f
        private var ty1 = 0f
        private var tx2 = 0f
        private var ty2 = 0f

        // Fade-out animation
        private var fadeStartMs = 0L
        private var fading = false
        private val fadeRunnable = Runnable {
            fading = true
            fadeStartMs = SystemClock.uptimeMillis()
            invalidate()
        }

        init {
            setWillNotDraw(false)
            buildFingerIconPath()
        }

        private fun dp(v: Float): Float = TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            v,
            resources.displayMetrics,
        )

        /** Builds a crisp Skydive-style pointing hand/finger icon with fingertip hotspot at (0, 0). */
        private fun buildFingerIconPath() {
            val s = dp(1f)
            arrowPath.reset()
            // Sleek stylized pointer arrow + touch fingertip silhouette, hotspot at tip (0,0)
            arrowPath.moveTo(0f, 0f)
            arrowPath.lineTo(1.2f * s, 21f * s)
            arrowPath.lineTo(6.4f * s, 16.4f * s)
            arrowPath.lineTo(10.6f * s, 25.0f * s)
            arrowPath.lineTo(14.2f * s, 23.2f * s)
            arrowPath.lineTo(10.1f * s, 14.8f * s)
            arrowPath.lineTo(17.5f * s, 14.2f * s)
            arrowPath.close()
        }

        fun startMove(x: Float, y: Float, durationMs: Long, onArrived: (() -> Unit)?) {
            removeCallbacks(fadeRunnable)
            fading = false
            pointerAlpha = 1f
            val (sw, sh, _) = SayHandCore.getScreenMetrics(context)
            val tx = x.coerceIn(0f, sw.toFloat())
            val ty = y.coerceIn(0f, sh.toFloat())
            if (!visible || curX < 0f || curY < 0f) {
                // Glide in from a short offset toward top-center, mirroring Skydive's home entry.
                val hx = sw * 0.5f
                val hy = dp(38f)
                val dx = hx - tx
                val dy = hy - ty
                val d = hypot(dx, dy).coerceAtLeast(1f)
                val maxIn = dp(190f)
                val k = (maxIn / d).coerceAtMost(1f)
                curX = tx + dx * k
                curY = ty + dy * k
                visible = true
            }
            fromX = curX
            fromY = curY
            toX = tx
            toY = ty
            val dist = hypot(toX - fromX, toY - fromY)
            moveDurMs = if (durationMs > 0L) {
                durationMs
            } else {
                (170f + dist * 0.28f).toLong().coerceIn(150L, 460L)
            }
            moveStartMs = SystemClock.uptimeMillis()
            bendDir = if (((fromX.toInt() xor toY.toInt()) and 1) == 0) 1f else -1f
            moving = dist > 2f
            moveCallback = onArrived
            visibility = View.VISIBLE
            if (!moving) {
                curX = toX
                curY = toY
                val cb = moveCallback
                moveCallback = null
                cb?.invoke()
            }
            invalidate()
        }

        fun triggerRipple(isLongPress: Boolean, holdMs: Long) {
            removeCallbacks(fadeRunnable)
            fading = false
            visible = true
            pointerAlpha = 1f
            rippleStartMs = SystemClock.uptimeMillis()
            rippleIsLong = isLongPress
            rippleDurMs = if (isLongPress) holdMs.coerceIn(400L, 2600L) + 320L else 480L
            rippleX = curX
            rippleY = curY
            rippleActive = true
            visibility = View.VISIBLE
            invalidate()
        }

        fun startSwipeTrail(x1: Float, y1: Float, x2: Float, y2: Float, durationMs: Long) {
            removeCallbacks(fadeRunnable)
            fading = false
            visible = true
            pointerAlpha = 1f
            tx1 = x1
            ty1 = y1
            tx2 = x2
            ty2 = y2
            curX = x1
            curY = y1
            trailStartMs = SystemClock.uptimeMillis()
            trailDurMs = durationMs.coerceIn(140L, 2000L)
            trailActive = true
            visibility = View.VISIBLE
            invalidate()
        }

        fun scheduleFadeOut(delayMs: Long) {
            removeCallbacks(fadeRunnable)
            postDelayed(fadeRunnable, delayMs)
        }

        override fun onDraw(canvas: Canvas) {
            val now = SystemClock.uptimeMillis()
            var needsNextFrame = false

            if (moving) {
                val rawT = ((now - moveStartMs).toFloat() / moveDurMs.coerceAtLeast(1L)).coerceIn(0f, 1f)
                val s = rawT * rawT * rawT * (10f - 15f * rawT + 6f * rawT * rawT)
                val dx = toX - fromX
                val dy = toY - fromY
                val d = hypot(dx, dy).coerceAtLeast(1f)
                val bend = (d * 0.08f).coerceAtMost(dp(26f)) * bendDir
                val off = bend * sin(Math.PI.toFloat() * s)
                curX = fromX + dx * s - (dy / d) * off
                curY = fromY + dy * s + (dx / d) * off
                if (rawT >= 1f) {
                    moving = false
                    curX = toX
                    curY = toY
                    val cb = moveCallback
                    moveCallback = null
                    cb?.let { post(it) }
                } else {
                    needsNextFrame = true
                }
            }

            if (trailActive) {
                val elapsed = now - trailStartMs
                if (elapsed <= trailDurMs) {
                    val t = (elapsed.toFloat() / trailDurMs).coerceIn(0f, 1f)
                    val s = t * t * (3f - 2f * t)
                    curX = tx1 + (tx2 - tx1) * s
                    curY = ty1 + (ty2 - ty1) * s
                    drawTrail(canvas, tx1, ty1, curX, curY, 1f)
                    needsNextFrame = true
                } else if (elapsed <= trailDurMs + trailFadeMs) {
                    val ft = 1f - ((elapsed - trailDurMs).toFloat() / trailFadeMs).coerceIn(0f, 1f)
                    drawTrail(canvas, tx1, ty1, tx2, ty2, ft)
                    needsNextFrame = true
                } else {
                    trailActive = false
                }
            }

            if (fading) {
                val ft = ((now - fadeStartMs).toFloat() / FADE_OUT_MS).coerceIn(0f, 1f)
                pointerAlpha = 1f - ft
                if (ft >= 1f) {
                    fading = false
                    visible = false
                    pointerAlpha = 0f
                } else {
                    needsNextFrame = true
                }
            }

            var pressScale = 1f
            if (rippleActive) {
                val elapsed = now - rippleStartMs
                val t = (elapsed.toFloat() / rippleDurMs.coerceAtLeast(1L)).coerceIn(0f, 1f)
                if (t < 1f) {
                    drawRipple(canvas, rippleX, rippleY, t, rippleIsLong)
                    pressScale = if (t < 0.25f) 0.86f else 1f
                    needsNextFrame = true
                } else {
                    rippleActive = false
                }
            }

            if (visible && pointerAlpha > 0.01f) {
                drawPointer(canvas, curX, curY, pointerAlpha, pressScale)
            }

            if (needsNextFrame) {
                postInvalidateOnAnimation()
            } else if (!visible && !moving && !trailActive && !rippleActive && !fading) {
                visibility = View.GONE
            }
        }

        private fun drawTrail(canvas: Canvas, x1: Float, y1: Float, x2: Float, y2: Float, alpha: Float) {
            val a = (alpha.coerceIn(0f, 1f) * 200f).toInt()
            trailPaint.strokeWidth = dp(5f)
            trailPaint.shader = LinearGradient(
                x1,
                y1,
                x2,
                y2,
                Color.argb((a * 0.15f).toInt(), 124, 92, 255),
                Color.argb(a, 52, 211, 153),
                Shader.TileMode.CLAMP,
            )
            canvas.drawLine(x1, y1, x2, y2, trailPaint)
            trailPaint.shader = null
        }

        private fun drawRipple(canvas: Canvas, x: Float, y: Float, t: Float, isLong: Boolean) {
            val maxR = dp(if (isLong) 34f else 28f)
            val wave = if (isLong) (t * 2.2f) % 1f else t
            val r = dp(6f) + maxR * wave
            val alpha = ((1f - wave) * 220f * pointerAlpha).toInt().coerceIn(0, 255)
            ripplePaint.strokeWidth = dp(2.4f)
            ripplePaint.color = if (isLong) {
                Color.argb(alpha, 251, 191, 36)
            } else {
                Color.argb(alpha, 124, 92, 255)
            }
            canvas.drawCircle(x, y, r, ripplePaint)

            // Inner glowing dot at the contact point
            val dotAlpha = ((1f - t) * 190f * pointerAlpha).toInt().coerceIn(0, 255)
            haloPaint.color = Color.argb(dotAlpha, 52, 211, 153)
            canvas.drawCircle(x, y, dp(5.5f), haloPaint)
        }

        private fun drawPointer(canvas: Canvas, x: Float, y: Float, alpha: Float, scale: Float) {
            val a255 = (alpha.coerceIn(0f, 1f) * 255f).toInt()
            val (sw, sh, _) = SayHandCore.getScreenMetrics(context)
            // Flip arrow near right/bottom screen edges so the cursor never clips off-screen (Joyride pattern).
            val flipX = if (x + dp(26f) > sw) -1f else 1f
            val flipY = if (y + dp(30f) > sh) -1f else 1f
            canvas.save()
            canvas.translate(x, y)
            canvas.scale(scale * flipX, scale * flipY)

            // Soft luminous halo behind fingertip hotspot so it pops over busy apps
            haloPaint.color = Color.argb((a255 * 0.30f).toInt(), 124, 92, 255)
            canvas.drawCircle(0f, 0f, dp(10.5f), haloPaint)
            haloPaint.color = Color.argb((a255 * 0.85f).toInt(), 52, 211, 153)
            canvas.drawCircle(0f, 0f, dp(2.8f), haloPaint)

            // Crisp dark shadow offset
            canvas.save()
            canvas.translate(dp(1.2f), dp(1.8f))
            fillPaint.color = Color.argb((a255 * 0.35f).toInt(), 0, 0, 0)
            canvas.drawPath(arrowPath, fillPaint)
            canvas.restore()

            // Skydive-style dark body + luminous white border
            fillPaint.color = Color.argb(a255, 24, 28, 38)
            canvas.drawPath(arrowPath, fillPaint)

            strokePaint.strokeWidth = (1.6f * density).coerceAtLeast(2f)
            strokePaint.color = Color.argb(a255, 248, 250, 252)
            canvas.drawPath(arrowPath, strokePaint)
            canvas.restore()
        }
    }

    companion object {
        private const val TAG = "SayHandPointer"
        private const val IDLE_HIDE_MS = 2600L
        private const val FADE_OUT_MS = 380f

        @Volatile
        var active: PointerOverlay? = null
            private set
    }
}
