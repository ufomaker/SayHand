package com.ufomaker.sayhand

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.util.Log
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

/**
 * Streaming 24 kHz mono float32 PCM output player for MiniCPM-o 5.5 full-duplex voice replies.
 * Uses a dedicated daemon writer thread so WebSocket / JNI callbacks never block, and supports
 * immediate [flush] on user barge-in interruption.
 */
object MiniCpmAudioPlayer {
    private const val TAG = "MiniCpmAudioPlayer"
    private const val DEFAULT_SAMPLE_RATE = 24000
    private const val MAX_QUEUED_CHUNKS = 80

    private val lock = Any()
    private val queue = LinkedBlockingQueue<FloatArray>(MAX_QUEUED_CHUNKS)
    private val running = AtomicBoolean(false)

    @Volatile
    private var track: AudioTrack? = null
    @Volatile
    private var activeRate: Int = DEFAULT_SAMPLE_RATE
    @Volatile
    private var writerThread: Thread? = null

    fun ensureStarted(sampleRate: Int = DEFAULT_SAMPLE_RATE) {
        val targetRate = if (sampleRate in 8000..48000) sampleRate else DEFAULT_SAMPLE_RATE
        synchronized(lock) {
            if (running.get() && track != null && activeRate == targetRate) {
                return
            }
            stopLocked()
            val minBuf = AudioTrack.getMinBufferSize(
                targetRate,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_FLOAT,
            ).coerceAtLeast(targetRate * 4 / 5) // >= 200ms float32 buffer
            val attrs = AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_ASSISTANT)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build()
            val fmt = AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_FLOAT)
                .setSampleRate(targetRate)
                .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                .build()
            try {
                val at = AudioTrack.Builder()
                    .setAudioAttributes(attrs)
                    .setAudioFormat(fmt)
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .setBufferSizeInBytes(minBuf)
                    .build()
                at.play()
                track = at
                activeRate = targetRate
                running.set(true)
                writerThread = thread(name = "MiniCpmAudioOut", isDaemon = true) {
                    while (running.get()) {
                        try {
                            val chunk = queue.take()
                            val current = track ?: continue
                            if (current.playState == AudioTrack.PLAYSTATE_PLAYING && chunk.isNotEmpty()) {
                                current.write(chunk, 0, chunk.size, AudioTrack.WRITE_BLOCKING)
                            }
                        } catch (_: InterruptedException) {
                            break
                        } catch (t: Throwable) {
                            Log.w(TAG, "AudioTrack write error: ${t.javaClass.simpleName}: ${t.message}")
                        }
                    }
                }
            } catch (t: Throwable) {
                Log.w(TAG, "AudioTrack init failed: ${t.javaClass.simpleName}: ${t.message}")
                track = null
                running.set(false)
            }
        }
    }

    /** Enqueues raw 24 kHz mono float32 PCM samples (called by Rust polling or JNI). */
    fun enqueue(samples: FloatArray, sampleRate: Int = DEFAULT_SAMPLE_RATE) {
        if (samples.isEmpty()) return
        ensureStarted(sampleRate)
        if (!running.get()) return
        while (!queue.offer(samples)) {
            queue.poll()
        }
    }

    /** Immediately drops queued audio and flushes the hardware AudioTrack (barge-in / stop). */
    fun flush() {
        synchronized(lock) {
            queue.clear()
            val at = track ?: return
            try {
                at.pause()
                at.flush()
                if (running.get()) {
                    at.play()
                }
            } catch (_: Throwable) {
            }
        }
    }

    fun release() {
        synchronized(lock) {
            stopLocked()
        }
    }

    private fun stopLocked() {
        running.set(false)
        queue.clear()
        writerThread?.interrupt()
        writerThread = null
        track?.let {
            try {
                it.pause()
                it.flush()
                it.stop()
                it.release()
            } catch (_: Throwable) {
            }
        }
        track = null
    }
}
