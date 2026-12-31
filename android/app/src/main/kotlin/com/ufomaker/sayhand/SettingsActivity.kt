package com.ufomaker.sayhand

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.SpannableString
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.util.TypedValue
import android.view.Gravity
import android.view.ViewGroup
import android.webkit.JavascriptInterface
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import java.io.File
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONArray
import org.json.JSONObject

/**
 * PhoneDive-styled WebView host for exact upstream Windows/macOS `assets/settings.html` (v0.3.0).
 */
class SettingsActivity : Activity() {

    private lateinit var webView: WebView
    private val mainHandler = Handler(Looper.getMainLooper())
    private var polling = false
    private var exportingLogs = false
    private var pendingExportZip: File? = null

    private val pollRunnable = object : Runnable {
        override fun run() {
            if (!polling || isFinishing || isDestroyed) return
            drainMessages()
            mainHandler.postDelayed(this, POLL_MS)
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        SayHandTheme.applyLightSystemBars(this)
        SayHandCore.ensureInitialized(this)

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = SayHandTheme.phoneDiveBackgroundDrawable()
        }

        // PhoneDive header bar
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(16), dp(12), dp(16), dp(10))
        }
        val titleView = TextView(this).apply {
            text = "SayHand 设置"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 17.5f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            maxLines = 1
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        val logBtn = TextView(this).apply {
            text = "导出日志"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_MUTED)
            background = SayHandTheme.pillDrawable(SayHandTheme.CARD_GLASS, SayHandTheme.CARD_BORDER, 2)
            setPadding(dp(10), dp(7), dp(10), dp(7))
            maxLines = 1
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(6) }
            setOnClickListener { startExportLogs() }
        }
        val permBtn = TextView(this).apply {
            text = "权限引导"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_MUTED)
            background = SayHandTheme.pillDrawable(SayHandTheme.CARD_GLASS, SayHandTheme.CARD_BORDER, 2)
            setPadding(dp(10), dp(7), dp(10), dp(7))
            maxLines = 1
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(6) }
            setOnClickListener {
                startActivity(Intent(this@SettingsActivity, PermissionGuideActivity::class.java))
            }
        }
        val doneBtn = TextView(this).apply {
            text = "完成"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.PRIMARY_BLUE)
            background = SayHandTheme.pillDrawable(Color.WHITE, SayHandTheme.CARD_BORDER, 2)
            elevation = dp(2).toFloat()
            setPadding(dp(13), dp(7), dp(13), dp(7))
            maxLines = 1
            setOnClickListener { finish() }
        }
        bar.addView(titleView)
        bar.addView(logBtn)
        bar.addView(permBtn)
        bar.addView(doneBtn)
        root.addView(
            bar,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT),
        )

        // Transparent WebView displaying PhoneDive-skinned upstream assets/settings.html
        webView = WebView(this).apply {
            setBackgroundColor(Color.TRANSPARENT)
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.setSupportZoom(false)
            settings.builtInZoomControls = false
            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean {
                    val uri = request?.url ?: return true
                    val scheme = uri.scheme?.lowercase().orEmpty()
                    if (scheme == "https" || scheme == "http") {
                        openExternal(uri.toString())
                    }
                    return true
                }
            }
            addJavascriptInterface(JsBridge(), "AndroidSettings")
        }
        root.addView(
            webView,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f),
        )
        setContentView(root)

        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime())
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }

        if (SayHandCore.isLoaded) {
            SayHandCore.nativeSetHotkeyLabel(HotkeyPrefs.displayLabel(this))
            val page = intent.getStringExtra(EXTRA_PAGE).orEmpty()
            SayHandCore.nativeSettingsOpen(page)
            val html = SayHandCore.nativeSettingsHtml()
            webView.loadDataWithBaseURL("https://sayhand.local/", html, "text/html", "UTF-8", null)
        } else {
            webView.loadData(
                "<p style='padding:24px;font-family:sans-serif'>Rust 核心未加载</p>",
                "text/html",
                "UTF-8",
            )
        }
    }

    override fun onResume() {
        super.onResume()
        polling = true
        mainHandler.post(pollRunnable)
    }

    override fun onPause() {
        polling = false
        mainHandler.removeCallbacks(pollRunnable)
        super.onPause()
    }

    override fun onDestroy() {
        polling = false
        mainHandler.removeCallbacks(pollRunnable)
        if (SayHandCore.isLoaded) {
            try { SayHandCore.nativeSettingsClose() } catch (_: Throwable) {}
        }
        try {
            (webView.parent as? ViewGroup)?.removeView(webView)
            webView.destroy()
        } catch (_: Throwable) {}
        super.onDestroy()
    }

    private fun drainMessages() {
        if (!SayHandCore.isLoaded) return
        val raw = try { SayHandCore.nativeSettingsPollMessages() } catch (_: Throwable) { return }
        if (raw.isBlank() || raw == "[]") return
        val arr = try { JSONArray(raw) } catch (_: Throwable) { return }
        for (i in 0 until arr.length()) {
            val itemStr = arr.optString(i, "")
            if (itemStr.isBlank()) continue
            val obj = try { JSONObject(itemStr) } catch (_: Throwable) { continue }
            when (obj.optString("say", "")) {
                "_open_url" -> openExternal(obj.optString("url", ""))
                "_copy" -> copyText(obj.optString("text", ""))
                "_paste" -> pasteToRust()
                "_close" -> finish()
                "_alert" -> showAlert(obj.optString("text", ""))
                "_pick_hotkey" -> showHotkeyPicker()
                else -> {
                    val quoted = JSONObject.quote(itemStr)
                    webView.evaluateJavascript("window.__sayhandSay && window.__sayhandSay($quoted);", null)
                }
            }
        }
    }

    private fun openExternal(url: String) {
        if (url.isBlank()) return
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        } catch (_: Throwable) {
            Toast.makeText(this, "无法打开链接", Toast.LENGTH_SHORT).show()
        }
    }

    private fun copyText(text: String) {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        cm.setPrimaryClip(ClipData.newPlainText("SayHand", text))
        Toast.makeText(this, "已复制", Toast.LENGTH_SHORT).show()
    }

    private fun pasteToRust() {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        val clip = cm.primaryClip ?: return
        if (clip.itemCount <= 0) return
        val text = clip.getItemAt(0).coerceToText(this)?.toString().orEmpty()
        if (SayHandCore.isLoaded) {
            SayHandCore.nativeSettingsClipboardPaste(text)
        }
    }

    private fun showHotkeyPicker() {
        if (isFinishing || isDestroyed) return
        val modes = HotkeyPrefs.Mode.entries
        val current = HotkeyPrefs.getMode(this)
        val checkedIdx = modes.indexOf(current).coerceAtLeast(0)
        val labels = modes.map { mode ->
            val full = "${mode.label}\n${mode.description}"
            SpannableString(full).apply {
                val nl = full.indexOf('\n')
                if (nl >= 0) {
                    setSpan(ForegroundColorSpan(SayHandTheme.TEXT_MUTED), nl + 1, full.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                    setSpan(RelativeSizeSpan(0.84f), nl + 1, full.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                }
            }
        }.toTypedArray<CharSequence>()

        AlertDialog.Builder(this)
            .setTitle("选择语音快捷键")
            .setSingleChoiceItems(labels, checkedIdx) { dialog, which ->
                val chosen = modes.getOrNull(which) ?: return@setSingleChoiceItems
                HotkeyPrefs.setMode(this, chosen)
                if (SayHandCore.isLoaded) {
                    SayHandCore.nativeSetHotkeyLabel(chosen.label)
                }
                val a11yOk = SayHandAccessibilityService.statusString(this) == SayHandAccessibilityService.STATUS_ENABLED
                val msg = if (chosen != HotkeyPrefs.Mode.NONE && !a11yOk) {
                    "已设为「${chosen.label}」，请先开启无障碍服务后生效"
                } else {
                    "已设为「${chosen.label}」"
                }
                Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
                dialog.dismiss()
            }
            .setNegativeButton("取消", null)
            .show()
    }

    private fun startExportLogs() {
        if (exportingLogs || isFinishing || isDestroyed) return
        exportingLogs = true
        Toast.makeText(this, "正在打包运行日志…", Toast.LENGTH_SHORT).show()
        val appCtx = applicationContext
        Thread {
            val result = runCatching { LogExporter.exportLogsZip(appCtx) }.getOrNull()
            mainHandler.post {
                exportingLogs = false
                if (isFinishing || isDestroyed) return@post
                if (result == null) {
                    Toast.makeText(this, "暂无可导出的运行日志，先执行一次语音任务后再试", Toast.LENGTH_LONG).show()
                    return@post
                }
                pendingExportZip = result.zipFile
                AlertDialog.Builder(this)
                    .setTitle("导出运行日志")
                    .setMessage(result.summaryText)
                    .setPositiveButton("分享发送") { _, _ ->
                        runCatching { LogExporter.shareZip(this, result.zipFile) }
                            .onFailure { Toast.makeText(this, "打开分享面板失败：${it.message}", Toast.LENGTH_SHORT).show() }
                    }
                    .setNeutralButton("保存到本地") { _, _ ->
                        pendingExportZip = result.zipFile
                        val saveIntent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                            addCategory(Intent.CATEGORY_OPENABLE)
                            type = "application/zip"
                            putExtra(Intent.EXTRA_TITLE, result.zipFile.name)
                        }
                        runCatching {
                            @Suppress("DEPRECATION")
                            startActivityForResult(saveIntent, REQ_SAVE_LOGS)
                        }.onFailure {
                            Toast.makeText(this, "无法打开文件选择器：${it.message}", Toast.LENGTH_SHORT).show()
                        }
                    }
                    .setNegativeButton("关闭", null)
                    .show()
            }
        }.start()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_SAVE_LOGS && resultCode == RESULT_OK) {
            val destUri = data?.data
            val srcZip = pendingExportZip
            if (destUri != null && srcZip != null && srcZip.isFile) {
                val appCtx = applicationContext
                Thread {
                    val ok = LogExporter.copyZipToUri(appCtx, srcZip, destUri)
                    mainHandler.post {
                        if (!isFinishing && !isDestroyed) {
                            Toast.makeText(this, if (ok) "日志已保存到本地" else "保存日志失败", Toast.LENGTH_SHORT).show()
                        }
                    }
                }.start()
            } else {
                Toast.makeText(this, "导出文件不可用，请重试", Toast.LENGTH_SHORT).show()
            }
        }
    }

    private fun showAlert(text: String) {
        if (text.isBlank() || isFinishing || isDestroyed) return
        AlertDialog.Builder(this)
            .setMessage(text)
            .setPositiveButton("好", null)
            .show()
    }

    private inner class JsBridge {
        @JavascriptInterface
        fun postMessage(json: String) {
            if (SayHandCore.isLoaded && json.isNotBlank()) {
                SayHandCore.nativeSettingsPostMessage(json)
            }
        }
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    companion object {
        const val EXTRA_PAGE = "page"
        private const val POLL_MS = 50L
        private const val REQ_SAVE_LOGS = 4091
    }
}
