package com.ufomaker.sayhand

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.InputMethod
import android.app.KeyguardManager
import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Path
import android.graphics.Rect
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.provider.Settings
import android.text.TextUtils
import android.view.Display
import android.view.KeyEvent
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.EditorInfo
import androidx.annotation.RequiresApi
import org.json.JSONObject
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * SayHand Accessibility Service ("hands"):
 * - Gestures (`tap`, `longPress`, `swipe`) with locked/non-interactive & screen-bounds guards.
 * - Text input & editor keys via API 33+ `InputMethod` / `InputConnection.commitText` with
 *   selection-preserving `ACTION_SET_TEXT` fallback and sensitive-field protection.
 *   (InputMethod & gesture safety patterns adapted from Joyride, fundotinc/joyride v0.1.30, MIT License.)
 */
class SayHandAccessibilityService : AccessibilityService() {

    private val mainHandler = Handler(Looper.getMainLooper())
    @Volatile private var activeImePackage: String = ""
    @Volatile private var activeImeWindowId: Int = -1
    @Volatile var lastTakeScreenshotElapsedMs: Long = 0L
    @Volatile var lastWindowChangeElapsedMs: Long = 0L

    // Hardware voice hotkey state (volume keys / headset button)
    private var holdKeyCode: Int = 0
    private var holdTriggered: Boolean = false
    private var lastVolDownUpMs: Long = 0L
    private var doubleTapConsumed: Boolean = false
    private var volDownPressedAtMs: Long = 0L

    private val longPressRunnable = Runnable {
        if (holdKeyCode == 0) return@Runnable
        holdTriggered = true
        vibrateShort()
        SubtitleStore.clear()
        if (isAgentBusyNow() && SayHandCore.isLoaded) {
            SayHandCore.nativeSendStop()
            LiveSpeechStore.triggerPaused("hotkey_interrupt")
        }
        VoiceForegroundService.startPtt(this)
    }

    private val pendingSingleVolDownRunnable = Runnable {
        lastVolDownUpMs = 0L
        adjustVolume(AudioManager.ADJUST_LOWER)
    }

    private fun clearHotkeyState() {
        mainHandler.removeCallbacks(longPressRunnable)
        mainHandler.removeCallbacks(pendingSingleVolDownRunnable)
        holdKeyCode = 0
        holdTriggered = false
        lastVolDownUpMs = 0L
        doubleTapConsumed = false
        volDownPressedAtMs = 0L
    }

    private fun isDeviceInteractiveAndUnlocked(): Boolean {
        val km = getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager
        if (km?.isKeyguardLocked == true) return false
        val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager
        if (pm != null && !pm.isInteractive) return false
        return true
    }

    private fun isAgentBusyNow(): Boolean {
        if (!SayHandCore.isLoaded) return false
        return try {
            val st = JSONObject(SayHandCore.nativeAgentStatus())
            val phase = st.optString("phase", "idle")
            st.optBoolean("bar_stop", false) || phase == "acting" || phase == "thinking"
        } catch (_: Throwable) {
            false
        }
    }

    private fun adjustVolume(direction: Int) {
        val am = getSystemService(Context.AUDIO_SERVICE) as? AudioManager ?: return
        try {
            am.adjustSuggestedStreamVolume(
                direction,
                AudioManager.USE_DEFAULT_STREAM_TYPE,
                AudioManager.FLAG_SHOW_UI,
            )
        } catch (_: Throwable) {
        }
    }

