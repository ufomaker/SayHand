package com.ufomaker.sayhand

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Typeface
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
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
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONArray
import org.json.JSONObject

/**
 * 1:1 WebView host for the exact upstream Windows/macOS `assets/settings.html` (v0.3.0).
 * Keeps only a slim native top bar (`返回` | `设置 (v0.3.0)` | `权限与保活 →`).
 */
class SettingsActivity : Activity() {

    private lateinit var webView: WebView
    private val mainHandler = Handler(Looper.getMainLooper())
    private var polling = false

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
            setBackgroundColor(SayHandTheme.BG)
        }

        // Slim native header bar
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(SayHandTheme.CARD)
            setPadding(dp(12), dp(10), dp(12), dp(10))
        }
        val backBtn = TextView(this).apply {
            text = "← 返回"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            setPadding(dp(8), dp(6), dp(12), dp(6))
            setOnClickListener { finish() }
        }
        val titleView = TextView(this).apply {
            text = "设置 (v0.3.0)"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(SayHandTheme.TEXT_PRIMARY)
            gravity = Gravity.CENTER
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        val permBtn = TextView(this).apply {
            text = "权限与保活 →"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(SayHandTheme.INFO)
            setPadding(dp(12), dp(6), dp(8), dp(6))
            setOnClickListener {
                startActivity(Intent(this@SettingsActivity, PermissionGuideActivity::class.java))
            }
        }
        bar.addView(backBtn)
        bar.addView(titleView)
        bar.addView(permBtn)
        root.addView(
            bar,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT),
        )

        val divider = android.view.View(this).apply { setBackgroundColor(SayHandTheme.BORDER) }
        root.addView(divider, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 1))

        // Locked-down WebView rendering exact upstream assets/settings.html
        webView = WebView(this).apply {
            setBackgroundColor(SayHandTheme.BG)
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
            try {
                SayHandCore.nativeSettingsClose()
            } catch (_: Throwable) {
            }
        }
        try {
            webView.destroy()
        } catch (_: Throwable) {
        }
        super.onDestroy()
    }

    private fun drainMessages() {
        if (!SayHandCore.isLoaded) return
        val raw = try {
            SayHandCore.nativeSettingsPollMessages()
        } catch (_: Throwable) {
            return
        }
        if (raw.isBlank() || raw == "[]") return
        val arr = try {
            JSONArray(raw)
        } catch (_: Throwable) {
            return
        }
        for (i in 0 until arr.length()) {
            val itemStr = arr.optString(i, "")
            if (itemStr.isBlank()) continue
            val obj = try {
                JSONObject(itemStr)
            } catch (_: Throwable) {
                continue
            }
            when (obj.optString("say", "")) {
                "_open_url" -> openExternal(obj.optString("url", ""))
                "_copy" -> copyText(obj.optString("text", ""))
                "_paste" -> pasteToRust()
                "_close" -> finish()
                "_alert" -> showAlert(obj.optString("text", ""))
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
    }
}
