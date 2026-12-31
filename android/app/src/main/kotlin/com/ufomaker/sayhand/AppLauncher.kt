package com.ufomaker.sayhand

import android.app.SearchManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import java.net.URLEncoder

/**
 * Direct local launcher for installed Android apps (fast 0-LLM path for pure "打开XXX"
 * utterances and `open_app` tool execution inside compound agent tasks).
 */
object AppLauncher {
    private const val CACHE_TTL_MS = 60_000L

    private data class CachedApp(
        val label: String,
        val pkg: String,
        val labelLower: String,
    )

    @Volatile
    private var cachedApps: List<CachedApp> = emptyList()

    @Volatile
    private var cacheLoadedMs: Long = 0L

    private val ALIAS_PACKAGES: Map<String, List<String>> = mapOf(
        "微信" to listOf("com.tencent.mm"),
        "wechat" to listOf("com.tencent.mm"),
        "qq" to listOf("com.tencent.mobileqq"),
        "支付宝" to listOf("com.eg.android.AlipayGphone"),
        "alipay" to listOf("com.eg.android.AlipayGphone"),
        "淘宝" to listOf("com.taobao.taobao"),
        "美团" to listOf("com.sankuai.meituan"),
        "美团外卖" to listOf("com.sankuai.meituan.takeoutnew"),
        "京东" to listOf("com.jingdong.app.mall"),
        "拼多多" to listOf("com.xunmeng.pinduoduo"),
        "抖音" to listOf("com.ss.android.ugc.aweme"),
        "小红书" to listOf("com.xingin.xhs"),
        "b站" to listOf("tv.danmaku.bili"),
        "哔哩哔哩" to listOf("tv.danmaku.bili"),
        "bilibili" to listOf("tv.danmaku.bili"),
        "高德" to listOf("com.autonavi.minimap"),
        "高德地图" to listOf("com.autonavi.minimap"),
        "百度地图" to listOf("com.baidu.BaiduMap"),
        "百度" to listOf("com.baidu.searchbox"),
        "谷歌" to listOf("com.android.chrome"),
        "chrome" to listOf("com.android.chrome"),
        "夸克" to listOf("com.quark.browser"),
        "设置" to listOf("com.android.settings"),
        "settings" to listOf("com.android.settings"),
        "相机" to listOf("com.android.camera", "com.miui.camera"),
        "相册" to listOf("com.miui.gallery", "com.google.android.apps.photos"),
        "日历" to listOf("com.android.calendar", "com.xiaomi.calendar"),
        "时钟" to listOf("com.android.deskclock"),
        "计算器" to listOf("com.miui.calculator", "com.android.calculator2"),
        "备忘录" to listOf("com.miui.notes"),
        "笔记" to listOf("com.miui.notes"),
        "浏览器" to listOf(
            "com.android.browser",
            "com.miui.browser",
            "com.android.chrome",
            "com.quark.browser",
            "com.microsoft.emmx",
            "mark.via",
            "org.mozilla.firefox",
        ),
        "browser" to listOf(
            "com.android.browser",
            "com.miui.browser",
            "com.android.chrome",
            "com.quark.browser",
            "com.microsoft.emmx",
            "mark.via",
            "org.mozilla.firefox",
        ),
    )

    private val COMPOUND_MARKERS = listOf(
        "然后", "再", "并", "并且", "搜", "查", "找", "看", "点", "发", "买",
        "里", "中", "的", "，", ",", "、", "：", ":", " ", "\n", "then", "and",
    )

    private val LEAD_PREFIXES = listOf(
        "请你帮我", "请帮我", "麻烦帮我", "帮我", "帮忙", "给我", "请", "现在", "马上", "去",
    )

    private val OPEN_VERBS = listOf("打开一下", "启动一下", "进入一下", "打开", "启动", "开启", "进入", "open ", "launch ")

    private val TRAIL_FILLERS = listOf("吧", "一下", "啊", "呀", "呢", "哦", "。", "！", "!", ".", "?", "？")

    private val POST_SEARCH_CHAIN_MARKERS = listOf(
        "然后", "再去", "再点", "并且", "并点", "点击", "点开", "点第一", "打开第", "进入第",
        "购买", "下单", "支付", "发给", "发送", "截屏", "截图", "复制", "下载",
        " then ", " and click", " and open", " click ",
    )

