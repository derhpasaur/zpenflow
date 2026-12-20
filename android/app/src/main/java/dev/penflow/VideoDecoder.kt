package dev.penflow

import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.util.Log
import android.view.Surface
import java.nio.ByteBuffer
import java.util.ArrayDeque


/**
 * Async hardware decoder rendering directly into a Surface.
 *
 * **Setup philosophy:** start from the predecessor's exactly-working
 * configuration (KEY_OPERATING_RATE=Short.MAX_VALUE + KEY_PRIORITY=0 on
 * Qualcomm, vendor.qti-ext-dec-low-latency.enable=1,
 * vendor.qti-ext-dec-picture-order.enable=1, immediate
 * `releaseOutputBuffer(idx, true)` rendering) and apply vendor hints behind
 * strict codec-name gates plus a `configure()`/`start()` fallback ladder so
 * picky OEM firmware degrades gracefully without ever disturbing working
 * Qualcomm chips.
 *
 * **Configure fallback ladder:**
 *   1. [ConfigureProfile.FULL_LOW_LATENCY]: `KEY_LOW_LATENCY=1` (API 30+),
 *      `KEY_OPERATING_RATE=Short.MAX_VALUE`, `KEY_PRIORITY=0` (omitted on
 *      Adreno 620), and vendor-matched low-latency / boost keys (including
 *      Android 12+ `supportedVendorParameters` detection for MediaTek C2).
 *      Qualcomm succeeds here on attempt 1 with zero extra overhead.
 *   2. [ConfigureProfile.CAPPED_OPERATING_RATE]: relaxes `KEY_OPERATING_RATE`
 *      to the stream's `fps` and drops `KEY_PRIORITY=0` (rescues MediaTek and
 *      other C2 decoders that reject extreme operating rates) while keeping
 *      `KEY_LOW_LATENCY` and vendor keys.
 *   3. [ConfigureProfile.STANDARD_LOW_LATENCY]: standard Android 11+
 *      `KEY_LOW_LATENCY=1` only; drops vendor keys and operating-rate hints.
 *   4. [ConfigureProfile.BASE_COMPAT]: plain format (`csd-0`, frame rate,
 *      buffer size, BT.709 color metadata) as a last-resort fallback.
 *
 * Design.md §10.2 Adreno 620 SIGSEGV fix:
 *   The combination KEY_OPERATING_RATE=240 + KEY_PRIORITY=0 crashes
 *   Adreno 620 (Snapdragon 765G — Mi 10 lite 5G, Redmi K30i 5G), per
 *   moonlight-android's MediaCodecHelper.java:482. The dev rig (MovinkPad
 *   / Adreno 720, Snapdragon 8s Gen 3) is fine with the combo. We
 *   detect the affected chip via `Build.HARDWARE` and fall back to
 *   moonlight's Short.MAX_VALUE workaround on those devices only.
 *
 * Render strategy: simple `releaseOutputBuffer(idx, true)` per callback,
 * paired with a `Surface.setFrameRate(fps, FIXED_SOURCE)` hint to keep
 * the panel's VRR controller from downclocking during idle periods.
 *   We previously implemented design.md §10.6 MIN_LATENCY drain
 *   (newest-wins, drop the rest, post render at System.nanoTime()) but
 *   it caused a "ratchet" decoder degradation on the MovinkPad: dropping
 *   most buffers made SurfaceFlinger see few presented frames, the panel
 *   dropped to a low refresh rate, BufferQueue back-pressured the
 *   remaining renders, the codec callback handler stalled inside
 *   `releaseOutputBuffer`, and `decodedNs` (captured at callback entry)
 *   ratcheted up to 30-40 ms when idle with no recovery until user touch
 *   re-woke the panel. Immediate `releaseOutputBuffer(idx, true)` matches
 *   the measured 7-8 ms Qualcomm baseline and avoids BufferQueue
 *   back-pressure on VRR panels, while `setFrameRate` keeps the panel
 *   from idling in the first place.
 *
 * Vendor key `vendor.qti-ext-dec-picture-order.enable=1`:
 *   Disables HEVC reorder buffering on Qualcomm. Saves 5-10 ms of decode
 *   delay (moonlight finding). Strictly gated to Qualcomm decoders.
 *
 * **Still deferred** (need lifecycle plumbing): §10.4 hung-decoder watchdog,
 * §10.5 surface-destroyed handler.
 *
 * Codec mime is chosen at construct time from the handshake's
 * `HELLO_PC.codec`: `video/avc` or `video/hevc`. The csd-0 layout is
 * opaque to us — MediaCodec consumes whatever the PC encoder produced.
 */
