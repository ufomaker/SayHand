package com.ufomaker.sayhand

import android.os.Handler
import android.os.Looper
import java.util.concurrent.atomic.AtomicLong

/**
 * Process-wide ring buffer holding ONLY user-facing conversation subtitles:
 * - [Kind.HEARD]: what the user spoke or typed.
 * - [Kind.REPLY]: model reply or concise completion summary.
 * - [Kind.CONFIRM]: confirmation prompt when user action is required.
 * - [Kind.ERROR]: real errors/timeouts that need attention.
 *
 * Low-level execution steps (tap, swipe, input, wait, annotate) intentionally stay out
 * of this store so the screen stays quiet and unobstructed.
 */
object SubtitleStore {
    private const val MAX_ENTRIES = 24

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
    )

    private val mainHandler = Handler(Looper.getMainLooper())
    private val lock = Any()
    private val entries = ArrayDeque<Entry>(MAX_ENTRIES)
    private val nextId = AtomicLong(1L)
    private val listeners = mutableSetOf<(List<Entry>) -> Unit>()

    @Volatile
    private var lastTranscriptSeq: Long = 0L

    @Volatile
    private var lastLiveCaption: String = ""

    @Volatile
    private var streamingHeardId: Long = 0L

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
            if (entries.isEmpty()) return
            entries.clear()
            streamingHeardId = 0L
            lastLiveCaption = ""
            entries.toList()
        }
        dispatch(snap)
    }

    /**
     * Appends a new line (or updates the latest line when [replaceLastIfSameKind] is true,
     * keeping streaming replies compact).
     */
    fun append(kind: Kind, rawText: String, isError: Boolean = (kind == Kind.ERROR), replaceLastIfSameKind: Boolean = false) {
        val text = rawText.replace('\n', ' ').replace(Regex("\\s+"), " ").trim()
        if (text.isEmpty()) return
        val effectiveError = isError || kind == Kind.ERROR
        val snap = synchronized(lock) {
            val last = entries.lastOrNull()
            if (replaceLastIfSameKind && last != null && last.kind == kind && last.isError == effectiveError) {
                entries.removeLast()
                entries.addLast(last.copy(text = text))
            } else if (last != null && last.kind == kind && last.isError == effectiveError && last.text == text) {
                return
            } else {
                if (kind == Kind.HEARD) {
                    streamingHeardId = 0L
                }
                if (effectiveError) {
                    lastErrorText = text
                }
                entries.addLast(Entry(id = nextId.getAndIncrement(), kind = kind, text = text, isError = effectiveError))
                while (entries.size > MAX_ENTRIES) {
                    entries.removeFirst()
                }
            }
            entries.toList()
        }
        dispatch(snap)
    }

    /**
     * Updates the current open-mic streaming caption in place so partial ASR deltas scroll cleanly.
     */
    fun updateLiveCaption(rawCaption: String) {
        val text = rawCaption.replace('\n', ' ').replace(Regex("\\s+"), " ").trim()
        if (text.isEmpty() || text == lastLiveCaption) return
        lastLiveCaption = text
        val snap = synchronized(lock) {
            val idx = if (streamingHeardId != 0L) entries.indexOfLast { it.id == streamingHeardId } else -1
            if (idx >= 0) {
                val old = entries[idx]
                entries[idx] = old.copy(text = text)
            } else {
                val id = nextId.getAndIncrement()
                streamingHeardId = id
                entries.addLast(Entry(id = id, kind = Kind.HEARD, text = text))
                while (entries.size > MAX_ENTRIES) {
                    entries.removeFirst()
                }
            }
            entries.toList()
        }
        dispatch(snap)
    }

    /**
     * Records a finalized PTT transcript once per unique [seq].
     */
    fun recordTranscriptSeq(seq: Long, rawText: String) {
        if (seq <= 0L) return
        val text = rawText.replace('\n', ' ').replace(Regex("\\s+"), " ").trim()
        if (text.isEmpty()) return
        synchronized(lock) {
            if (seq <= lastTranscriptSeq) return
            lastTranscriptSeq = seq
            lastLiveCaption = ""
            streamingHeardId = 0L
        }
        append(Kind.HEARD, text)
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