    private val ZH_BROWSER_SEARCH_RE = Regex(
        """^(?:打开|启动|开启|进入|用)(?:一下)?\s*(浏览器|谷歌浏览器|chrome|夸克浏览器|夸克|edge|firefox|火狐)\s*(?:然后|再|并|并且|去|来|，|,|\s)*(?:搜索一下|搜一下|搜索|搜|查一下|查询|查找|谷歌一下|百度一下)\s*(.+)$""",
        RegexOption.IGNORE_CASE,
    )

    private val EN_BROWSER_SEARCH_RE = Regex(
        """^(?:open|launch)\s+(?:the\s+)?(browser|chrome|edge|firefox)(?:\s+(?:and|then|to))?\s+search(?:\s+for)?\s+(.+)$""",
        RegexOption.IGNORE_CASE,
    )

    private val URL_SCHEME_RE = Regex("""^https?://\S+$""", RegexOption.IGNORE_CASE)
    private val BARE_DOMAIN_RE = Regex(
        """^[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)+(?:/\S*)?$""",
        RegexOption.IGNORE_CASE,
    )
    private val COMMON_TLDS = setOf(
        "com", "cn", "net", "org", "io", "dev", "ai", "app", "co", "me", "edu", "gov", "info", "tv", "hk", "tw",
    )

    data class BrowserSearchIntent(
        val appQuery: String,
        val searchQuery: String,
    )

    data class CompoundAppPrefix(
        val appQuery: String,
        val appLabel: String,
        val appPkg: String,
        val remainingTask: String,
    )

    private fun stripLeadAndTrail(utterance: String): String {
        var s = utterance.trim()
        if (s.isEmpty()) return ""
        var changed = true
        while (changed) {
            changed = false
            for (tail in TRAIL_FILLERS) {
                if (s.endsWith(tail)) {
                    s = s.removeSuffix(tail).trim()
                    changed = true
                }
            }
        }
        changed = true
        while (changed) {
            changed = false
            for (pre in LEAD_PREFIXES) {
                if (s.startsWith(pre)) {
                    s = s.removePrefix(pre).trim()
                    changed = true
                }
            }
        }
        return s
    }

    /**
     * Extracts a pure browser search command (0-LLM fast path), rejecting follow-up chained actions.
     */
    fun extractDirectBrowserSearch(utterance: String): BrowserSearchIntent? {
        val s = stripLeadAndTrail(utterance)
        if (s.isEmpty()) return null
        val match = ZH_BROWSER_SEARCH_RE.matchEntire(s) ?: EN_BROWSER_SEARCH_RE.matchEntire(s) ?: return null
        val appRaw = match.groupValues[1].trim()
        val query = match.groupValues[2].trim().trim('"', '\'', '“', '”', '「', '」')
        if (query.isEmpty() || query.length > 60) return null
        val qLower = query.lowercase()
        if (POST_SEARCH_CHAIN_MARKERS.any { qLower.contains(it) }) return null
        val appQuery = when (appRaw.lowercase()) {
            "谷歌浏览器" -> "chrome"
            "夸克浏览器" -> "夸克"
            "火狐" -> "firefox"
            else -> appRaw
        }
        return BrowserSearchIntent(appQuery = appQuery, searchQuery = query)
    }

    private fun isUrlOrDomain(text: String): Boolean {
        if (URL_SCHEME_RE.matches(text)) return true
        if (!BARE_DOMAIN_RE.matches(text)) return false
        val host = text.substringBefore('/')
        val tld = host.substringAfterLast('.').lowercase()
        return tld in COMMON_TLDS
    }

    private fun isGooglePreferredBrowser(pkg: String): Boolean {
        val p = pkg.lowercase()
        return p.contains("chrome") || p.contains("firefox") || p.contains("emmx") || p.contains("google")
    }

