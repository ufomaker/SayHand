package com.ufomaker.sayhand

import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.EditorInfo

/**
 * Rich-text & safe editor input helper adapted from Joyride (fundotinc/joyride, v0.1.30, MIT License,
 * Copyright (c) 2026 Thomas Dimson and contributors — SkydiveEditor.kt / LegacyEditor.kt).
 *
 * Strategy:
 * 1. Refuse password/sensitive fields and SayHand's own UI windows.
 * 2. Refresh node before acting so cached trees never produce silent failures.
 * 3. On API 33+, prefer `InputConnection.commitText` when the focused editor belongs to the target
 *    app (handles rich-text editors such as Samsung Notes, WebView, and Compose fields).
 * 4. Fall back to selection-preserving `ACTION_SET_TEXT` (respecting `isShowingHintText`, avoiding
 *    blind overwrites of null/withheld text, and restoring cursor without failing an already committed edit).
 * 5. Never retry an uncertain edit.
 */
internal object EditorInputHelper {
    private const val MAX_INPUT_LEN = 8192

    /** Safe abstraction over API 33+ `InputMethod.AccessibilityInputConnection` (avoids VerifyError on API < 33). */
    interface ImeBridge {
        val packageName: String
        val inputType: Int
        val imeOptions: Int
        fun commitText(text: CharSequence): Boolean
        fun performEditorAction(action: Int): Boolean
        fun performContextMenuAction(id: Int): Boolean
        fun sendKeyEvent(event: KeyEvent): Boolean
    }

    fun isSensitiveInputType(type: Int): Boolean =
        when (type and (InputType.TYPE_MASK_CLASS or InputType.TYPE_MASK_VARIATION)) {
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD,
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD,
            InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD,
            -> true
            else -> false
        }

    fun isSensitiveNode(node: AccessibilityNodeInfo): Boolean {
        if (node.isPassword || isSensitiveInputType(node.inputType)) return true
        if (Build.VERSION.SDK_INT >= 34 && node.isAccessibilityDataSensitive) return true
        return false
    }

    /**
     * Checks whether a Tab/Enter navigation key maps to a safe field-navigation IME action
     * (never accidentally triggering Send, Go, or Done for Tab).
     */
    fun safeNavigationAction(key: String, imeOptions: Int): Int? {
        val action = imeOptions and EditorInfo.IME_MASK_ACTION
        return when (key.lowercase()) {
            "tab" -> EditorInfo.IME_ACTION_NEXT.takeIf {
                action == it || (imeOptions and EditorInfo.IME_FLAG_NAVIGATE_NEXT) != 0
            }
            "enter", "return" -> action.takeIf {
                (imeOptions and EditorInfo.IME_FLAG_NO_ENTER_ACTION) == 0 &&
                    (it == EditorInfo.IME_ACTION_NEXT || it == EditorInfo.IME_ACTION_PREVIOUS)
            }
            else -> null
        }
    }

    private fun String.isCodePointBoundary(index: Int): Boolean =
        index in 0..length && (
            index == 0 || index == length ||
                !Character.isSurrogatePair(this[index - 1], this[index])
            )

    private fun deleteByKey(value: String, start: Int, end: Int, key: String): Pair<String, Int>? {
        if (key != "backspace" && key != "delete") return null
        if (start > end || !value.isCodePointBoundary(start) || !value.isCodePointBoundary(end)) return null
        val from = if (start == end && key == "backspace" && start > 0) {
            value.offsetByCodePoints(start, -1)
        } else {
            start
        }
        val to = if (start == end && key == "delete" && end < value.length) {
            value.offsetByCodePoints(end, 1)
        } else {
            end
        }
        if (from == to) return null
        return value.removeRange(from, to) to from
    }

