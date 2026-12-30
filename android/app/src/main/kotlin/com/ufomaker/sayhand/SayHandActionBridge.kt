package com.ufomaker.sayhand

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Static JNI callback bridge invoked by Rust `src/android/input.rs`
 * so the exact upstream v0.3.0 `Agent` + `Executor` can drive Android
 * Accessibility gestures, AppLauncher, PointerOverlay, AnnotationOverlay,
 * and on-demand Accessibility screenshots.
 */
object SayHandActionBridge {
    private const val TAG = "SayHandActionBridge"
    private val mainHandler = Handler(Looper.getMainLooper())

    @Volatile
    private var appContextRef: Context? = null

    @Volatile
    private var pointerRef: WeakReference<PointerOverlay>? = null

    @Volatile
    private var annotationRef: WeakReference<AnnotationOverlay>? = null

    fun setAppContext(context: Context) {
        appContextRef = context.applicationContext ?: context
    }

    fun bindOverlays(pointer: PointerOverlay?, annotation: AnnotationOverlay?) {
        pointerRef = pointer?.let { WeakReference(it) }
        annotationRef = annotation?.let { WeakReference(it) }
    }

    @JvmStatic
    fun tap(x: Int, y: Int, longPress: Boolean): Boolean {
        val svc = SayHandAccessibilityService.instance ?: return false
        val latch = CountDownLatch(1)
        val ok = AtomicBoolean(false)
        val dispatched = if (longPress) {
            svc.longPress(x.toFloat(), y.toFloat(), 600L) {
                ok.set(it)
                latch.countDown()
            }
        } else {
            svc.tap(x.toFloat(), y.toFloat()) {
                ok.set(it)
                latch.countDown()
            }
        }
        if (!dispatched) return false
        latch.await(1500L, TimeUnit.MILLISECONDS)
        return ok.get()
    }

    @JvmStatic
    fun swipe(x0: Int, y0: Int, x1: Int, y1: Int, durMs: Int): Boolean {
        val svc = SayHandAccessibilityService.instance ?: return false
        val latch = CountDownLatch(1)
        val ok = AtomicBoolean(false)
        val clamped = durMs.toLong().coerceIn(80L, 1200L)
        val dispatched = svc.swipe(
            x0.toFloat(),
            y0.toFloat(),
            x1.toFloat(),
            y1.toFloat(),
            clamped,
        ) {
            ok.set(it)
            latch.countDown()
        }
        if (!dispatched) return false
        latch.await(clamped + 1200L, TimeUnit.MILLISECONDS)
        return ok.get()
    }

    @JvmStatic
    fun inputText(text: String): Boolean {
        val svc = SayHandAccessibilityService.instance ?: return false
        return try {
            svc.inputText(text)
        } catch (t: Throwable) {
            Log.w(TAG, "inputText failed: ${t.message}")
            false
        }
    }

    @JvmStatic
    fun pressKey(name: String): Boolean {
        val svc = SayHandAccessibilityService.instance ?: return false
        return try {
            svc.pressGlobalKey(name)
        } catch (t: Throwable) {
            Log.w(TAG, "pressKey($name) failed: ${t.message}")
            false
        }
    }

    @JvmStatic
    fun openApp(name: String): Boolean {
        val ctx = appContextRef ?: SayHandAccessibilityService.instance ?: return false
        return try {
            val (ok, detail) = AppLauncher.launchByName(ctx, name)
            Log.i(TAG, "openApp($name) -> ok=$ok ($detail)")
            ok
        } catch (t: Throwable) {
            Log.w(TAG, "openApp($name) failed: ${t.message}")
            false
        }
    }

    private fun currentPackage(): String {
        return try {
            SayHandAccessibilityService.instance?.rootInActiveWindow?.packageName?.toString().orEmpty()
        } catch (_: Throwable) {
            ""
        }
    }

    @JvmStatic
    fun isFrontApp(name: String): Boolean {
        val pkg = currentPackage().lowercase()
        if (pkg.isEmpty()) return false
        val q = name.trim().lowercase()
        if (q.isEmpty()) return false
        if (pkg.contains(q)) return true
        val ctx = appContextRef ?: return false
        return try {
            val pm = ctx.packageManager
            val label = pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString().lowercase()
            label.contains(q)
        } catch (_: Throwable) {
            false
        }
    }

    @JvmStatic
    fun foregroundId(): Long {
        val pkg = currentPackage()
        if (pkg.isEmpty()) return 0L
        return pkg.hashCode().toLong() and 0xFFFF_FFFFL
    }

    @JvmStatic
    fun isOwnAppForeground(): Boolean {
        val pkg = currentPackage()
        if (pkg.isEmpty()) return false
        val own = appContextRef?.packageName ?: "com.ufomaker.sayhand"
        return pkg == own
    }

    @JvmStatic
    fun requestScreenshot(): Boolean {
        val svc = SayHandAccessibilityService.instance ?: return false
        val latch = CountDownLatch(1)
        val ok = AtomicBoolean(false)
        mainHandler.post {
            try {
                svc.captureScreenshotToCore(retriesLeft = 0) { success, _ ->
                    ok.set(success)
                    latch.countDown()
                }
            } catch (_: Throwable) {
                latch.countDown()
            }
        }
        latch.await(2200L, TimeUnit.MILLISECONDS)
        return ok.get()
    }

    @JvmStatic
    fun pointerMove(x: Int, y: Int) {
        val ptr = pointerRef?.get() ?: return
        mainHandler.post { ptr.moveTo(x.toFloat(), y.toFloat()) }
    }

    @JvmStatic
    fun pointerPress(x: Int, y: Int) {
        val ptr = pointerRef?.get() ?: return
        mainHandler.post { ptr.tapAt(x.toFloat(), y.toFloat()) }
    }

    @JvmStatic
    fun pointerHide() {
        val ptr = pointerRef?.get() ?: return
        mainHandler.post { ptr.hideLater(500L) }
    }

    @JvmStatic
    fun onAnnotate(json: String) {
        val overlay = annotationRef?.get() ?: return
        mainHandler.post {
            try {
                val obj = JSONObject(json)
                if (obj.optBoolean("clear", false)) {
                    val id = obj.optString("id", "").ifBlank { null }
                    overlay.clear(id)
                    return@post
                }
                val shape = obj.optString("shape", "circle")
                val id = obj.optString("id", "mark_${System.nanoTime()}")
                val pts = ArrayList<Pair<Float, Float>>()
                val arr: JSONArray? = obj.optJSONArray("points")
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val p = arr.optJSONArray(i)
                        if (p != null && p.length() >= 2) {
                            pts.add(p.optDouble(0, 0.0).toFloat() to p.optDouble(1, 0.0).toFloat())
                        }
                    }
                }
                overlay.addMark(
                    AnnotationOverlay.MarkSpec(
                        id = id,
                        shape = shape,
                        x0 = obj.optDouble("x0", 0.0).toFloat(),
                        y0 = obj.optDouble("y0", 0.0).toFloat(),
                        x1 = obj.optDouble("x1", 0.0).toFloat(),
                        y1 = obj.optDouble("y1", 0.0).toFloat(),
                        points = pts,
                        text = obj.optString("text", ""),
                        colorName = obj.optString("color", "violet"),
                        stay = obj.optString("stay", "long"),
                    ),
                )
            } catch (t: Throwable) {
                Log.w(TAG, "onAnnotate parse error: ${t.message}")
            }
        }
    }
}
