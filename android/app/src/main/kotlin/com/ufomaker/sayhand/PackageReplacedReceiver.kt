package com.ufomaker.sayhand

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log

/**
 * Triggered automatically after an in-place APK upgrade (`ACTION_MY_PACKAGE_REPLACED`).
 *
 * If Android / HyperOS revoked the AccessibilityService toggle during replacement:
 * - When the user opted into auto-restore AND explicitly granted `WRITE_SECURE_SETTINGS`
 *   once via ADB, appends SayHand's service back to `ENABLED_ACCESSIBILITY_SERVICES`.
 * - Otherwise, posts a quiet one-tap notification jumping straight to `PermissionGuideActivity`.
 */
class PackageReplacedReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        if (intent?.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        val appCtx = context.applicationContext
        val enabled = SayHandAccessibilityService.isEnabledInSettings(appCtx)
        Log.i(TAG, "package replaced v${BuildConfig.VERSION_NAME}(${BuildConfig.VERSION_CODE}) a11yEnabled=$enabled")
        if (enabled) return

        if (SayHandAccessibilityService.isAutoRestoreEnabled(appCtx) &&
            SayHandAccessibilityService.hasWriteSecureSettings(appCtx)
        ) {
            val (ok, msg) = SayHandAccessibilityService.tryRestoreIfAuthorized(appCtx)
            Log.i(TAG, "auto-restore after update ok=$ok msg=$msg")
            if (ok) return
        }

        postRestoreNotification(appCtx)
    }

    private fun postRestoreNotification(context: Context) {
        if (!SayHandCore.hasNotificationsPermission(context)) return
        try {
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            if (nm.getNotificationChannel(CHANNEL_ID) == null) {
                val ch = NotificationChannel(
                    CHANNEL_ID,
                    "无障碍恢复提醒",
                    NotificationManager.IMPORTANCE_HIGH,
                ).apply {
                    description = "覆盖安装更新后若无障碍被系统关闭，提示一键跳转恢复"
                    setShowBadge(true)
                }
                nm.createNotificationChannel(ch)
            }
            val openIntent = Intent(context, PermissionGuideActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
                putExtra(EXTRA_FROM_UPGRADE, true)
            }
            val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            val pi = PendingIntent.getActivity(context, 3001, openIntent, piFlags)
            val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(context, CHANNEL_ID)
            } else {
                @Suppress("DEPRECATION")
                Notification.Builder(context)
            }
            val notif = builder
                .setSmallIcon(R.drawable.ic_stat_sayhand)
                .setContentTitle("SayHand 已更新 · 无障碍需重新开启")
                .setContentText("系统更新应用时关闭了无障碍开关，点此查看指引并一键恢复。")
                .setContentIntent(pi)
                .setAutoCancel(true)
                .build()
            nm.notify(NOTIF_ID, notif)
        } catch (t: Throwable) {
            Log.w(TAG, "postRestoreNotification failed: ${t.message}")
        }
    }

    companion object {
        private const val TAG = "SayHandUpgrade"
        private const val CHANNEL_ID = "sayhand_upgrade_a11y"
        private const val NOTIF_ID = 1099
        const val EXTRA_FROM_UPGRADE = "from_upgrade"
    }
}
