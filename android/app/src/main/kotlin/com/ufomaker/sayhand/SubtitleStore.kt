package com.ufomaker.sayhand

import android.os.Handler
import android.os.Looper
import java.util.concurrent.atomic.AtomicLong

/**
 * Process-wide holder for ONLY the single current assistant-to-user message:
 * - [Kind.REPLY]: model reply or concise completion summary.
 * - [Kind.CONFIRM]: confirmation prompt when user action is required.
 * - [Kind.ERROR]: real errors/timeouts that need attention.
 *
 * Old messages are replaced immediately on each new update and permanently cleared
 * when expired, dismissed, or when a new task begins.
 */
object SubtitleStore {
    enum class Kind(val tag: String) {
        HEARD("听"),
        REPLY("答"),
        CONFIRM("需确认"),
        ERROR("错"),
    }

    data class Entry(
        val id: Long,
        val kind: Kind,
        val text: String,
        val isError: Boolean = false,
        val revision: Long = 0L,
    )

    private val mainHandler = Handler(Looper.getMainLooper())
    private val lock = Any()
    private val entries = ArrayDeque<Entry>(1)
    private val nextId = AtomicLong(1L)
    private val nextRevision = AtomicLong(1L)
    private val listeners = mutableSetOf<(List<Entry>) -> Unit>()

    @Volatile
    private var lastTranscriptSeq: Long = 0L

    @Volatile
    private var lastLiveCaption: String = ""

    @Volatile
    var lastErrorText: String = ""
        private set

    fun addListener(listener: (List<Entry>) -> Unit) {
        val snap = synchronized(lock) {
            listeners.add(listener)
            entries.toList()
        }
        mainHandler.post {
            try {
                listener(snap)
            } catch (_: Throwable) {
            }
        }
    }

    fun removeListener(listener: (List<Entry>) -> Unit) {
        synchronized(lock) {
            listeners.remove(listener)
        }
    }

    fun snapshot(): List<Entry> = synchronized(lock) { entries.toList() }

    fun clear() {
        val snap = synchronized(lock) {
            lastLiveCaption = ""
            lastErrorText = ""
            if (entries.isEmpty()) return
            entries.clear()
            entries.toList()
        }
        dispatch(snap)
    }

    /**
     * Shows [rawText] as the single current message, replacing any previous entry.
     * When [replaceLastIfSameKind] is true and the current entry has the same kind,
     * the entry id is preserved while its revision bumps for streaming updates.
     */
    fun append(kind: Kind, rawText: String, isError: Boolean = (kind == Kind.ERROR), replaceLastIfSameKind: Boolean = false) {
        if (kind == Kind.HEARD) return
        val stripped = rawText.replace('\n', ' ').replace(Regex("\\s+"), " ").trim()
        // Strip stray spaces emitted between adjacent CJK characters (e.g. Gemini transcription).
        val text = stripped
            .replace(Regex("([\\u4e00-\\u9fff])\\s+([\\u4e00-\\u9fff])"), "$1$2")
            .replace(Regex("([\\u4e00-\\u9fff])\\s+([\\u4e00-\\u9fff])"), "$1$2")
            .trim()
        if (text.isEmpty()) return
        if (kind == Kind.REPLY && text.lowercase().replace(".", "").trim() == "let me check") return
        val effectiveError = isError || kind == Kind.ERROR
        val snap = synchronized(lock) {
            val last = entries.lastOrNull()
            if (last != null && last.kind == kind && last.isError == effectiveError && last.text == text) {
                return
            }
            if (effectiveError) {
                lastErrorText = text
            }
            val next = if (replaceLastIfSameKind && last != null && last.kind == kind && last.isError == effectiveError) {
                last.copy(text = text, revision = nextRevision.getAndIncrement())
            } else {
                Entry(
                    id = nextId.getAndIncrement(),
                    kind = kind,
                    text = text,
                    isError = effectiveError,
                    revision = nextRevision.getAndIncrement(),
                )
            }
            entries.clear()
            entries.addLast(next)
            entries.toList()
        }
        dispatch(snap)
    }

    /**
     * Kept as a no-op so callers cannot re-introduce user ASR / live-caption subtitles.
     */
    fun updateLiveCaption(rawCaption: String) {
        val text = rawCaption.replace('\n', ' ').replace(Regex("\\s+"), " ").trim()
        if (text.isEmpty() || text == lastLiveCaption) return
        lastLiveCaption = text
    }

    /**
     * Tracks finalized PTT transcript sequence numbers without emitting HEARD subtitles.
     */
    fun recordTranscriptSeq(seq: Long, rawText: String) {
        if (seq <= 0L) return
        val text = rawText.replace('\n', ' ').replace(Regex("\\s+"), " ").trim()
        if (text.isEmpty()) return
        synchronized(lock) {
            if (seq <= lastTranscriptSeq) return
            lastTranscriptSeq = seq
            lastLiveCaption = ""
        }
    }

    private fun dispatch(snapshot: List<Entry>) {
        val targets = synchronized(lock) { listeners.toList() }
        if (targets.isEmpty()) return
        mainHandler.post {
            for (cb in targets) {
                try {
                    cb(snapshot)
                } catch (_: Throwable) {
                }
            }
        }
    }
}
