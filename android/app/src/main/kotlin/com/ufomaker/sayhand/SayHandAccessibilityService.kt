package com.ufomaker.sayhand

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.content.ComponentName
import android.content.Context
import android.graphics.Path
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.text.TextUtils
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo

/**
 * SayHand A1 Accessibility Service ("hands"):
 * supports tap, longPress, swipe via `dispatchGesture`, and text input via `ACTION_SET_TEXT`.
 */
class SayHandAccessibilityService : AccessibilityService() {

    private val mainHandler = Handler(Looper.getMainLooper())

    override fun onServiceConnected() {
        super.onServiceConnected()
        instance = this
        notifyStateChanged()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        // A1 does not stream events continuously; gestures/text input are invoked on demand.
    }

    override fun onInterrupt() {
        // Nothing queued to cancel yet.
    }

    override fun onUnbind(intent: android.content.Intent?): Boolean {
        if (instance === this) {
            instance = null
            notifyStateChanged()
        }
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        if (instance === this) {
            instance = null
            notifyStateChanged()
        }
        super.onDestroy()
    }

    /**
     * Single tap at screen coordinates `(x, y)` using `dispatchGesture`.
     */
    fun tap(x: Float, y: Float, onResult: ((Boolean) -> Unit)? = null): Boolean {
        val sx = x.coerceAtLeast(0f)
        val sy = y.coerceAtLeast(0f)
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
        val sx = x.coerceAtLeast(0f)
        val sy = y.coerceAtLeast(0f)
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
        val sx1 = x1.coerceAtLeast(0f)
        val sy1 = y1.coerceAtLeast(0f)
        val sx2 = x2.coerceAtLeast(0f)
        val sy2 = y2.coerceAtLeast(0f)
        val dur = durationMs.coerceIn(MIN_SWIPE_MS, MAX_GESTURE_MS)
        val path = Path().apply {
            moveTo(sx1, sy1)
            lineTo(sx2, sy2)
        }
        val stroke = GestureDescription.StrokeDescription(path, 0L, dur)
        return dispatchSingleStroke(stroke, onResult)
    }

    /**
     * Set text on the target editable input node via `ACTION_SET_TEXT`.
     * Resolution order:
     * 1. Editable node whose screen bounds contain `(x, y)` (when coordinates are given).
     * 2. Currently focused input node (`FOCUS_INPUT`).
     * 3. First editable node in `rootInActiveWindow` (or interactive windows).
     */
    fun inputText(text: String, x: Float? = null, y: Float? = null): Boolean {
        val roots = collectRoots()
        if (roots.isEmpty()) {
            setError("无障碍输入失败：当前无法读取活跃窗口节点")
            return false
        }

        var target: AccessibilityNodeInfo? = null
        if (x != null && y != null) {
            val xi = x.toInt()
            val yi = y.toInt()
            for (root in roots) {
                val hit = findEditableAt(root, xi, yi)
                if (hit != null) {
                    target = hit
                    break
                }
            }
        }
        if (target == null) {
            for (root in roots) {
                val focused = root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                if (focused != null && isTextEditable(focused)) {
                    target = focused
                    break
                }
            }
        }
        if (target == null) {
            for (root in roots) {
                val first = findFirstEditable(root)
                if (first != null) {
                    target = first
                    break
                }
            }
        }

        val node = target ?: run {
            setError("无障碍输入失败：未找到可编辑输入框")
            return false
        }
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
        }
        return try {
            val ok = node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
            if (ok) {
                lastError = ""
            } else {
                setError("无障碍输入失败：目标输入框拒绝 ACTION_SET_TEXT")
            }
            ok
        } catch (t: Throwable) {
            setError("无障碍输入异常：${t.javaClass.simpleName}: ${t.message}")
            false
        }
    }

    private fun dispatchSingleStroke(
        stroke: GestureDescription.StrokeDescription,
        onResult: ((Boolean) -> Unit)?,
    ): Boolean {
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
                lastError = ""
                onResult?.invoke(true)
            }

            override fun onCancelled(gestureDescription: GestureDescription?) {
                setError("无障碍手势被系统取消（可能被前台手势/锁屏/权限限制拦截）")
                onResult?.invoke(false)
            }
        }
        return try {
            val accepted = dispatchGesture(gesture, callback, mainHandler)
            if (!accepted) {
                setError("dispatchGesture 返回 false（无障碍服务可能未就绪或手势能力受限）")
            }
            accepted
        } catch (t: Throwable) {
            setError("dispatchGesture 异常：${t.javaClass.simpleName}: ${t.message}")
            onResult?.invoke(false)
            false
        }
    }

    private fun collectRoots(): List<AccessibilityNodeInfo> {
        val list = mutableListOf<AccessibilityNodeInfo>()
        rootInActiveWindow?.let { list.add(it) }
        val winList = windows
        if (winList != null) {
            for (w in winList) {
                val r = w.root ?: continue
                if (list.none { it == r }) {
                    list.add(r)
                }
            }
        }
        return list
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

    companion object {
        const val STATUS_ENABLED = "enabled"
        const val STATUS_ENABLED_NOT_BOUND = "enabled_not_bound"
        const val STATUS_DISABLED = "disabled"

        private const val TAP_DURATION_MS = 50L
        private const val MIN_SWIPE_MS = 50L
        private const val DEFAULT_SWIPE_MS = 300L
        private const val MIN_LONG_PRESS_MS = 400L
        private const val DEFAULT_LONG_PRESS_MS = 600L
        private const val MAX_GESTURE_MS = 5000L

        @Volatile
        var instance: SayHandAccessibilityService? = null
            private set

        @Volatile
        var lastError: String = ""
            private set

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
    }
}
