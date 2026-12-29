package com.ufomaker.sayhand

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import java.io.ByteArrayInputStream
import java.security.MessageDigest
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate

/**
 * Reads the installed APK's signing certificate fingerprint and metadata so users
 * can diagnose debug/release signing mismatches directly inside the app.
 */
object SignatureInfoHelper {
    data class Info(
        val packageName: String,
        val versionName: String,
        val versionCode: Long,
        val targetSdk: Int,
        val isDebugBuild: Boolean,
        val subjectDn: String,
        val sha256Full: String,
    ) {
        val sha256Short: String
            get() = if (sha256Full.length >= 16) sha256Full.take(16) else sha256Full
        val trackLabel: String
            get() = when {
                subjectDn.contains("Android Debug", ignoreCase = true) -> "Debug 签名"
                subjectDn.contains("SayHand Release", ignoreCase = true) -> "Release 固定签名"
                subjectDn.isNotBlank() -> subjectDn
                else -> "未知签名"
            }
    }

    @Suppress("DEPRECATION")
    fun current(context: Context): Info {
        val pm = context.packageManager
        val pkgName = context.packageName
        var sha256 = "unknown"
        var dn = ""
        var targetSdk = context.applicationInfo.targetSdkVersion
        var versionCode = BuildConfig.VERSION_CODE.toLong()
        try {
            val info = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                pm.getPackageInfo(pkgName, PackageManager.GET_SIGNING_CERTIFICATES)
            } else {
                pm.getPackageInfo(pkgName, PackageManager.GET_SIGNATURES)
            }
            targetSdk = info.applicationInfo?.targetSdkVersion ?: targetSdk
            versionCode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                info.longVersionCode
            } else {
                info.versionCode.toLong()
            }
            val sigBytes = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                val si = info.signingInfo
                if (si != null) {
                    val arr = if (si.hasMultipleSigners()) si.apkContentsSigners else si.signingCertificateHistory
                    arr?.firstOrNull()?.toByteArray()
                } else {
                    null
                }
            } else {
                info.signatures?.firstOrNull()?.toByteArray()
            }
            if (sigBytes != null) {
                val digest = MessageDigest.getInstance("SHA-256").digest(sigBytes)
                sha256 = digest.joinToString("") { "%02x".format(it) }
                val cf = CertificateFactory.getInstance("X.509")
                val cert = cf.generateCertificate(ByteArrayInputStream(sigBytes)) as? X509Certificate
                dn = cert?.subjectX500Principal?.name.orEmpty()
            }
        } catch (_: Throwable) {
        }
        return Info(
            packageName = pkgName,
            versionName = BuildConfig.VERSION_NAME,
            versionCode = versionCode,
            targetSdk = targetSdk,
            isDebugBuild = BuildConfig.DEBUG,
            subjectDn = dn,
            sha256Full = sha256,
        )
    }
}
