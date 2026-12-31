package com.ufomaker.sayhand

import android.app.Activity
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.BufferedOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/**
 * Safely packages whitelisted diagnostic logs (`run-*.jsonl`, `costs.jsonl`, `crashes.jsonl`)
 * plus a generated `summary.txt` into `cacheDir/exports/`. Never includes `.env`, API keys, or tokens.
 */
object LogExporter {

    private const val MAX_RUN_LOGS = 5
    private const val MAX_KEEP_EXPORTS = 2

    data class ExportResult(
        val zipFile: File,
        val includedCount: Int,
        val totalBytes: Long,
        val summaryText: String,
    )

    private data class QuickStats(
        val fileName: String,
        val totalEvents: Int,
        val firstActMedianMs: Long?,
        val substantive: Int,
        val controlOnly: Int,
        val dispatchedOnly: Int,
        val onDemandReflect: Int,
        val kvCompactions: Int,
        val kvBytesSaved: Long,
        val batchReject: Int,
        val batchBreak: Int,
        val leftOutSteps: Int,
        val caretDetected: Int,
    )

    fun exportLogsZip(context: Context): ExportResult? {
        val logDir = File(context.filesDir, "logs")
        if (!logDir.isDirectory) return null

        val allFiles = logDir.listFiles()?.filter { it.isFile }.orEmpty()
        val runLogs = allFiles
            .filter { it.name.startsWith("run-") && it.name.endsWith(".jsonl") }
            .sortedByDescending { it.lastModified() }
            .take(MAX_RUN_LOGS)

        val extraLogs = listOf("costs.jsonl", "crashes.jsonl")
            .mapNotNull { name -> allFiles.firstOrNull { it.name == name } }

        val whitelist = runLogs + extraLogs
        if (whitelist.isEmpty()) return null

        val exportDir = File(context.cacheDir, "exports").apply { mkdirs() }
        pruneOldExports(exportDir)

        val stamp = SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(Date())
        val zipFile = File(exportDir, "SayHand-logs-$stamp.zip")
        val stats = runLogs.firstOrNull()?.let { parseQuickStats(it) }
        val summary = buildSummary(context, whitelist, stats, stamp)

        ZipOutputStream(BufferedOutputStream(FileOutputStream(zipFile))).use { zos ->
            // Write summary.txt first for easy inspection.
            zos.putNextEntry(ZipEntry("summary.txt"))
            zos.write(summary.toByteArray(Charsets.UTF_8))
            zos.closeEntry()

            // Include scrubbed current-PID logcat tail for Kotlin-side diagnostics.
            val logcatBytes = captureOwnLogcat()
            if (logcatBytes.isNotEmpty()) {
                zos.putNextEntry(ZipEntry("android-logcat.txt"))
                zos.write(logcatBytes)
                zos.closeEntry()
            }

            // Include rolling metadata-only speech recognizer diagnostics (never raw transcripts).
            val speechDiagBytes = dumpSpeechEvents()
            if (speechDiagBytes.isNotEmpty()) {
                zos.putNextEntry(ZipEntry("speech-diag.txt"))
                zos.write(speechDiagBytes)
                zos.closeEntry()
            }

            val buffer = ByteArray(8192)
            for (file in whitelist) {
                zos.putNextEntry(ZipEntry(file.name))
                FileInputStream(file).use { fis ->
                    while (true) {
                        val read = fis.read(buffer)
                        if (read <= 0) break
                        zos.write(buffer, 0, read)
                    }
                }
                zos.closeEntry()
            }
        }

        val sizeLabel = formatBytes(zipFile.length())
        val dialogSummary = buildString {
            appendLine("文件：${zipFile.name}")
            appendLine("大小：$sizeLabel（含 ${whitelist.size} 份日志 + summary.txt）")
            if (stats != null) {
                appendLine()
                appendLine("最新日志：${stats.fileName}")
                appendLine("事件数：${stats.totalEvents}")
                appendLine("首步中位耗时：${stats.firstActMedianMs?.let { "${it} ms" } ?: "暂无"}")
                appendLine("进展分布：推进 ${stats.substantive} / 控件 ${stats.controlOnly} / 无变化 ${stats.dispatchedOnly}")
                appendLine("按需反思：${stats.onDemandReflect} 次｜KV 压缩：${stats.kvCompactions} 次（省 ${formatBytes(stats.kvBytesSaved)}）")
                appendLine("护栏拦截/熔断：${stats.batchReject}/${stats.batchBreak}｜未执行尾步：${stats.leftOutSteps}")
                append("视觉光标检测：${stats.caretDetected} 次")
            }
            append("\n\n仅打包诊断日志，不包含 API Key、.env 或账号凭据。")
        }

        return ExportResult(
            zipFile = zipFile,
            includedCount = whitelist.size,
            totalBytes = zipFile.length(),
            summaryText = dialogSummary,
        )
    }