    fun launchUrl(context: Context, rawUrl: String, browserHint: String = "浏览器"): Pair<Boolean, String> {
        val trimmed = rawUrl.trim()
        if (trimmed.isEmpty()) return false to "网址为空"
        val withScheme = if (URL_SCHEME_RE.matches(trimmed)) trimmed else "https://$trimmed"
        val uri = runCatching { Uri.parse(withScheme) }.getOrNull()
            ?: return false to "网址格式无效：$trimmed"
        var apps = loadLaunchableApps(context, forceRefresh = false)
        val hint = browserHint.trim().ifEmpty { "浏览器" }
        var target = findBestApp(context, hint, apps) ?: findBestApp(context, "浏览器", apps)
        if (target == null) {
            apps = loadLaunchableApps(context, forceRefresh = true)
            target = findBestApp(context, hint, apps) ?: findBestApp(context, "浏览器", apps)
        }
        val intent = Intent(Intent.ACTION_VIEW, uri).apply {
            if (target != null) setPackage(target.pkg)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return try {
            context.startActivity(intent)
            true to (target?.label ?: "浏览器")
        } catch (t: Throwable) {
            false to "打开网址失败：${t.javaClass.simpleName}"
        }
    }

    fun launchBrowserSearch(context: Context, appQuery: String, searchQuery: String): Pair<Boolean, String> {
        val q = searchQuery.trim()
        if (q.isEmpty()) return false to "搜索词为空"
        var apps = loadLaunchableApps(context, forceRefresh = false)
        var target = findBestApp(context, appQuery, apps)
        if (target == null) {
            apps = loadLaunchableApps(context, forceRefresh = true)
            target = findBestApp(context, appQuery, apps)
        }
        if (target == null) {
            return false to "未找到浏览器「$appQuery」"
        }
        val uri = if (isUrlOrDomain(q)) {
            val withScheme = if (URL_SCHEME_RE.matches(q)) q else "https://$q"
            Uri.parse(withScheme)
        } else {
            val encoded = URLEncoder.encode(q, "UTF-8")
            val url = if (isGooglePreferredBrowser(target.pkg)) {
                "https://www.google.com/search?q=$encoded"
            } else {
                "https://www.baidu.com/s?wd=$encoded"
            }
            Uri.parse(url)
        }
        val viewIntent = Intent(Intent.ACTION_VIEW, uri).apply {
            setPackage(target.pkg)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return try {
            context.startActivity(viewIntent)
            val msg = if (isUrlOrDomain(q)) "已在${target.label}中打开 $q" else "已在${target.label}中搜索 $q"
            true to msg
        } catch (_: Throwable) {
            // Fallback to ACTION_WEB_SEARCH scoped to the same browser package.
            val searchIntent = Intent(Intent.ACTION_WEB_SEARCH).apply {
                putExtra(SearchManager.QUERY, q)
                setPackage(target.pkg)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            try {
                context.startActivity(searchIntent)
                true to "已在${target.label}中搜索 $q"
            } catch (t: Throwable) {
                false to "浏览器搜索启动失败：${t.javaClass.simpleName}"
            }
        }
    }

    private val ZH_BOUNDARY_WORDS = listOf(
        "然后", "再去", "再", "并且", "并", "去", "里", "中", "，", ",", " ", "\t", "\n",
        "搜", "查", "找", "看", "点", "发", "买",
    )

    private val EN_BOUNDARY_WORDS = listOf(" and ", " then ", " to ", " ")

    private val PURE_CONNECTORS = listOf("然后", "并且", "并", "再", "，", ",", "and ", "then ")

    /**
     * Detects compound tasks starting with "打开<已安装App>..." so the app can be pre-launched
     * locally in ~0.2s before Step 1 screenshot/VLM runs.
     */
    fun extractCompoundOpenAppPrefix(context: Context, utterance: String): CompoundAppPrefix? {
        var s = utterance.trim()
        if (s.isEmpty()) return null
        var changed = true
        while (changed) {
            changed = false
            for (pre in LEAD_PREFIXES) {
                if (s.startsWith(pre)) {
                    s = s.removePrefix(pre).trim()
                    changed = true
                }
            }
        }
        val lower = s.lowercase()
        val remainder = OPEN_VERBS.firstNotNullOfOrNull { verb ->
            if (lower.startsWith(verb)) s.substring(verb.length).trim() else null
        } ?: return null
        if (remainder.length < 3) return null
        val remLower = remainder.lowercase()

        val apps = loadLaunchableApps(context, forceRefresh = false)
        val candidates = buildSet {
            addAll(ALIAS_PACKAGES.keys)
            for (app in apps) {
                if (app.labelLower.length >= 2) {
                    add(app.labelLower)
                }
            }
        }.sortedByDescending { it.length }

        for (cand in candidates) {
            if (!remLower.startsWith(cand)) continue
            if (remLower.length == cand.length) continue
            val after = remainder.substring(cand.length)
            val afterLower = after.lowercase()
            val validBoundary = ZH_BOUNDARY_WORDS.any { afterLower.startsWith(it) } ||
                EN_BOUNDARY_WORDS.any { afterLower.startsWith(it) }
            if (!validBoundary) continue

            val target = findBestApp(context, cand, apps) ?: continue
            var tail = after.trim()
            var stripped = true
            while (stripped) {
                stripped = false
                val tl = tail.lowercase()
                for (conn in PURE_CONNECTORS) {
                    if (tl.startsWith(conn)) {
                        tail = tail.substring(conn.length).trim()
                        stripped = true
                        break
                    }
                }
            }
            if (tail.isEmpty()) continue
            return CompoundAppPrefix(
                appQuery = cand,
                appLabel = target.label,
                appPkg = target.pkg,
                remainingTask = tail,
            )
        }
        return null
    }

    /**
     * Extracts an app name ONLY when [utterance] is a pure "打开XXX" command with no follow-up action.
     * Compound utterances like "打开浏览器然后搜索谷歌" return `null` so the full agent loop handles them.
     */
    fun extractDirectOpenAppTarget(utterance: String): String? {
        var s = utterance.trim()
        if (s.isEmpty()) return null
        var changed = true
        while (changed) {
            changed = false
            for (tail in TRAIL_FILLERS) {
                if (s.endsWith(tail)) {
                    s = s.removeSuffix(tail).trim()
                    changed = true
                }
            }
        }
        changed = true
        while (changed) {
            changed = false
            for (pre in LEAD_PREFIXES) {
                if (s.startsWith(pre)) {
                    s = s.removePrefix(pre).trim()
                    changed = true
                }
            }
        }
        val lower = s.lowercase()
        val target = OPEN_VERBS.firstNotNullOfOrNull { verb ->
            if (lower.startsWith(verb)) s.substring(verb.length).trim() else null
        } ?: return null
        if (target.isEmpty() || target.length > 16) return null
        val targetLower = target.lowercase()
        if (COMPOUND_MARKERS.any { targetLower.contains(it) }) return null
        return target
    }

    private fun loadLaunchableApps(context: Context, forceRefresh: Boolean = false): List<CachedApp> {
        val now = SystemClock.elapsedRealtime()
        val current = cachedApps
        if (!forceRefresh && current.isNotEmpty() && now - cacheLoadedMs < CACHE_TTL_MS) {
            return current
        }
        val pm = context.packageManager
        val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val resolved = runCatching { pm.queryIntentActivities(intent, 0) }.getOrDefault(emptyList())
        val list = resolved
            .mapNotNull { ri ->
                val pkg = ri.activityInfo?.packageName ?: return@mapNotNull null
                if (pkg == context.packageName) return@mapNotNull null
                val label = runCatching { ri.loadLabel(pm).toString().trim() }.getOrDefault("")
                if (label.isEmpty()) return@mapNotNull null
                CachedApp(label = label, pkg = pkg, labelLower = label.lowercase())
            }
            .distinctBy { "${it.pkg}|${it.labelLower}" }
        cachedApps = list
        cacheLoadedMs = now
        return list
    }

    private fun resolveDefaultBrowserPkg(context: Context): String? {
        val probe = Intent(Intent.ACTION_VIEW, Uri.parse("https://example.com"))
        val ri = runCatching { context.packageManager.resolveActivity(probe, 0) }.getOrNull() ?: return null
        val pkg = ri.activityInfo?.packageName ?: return null
        if (pkg == "android" || pkg == context.packageName) return null
        return pkg
    }

    private fun findBestApp(context: Context, query: String, apps: List<CachedApp>): CachedApp? {
        val q = query.trim().lowercase()
        if (q.isEmpty()) return null

        // 1. Canonical built-in alias package match first (prevents disguised apps such as
        //    renamed Magisk labeled "Settings" from hijacking com.android.settings).
        val aliasPkgs = ALIAS_PACKAGES[q]
        if (aliasPkgs != null) {
            for (pkg in aliasPkgs) {
                apps.firstOrNull { it.pkg.equals(pkg, ignoreCase = true) }?.let { return it }
            }
        }

        // 2. Default system browser when user asks for "浏览器" / "browser"
        if (q == "浏览器" || q == "browser") {
            resolveDefaultBrowserPkg(context)?.let { defaultPkg ->
                apps.firstOrNull { it.pkg == defaultPkg }?.let { return it }
            }
        }

        // 3. Exact label match
        apps.firstOrNull { it.labelLower == q }?.let { return it }

        // 4. Label contains query (prefer shortest label)
        apps.filter { it.labelLower.contains(q) }
            .minByOrNull { it.label.length }
            ?.let { return it }

        // 5. Query contains label (skip 1-char labels to avoid false hits)
        apps.filter { it.label.length >= 2 && q.contains(it.labelLower) }
            .maxByOrNull { it.label.length }
            ?.let { return it }

        return null
    }

    fun getTopLaunchableAppNames(context: Context, maxCount: Int = 80): List<String> {
        val apps = loadLaunchableApps(context, forceRefresh = false)
        val result = mutableListOf<String>()
        val seen = HashSet<String>()
        val pm = context.packageManager
        for (alias in ALIAS_PACKAGES.keys) {
            val target = findBestApp(context, alias, apps) ?: continue
            val display = if (alias.length >= 2) alias else target.label
            val key = display.lowercase()
            if (seen.add(key)) {
                result.add(display)
                if (result.size >= maxCount) return result
            }
        }
        // Prioritize third-party user-installed apps (e.g. 麦芽田) before extra system tools.
        val (userApps, sysApps) = apps.partition { app ->
            runCatching {
                val ai = pm.getApplicationInfo(app.pkg, 0)
                (ai.flags and android.content.pm.ApplicationInfo.FLAG_SYSTEM) == 0
            }.getOrDefault(false)
        }
        for (app in userApps + sysApps) {
            if (app.label.length in 2..14 && seen.add(app.labelLower)) {
                result.add(app.label)
                if (result.size >= maxCount) break
            }
        }
        return result
    }

    fun launchByName(context: Context, query: String): Pair<Boolean, String> {
        val (ok, labelOrErr, _) = launchByNameWithPackage(context, query)
        return ok to labelOrErr
    }

    fun launchByNameWithPackage(context: Context, query: String): Triple<Boolean, String, String> {
        val clean = query.trim()
        if (clean.isEmpty()) return Triple(false, "应用名称为空", "")
        var apps = loadLaunchableApps(context, forceRefresh = false)
        var target = findBestApp(context, clean, apps)
        if (target == null) {
            apps = loadLaunchableApps(context, forceRefresh = true)
            target = findBestApp(context, clean, apps)
        }
        if (target == null) {
            return Triple(false, "未找到应用「$clean」", "")
        }
        val launch = context.packageManager.getLaunchIntentForPackage(target.pkg)
            ?: return Triple(false, "应用「${target.label}」无法启动", target.pkg)
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
        return try {
            context.startActivity(launch)
            Triple(true, target.label, target.pkg)
        } catch (t: Throwable) {
            Triple(false, "启动「${target.label}」失败：${t.javaClass.simpleName}", target.pkg)
        }
    }

    private val HOME_COMMANDS = setOf(
        "返回桌面",
        "回桌面",
        "回到桌面",
        "回主页",
        "返回主页",
        "回到主屏幕",
        "回主屏幕",
        "主屏幕",
        "go home",
    )

    /**
     * 0-LLM local fast path for unambiguous Android navigation & launch utterances
     * ("返回桌面", pure "打开备忘录", pure "打开浏览器搜XXX").
     * Compound tasks return `false` and fall through to the Rust LLM agent.
     */
    fun tryHandleLocalFastCommand(context: Context, rawText: String): Boolean {
        val cleaned = stripLeadAndTrail(rawText).lowercase()
        if (cleaned.isEmpty()) return false

        if (cleaned in HOME_COMMANDS) {
            val ok = SayHandActionBridge.pressKey("home")
            if (ok) {
                android.util.Log.i("AppLauncher", "0-LLM home command dispatched: '$cleaned'")
                return true
            }
            return false
        }

        extractDirectBrowserSearch(rawText)?.let { intent ->
            val (ok, detail) = launchBrowserSearch(context, intent.appQuery, intent.searchQuery)
            android.util.Log.i("AppLauncher", "0-LLM browser search -> ok=$ok ($detail)")
            if (ok) return true
        }

        extractDirectOpenAppTarget(rawText)?.let { appName ->
            val (ok, detail) = launchByName(context, appName)
            android.util.Log.i("AppLauncher", "0-LLM openApp($appName) -> ok=$ok ($detail)")
            if (ok) return true
        }

        return false
    }
}
