package com.ufomaker.sayhand

import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings

/**
 * Battery optimization, HyperOS / MIUI background keep-alive, and safe Settings navigation helper.
 * Every launcher returns `(ok, message)` so the UI always displays feedback instead of failing silently.
 * Only opens official user-facing system settings screens; never bypasses OS restrictions.
 */
object KeepAliveHelper {

    fun isIgnoringBatteryOptimizations(context: Context): Boolean {
        return try {
            val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return false
            pm.isIgnoringBatteryOptimizations(context.packageName)
        } catch (_: Throwable) {
            false
        }
    }

    fun isXiaomiOrHyperOs(): Boolean {
        val mfr = Build.MANUFACTURER.orEmpty().lowercase()
        val brand = Build.BRAND.orEmpty().lowercase()
        if (mfr.contains("xiaomi") || mfr.contains("redmi") || mfr.contains("poco") ||
            brand.contains("xiaomi") || brand.contains("redmi") || brand.contains("poco")
        ) {
            return true
        }
        return readSystemProp("ro.mi.os.version.name").isNotEmpty() ||
            readSystemProp("ro.miui.ui.version.name").isNotEmpty()
    }

    fun describeDeviceRom(): String {
        val hyperOs = readSystemProp("ro.mi.os.version.name")
        val miui = readSystemProp("ro.miui.ui.version.name")
        val osLabel = when {
            hyperOs.isNotEmpty() -> "澎湃 OS $hyperOs"
            miui.isNotEmpty() -> "MIUI $miui"
            else -> "Android ${Build.VERSION.RELEASE}"
        }
        return "${Build.MANUFACTURER} ${Build.MODEL} · $osLabel (API ${Build.VERSION.SDK_INT})"
    }

    private fun readSystemProp(key: String): String {
        return try {
            val cls = Class.forName("android.os.SystemProperties")
            val get = cls.getMethod("get", String::class.java, String::class.java)
            (get.invoke(null, key, "") as? String).orEmpty().trim()
        } catch (_: Throwable) {
            ""
        }
    }

    fun openBatteryOptimizationWhitelist(context: Context): Pair<Boolean, String> {
        if (isIgnoringBatteryOptimizations(context)) {
            return openBatteryOptimizationList(context)
        }
        val requestIntent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
            data = Uri.parse("package:${context.packageName}")
        }
        val direct = safeStartActivity(context, requestIntent, "电池优化白名单弹窗")
        if (direct.first) {
            return true to "已请求系统弹出电池优化白名单确认框，请选择「允许 / 无限制」"
        }
        val list = openBatteryOptimizationList(context)
        if (list.first) {
            return true to "系统不支持直达弹窗，已打开电池优化列表，请找到 SayHand 设为「不优化 / 无限制」"
        }
        return openAppDetails(context, "未能打开电池优化设置，已跳转应用信息页，请手动进入「省电策略 → 无限制」")
    }

    fun openBatteryOptimizationList(context: Context): Pair<Boolean, String> {
        val intent = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
        return safeStartActivity(context, intent, "电池优化列表")
    }

    fun openHyperOsAutoStart(context: Context): Pair<Boolean, String> {
        val candidates = listOf(
            Intent().apply {
                component = ComponentName(
                    "com.miui.securitycenter",
                    "com.miui.permcenter.autostart.AutoStartManagementActivity",
                )
            },
            Intent().apply {
                component = ComponentName(
                    "com.miui.securitycenter",
                    "com.miui.permcenter.autostart.AutoStartManagementActivity",
                )
                putExtra("package_name", context.packageName)
            },
            Intent("miui.intent.action.OP_AUTO_START").apply {
                addCategory(Intent.CATEGORY_DEFAULT)
            },
        )
        for (intent in candidates) {
            val res = safeStartActivity(context, intent, "澎湃 OS 自启动管理")
            if (res.first) {
                return true to "已打开自启动管理，请开启 SayHand 自启动开关"
            }
        }
        val fallbackMsg = if (isXiaomiOrHyperOs()) {
            "未找到澎湃 OS 自启动直达页，已打开应用信息页，请手动开启「自启动」"
        } else {
            "当前非小米/澎湃 OS 设备，已打开应用信息页；请检查电池与后台限制选项"
        }
        return openAppDetails(context, fallbackMsg)
    }

    fun openHyperOsBatterySaver(context: Context): Pair<Boolean, String> {
        val appLabel = try {
            context.getString(R.string.app_name)
        } catch (_: Throwable) {
            "SayHand"
        }
        val candidates = listOf(
            Intent().apply {
                component = ComponentName(
                    "com.miui.powerkeeper",
                    "com.miui.powerkeeper.ui.HiddenAppsConfigActivity",
                )
                putExtra("package_name", context.packageName)
                putExtra("package_label", appLabel)
            },
            Intent().apply {
                component = ComponentName(
                    "com.miui.powerkeeper",
                    "com.miui.powerkeeper.ui.HiddenAppsContainerManagementActivity",
                )
            },
        )
        for (intent in candidates) {
            val res = safeStartActivity(context, intent, "澎湃 OS 省电策略")
            if (res.first) {
                return true to "已打开省电策略，请选择「无限制」以保证前台语音与悬浮球稳定运行"
            }
        }
        val list = openBatteryOptimizationList(context)
        if (list.first) {
            return true to "未找到澎湃 OS 省电策略直达页，已打开系统电池优化列表"
        }
        return openAppDetails(context, "未找到省电策略页面，已打开应用信息页，请手动调整电池策略为「无限制」")
    }

    fun openAppDetails(
        context: Context,
        customOkMessage: String? = null,
    ): Pair<Boolean, String> {
        val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
            data = Uri.parse("package:${context.packageName}")
        }
        val res = safeStartActivity(context, intent, "应用信息页")
        return if (res.first && customOkMessage != null) {
            true to customOkMessage
        } else {
            res
        }
    }

    fun openAccessibilitySettings(context: Context): Pair<Boolean, String> {
        return safeStartActivity(context, Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS), "无障碍设置")
    }

    fun openOverlaySettings(context: Context): Pair<Boolean, String> {
        val intent = Intent(
            Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
            Uri.parse("package:${context.packageName}"),
        )
        val res = safeStartActivity(context, intent, "悬浮窗权限设置")
        if (res.first) return res
        return openAppDetails(context, "未找到悬浮窗直达页，已打开应用信息页，请手动授予「显示在其他应用上层」")
    }

    fun openNotificationSettings(context: Context): Pair<Boolean, String> {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
            }
            val res = safeStartActivity(context, intent, "通知权限设置")
            if (res.first) return res
        }
        return openAppDetails(context, "未能打开通知设置页，已打开应用信息页")
    }

    fun safeStartActivity(context: Context, intent: Intent, label: String): Pair<Boolean, String> {
        return try {
            if (context !is android.app.Activity) {
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(intent)
            true to "已打开$label"
        } catch (_: ActivityNotFoundException) {
            false to "系统未提供$label 页面"
        } catch (se: SecurityException) {
            false to "系统拒绝打开$label：${se.message ?: "权限不足"}"
        } catch (t: Throwable) {
            false to "打开$label 失败：${t.javaClass.simpleName}: ${t.message ?: ""}"
        }
    }
}