    fun shareZip(activity: Activity, zipFile: File) {
        val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", zipFile)
        val sendIntent = Intent(Intent.ACTION_SEND).apply {
            type = "application/zip"
            putExtra(Intent.EXTRA_STREAM, uri)
            putExtra(Intent.EXTRA_SUBJECT, zipFile.name)
            clipData = ClipData.newRawUri(zipFile.name, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        activity.startActivity(Intent.createChooser(sendIntent, "分享 SayHand 日志"))
    }

    fun copyZipToUri(context: Context, zipFile: File, destUri: Uri): Boolean {
        return try {
            context.contentResolver.openOutputStream(destUri)?.use { out ->
                FileInputStream(zipFile).use { input ->
                    input.copyTo(out)
                }
            } != null
        } catch (_: Throwable) {
            false
        }
    }

    private fun pruneOldExports(exportDir: File) {
        val old = exportDir.listFiles()
            ?.filter { it.isFile && it.name.startsWith("SayHand-logs-") && it.name.endsWith(".zip") }
            ?.sortedByDescending { it.lastModified() }
            .orEmpty()
        old.drop(MAX_KEEP_EXPORTS).forEach { runCatching { it.delete() } }
    }

    private fun parseQuickStats(file: File): QuickStats {
        var total = 0
        val firstActMs = mutableListOf<Long>()
        var substantive = 0
        var controlOnly = 0
        var dispatchedOnly = 0
        var onDemandReflect = 0
        var kvCompactions = 0
        var kvBytesSaved = 0L
        var batchReject = 0
        var batchBreak = 0
        var leftOutSteps = 0
        var caretDetected = 0

        runCatching {
            file.forEachLine(Charsets.UTF_8) { raw ->
                val line = raw.trim()
                if (line.isEmpty()) return@forEachLine
                val ev = runCatching { JSONObject(line) }.getOrNull() ?: return@forEachLine
                total += 1
                when (ev.optString("ev", "")) {
                    "first_act" -> {
                        val ms = when {
                            ev.has("total_ms") -> ev.optLong("total_ms", -1L)
                            ev.has("ms") -> ev.optLong("ms", -1L)
                            else -> -1L
                        }
                        if (ms >= 0L) firstActMs.add(ms)
                    }
                    "step" -> {
                        when (ev.optString("progress", "")) {
                            "substantive" -> substantive += 1
                            "control_only" -> controlOnly += 1
                            "dispatched_only" -> dispatchedOnly += 1
                        }
                        if (ev.optBoolean("caret_detected", false)) caretDetected += 1
                    }
                    "on_demand_reflect" -> onDemandReflect += 1
                    "kv_compact" -> {
                        kvCompactions += 1
                        kvBytesSaved += ev.optLong("bytes_saved", 0L).coerceAtLeast(0L)
                    }
                    "batch_guard_reject" -> batchReject += 1
                    "batch_guard_break" -> batchBreak += 1
                    "left_out" -> leftOutSteps += ev.optInt("steps", 0).coerceAtLeast(0)
                }
            }
        }

        val median = if (firstActMs.isEmpty()) {
            null
        } else {
            val sorted = firstActMs.sorted()
            sorted[sorted.size / 2]
        }

        return QuickStats(
            fileName = file.name,
            totalEvents = total,
            firstActMedianMs = median,
            substantive = substantive,
            controlOnly = controlOnly,
            dispatchedOnly = dispatchedOnly,
            onDemandReflect = onDemandReflect,
            kvCompactions = kvCompactions,
            kvBytesSaved = kvBytesSaved,
            batchReject = batchReject,
            batchBreak = batchBreak,
            leftOutSteps = leftOutSteps,
            caretDetected = caretDetected,
        )
    }

    private fun buildSummary(
        context: Context,
        files: List<File>,
        stats: QuickStats?,
        stamp: String,
    ): String = buildString {
        appendLine("SayHand Diagnostic Log Export")
        appendLine("ExportedAt: $stamp")
        appendLine("AppVersion: ${BuildConfig.VERSION_NAME} (vc${BuildConfig.VERSION_CODE})")
        appendLine("Package: ${context.packageName}")
        appendLine("Device: ${Build.MANUFACTURER} ${Build.MODEL} (Android ${Build.VERSION.RELEASE}, SDK ${Build.VERSION.SDK_INT})")
        appendLine()
        appendLine("IncludedFiles:")
        for (f in files) {
            appendLine("  - ${f.name} (${f.length()} bytes)")
        }
        if (stats != null) {
            appendLine()
            appendLine("LatestRunQuickStats (${stats.fileName}):")
            appendLine("  total_events: ${stats.totalEvents}")
            appendLine("  first_act_median_ms: ${stats.firstActMedianMs ?: "n/a"}")
            appendLine("  progress_substantive: ${stats.substantive}")
            appendLine("  progress_control_only: ${stats.controlOnly}")
            appendLine("  progress_dispatched_only: ${stats.dispatchedOnly}")
            appendLine("  on_demand_reflect: ${stats.onDemandReflect}")
            appendLine("  kv_compact_events: ${stats.kvCompactions}")
            appendLine("  kv_bytes_saved: ${stats.kvBytesSaved}")
            appendLine("  batch_guard_reject: ${stats.batchReject}")
            appendLine("  batch_guard_break: ${stats.batchBreak}")
            appendLine("  left_out_steps: ${stats.leftOutSteps}")
            appendLine("  caret_detected: ${stats.caretDetected}")
        }
        appendLine()
        appendLine("Privacy: Strictly whitelisted diagnostic logs only. No .env, API keys, or account credentials included.")
    }

    private val speechEvents = ArrayDeque<String>()
    private val speechTimeFmt = SimpleDateFormat("HH:mm:ss.SSS", Locale.US)

    /**
     * Record a lightweight speech-engine lifecycle event into a 300-line in-memory ring buffer.
     * Callers must only pass metadata (event names, error codes, lengths, timings) — never raw
     * user speech transcripts or credentials.
     */
    fun recordSpeechEvent(event: String) {
        val line = synchronized(speechEvents) {
            val ts = speechTimeFmt.format(Date())
            val entry = "$ts $event"
            if (speechEvents.size >= 300) {
                speechEvents.removeFirst()
            }
            speechEvents.addLast(entry)
            entry
        }
        android.util.Log.d("SpeechDiag", line)
    }

    private fun dumpSpeechEvents(): ByteArray {
        val text = synchronized(speechEvents) {
            if (speechEvents.isEmpty()) "" else speechEvents.joinToString("\n") + "\n"
        }
        return text.toByteArray(Charsets.UTF_8)
    }

    private fun captureOwnLogcat(): ByteArray {
        return runCatching {
            val pid = android.os.Process.myPid()
            val proc = ProcessBuilder("logcat", "-d", "-v", "time", "--pid=$pid")
                .redirectErrorStream(true)
                .start()
            val raw = proc.inputStream.bufferedReader(Charsets.UTF_8).readText()
            proc.waitFor(2, java.util.concurrent.TimeUnit.SECONDS)
            runCatching { proc.destroyForcibly() }
            val scrubbed = raw
                .lineSequence()
                .filterNot { line ->
                    line.contains("MiResource") ||
                        line.contains("getMiuiFreeformStackInfo") ||
                        line.contains("InterceptorProxy-Helper") ||
                        line.contains("ViewRootImpl")
                }
                .toList()
                .takeLast(400)
                .joinToString("\n") { line ->
                    line
                        .replace(Regex("sk-[A-Za-z0-9_-]+"), "sk-***")
                        .replace(Regex("Bearer\\s+[^\\s]+", RegexOption.IGNORE_CASE), "Bearer ***")
                        .replace(Regex("api[_-]?key=[^\\s&]+", RegexOption.IGNORE_CASE), "api_key=***")
                }
            if (scrubbed.isBlank()) ByteArray(0) else (scrubbed + "\n").toByteArray(Charsets.UTF_8)
        }.getOrDefault(ByteArray(0))
    }

    private fun formatBytes(bytes: Long): String {
        if (bytes < 1024L) return "$bytes B"
        val kb = bytes / 1024.0
        if (kb < 1024.0) return String.format(Locale.US, "%.1f KB", kb)
        val mb = kb / 1024.0
        return String.format(Locale.US, "%.2f MB", mb)
    }
}
