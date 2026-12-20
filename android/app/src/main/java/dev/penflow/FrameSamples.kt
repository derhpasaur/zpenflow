package dev.penflow

import java.util.concurrent.ConcurrentHashMap

/**
 * HUD samples waiting for their frame to come out of the decoder.
 *
 * Keyed by the frame's presentation time in **microseconds**: that is what
 * MediaCodec carries through (`queueInputBuffer(..., ptsNs / 1000, ...)` in,
 * `BufferInfo.presentationTimeUs` out). The PC's `pts_ns` is the encoder's
 * sample time, a multiple of 100 ns, so keying by nanoseconds and looking up
 * `presentationTimeUs * 1000` matched only one frame in ten and the HUD
 * lost most of its samples.
 */
class FrameSamples<T>(
    private val maxAgeUs: Long = 1_000_000L,
    private val maxEntries: Int = 256,
) {
    init {
        require(maxAgeUs >= 0L) { "maxAgeUs must be non-negative: $maxAgeUs" }
        require(maxEntries > 0) { "maxEntries must be positive: $maxEntries" }
    }

    private val pending = ConcurrentHashMap<Long, T>()

    /** Record the sample for the frame with PC timestamp [ptsNs]; drops
     *  samples older than [maxAgeUs] (and any stale future-timestamp entries
     *  left over after a backward PTS reset) so the map stays bounded if the
     *  decoder never returns some frames. */
    fun put(ptsNs: Long, sample: T) {
        val us = ptsNs / 1000L
        val cutoff = if (us < Long.MIN_VALUE + maxAgeUs) Long.MIN_VALUE else us - maxAgeUs
        pending.keys.removeAll { it < cutoff || it > us }
        while (pending.size >= maxEntries) {
            val oldest = pending.keys.minOrNull() ?: break
            pending.remove(oldest)
        }
        pending[us] = sample
    }

    /** The sample for the decoded frame with [presentationTimeUs], if any. */
    fun take(presentationTimeUs: Long): T? = pending.remove(presentationTimeUs)

    /** Drop all pending samples (call on disconnect or mid-session stream restart). */
    fun clear() = pending.clear()

    val size: Int get() = pending.size
}
