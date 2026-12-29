package com.ufomaker.sayhand

import android.os.Handler
import android.os.Looper
import java.util.concurrent.atomic.AtomicLong

/**
 * Process-wide ring buffer holding live conversation subtitles (heard speech + model replies)
 * displayed by [SubtitleOverlay] without requiring the user to open or expand the app.
 */
object SubtitleStore {
    private const val MAX_ENTRIES = 40

    enum class Kind(val tag: String) {
        HEARD("听"),
        REPLY("答"),
        STATUS("态"),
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

    /**
     * Appends a new line (or updates the latest line when [replaceLastIfSameKind] is true,
     * keeping progress updates / streaming text compact).
     */
    fun append(kind: Kind, rawText: String, isError: Boolean = false, replaceLastIfSameKind: Boolean = false) {
        val text = rawText.replace('\n', ' ').replace(Regex("\\s+"), " ").trim()
        if (text.isEmpty()) return
        val snap = synchronized(lock) {
            val last = entries.lastOrNull()
            if (replaceLastIfSameKind && last != null && last.kind == kind && last.isError == isError) {
                entries.removeLast()
                entries.addLast(last.copy(text = text))
            } else if (last != null && last.kind == kind && last.isError == isError && last.text == text) {
                return
            } else {
                if (kind == Kind.HEARD) {
                    streamingHeardId = 0L
                }
                entries.addLast(Entry(id = nextId.getAndIncrement(), kind = kind, text = text, isError = isError))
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
