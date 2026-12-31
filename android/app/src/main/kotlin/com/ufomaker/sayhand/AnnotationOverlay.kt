package com.ufomaker.sayhand

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PathMeasure
import android.graphics.PixelFormat
import android.graphics.RectF
import android.graphics.Typeface
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sin

/**
 * Full-screen click-through screen annotation overlay matching Mac SayHand's hand-drawn marks:
 * supports animated `circle`, `box`, `arrow`, `line`, and floating `text` labels with auto-fade.
 */
class AnnotationOverlay(
    private val context: Context,
    private val windowManager: WindowManager,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val view = AnnotationView(context)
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
            view.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            view.visibility = View.GONE
            windowManager.addView(view, params)
            attached = true
            active = this
        } catch (t: Throwable) {
            Log.e(TAG, "annotation overlay attach failed: ${t.javaClass.simpleName}: ${t.message}")
            detachSafe()
        }
    }

    fun hide() {
        if (active === this) active = null
        mainHandler.removeCallbacksAndMessages(null)
        view.clearAll()
        detachSafe()
    }

    private fun detachSafe() {
        attached = false
        if (view.isAttachedToWindow) {
            try {
                windowManager.removeView(view)
            } catch (_: Throwable) {
            }
        }
    }

    data class MarkSpec(
        val id: String,
        val shape: String, // circle | box | arrow | line | text
        val x0: Float = 0f,
        val y0: Float = 0f,
        val x1: Float = 0f,
        val y1: Float = 0f,
        val points: List<Pair<Float, Float>> = emptyList(),
        val text: String = "",
        val colorName: String = "violet",
        val stay: String = "long", // short | long | keep
    )

    fun addMark(spec: MarkSpec) {
        mainHandler.post {
            if (!attached) return@post
            view.putMark(spec)
        }
    }

    fun clear(id: String? = null) {
        mainHandler.post {
            if (!attached) return@post
            if (id.isNullOrBlank()) view.clearAll() else view.clearById(id)
        }
    }

    fun hasMarks(): Boolean = view.markCount > 0

    fun runDemoCircle() {
        mainHandler.post {
            if (!attached) return@post
            val (sw, sh, _) = SayHandCore.getScreenMetrics(context)
            val cx = sw * 0.5f
            val cy = sh * 0.42f
            val rx = sw * 0.24f
            val ry = dp(52f)
            val id = "demo_circle"
            view.putMark(
                MarkSpec(
                    id = id,
                    shape = "circle",
                    x0 = cx - rx,
                    y0 = cy - ry,
                    x1 = cx + rx,
                    y1 = cy + ry,
                    text = "AI 圈选目标示例",
                    colorName = "violet",
                    stay = "short",
                ),
            )
            PointerOverlay.active?.moveTo(cx + rx, cy, durationMs = 460L) {
                PointerOverlay.active?.hideLater(1800L)
            }
        }
    }

    private fun dp(v: Float): Float = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        v,
        context.resources.displayMetrics,
    )

    private class LiveMark(
        val spec: MarkSpec,
        val strokePath: Path,
        val strokeMeasure: PathMeasure,
        val arrowHeadPath: Path?,
        val color: Int,
        val bornMs: Long,
        val drawDurMs: Long,
        val stayMs: Long?, // null = keep until cleared
        val labelX: Float,
        val labelY: Float,
    ) {
        var fadeOutStartMs: Long? = null
    }

    private inner class AnnotationView(ctx: Context) : View(ctx) {
        private val marks = LinkedHashMap<String, LiveMark>()
        private val density = ctx.resources.displayMetrics.density
        private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val glowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val platePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
        }
        private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 13.5f, ctx.resources.displayMetrics)
        }
        private val tmpPath = Path()
        private val textRect = RectF()

        val markCount: Int
            get() = marks.size

        fun putMark(spec: MarkSpec) {
            val now = SystemClock.uptimeMillis()
            val color = resolveColor(spec.colorName)
            val seed = hashId(spec.id)
            val (mainPath, headPath, labelPt) = buildGeometry(spec, seed)
            val pm = PathMeasure(mainPath, false)
            val drawDurMs = when (spec.shape) {
                "text" -> 120L
                "arrow" -> 340L
                "circle" -> 520L
                "box" -> 460L
                else -> 420L
            }
            val stayMs = when (spec.stay.lowercase()) {
                "keep" -> null
                "short" -> 6000L
                else -> 20000L
            }
            marks[spec.id] = LiveMark(
                spec = spec,
                strokePath = mainPath,
                strokeMeasure = pm,
                arrowHeadPath = headPath,
                color = color,
                bornMs = now,
                drawDurMs = drawDurMs,
                stayMs = stayMs,
                labelX = labelPt.first,
                labelY = labelPt.second,
            )
            while (marks.size > MAX_MARKS) {
                val firstKey = marks.keys.firstOrNull() ?: break
                marks.remove(firstKey)
            }
            visibility = View.VISIBLE
            invalidate()
        }

        fun clearById(id: String) {
            val now = SystemClock.uptimeMillis()
            marks[id]?.fadeOutStartMs = now
            invalidate()
        }

        fun clearAll() {
            val now = SystemClock.uptimeMillis()
            if (marks.isEmpty()) return
            for (m in marks.values) {
                if (m.fadeOutStartMs == null) m.fadeOutStartMs = now
            }
            invalidate()
        }

        private fun buildGeometry(spec: MarkSpec, seed: Long): Triple<Path, Path?, Pair<Float, Float>> {
            val path = Path()
            var head: Path? = null
            val pad = dp(8f)
            return when (spec.shape.lowercase()) {
                "circle" -> {
                    val left = min(spec.x0, spec.x1) - pad
                    val top = min(spec.y0, spec.y1) - pad
                    val right = max(spec.x0, spec.x1) + pad
                    val bottom = max(spec.y0, spec.y1) + pad
                    val cx = (left + right) * 0.5f
                    val cy = (top + bottom) * 0.5f
                    val rx = max((right - left) * 0.5f, dp(16f))
                    val ry = max((bottom - top) * 0.5f, dp(16f))
                    val e = 2.0 + 1.8 * (((max(rx, ry) * 2f / dp(1f)) - 55.0) / 140.0).coerceIn(0.0, 1.0)
                    val a0 = -2.0 + 0.35 * noise(seed, 1)
                    val sweep = (2.0 * PI) + 0.38
                    val f1 = noise(seed, 2) * 3.0
                    val f2 = noise(seed, 3) * 3.0
                    val steps = 72
                    for (i in 0..steps) {
                        val t = i.toFloat() / steps
                        val a = a0 + sweep * t
                        val wobble = 1.0 + 0.025 * sin(2.0 * a + f1) + 0.012 * sin(5.0 * a + f2) + 0.03 * (t - 0.5)
                        val denom = (abs(cos(a)).pow(e) + abs(sin(a)).pow(e)).pow(1.0 / e).coerceAtLeast(0.01)
                        val k = (wobble / denom).toFloat()
                        val px = cx + rx * k * cos(a).toFloat()
                        val py = cy + ry * k * sin(a).toFloat()
                        if (i == 0) path.moveTo(px, py) else path.lineTo(px, py)
                    }
                    Triple(path, null, cx to (cy - ry - dp(12f)))
                }
                "box" -> {
                    val left = min(spec.x0, spec.x1) - pad
                    val top = min(spec.y0, spec.y1) - pad
                    val right = max(spec.x0, spec.x1) + pad
                    val bottom = max(spec.y0, spec.y1) + pad
                    val r = dp(10f)
                    path.addRoundRect(RectF(left, top, right, bottom), r, r, Path.Direction.CW)
                    Triple(path, null, ((left + right) * 0.5f) to (top - dp(12f)))
                }
                "arrow" -> {
                    val ax = spec.x0
                    val ay = spec.y0
                    val bx = spec.x1
                    val by = spec.y1
                    val dx = bx - ax
                    val dy = by - ay
                    val len = hypot(dx, dy).coerceAtLeast(1f)
                    val bend = (len * 0.08f) * if (noise(seed, 4) < 0.0) -1f else 1f
                    val mx = (ax + bx) * 0.5f - (dy / len) * bend
                    val my = (ay + by) * 0.5f + (dx / len) * bend
                    path.moveTo(ax, ay)
                    path.quadTo(mx, my, bx, by)

                    val angle = atan2(by - my, bx - mx)
                    val headLen = (len * 0.25f).coerceIn(dp(12f), dp(26f))
                    head = Path().apply {
                        val a1 = angle + 0.48f
                        val a2 = angle - 0.48f
                        moveTo(bx - headLen * cos(a1), by - headLen * sin(a1))
                        lineTo(bx, by)
                        lineTo(bx - headLen * cos(a2), by - headLen * sin(a2))
                    }
                    Triple(path, head, mx to (my - dp(14f)))
                }
                "line" -> {
                    val pts = if (spec.points.size >= 2) spec.points else listOf(spec.x0 to spec.y0, spec.x1 to spec.y1)
                    pts.forEachIndexed { idx, p ->
                        if (idx == 0) path.moveTo(p.first, p.second) else path.lineTo(p.first, p.second)
                    }
                    val mid = pts[pts.size / 2]
                    Triple(path, null, mid.first to (mid.second - dp(14f)))
                }
                else -> {
                    // text only
                    Triple(path, null, spec.x0 to spec.y0)
                }
            }
        }

        override fun onDraw(canvas: Canvas) {
            if (marks.isEmpty()) return
            val now = SystemClock.uptimeMillis()
            val toRemove = mutableListOf<String>()
            var keepAnimating = false

            for ((id, m) in marks) {
                val elapsed = now - m.bornMs
                val drawT = (elapsed.toFloat() / m.drawDurMs.coerceAtLeast(1L)).coerceIn(0f, 1f)
                val easedDraw = drawT * drawT * (3f - 2f * drawT)
                if (drawT < 1f) keepAnimating = true

                var alpha = 1f
                val fadeStart = m.fadeOutStartMs
                if (fadeStart != null) {
                    val ft = ((now - fadeStart).toFloat() / ERASE_MS).coerceIn(0f, 1f)
                    alpha = 1f - ft
                    if (ft >= 1f) {
                        toRemove.add(id)
                        continue
                    }
                    keepAnimating = true
                } else if (m.stayMs != null) {
                    val lifeEnd = m.bornMs + m.drawDurMs + m.stayMs
                    if (now >= lifeEnd) {
                        val ft = ((now - lifeEnd).toFloat() / FADE_MS).coerceIn(0f, 1f)
                        alpha = 1f - ft
                        if (ft >= 1f) {
                            toRemove.add(id)
                            continue
                        }
                        keepAnimating = true
                    } else {
                        // Wake up right when fade begins without polling every frame.
                        postInvalidateDelayed(lifeEnd - now + 16L)
                    }
                }

                val a255 = (alpha * 255f).toInt().coerceIn(0, 255)
                val totalLen = m.strokeMeasure.length
                if (totalLen > 1f) {
                    tmpPath.reset()
                    m.strokeMeasure.getSegment(0f, totalLen * easedDraw, tmpPath, true)
                    // Subtle halo stroke behind mark for readability on dark & light screens
                    glowPaint.strokeWidth = dp(9f)
                    glowPaint.color = Color.argb((a255 * 0.25f).toInt(), Color.red(m.color), Color.green(m.color), Color.blue(m.color))
                    canvas.drawPath(tmpPath, glowPaint)

                    // Crisp main ink stroke
                    strokePaint.strokeWidth = (3.8f * density).coerceAtLeast(4f)
                    strokePaint.color = Color.argb(a255, Color.red(m.color), Color.green(m.color), Color.blue(m.color))
                    canvas.drawPath(tmpPath, strokePaint)

                    if (m.arrowHeadPath != null && easedDraw > 0.85f) {
                        val ha = (((easedDraw - 0.85f) / 0.15f).coerceIn(0f, 1f) * a255).toInt()
                        strokePaint.color = Color.argb(ha, Color.red(m.color), Color.green(m.color), Color.blue(m.color))
                        canvas.drawPath(m.arrowHeadPath, strokePaint)
                    }
                }

                if (m.spec.text.isNotBlank()) {
                    val textAlpha = if (m.spec.shape == "text") alpha else alpha * ((drawT - 0.25f) / 0.75f).coerceIn(0f, 1f)
                    if (textAlpha > 0.02f) {
                        drawLabelPill(canvas, m.spec.text, m.labelX, m.labelY, m.color, textAlpha)
                    }
                }
            }

            for (id in toRemove) {
                marks.remove(id)
            }
            if (keepAnimating) {
                postInvalidateOnAnimation()
            } else if (marks.isEmpty()) {
                visibility = View.GONE
            }
        }

        private fun drawLabelPill(canvas: Canvas, text: String, anchorX: Float, anchorY: Float, accent: Int, alpha: Float) {
            val padX = dp(10f)
            val padY = dp(6f)
            val (sw, sh, _) = SayHandCore.getScreenMetrics(context)
            val maxTextW = max(dp(120f), sw - dp(48f) - padX * 2f).toInt()
            val tp = TextPaint(textPaint)
            val layout = StaticLayout.Builder.obtain(text, 0, text.length, tp, maxTextW)
                .setAlignment(Layout.Alignment.ALIGN_NORMAL)
                .setLineSpacing(dp(2f), 1f)
                .setIncludePad(false)
                .build()
            var maxLineW = 0f
            for (i in 0 until layout.lineCount) {
                maxLineW = max(maxLineW, layout.getLineWidth(i))
            }
            val w = maxLineW + padX * 2f
            val h = layout.height + padY * 2f
            val left = (anchorX - w * 0.5f).coerceIn(dp(12f), max(dp(12f), sw - w - dp(12f)))
            val top = (anchorY - h * 0.5f).coerceIn(dp(36f), max(dp(36f), sh - h - dp(36f)))
            textRect.set(left, top, left + w, top + h)

            val a255 = (alpha.coerceIn(0f, 1f) * 255f).toInt()
            platePaint.color = Color.argb((a255 * 0.94f).toInt(), 255, 255, 255)
            canvas.drawRoundRect(textRect, dp(10f), dp(10f), platePaint)

            strokePaint.strokeWidth = dp(1.4f)
            strokePaint.color = Color.argb((a255 * 0.85f).toInt(), Color.red(accent), Color.green(accent), Color.blue(accent))
            canvas.drawRoundRect(textRect, dp(10f), dp(10f), strokePaint)

            tp.color = Color.argb(a255, 15, 23, 42)
            canvas.save()
            canvas.translate(left + padX, top + padY)
            layout.draw(canvas)
            canvas.restore()
        }
    }

    companion object {
        private const val TAG = "SayHandAnnotate"
        private const val MAX_MARKS = 12
        private const val ERASE_MS = 260f
        private const val FADE_MS = 650f

        @Volatile
        var active: AnnotationOverlay? = null
            private set

        fun resolveColor(name: String): Int = when (name.trim().lowercase().removeSuffix("色")) {
            "red", "红" -> Color.parseColor("#FF453A")
            "orange", "橙", "橘" -> Color.parseColor("#FF9500")
            "yellow", "黄" -> Color.parseColor("#FFD60A")
            "green", "绿" -> Color.parseColor("#30D158")
            "blue", "蓝" -> Color.parseColor("#0A84FF")
            "pink", "粉", "粉红" -> Color.parseColor("#FF3791")
            "white", "白" -> Color.parseColor("#FFFFFF")
            "black", "黑" -> Color.parseColor("#141418")
            "gray", "grey", "灰" -> Color.parseColor("#8E8E93")
            else -> Color.parseColor("#7C5CFF") // violet default matching Mac SayHand
        }

        private fun hashId(id: String): Long {
            var h = -3750763034362895579L
            for (b in id.toByteArray()) {
                h = (h xor (b.toLong() and 0xff)) * 1099511628211L
            }
            return h
        }

        private fun noise(seed: Long, k: Long): Double {
            var x = seed xor (k * -7046029254386353131L)
            x = (x xor (x ushr 30)) * -4658895280553007687L
            x = (x xor (x ushr 27)) * -7723592293110705685L
            x = x xor (x ushr 31)
            return ((x ushr 40).toDouble() / (1L shl 23).toDouble()) - 1.0
        }
    }
}