    private fun vibrateShort() {
        try {
            val vibrator = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                (getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager)?.defaultVibrator
            } else {
                @Suppress("DEPRECATION")
                getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
            } ?: return
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                vibrator.vibrate(VibrationEffect.createOneShot(HOTKEY_VIBRATE_MS, VibrationEffect.DEFAULT_AMPLITUDE))
            } else {
                @Suppress("DEPRECATION")
                vibrator.vibrate(HOTKEY_VIBRATE_MS)
            }
        } catch (_: Throwable) {
        }
    }

    override fun onKeyEvent(event: KeyEvent?): Boolean {
        if (event == null) return false
        val mode = HotkeyPrefs.getMode(this)
        if (mode == HotkeyPrefs.Mode.NONE) return false
        if (!isDeviceInteractiveAndUnlocked()) return false

        val keyCode = event.keyCode
        val now = SystemClock.elapsedRealtime()

        if (mode == HotkeyPrefs.Mode.VOL_DOWN_DOUBLE) {
            if (keyCode != KeyEvent.KEYCODE_VOLUME_DOWN) return false
            when (event.action) {
                KeyEvent.ACTION_DOWN -> {
                    if (event.repeatCount == 0) {
                        if (lastVolDownUpMs > 0L && now - lastVolDownUpMs <= DOUBLE_TAP_WINDOW_MS) {
                            mainHandler.removeCallbacks(pendingSingleVolDownRunnable)
                            lastVolDownUpMs = 0L
                            doubleTapConsumed = true
                            vibrateShort()
                            SubtitleStore.clear()
                            if (VoiceForegroundService.isRunning || isAgentBusyNow()) {
                                if (SayHandCore.isLoaded && isAgentBusyNow()) {
                                    SayHandCore.nativeSendStop()
                                    LiveSpeechStore.triggerPaused("hotkey_stop")
                                }
                                VoiceForegroundService.stop(this)
                            } else {
                                VoiceForegroundService.startSingleTurn(this)
                            }
                            return true
                        }
                        doubleTapConsumed = false
                        volDownPressedAtMs = now
                        return true
                    } else {
                        if (doubleTapConsumed) return true
                        adjustVolume(AudioManager.ADJUST_LOWER)
                        return true
                    }
                }
                KeyEvent.ACTION_UP -> {
                    if (doubleTapConsumed) {
                        doubleTapConsumed = false
                        return true
                    }
                    if (now - volDownPressedAtMs < LONG_PRESS_MS + 90L) {
                        lastVolDownUpMs = now
                        mainHandler.removeCallbacks(pendingSingleVolDownRunnable)
                        mainHandler.postDelayed(pendingSingleVolDownRunnable, DOUBLE_TAP_WINDOW_MS)
                    }
                    return true
                }
            }
            return false
        }

        val matchesHold = when (mode) {
            HotkeyPrefs.Mode.VOL_DOWN_HOLD -> keyCode == KeyEvent.KEYCODE_VOLUME_DOWN
            HotkeyPrefs.Mode.VOL_UP_HOLD -> keyCode == KeyEvent.KEYCODE_VOLUME_UP
            HotkeyPrefs.Mode.HEADSET_HOLD -> keyCode == KeyEvent.KEYCODE_HEADSETHOOK || keyCode == KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE
            else -> false
        }
        if (!matchesHold) return false

        return when (event.action) {
            KeyEvent.ACTION_DOWN -> {
                if (event.repeatCount == 0) {
                    holdKeyCode = keyCode
                    holdTriggered = false
                    mainHandler.removeCallbacks(longPressRunnable)
                    mainHandler.postDelayed(longPressRunnable, LONG_PRESS_MS)
                }
                true
            }
            KeyEvent.ACTION_UP -> {
                mainHandler.removeCallbacks(longPressRunnable)
                val fired = holdTriggered
                holdTriggered = false
                holdKeyCode = 0
                if (fired) {
                    VoiceForegroundService.stopPtt(this)
                } else {
                    when (keyCode) {
                        KeyEvent.KEYCODE_VOLUME_DOWN -> adjustVolume(AudioManager.ADJUST_LOWER)
                        KeyEvent.KEYCODE_VOLUME_UP -> adjustVolume(AudioManager.ADJUST_RAISE)
                    }
                }
                true
            }
            else -> false
        }
    }

    override fun onServiceConnected() {
        super.onServiceConnected()
        instance = this
        notifyStateChanged()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        if (event == null) return
        val now = android.os.SystemClock.elapsedRealtime()
        when (event.eventType) {
            AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED,
            AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED -> {
                lastWindowChangeElapsedMs = now
            }
            AccessibilityEvent.TYPE_TOUCH_INTERACTION_START -> {
                if (activeGestureCount.get() == 0 && now - lastInjectEndMs > SELF_TOUCH_GRACE_MS) {
                    lastUserTouchMs = now
                    onUserTakeover?.invoke(now)
                }
            }
        }
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    override fun onCreateInputMethod(): InputMethod = object : InputMethod(this) {
        override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
            super.onStartInput(attribute, restarting)
            activeImePackage = attribute.packageName.orEmpty()
            activeImeWindowId = runCatching {
                windows?.firstOrNull { it.isFocused && it.displayId == Display.DEFAULT_DISPLAY }?.id ?: -1
            }.getOrDefault(-1)
        }

        override fun onFinishInput() {
            super.onFinishInput()
            activeImePackage = ""
            activeImeWindowId = -1
        }
    }

    override fun onInterrupt() {
        activeImePackage = ""
        activeImeWindowId = -1
    }

    override fun onUnbind(intent: android.content.Intent?): Boolean {
        clearHotkeyState()
        activeImePackage = ""
        activeImeWindowId = -1
        if (instance === this) {
            instance = null
            notifyStateChanged()
        }
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        clearHotkeyState()
        activeImePackage = ""
        activeImeWindowId = -1
        if (instance === this) {
            instance = null
            notifyStateChanged()
        }
        super.onDestroy()
    }

    private fun canDispatchGesturesNow(): Pair<Boolean, String> {
        val km = getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager
        if (km?.isKeyguardLocked == true) {
            return false to "屏幕处于锁屏状态，无法派发手势"
        }
        val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager
        if (pm != null && !pm.isInteractive) {
            return false to "屏幕已熄灭，无法派发手势"
        }
        return true to ""
    }

    private fun screenBoundsRect(): Rect {
        val (w, h, _) = SayHandCore.getScreenMetrics(this)
        return Rect(0, 0, w.coerceAtLeast(1), h.coerceAtLeast(1))
    }

    /**
     * Single tap at screen coordinates `(x, y)` using `dispatchGesture`.
     */
    fun tap(x: Float, y: Float, onResult: ((Boolean) -> Unit)? = null): Boolean {
        val bounds = screenBoundsRect()
        val sx = x.coerceIn(0f, (bounds.width() - 1).toFloat())
        val sy = y.coerceIn(0f, (bounds.height() - 1).toFloat())
        val path = Path().apply { moveTo(sx, sy) }
        val stroke = GestureDescription.StrokeDescription(path, 0L, TAP_DURATION_MS)
        return dispatchSingleStroke(stroke, onResult)
    }

    /**
     * Long press at `(x, y)` for `durationMs` (clamped 400..5000ms) using `dispatchGesture`.
     */
    fun longPress(
        x: Float,
        y: Float,
        durationMs: Long = DEFAULT_LONG_PRESS_MS,
        onResult: ((Boolean) -> Unit)? = null,
    ): Boolean {
        val bounds = screenBoundsRect()
        val sx = x.coerceIn(0f, (bounds.width() - 1).toFloat())
        val sy = y.coerceIn(0f, (bounds.height() - 1).toFloat())
        val dur = durationMs.coerceIn(MIN_LONG_PRESS_MS, MAX_GESTURE_MS)
        val path = Path().apply { moveTo(sx, sy) }
        val stroke = GestureDescription.StrokeDescription(path, 0L, dur)
        return dispatchSingleStroke(stroke, onResult)
    }

    /**
     * Linear swipe from `(x1, y1)` to `(x2, y2)` over `durationMs` (clamped 50..5000ms).
     */
    fun swipe(
        x1: Float,
        y1: Float,
        x2: Float,
        y2: Float,
        durationMs: Long = DEFAULT_SWIPE_MS,
        onResult: ((Boolean) -> Unit)? = null,
    ): Boolean {
        val bounds = screenBoundsRect()
        val maxX = (bounds.width() - 1).toFloat()
        val maxY = (bounds.height() - 1).toFloat()
        val sx1 = x1.coerceIn(0f, maxX)
        val sy1 = y1.coerceIn(0f, maxY)
        val sx2 = x2.coerceIn(0f, maxX)
        val sy2 = y2.coerceIn(0f, maxY)
        val dur = durationMs.coerceIn(MIN_SWIPE_MS, MAX_GESTURE_MS)
        val path = Path().apply {
            moveTo(sx1, sy1)
            lineTo(sx2, sy2)
        }
        val stroke = GestureDescription.StrokeDescription(path, 0L, dur)
        return dispatchSingleStroke(stroke, onResult)
    }

    private fun currentImeBridge(): EditorInputHelper.ImeBridge? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return null
        return runCatching {
            val ime = inputMethod ?: return null
            if (!ime.currentInputStarted) return null
            val info = ime.currentInputEditorInfo ?: return null
            val conn = ime.currentInputConnection ?: return null
            object : EditorInputHelper.ImeBridge {
                override val packageName: String = info.packageName.orEmpty()
                override val inputType: Int = info.inputType
                override val imeOptions: Int = info.imeOptions
                override fun commitText(text: CharSequence): Boolean {
                    conn.commitText(text, 1, null)
                    return true
                }
                override fun performEditorAction(action: Int): Boolean {
                    conn.performEditorAction(action)
                    return true
                }
                override fun performContextMenuAction(id: Int): Boolean {
                    conn.performContextMenuAction(id)
                    return true
                }
                override fun sendKeyEvent(event: android.view.KeyEvent): Boolean {
                    conn.sendKeyEvent(event)
                    return true
                }
            }
        }.getOrNull()
    }

    /**
     * Input text into the target editor:
     * - API 33+: prefers `InputMethod.AccessibilityInputConnection.commitText` (works on rich-text
     *   editors like Samsung Notes, WebView, and Compose fields).
     * - Fallback: selection-preserving `ACTION_SET_TEXT` with `node.refresh()`, hint-text guard,
     *   and post-edit verification.
     * - Always refuses password/sensitive fields and SayHand's own UI windows.
     */
    fun inputText(text: String, x: Float? = null, y: Float? = null): Boolean {
        val (ready, blockReason) = canDispatchGesturesNow()
        if (!ready) {
            setError("无障碍输入失败：$blockReason")
            return false
        }
        val roots = collectExternalRoots()
        val target = resolveInputTarget(roots, x, y)
        val ime = currentImeBridge()
        val targetPkg = target?.packageName?.toString().orEmpty()
            .ifBlank { activeImePackage }
            .ifBlank { roots.firstOrNull()?.packageName?.toString().orEmpty() }

        val (ok, detail) = EditorInputHelper.commitText(
            text = text,
            targetNode = target,
            targetPackage = targetPkg,
            ownPackage = packageName,
            ime = ime,
        )
        if (ok) {
            lastError = ""
        } else {
            setError(detail)
        }
        return ok
    }

    /**
     * Press a system navigation key (`back`, `home`, `recents`) or editor key
     * (`enter`, `backspace`, `delete`, `ctrl+a`/`select_all`, `tab`).
     */
    fun pressGlobalKey(key: String): Boolean {
        val k = key.trim().lowercase()
        return when (k) {
            "back", "esc", "escape" -> performGlobalAction(GLOBAL_ACTION_BACK)
            "home" -> performGlobalAction(GLOBAL_ACTION_HOME)
            "recents" -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            "enter", "return", "backspace", "delete", "ctrl+a", "select_all", "tab" -> {
                val roots = collectExternalRoots()
                val target = resolveInputTarget(roots, null, null)
                val (ok, detail) = EditorInputHelper.applyEditorKey(
                    keyName = k,
                    targetNode = target,
                    ownPackage = packageName,
                    ime = currentImeBridge(),
                )
                if (ok) {
                    lastError = ""
                } else {
                    setError(detail)
                }
                ok
            }
            else -> {
                setError("不支持的按键：$key")
                false
            }
        }
    }

    /**
     * Capture the current default display via `AccessibilityService.takeScreenshot` (API 30+)
     * and push it into Rust `FrameStore`. No MediaProjection permission dialog is required.
     */
    fun captureScreenshotToCore(retriesLeft: Int = 1, onResult: (Boolean, String) -> Unit) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            onResult(false, "系统版本低于 Android 11，请先开启「屏幕采集 (MediaProjection)」")
            return
        }
        if (!SayHandCore.isLoaded) {
            onResult(false, "Rust 核心未加载")
            return
        }
        val elapsed = android.os.SystemClock.elapsedRealtime() - lastTakeScreenshotElapsedMs
        if (lastTakeScreenshotElapsedMs > 0L && elapsed < TAKE_SCREENSHOT_COOLDOWN_MS) {
            mainHandler.postDelayed({
                takeScreenshotNow(retriesLeft = retriesLeft, onResult = onResult)
            }, TAKE_SCREENSHOT_COOLDOWN_MS - elapsed)
            return
        }
        takeScreenshotNow(retriesLeft = retriesLeft, onResult = onResult)
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun takeScreenshotNow(retriesLeft: Int, onResult: (Boolean, String) -> Unit) {
        try {
            takeScreenshot(
                Display.DEFAULT_DISPLAY,
                mainExecutor,
                object : TakeScreenshotCallback {
                    override fun onSuccess(result: ScreenshotResult) {
                        lastTakeScreenshotElapsedMs = android.os.SystemClock.elapsedRealtime()
                        var hwBitmap: Bitmap? = null
                        var softBitmap: Bitmap? = null
                        var scaledBitmap: Bitmap? = null
                        try {
                            val hb = result.hardwareBuffer
                            val cs = result.colorSpace
                            hwBitmap = try {
                                Bitmap.wrapHardwareBuffer(hb, cs)
                            } finally {
                                hb.close()
                            }
                            if (hwBitmap == null) {
                                onResult(false, "无障碍截图转换 HardwareBuffer 失败")
                                return
                            }
                            softBitmap = hwBitmap.copy(Bitmap.Config.ARGB_8888, false)
                            if (softBitmap == null) {
                                onResult(false, "无障碍截图复制像素失败")
                                return
                            }
                            val origW = softBitmap.width
                            val origH = softBitmap.height
                            val maxEdge = 1274f // 91 * 14: ViT patch-aligned for DeepSeek/OpenAI
                            val scale = if (max(origW, origH) > 1274) {
                                maxEdge / max(origW, origH).toFloat()
                            } else {
                                1f
                            }
                            val nw = if (scale < 1f) {
                                ((origW * scale) / 14f).roundToInt().coerceAtLeast(1) * 14
                            } else {
                                (origW / 14).coerceAtLeast(1) * 14
                            }
                            val nh = if (scale < 1f) {
                                ((origH * scale) / 14f).roundToInt().coerceAtLeast(1) * 14
                            } else {
                                (origH / 14).coerceAtLeast(1) * 14
                            }
                            val outBitmap = if (nw != origW || nh != origH) {
                                Bitmap.createScaledBitmap(softBitmap, nw, nh, true).also {
                                    scaledBitmap = it
                                }
                            } else {
                                softBitmap
                            }
                            val w = outBitmap.width
                            val h = outBitmap.height
                            val byteCount = outBitmap.rowBytes * h
                            val buf = ByteBuffer.allocateDirect(byteCount)
                            outBitmap.copyPixelsToBuffer(buf)
                            buf.rewind()
                            val count = SayHandCore.nativePushRgbaFrame(
                                w = w,
                                h = h,
                                rowStride = outBitmap.rowBytes,
                                pixelStride = 4,
                                buffer = buf,
                                offset = 0,
                                displayX = 0,
                                displayY = 0,
                                displayIndex = 0,
                            )
                            if (count >= 0L) {
                                lastError = ""
                                onResult(true, "${w}x${h}")
                            } else {
                                onResult(false, "写入 FrameStore 失败")
                            }
                        } catch (t: Throwable) {
                            onResult(false, "处理无障碍截图异常：${t.javaClass.simpleName}: ${t.message}")
                        } finally {
                            if (scaledBitmap != null && scaledBitmap !== softBitmap) {
                                scaledBitmap?.recycle()
                            }
                            softBitmap?.recycle()
                            hwBitmap?.recycle()
                        }
                    }

                    override fun onFailure(errorCode: Int) {
                        lastTakeScreenshotElapsedMs = android.os.SystemClock.elapsedRealtime()
                        if (retriesLeft > 0 && errorCode == ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT) {
                            mainHandler.postDelayed({
                                takeScreenshotNow(retriesLeft = retriesLeft - 1, onResult = onResult)
                            }, TAKE_SCREENSHOT_RETRY_DELAY_MS)
                            return
                        }
                        val label = when (errorCode) {
                            ERROR_TAKE_SCREENSHOT_INTERNAL_ERROR -> "系统内部错误"
                            ERROR_TAKE_SCREENSHOT_NO_ACCESSIBILITY_ACCESS -> "无障碍权限未生效"
                            ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT -> "截图间隔过短被限流"
                            ERROR_TAKE_SCREENSHOT_INVALID_DISPLAY -> "无效屏幕 ID"
                            ERROR_TAKE_SCREENSHOT_INVALID_WINDOW -> "当前窗口受保护/不可截屏"
                            else -> "错误码 $errorCode"
                        }
                        val msg = "无障碍截图失败（$label，code=$errorCode）"
                        setError(msg)
                        onResult(false, msg)
                    }
                },
            )
        } catch (t: Throwable) {
            lastTakeScreenshotElapsedMs = android.os.SystemClock.elapsedRealtime()
            val msg = "调用 takeScreenshot 异常：${t.javaClass.simpleName}: ${t.message}"
            setError(msg)
            onResult(false, msg)
        }
    }

    private fun dispatchSingleStroke(
        stroke: GestureDescription.StrokeDescription,
        onResult: ((Boolean) -> Unit)?,
    ): Boolean {
        val (ready, blockReason) = canDispatchGesturesNow()
        if (!ready) {
            setError(blockReason)
            onResult?.invoke(false)
            return false
        }
        val gesture = try {
            GestureDescription.Builder()
                .addStroke(stroke)
                .build()
        } catch (t: Throwable) {
            setError("手势构造失败：${t.javaClass.simpleName}: ${t.message}")
            onResult?.invoke(false)
            return false
        }
        val callback = object : GestureResultCallback() {
            override fun onCompleted(gestureDescription: GestureDescription?) {
                activeGestureCount.updateAndGet { (it - 1).coerceAtLeast(0) }
                lastInjectEndMs = android.os.SystemClock.elapsedRealtime()
                lastError = ""
                onResult?.invoke(true)
            }

            override fun onCancelled(gestureDescription: GestureDescription?) {
                activeGestureCount.updateAndGet { (it - 1).coerceAtLeast(0) }
                lastInjectEndMs = android.os.SystemClock.elapsedRealtime()
                setError("无障碍手势被系统取消（可能被前台手势/锁屏/权限限制拦截）")
                onResult?.invoke(false)
            }
        }
        return try {
            activeGestureCount.incrementAndGet()
            val accepted = dispatchGesture(gesture, callback, mainHandler)
            if (!accepted) {
                activeGestureCount.updateAndGet { (it - 1).coerceAtLeast(0) }
                lastInjectEndMs = android.os.SystemClock.elapsedRealtime()
                setError("dispatchGesture 返回 false（无障碍服务可能未就绪或手势能力受限）")
                onResult?.invoke(false)
            }
            accepted
        } catch (t: Throwable) {
            activeGestureCount.updateAndGet { (it - 1).coerceAtLeast(0) }
            lastInjectEndMs = android.os.SystemClock.elapsedRealtime()
            setError("dispatchGesture 异常：${t.javaClass.simpleName}: ${t.message}")
            onResult?.invoke(false)
            false
        }
    }

    private fun collectExternalRoots(): List<AccessibilityNodeInfo> {
        val list = mutableListOf<AccessibilityNodeInfo>()
        val ownPkg = packageName
        rootInActiveWindow?.let { r ->
            if (r.packageName?.toString() != ownPkg) {
                list.add(r)
            }
        }
        val winList = windows
        if (winList != null) {
            for (w in winList) {
                if (w.displayId != Display.DEFAULT_DISPLAY) continue
                val r = w.root ?: continue
                if (r.packageName?.toString() == ownPkg) continue
                if (list.none { it == r }) {
                    list.add(r)
                }
            }
        }
        return list
    }

    private fun resolveInputTarget(roots: List<AccessibilityNodeInfo>, x: Float?, y: Float?): AccessibilityNodeInfo? {
        if (x != null && y != null) {
            val xi = x.toInt()
            val yi = y.toInt()
            for (root in roots) {
                val hit = findEditableAt(root, xi, yi)
                if (hit != null) return hit
            }
        }
        for (root in roots) {
            val focused = root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            if (focused != null && isTextEditable(focused)) return focused
        }
        for (root in roots) {
            val first = findFirstEditable(root)
            if (first != null) return first
        }
        return null
    }

    private fun isTextEditable(node: AccessibilityNodeInfo): Boolean {
        if (node.isEditable) return true
        val cls = node.className?.toString().orEmpty()
        return cls.contains("EditText", ignoreCase = true)
    }

    private fun findEditableAt(root: AccessibilityNodeInfo, x: Int, y: Int): AccessibilityNodeInfo? {
        var best: AccessibilityNodeInfo? = null
        var bestArea = Long.MAX_VALUE
        val rect = Rect()
        fun walk(node: AccessibilityNodeInfo) {
            node.getBoundsInScreen(rect)
            if (!rect.contains(x, y)) return
            if (isTextEditable(node) && node.isVisibleToUser) {
                val area = rect.width().toLong() * rect.height().toLong()
                if (area in 1 until bestArea) {
                    best = node
                    bestArea = area
                }
            }
            for (i in 0 until node.childCount) {
                val child = node.getChild(i) ?: continue
                walk(child)
            }
        }
        walk(root)
        return best
    }

    private fun findFirstEditable(root: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        val queue = ArrayDeque<AccessibilityNodeInfo>()
        queue.add(root)
        while (queue.isNotEmpty()) {
            val node = queue.removeFirst()
            if (isTextEditable(node) && node.isVisibleToUser) {
                return node
            }
            for (i in 0 until node.childCount) {
                val child = node.getChild(i) ?: continue
                queue.add(child)
            }
        }
        return null
    }

    /** Fast (<1ms) check for the package name of the currently active non-SayHand window. */
    fun activeExternalPackageName(): String? =
        collectExternalRoots().firstOrNull()?.packageName?.toString()

    /**
     * Compact semantic UI tree summary aligned to screenshot coordinates (hybrid perception,
     * inspired by droidrun/mobilerun Portal & MadeAgents/mobile-use).
     * Excludes SayHand's own windows and never exposes password text values.
     */
    fun dumpCompactUiTree(
        sentW: Int,
        sentH: Int,
        screenW: Int,
        screenH: Int,
        maxItems: Int = 36,
        maxChars: Int = 1000,
        interactiveOnly: Boolean = false,
    ): String {
        val roots = collectExternalRoots()
        if (roots.isEmpty()) return ""
        val sw = screenW.coerceAtLeast(1).toFloat()
        val sh = screenH.coerceAtLeast(1).toFloat()
        val tw = sentW.coerceAtLeast(1).toFloat()
        val th = sentH.coerceAtLeast(1).toFloat()
        val sx = tw / sw
        val sy = th / sh

        val out = StringBuilder()
        val rect = Rect()
        val seen = HashSet<String>()
        var count = 0
        var visitedNodes = 0
        val queue = ArrayDeque<AccessibilityNodeInfo>()
        for (r in roots) queue.add(r)

        while (queue.isNotEmpty() && visitedNodes < MAX_UI_TREE_NODES && count < maxItems && out.length < maxChars) {
            val node = queue.removeFirst()
            visitedNodes++
            if (node.isVisibleToUser) {
                node.getBoundsInScreen(rect)
                val w = rect.width()
                val h = rect.height()
                if (w >= 8 && h >= 8 && rect.right > 0 && rect.bottom > 0 && rect.left < screenW && rect.top < screenH) {
                    val isEditable = isTextEditable(node)
                    val isClickable = node.isClickable || node.isLongClickable
                    val rawText = if (node.isPassword) {
                        "[密码框]"
                    } else {
                        node.text?.toString()?.trim().orEmpty()
                            .ifBlank { node.contentDescription?.toString()?.trim().orEmpty() }
                    }
                    val label = rawText.replace(Regex("\\s+"), " ").take(28)
                    val clsShort = node.className?.toString()?.substringAfterLast('.').orEmpty()
                    val isInteractive = isEditable || isClickable || node.isCheckable ||
                        clsShort.contains("Button", ignoreCase = true)
                    if (interactiveOnly && !isInteractive) {
                        for (i in 0 until node.childCount) {
                            val child = node.getChild(i) ?: continue
                            queue.add(child)
                        }
                        continue
                    }
                    if (label.isNotEmpty() || isEditable) {
                        val cx = ((rect.exactCenterX()) * sx).roundToInt()
                        val cy = ((rect.exactCenterY()) * sy).roundToInt()
                        val x0 = (rect.left * sx).roundToInt()
                        val y0 = (rect.top * sy).roundToInt()
                        val x1 = (rect.right * sx).roundToInt()
                        val y1 = (rect.bottom * sy).roundToInt()
                        val sig = "$label|$cx|$cy"
                        if (seen.add(sig)) {
                            val role = when {
                                isEditable -> "输入"
                                isClickable -> "点"
                                clsShort.contains("Button", ignoreCase = true) -> "钮"
                                clsShort.contains("Switch", ignoreCase = true) || node.isCheckable -> "开关"
                                else -> "文"
                            }
                            val line = if (interactiveOnly) {
                                "[$count] $role \"${label.ifEmpty { clsShort }}\" ($cx,$cy)\n"
                            } else {
                                "[$count] $role \"${label.ifEmpty { clsShort }}\" 中心($cx,$cy) 框[$x0,$y0,$x1,$y1]\n"
                            }
                            if (out.length + line.length <= maxChars) {
                                out.append(line)
                                count++
                            }
                        }
                    }
                }
            }
            for (i in 0 until node.childCount) {
                val child = node.getChild(i) ?: continue
                queue.add(child)
            }
        }
        return out.toString().trimEnd()
    }

    /**
     * Returns the visible label (`text` / `contentDescription`) of the smallest non-password node
     * covering `(x, y)` in screen pixels, used by the client-side sensitive-action guard.
     */
    fun describeNodeAt(x: Int, y: Int): String {
        val roots = collectExternalRoots()
        if (roots.isEmpty()) return ""
        val rect = Rect()
        var bestLabel = ""
        var bestArea = Long.MAX_VALUE
        fun walk(node: AccessibilityNodeInfo) {
            if (!node.isVisibleToUser || node.isPassword) return
            node.getBoundsInScreen(rect)
            if (!rect.contains(x, y)) return
            val label = node.text?.toString()?.trim().orEmpty()
                .ifBlank { node.contentDescription?.toString()?.trim().orEmpty() }
            if (label.isNotEmpty()) {
                val area = rect.width().toLong() * rect.height().toLong()
                if (area in 1 until bestArea) {
                    bestArea = area
                    bestLabel = label.replace(Regex("\\s+"), " ").take(48)
                }
            }
            for (i in 0 until node.childCount) {
                val child = node.getChild(i) ?: continue
                walk(child)
            }
        }
        for (r in roots) walk(r)
        return bestLabel
    }

    companion object {
        const val STATUS_ENABLED = "enabled"
        const val STATUS_ENABLED_NOT_BOUND = "enabled_not_bound"
        const val STATUS_DISABLED = "disabled"

        private const val TAP_DURATION_MS = 45L
        private const val MIN_SWIPE_MS = 50L
        private const val DEFAULT_SWIPE_MS = 300L
        private const val MIN_LONG_PRESS_MS = 400L
        private const val DEFAULT_LONG_PRESS_MS = 600L
        private const val MAX_GESTURE_MS = 5000L
        private const val TAKE_SCREENSHOT_COOLDOWN_MS = 1020L
        private const val TAKE_SCREENSHOT_RETRY_DELAY_MS = 450L
        private const val MAX_UI_TREE_NODES = 64
        private const val LONG_PRESS_MS = 260L
        private const val DOUBLE_TAP_WINDOW_MS = 320L
        private const val HOTKEY_VIBRATE_MS = 28L

        @Volatile
        var instance: SayHandAccessibilityService? = null
            private set

        @Volatile
        var lastUserTouchMs: Long = 0L
            private set

        val activeGestureCount = AtomicInteger(0)

        @Volatile
        var lastInjectEndMs: Long = 0L

        const val SELF_TOUCH_GRACE_MS: Long = 650L

        @Volatile
        var onUserTakeover: ((Long) -> Unit)? = null

        @Volatile
        var lastError: String = ""
            private set

        fun clearLastError() {
            lastError = ""
        }

        @Volatile
        var onStateChanged: (() -> Unit)? = null

        private fun setError(msg: String) {
            lastError = msg
            notifyStateChanged()
        }

        private fun notifyStateChanged() {
            onStateChanged?.invoke()
        }

        fun isEnabledInSettings(context: Context): Boolean {
            return try {
                val masterEnabled = Settings.Secure.getInt(
                    context.contentResolver,
                    Settings.Secure.ACCESSIBILITY_ENABLED,
                    0,
                )
                if (masterEnabled != 1) return false
                val enabled = Settings.Secure.getString(
                    context.contentResolver,
                    Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
                ) ?: return false
                val expected = ComponentName(context, SayHandAccessibilityService::class.java)
                val splitter = TextUtils.SimpleStringSplitter(':')
                splitter.setString(enabled)
                while (splitter.hasNext()) {
                    val raw = splitter.next()
                    val cn = ComponentName.unflattenFromString(raw)
                    if (cn == expected) return true
                }
                false
            } catch (t: Throwable) {
                lastError = "读取无障碍状态失败：${t.javaClass.simpleName}: ${t.message}"
                false
            }
        }

        fun statusString(context: Context): String {
            return when {
                instance != null -> STATUS_ENABLED
                isEnabledInSettings(context) -> STATUS_ENABLED_NOT_BOUND
                else -> STATUS_DISABLED
            }
        }

        fun displayLabel(status: String): String = when (status) {
            STATUS_ENABLED -> "已连接"
            STATUS_ENABLED_NOT_BOUND -> "已开启未连接"
            else -> "未开启"
        }

        fun isRestrictedSettingsLikely(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU

        private const val PREFS_A11Y = "sayhand_accessibility"
        private const val KEY_AUTO_RESTORE = "auto_restore_after_upgrade"
        const val ADB_GRANT_SECURE_SETTINGS_CMD =
            "adb shell pm grant com.ufomaker.sayhand android.permission.WRITE_SECURE_SETTINGS"

        fun hasWriteSecureSettings(context: Context): Boolean =
            context.checkSelfPermission(android.Manifest.permission.WRITE_SECURE_SETTINGS) ==
                PackageManager.PERMISSION_GRANTED

        fun isAutoRestoreEnabled(context: Context): Boolean =
            context.applicationContext
                .getSharedPreferences(PREFS_A11Y, Context.MODE_PRIVATE)
                .getBoolean(KEY_AUTO_RESTORE, true)

        fun setAutoRestoreEnabled(context: Context, enabled: Boolean) {
            context.applicationContext
                .getSharedPreferences(PREFS_A11Y, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(KEY_AUTO_RESTORE, enabled)
                .apply()
        }

        /**
         * Safely appends SayHandAccessibilityService back into `ENABLED_ACCESSIBILITY_SERVICES`
         * ONLY when the user has explicitly granted `WRITE_SECURE_SETTINGS` via ADB.
         * Never removes or modifies any other app's accessibility service.
         */
        fun tryRestoreIfAuthorized(context: Context): Pair<Boolean, String> {
            if (!hasWriteSecureSettings(context)) {
                return false to "未授予 WRITE_SECURE_SETTINGS，请按指引在系统设置中手动开启"
            }
            return try {
                val cr = context.contentResolver
                val expected = ComponentName(context, SayHandAccessibilityService::class.java)
                val existing = Settings.Secure.getString(cr, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES).orEmpty()
                val kept = mutableListOf<String>()
                var alreadyPresent = false
                val splitter = TextUtils.SimpleStringSplitter(':')
                splitter.setString(existing)
                while (splitter.hasNext()) {
                    val entry = splitter.next().trim()
                    if (entry.isEmpty()) continue
                    if (ComponentName.unflattenFromString(entry) == expected) {
                        alreadyPresent = true
                    }
                    kept.add(entry)
                }
                if (!alreadyPresent) {
                    kept.add(expected.flattenToString())
                }
                val okList = Settings.Secure.putString(
                    cr,
                    Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
                    kept.joinToString(":"),
                )
                val okEnable = Settings.Secure.putInt(cr, Settings.Secure.ACCESSIBILITY_ENABLED, 1)
                if (okList && okEnable) {
                    lastError = ""
                    notifyStateChanged()
                    true to "已自动恢复 SayHand 无障碍开关"
                } else {
                    false to "系统拒绝写入无障碍开关"
                }
            } catch (t: Throwable) {
                val msg = "自动恢复失败：${t.javaClass.simpleName}: ${t.message}"
                lastError = msg
                false to msg
            }
        }
    }
}