    /**
     * Commits text into the active editor.
     * Returns `(ok, diagnosticMessage)`.
     */
    fun commitText(
        text: String,
        targetNode: AccessibilityNodeInfo?,
        targetPackage: String,
        ownPackage: String,
        ime: ImeBridge?,
    ): Pair<Boolean, String> {
        if (text.isEmpty()) return false to "输入内容为空"
        if (text.length > MAX_INPUT_LEN) return false to "输入内容超出长度上限 ($MAX_INPUT_LEN)"
        if (targetPackage == ownPackage) return false to "已拦截：避免误输入到 SayHand 自身界面"

        // Guard sensitive IME editor even when no AccessibilityNodeInfo is available.
        if (ime != null && isSensitiveInputType(ime.inputType)) {
            return false to "已拦截：密码/敏感输入框禁止自动输入"
        }

        // Verify node freshness & sensitivity when we have a node.
        val node = targetNode?.takeIf { runCatching { it.refresh() }.getOrDefault(false) }
        if (node != null) {
            if (node.packageName?.toString() == ownPackage) {
                return false to "已拦截：避免误输入到 SayHand 自身界面"
            }
            if (isSensitiveNode(node)) {
                return false to "已拦截：密码/敏感输入框禁止自动输入"
            }
        }

        // Path 1 (API 33+): Real AccessibilityInputConnection.commitText for rich-text editors (Notes, WebView, Compose).
        if (ime != null) {
            val imePkg = ime.packageName
            val expectedPkg = node?.packageName?.toString().orEmpty().ifBlank { targetPackage }
            if (imePkg.isNotBlank() && imePkg != ownPackage && (expectedPkg.isBlank() || imePkg == expectedPkg)) {
                val committed = try {
                    ime.commitText(text)
                } catch (_: Throwable) {
                    false
                }
                if (committed) {
                    // Best-effort post-edit confirmation only; do not retry if text is unreadable on rich editors.
                    node?.let { runCatching { it.refresh() } }
                    return true to "input_connection"
                }
            }
        }

        // Path 2: Selection-preserving ACTION_SET_TEXT fallback.
        if (node == null) {
            return false to "无障碍输入失败：未找到可编辑输入框（且无可用输入法连接）"
        }
        val showingHint = node.isShowingHintText
        val rawText = node.text?.toString()
        val existing = if (showingHint) "" else rawText.orEmpty()

        // If the app withheld text (null without showing hint), only proceed when field is empty/unset selection.
        val rawStart = node.textSelectionStart
        val rawEnd = node.textSelectionEnd
        val start = minOf(rawStart, rawEnd)
        val end = maxOf(rawStart, rawEnd)

        val (nextText, cursorPos) = when {
            showingHint -> text to text.length
            rawText == null && end != 0 -> return false to "无障碍输入失败：目标输入框未暴露现有文本，已避免误覆盖"
            start in 0..existing.length && end in start..existing.length &&
                existing.isCodePointBoundary(start) && existing.isCodePointBoundary(end) -> {
                val replaced = existing.replaceRange(start, end, text)
                val cursor = if (end < existing.length) start + text.length else null
                replaced to cursor
            }
            else -> text to null
        }

        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, nextText)
        }
        val ok = try {
            node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
        } catch (t: Throwable) {
            return false to "无障碍输入异常：${t.javaClass.simpleName}: ${t.message}"
        }
        if (!ok) {
            return false to "无障碍输入失败：目标输入框拒绝 ACTION_SET_TEXT"
        }
        // Restore cursor position when inserting into the middle; never fail an already committed edit.
        if (cursorPos != null) {
            runCatching {
                node.performAction(
                    AccessibilityNodeInfo.ACTION_SET_SELECTION,
                    Bundle().apply {
                        putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursorPos)
                        putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursorPos)
                    },
                )
            }
        }
        // Refresh once after commit for post-execution verification (never retries).
        val verifiedText = runCatching {
            if (node.refresh() && !node.isShowingHintText) node.text?.toString() else null
        }.getOrNull()
        val detail = if (verifiedText != null && verifiedText.contains(text)) {
            "action_set_text_verified"
        } else {
            "action_set_text"
        }
        return true to detail
    }

    /**
     * Handles editor keys (`enter`, `backspace`, `delete`, `ctrl+a`, `tab`) via API 33+ InputConnection
     * with safe node-level fallback.
     */
    fun applyEditorKey(
        keyName: String,
        targetNode: AccessibilityNodeInfo?,
        ownPackage: String,
        ime: ImeBridge?,
    ): Pair<Boolean, String> {
        val key = keyName.trim().lowercase()
        val node = targetNode?.takeIf { runCatching { it.refresh() }.getOrDefault(false) }
        if (node != null && (node.packageName?.toString() == ownPackage || isSensitiveNode(node))) {
            return false to "已拦截：敏感输入框或自身界面"
        }
        if (ime != null && isSensitiveInputType(ime.inputType)) {
            return false to "已拦截：密码/敏感输入框"
        }

        val hasIme = ime != null && ime.packageName.isNotBlank() && ime.packageName != ownPackage

        val existing = if (node != null && !node.isShowingHintText) node.text?.toString().orEmpty() else ""
        val start = if (node != null) minOf(node.textSelectionStart, node.textSelectionEnd) else -1
        val end = if (node != null) maxOf(node.textSelectionStart, node.textSelectionEnd) else -1

        return when (key) {
            "ctrl+a", "select_all" -> {
                if (hasIme) {
                    val ok = runCatching { ime!!.performContextMenuAction(android.R.id.selectAll) }.getOrDefault(false)
                    if (ok) return true to "select_all_ime"
                }
                if (node == null || existing.isEmpty()) return false to "无可全选内容"
                val ok = node.performAction(
                    AccessibilityNodeInfo.ACTION_SET_SELECTION,
                    Bundle().apply {
                        putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, 0)
                        putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, existing.length)
                    },
                )
                ok to if (ok) "select_all_node" else "全选失败"
            }
            "tab" -> {
                if (hasIme) {
                    val action = safeNavigationAction("tab", ime!!.imeOptions)
                    if (action != null) {
                        val ok = runCatching { ime.performEditorAction(action) }.getOrDefault(false)
                        if (ok) return true to "tab_ime"
                    }
                }
                val next = node?.focusSearch(View.FOCUS_FORWARD) ?: return false to "未找到下一个输入框"
                if (!runCatching { next.refresh() }.getOrDefault(false) ||
                    next.windowId != node.windowId ||
                    next.packageName != node.packageName ||
                    !next.isVisibleToUser ||
                    !next.isEnabled ||
                    next.isFocused ||
                    !next.isEditable ||
                    isSensitiveNode(next)
                ) {
                    return false to "下一个焦点控件不可安全切换"
                }
                val ok = next.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
                ok to if (ok) "tab_focus" else "切换焦点失败"
            }
            "backspace", "delete" -> {
                if (hasIme) {
                    val code = if (key == "backspace") KeyEvent.KEYCODE_DEL else KeyEvent.KEYCODE_FORWARD_DEL
                    val now = android.os.SystemClock.uptimeMillis()
                    val okDown = runCatching { ime!!.sendKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_DOWN, code, 0)) }.getOrDefault(false)
                    val okUp = runCatching { ime!!.sendKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_UP, code, 0)) }.getOrDefault(false)
                    if (okDown && okUp) return true to "${key}_ime"
                }
                if (node == null) return false to "未找到可删除内容的输入框"
                val edit = deleteByKey(existing, start, end, key) ?: return false to "当前位置无可删除字符"
                val ok = node.performAction(
                    AccessibilityNodeInfo.ACTION_SET_TEXT,
                    Bundle().apply {
                        putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, edit.first)
                    },
                )
                if (ok) {
                    runCatching {
                        node.performAction(
                            AccessibilityNodeInfo.ACTION_SET_SELECTION,
                            Bundle().apply {
                                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, edit.second)
                                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, edit.second)
                            },
                        )
                    }
                }
                ok to if (ok) "${key}_node" else "删除失败"
            }
            "enter", "return" -> {
                if (hasIme) {
                    val action = ime!!.imeOptions and EditorInfo.IME_MASK_ACTION
                    if (action in EditorInfo.IME_ACTION_GO..EditorInfo.IME_ACTION_PREVIOUS) {
                        val ok = runCatching { ime.performEditorAction(action) }.getOrDefault(false)
                        if (ok) return true to "enter_ime_action"
                    }
                    val now = android.os.SystemClock.uptimeMillis()
                    val okDown = runCatching { ime.sendKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER, 0)) }.getOrDefault(false)
                    val okUp = runCatching { ime.sendKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ENTER, 0)) }.getOrDefault(false)
                    if (okDown && okUp) return true to "enter_ime_key"
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && node != null) {
                    val ok = node.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
                    if (ok) return true to "enter_a11y"
                }
                false to "目标输入框不支持无障碍回车动作"
            }
            else -> false to "不支持的按键：$keyName"
        }
    }
}