class VideoDecoder(
    private val width: Int,
    private val height: Int,
    private val fps: Int,
    private val codecId: Byte,
    private val surface: Surface,
    private val csd0: ByteArray,
    /** Called from the codec callback thread for every emitted output frame.
     *  `presentationTimeUs` is the PC pts_ns / 1000 we passed to
     *  `queueInputBuffer`, so the caller can match it against its own
     *  pending samples without any FIFO assumption (see FrameSamples). */
    private val onDecoded: (presentationTimeUs: Long, decodedNs: Long) -> Unit = { _, _ -> },
    /** A frame was dropped (backlog overflow, or too big for the input
     *  buffer): ask the PC for a keyframe. Called from any thread. */
    private val onNeedKeyframe: () -> Unit = {},
    /** The codec failed. The decoder is unusable; the caller should end
     *  the session (reconnecting builds a fresh decoder, and a new
     *  session starts with a keyframe). Called on the codec thread. */
    private val onFatal: (reason: String) -> Unit = {},
) {

    private enum class OperatingRateMode { MAX, STREAM_FPS, NONE }

    private enum class ConfigureProfile(
        val useLowLatencyKey: Boolean,
        val operatingRateMode: OperatingRateMode,
        val usePriority: Boolean,
        val useVendorKeys: Boolean,
    ) {
        FULL_LOW_LATENCY(true, OperatingRateMode.MAX, true, true),
        CAPPED_OPERATING_RATE(true, OperatingRateMode.STREAM_FPS, false, true),
        STANDARD_LOW_LATENCY(true, OperatingRateMode.NONE, false, false),
        BASE_COMPAT(false, OperatingRateMode.NONE, false, false),
    }

    private val mime: String = mimeFor(codecId)
    // Use `MediaCodec.createDecoderByType` (platform default).
    //
    // We previously preferred the `.low_latency`-suffixed variant via
    // `createLowLatencyDecoder`, but that turned out to *increase*
    // per-frame decode latency on Snapdragon 8s Gen 3: the standard
    // c2.qti.{avc,hevc}.decoder reports `output_delay = 4` (small
    // internal pipeline), while the `.low_latency` variant reports
    // `output_delay = 24` regardless of the SPS we feed it (the
    // `.low_latency` variant trades a deeper output pipeline for
    // lower jitter — wrong trade for our zero-reorder, low-frame-
    // rate-variation workload). The combination of the encoder-side
    // SPS patcher (1-deep DPB declared in the bitstream) plus the
    // standard decoder gives the smallest measured per-frame
    // latency.
    //
    // `KEY_LOW_LATENCY = 1` plus the existing
    // `vendor.qti-ext-dec-low-latency.enable` vendor key still tell
    // the standard decoder to skip whatever output reordering it
    // would otherwise do.
    @Volatile
    private var codec: MediaCodec = MediaCodec.createDecoderByType(mime)

    /** Owning codec callbacks; elevated display priority reduces scheduling jitter. */
    private val codecThread = HandlerThread("video-codec", Process.THREAD_PRIORITY_DISPLAY).apply { start() }
    private val codecHandler = Handler(codecThread.looper)

    // Single mutex protecting both INPUT queues. Producer (network thread)
    // calls feed(); consumer (codec callback thread) calls onInputBufferAvailable.
    // Each pending data carries its caller-supplied PTS (PC pts_ns) so
    // MediaCodec sees a stable, unique presentationTimeUs per frame and the
    // network thread can match outputs back without FIFO assumptions.
    private val lock = Any()
    private val pending = DecoderInputQueue()
    private val parkedIndices = ArrayDeque<Int>()

    /** Configure and start the codec. On failure the codec and its thread
     *  are released before the exception propagates: hardware decoder
     *  instances are limited, and a leaked one per failed attempt can
     *  leave later sessions without a decoder. */
    fun start() {
        try {
            startCodec()
        } catch (t: Throwable) {
            stop()
            throw t
        }
    }

    private fun startCodec() {
        // codec.name reflects the actual decoder we got from
        // createDecoderByType — known before configure() so we can
        // branch the format flags correctly.
        val rawCodecName = codec.name
        val codecName = rawCodecName.lowercase()
        val isQualcomm = codecName.startsWith("omx.qcom.") ||
            codecName.startsWith("c2.qti.") ||
            codecName.startsWith("c2.qcom.")
        val isMediaTek = codecName.startsWith("omx.mtk.") || codecName.startsWith("c2.mtk.")
        val isExynos = codecName.startsWith("omx.exynos.") || codecName.startsWith("c2.exynos.")
        val isHisilicon = codecName.startsWith("omx.hisi.") || codecName.startsWith("c2.hisi.")
        val isRockchip = codecName.startsWith("omx.rk.") || codecName.startsWith("c2.rk.")
        val isAdreno620 = isAdreno620Hardware()

        // On Android 12+ (API 31+), inspect MediaTek's declared vendor
        // parameters before configuring so we enable C2 boost / low-latency
        // keys the firmware actually exposes (e.g.
        // `vendor.mtk.vdec.cpu.boost.mode.value`) without extra Binder calls
        // on Qualcomm or other SoCs.
        val mtkVendorParams: Map<String, String> =
            if (isMediaTek && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                runCatching {
                    codec.supportedVendorParameters.associateBy { it.lowercase() }
                }.getOrElse { emptyMap() }
            } else {
                emptyMap()
            }
        if (isMediaTek && mtkVendorParams.isNotEmpty()) {
            Log.i(TAG, "$rawCodecName declared vendor params: ${mtkVendorParams.values.joinToString(", ")}")
        }

        val callback = object : MediaCodec.Callback() {
            override fun onInputBufferAvailable(c: MediaCodec, index: Int) {
                if (c !== codec) return
                val frame = synchronized(lock) {
                    pending.poll() ?: run {
                        parkedIndices.addLast(index)
                        null
                    }
                }
                if (frame != null) {
                    feedBuffer(c, index, frame)
                }
            }

            override fun onOutputBufferAvailable(
                c: MediaCodec,
                index: Int,
                info: MediaCodec.BufferInfo
            ) {
                if (c !== codec) return
                val decodedNs = System.nanoTime()
                // MediaCodec round-trips the input PTS (pts_ns / 1000) as
                // info.presentationTimeUs; the caller matches its HUD sample
                // by it (see FrameSamples). Immediate render (`true`) keeps
                // Qualcomm on its validated 7-8 ms baseline and prevents
                // BufferQueue back-pressure if a VRR panel momentarily shifts.
                c.releaseOutputBuffer(index, true)
                onDecoded(info.presentationTimeUs, decodedNs)
            }

            override fun onError(c: MediaCodec, e: MediaCodec.CodecException) {
                if (c !== codec) return
                val what = "decoder error: code=${e.errorCode} diagnostic=${e.diagnosticInfo} " +
                    "recoverable=${e.isRecoverable} transient=${e.isTransient}"
                Log.e(TAG, what, e)
                // Previously only logged: the codec stopped producing
                // frames, the picture froze, and input piled up. A fresh
                // session (new codec, starts on a keyframe) is the one
                // recovery that works for every kind of codec error.
                onFatal(what)
            }

            override fun onOutputFormatChanged(c: MediaCodec, format: MediaFormat) {
                if (c !== codec) return
                Log.i(TAG, "decoder output format: $format")
            }
        }

        val ladder = buildList {
            add(ConfigureProfile.FULL_LOW_LATENCY)
            add(ConfigureProfile.CAPPED_OPERATING_RATE)
            // STANDARD_LOW_LATENCY only differs from BASE_COMPAT on API 30+.
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                add(ConfigureProfile.STANDARD_LOW_LATENCY)
            }
            add(ConfigureProfile.BASE_COMPAT)
        }

        var chosenProfile: ConfigureProfile? = null
        var chosenKeys: List<String> = emptyList()
        var lastError: Throwable? = null

        for ((idx, profile) in ladder.withIndex()) {
            val appliedKeys = mutableListOf<String>()
            val format = buildFormat(
                profile = profile,
                codecName = codecName,
                isQualcomm = isQualcomm,
                isMediaTek = isMediaTek,
                isExynos = isExynos,
                isHisilicon = isHisilicon,
                isRockchip = isRockchip,
                isAdreno620 = isAdreno620,
                mtkVendorParams = mtkVendorParams,
                appliedKeys = appliedKeys,
            )
            try {
                // setCallback must be called before configure() on each try
                // because reset() / codec recreation clears prior callbacks.
                codec.setCallback(callback, codecHandler)
                codec.configure(format, surface, null, 0)
                codec.start()
                chosenProfile = profile
                chosenKeys = appliedKeys
                break
            } catch (t: Throwable) {
                lastError = t
                val isLastAttempt = idx == ladder.lastIndex
                Log.w(
                    TAG,
                    "configure/start failed on profile=${profile.name} ($rawCodecName, " +
                        "keys=[${appliedKeys.joinToString(", ")}]): " +
                        "${t.javaClass.simpleName}: ${t.message}" +
                        if (isLastAttempt) "" else "; trying next fallback"
                )
                if (!isLastAttempt) {
                    resetOrRecreateCodec(rawCodecName)
                }
            }
        }

        if (chosenProfile == null) {
            throw lastError ?: IllegalStateException("failed to configure $rawCodecName")
        }

        // Tell SurfaceFlinger our intended source frame rate. Without this
        // hint MovinkPad's VRR / Adaptive Refresh Rate controller can drop
        // the panel to a low rate when the rest of the system looks idle —
        // which then back-pressures our render path (the BufferQueue fills
        // because consumer is slower than producer), the codec callback
        // handler gets stuck waiting on `releaseOutputBuffer`, and dec_us
        // ratchets up with no recovery until user touch wakes the panel.
        // FRAME_RATE_COMPATIBILITY_FIXED_SOURCE = "I want this exact rate;
        // pick the panel mode that doesn't drop frames against my source."
        // On API 31+ also pass CHANGE_FRAME_RATE_ALWAYS so the platform
        // commits to the requested rate even when the transition isn't
        // seamless — better than getting silently downclocked because the
        // panel's seamless modes don't include our target. (Android's
        // default, CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS, sometimes refuses the
        // change on MovinkPad's panel modes, which voids FIXED_SOURCE.)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                surface.setFrameRate(
                    fps.toFloat(),
                    Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE,
                    Surface.CHANGE_FRAME_RATE_ALWAYS,
                )
            } catch (t: Throwable) {
                Log.w(TAG, "Surface.setFrameRate($fps, ALWAYS) failed; panel VRR may downclock", t)
            }
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                surface.setFrameRate(fps.toFloat(), Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
            } catch (t: Throwable) {
                Log.w(TAG, "Surface.setFrameRate($fps) failed; panel VRR may downclock", t)
            }
        }

        Log.i(
            TAG,
            "started $mime decoder ${width}x${height}@${fps} on $codecName " +
                "(profile=${chosenProfile.name}, qualcomm=$isQualcomm, mtk=$isMediaTek, " +
                "exynos=$isExynos, adreno620=$isAdreno620, keys=[${chosenKeys.joinToString(", ")}])"
        )
    }

    private fun buildFormat(
        profile: ConfigureProfile,
        codecName: String,
        isQualcomm: Boolean,
        isMediaTek: Boolean,
        isExynos: Boolean,
        isHisilicon: Boolean,
        isRockchip: Boolean,
        isAdreno620: Boolean,
        mtkVendorParams: Map<String, String>,
        appliedKeys: MutableList<String>,
    ): MediaFormat = MediaFormat.createVideoFormat(mime, width, height).apply {
        fun putInt(key: String, value: Int) {
            setInteger(key, value)
            appliedKeys.add("$key=$value")
        }

        setByteBuffer("csd-0", ByteBuffer.wrap(csd0))
        setInteger(MediaFormat.KEY_FRAME_RATE, fps)
        // Input buffer size. Left to the codec, it can be smaller than
        // an IDR frame of a detailed desktop at high bitrate; the copy
        // into the buffer then threw on the codec thread and took the
        // app down. One byte per pixel is far above any real access
        // unit at our bitrates; oversized frames are still handled in
        // feedBuffer.
        setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, maxOf(width * height, 2 * 1024 * 1024))

        // Colour metadata. The PC encoder writes BT.709 full-range NV12
        // (capture is sRGB scan-out, ColorConverter targets
        // YCBCR_FULL_G22_LEFT_P709, MF input type carries
        // MFNominalRange_0_255). Without telling MediaCodec this
        // explicitly, some implementations and SurfaceFlinger fall back
        // to the AVC/HEVC default of "limited range BT.709", clamping
        // 16->0 and 235->255 with full clipping above 235 — visible as
        // blown-out highlights on greyscale ramps (issue #1). Mirrors
        // Moonlight's MediaCodecDecoderRenderer.createBaseMediaFormat.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_FULL)
            setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
            setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
        }

        if (profile.useLowLatencyKey && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            putInt(MediaFormat.KEY_LOW_LATENCY, 1)
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            when (profile.operatingRateMode) {
                OperatingRateMode.MAX -> {
                    // `Short.MAX_VALUE` (32767) is moonlight's value for
                    // "as fast as physically possible". Adreno's c2.qti
                    // codec service interprets this as a hard hint to
                    // hold the decoder block at peak clock — saves 1-3 ms
                    // of decode tail vs. the predecessor's 240 hint
                    // (which Qualcomm's DVFS treated as "I'll match real
                    // demand" and slowly downclocked between frames).
                    // Validated working on Adreno 720 (Snapdragon 8s Gen
                    // 3 — the dev rig); Adreno 620 skips KEY_PRIORITY below
                    // to dodge a SIGSEGV from the combo.
                    putInt(MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE.toInt())
                }
                OperatingRateMode.STREAM_FPS -> {
                    putInt(MediaFormat.KEY_OPERATING_RATE, fps)
                }
                OperatingRateMode.NONE -> Unit
            }
            if (profile.usePriority && !isAdreno620) {
                // §10.2: KEY_OPERATING_RATE + KEY_PRIORITY=0 SIGSEGVs
                // Adreno 620 (Snapdragon 765G), so omit KEY_PRIORITY there.
                putInt(MediaFormat.KEY_PRIORITY, 0)
            }
        }

        if (profile.useVendorKeys && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (isQualcomm) {
                // Qualcomm-private low-latency pipeline switch.
                putInt("vendor.qti-ext-dec-low-latency.enable", 1)
                // Disables HEVC reorder buffering — saves 5-10 ms per frame.
                putInt("vendor.qti-ext-dec-picture-order.enable", 1)
            } else if (isMediaTek) {
                applyMediaTekVendorKeys(codecName, mtkVendorParams, ::putInt)
            } else if (isExynos) {
                // Samsung Exynos RTC low-latency decode mode.
                putInt("vendor.rtc-ext-dec-low-latency.enable", 1)
            } else if (isHisilicon) {
                // Huawei HiSilicon / Kirin low-latency scene hints.
                putInt("vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req", 1)
                putInt("vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-rdy", -1)
            } else if (isRockchip) {
                // Rockchip low-latency decoder mode.
                putInt("vendor.rk.ext.dec-low-latency.enable", 1)
            }
        }
    }

    private fun applyMediaTekVendorKeys(
        codecName: String,
        mtkVendorParams: Map<String, String>,
        putInt: (String, Int) -> Unit,
    ) {
        fun isDeclaredInt(lowerKey: String): String? {
            val exact = mtkVendorParams[lowerKey] ?: return null
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                val isInt = runCatching {
                    codec.getParameterDescriptor(exact)?.type == MediaFormat.TYPE_INTEGER
                }.getOrDefault(false)
                if (!isInt) return null
            }
            return exact
        }

        // Android 12+ MediaTek C2 CPU/VDEC boost hints (only sent when the
        // codec explicitly declares them in supportedVendorParameters).
        val boostValueKey = isDeclaredInt("vendor.mtk.vdec.cpu.boost.mode.value")
        val boostKey = if (boostValueKey == null) isDeclaredInt("vendor.mtk.vdec.cpu.boost.mode") else null
        if (boostValueKey != null) {
            putInt(boostValueKey, 1)
        } else if (boostKey != null) {
            putInt(boostKey, 1)
        }

        // MediaTek C2 low-latency and seek-keyframe hints (accepted by name on
        // Dimensity / Helio builds; if rejected, the fallback ladder drops them).
        val lowLatencyKey = isDeclaredInt("vendor.low-latency.enable") ?: "vendor.low-latency.enable"
        putInt(lowLatencyKey, 1)

        val waitKfKey = isDeclaredInt("vendor.mtk.ext.vdec.wait.keyframe.for.seek")
            ?: "vendor.mtk.ext.vdec.wait.keyframe.for.seek"
        putInt(waitKfKey, 0)

        // Legacy `vdec-lowlatency` works on OMX.MTK decoders, but C2 decoders
        // typically ignore it with log spam unless explicitly declared.
        val legacyKey = isDeclaredInt("vdec-lowlatency")
        if (legacyKey != null) {
            putInt(legacyKey, 1)
        } else if (codecName.startsWith("omx.mtk.") || Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            putInt("vdec-lowlatency", 1)
        }
    }

    private fun resetOrRecreateCodec(preferredName: String) {
        try {
            codec.reset()
            return
        } catch (t: Throwable) {
            Log.w(TAG, "codec.reset() failed on $preferredName (${t.message}); recreating")
        }
        try {
            codec.release()
        } catch (_: Throwable) {
        }
        codec = try {
            MediaCodec.createByCodecName(preferredName)
        } catch (_: Throwable) {
            MediaCodec.createDecoderByType(mime)
        }
    }

    /** Submit a coded video access unit (Annex-B framed). `framePtsNs` is the
     *  server-stamped PC pts_ns; we pass it through MediaCodec as the input
     *  buffer's `presentationTimeUs` (truncated to microseconds) so the
     *  network thread can match outputs back by PTS instead of FIFO order.
     *  `isKeyframe` propagates the server-side FRAME_FLAG_KEYFRAME so that
     *  IDR access units carry MediaCodec's BUFFER_FLAG_KEY_FRAME, hinting
     *  to the codec that it can drop any cached reference state and re-anchor. */
    fun feed(framePtsNs: Long, coded: ByteArray, isKeyframe: Boolean = false) {
        var requestKeyframe = false
        var toFeed: Pair<Int, DecoderInputQueue.Frame>? = null
        synchronized(lock) {
            // Every frame goes through the queue, so its rules (drop while
            // waiting for a keyframe) apply even when a buffer is free.
            val offer = pending.offer(DecoderInputQueue.Frame(framePtsNs, coded, isKeyframe))
            if (offer == DecoderInputQueue.Offer.DROPPED_REQUEST_KEYFRAME) {
                Log.w(TAG, "decoder backlog full; dropping frames until a keyframe")
                requestKeyframe = true
            }
            if (parkedIndices.isNotEmpty()) {
                pending.poll()?.let { toFeed = parkedIndices.removeFirst() to it }
            }
        }
        if (requestKeyframe) onNeedKeyframe()
        toFeed?.let { (index, frame) -> feedBuffer(codec, index, frame) }
    }

    private fun feedBuffer(c: MediaCodec, index: Int, frame: DecoderInputQueue.Frame) {
        val buf = c.getInputBuffer(index) ?: return
        buf.clear()
        if (frame.data.size > buf.capacity()) {
            // Used to throw BufferOverflowException on the codec thread,
            // which killed the app. Hand the buffer back empty, drop the
            // frame, and resynchronise on a keyframe.
            Log.w(TAG, "frame of ${frame.data.size} bytes exceeds input buffer (${buf.capacity()}); dropped")
            c.queueInputBuffer(index, 0, 0, frame.ptsNs / 1000, 0)
            val request = synchronized(lock) { pending.needKeyframe() }
            if (request) onNeedKeyframe()
            return
        }
        buf.put(frame.data)
        val flags = if (frame.isKeyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
        c.queueInputBuffer(index, 0, frame.data.size, frame.ptsNs / 1000, flags)
    }

    fun stop() {
        val c = codec
        try {
            c.stop()
        } catch (_: IllegalStateException) {
        }
        try {
            c.release()
        } catch (_: Throwable) {
        }
        codecThread.quitSafely()
    }

    companion object {
        private const val TAG = "VideoDecoder"

        fun mimeFor(codec: Byte): String = when (codec) {
            Protocol.CODEC_H264 -> "video/avc"
            Protocol.CODEC_HEVC -> "video/hevc"
            else -> throw IllegalArgumentException("unknown codec id: $codec")
        }

        /**
         * Identify Adreno 620 chips (Snapdragon 765G — Xiaomi Mi 10 lite
         * 5G, Redmi K30i 5G, etc.) where KEY_OPERATING_RATE=240 +
         * KEY_PRIORITY=0 SIGSEGVs the decoder. moonlight-android's
         * MediaCodecHelper.java enumerates the same set via Build.HARDWARE
         * being "lito" (Snapdragon 765G's hardware identifier).
         *
         * False negatives are safer than false positives: a missed
         * detection means we use the same combo predecessor uses today,
         * which works on every other Adreno we've tested.
         */
        private fun isAdreno620Hardware(): Boolean {
            val hw = Build.HARDWARE.lowercase()
            // "lito" = Snapdragon 765G platform = Adreno 620.
            return hw == "lito"
        }
    }
}
