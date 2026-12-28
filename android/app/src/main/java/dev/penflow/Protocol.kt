package dev.penflow

import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Binary wire protocol — see protocol/PROTOCOL.md.
 *
 * All multi-byte values are big-endian.
 */
object Protocol {

    // PC -> Android
    const val MSG_HELLO_PC: Byte = 0x01
    const val MSG_VIDEO_CONFIG: Byte = 0x02
    const val MSG_VIDEO_FRAME: Byte = 0x03
    const val MSG_BRUSH_HINT: Byte = 0x04
    const val MSG_TELEMETRY: Byte = 0x05
    const val MSG_TIME_SYNC_RESP: Byte = 0x06
    const val MSG_CLIENT_CONFIG: Byte = 0x07
    const val MSG_PC_GOODBYE: Byte = 0x7F

    // Bits in CLIENT_CONFIG.flags
    const val CLIENT_CFG_FLAG_HUD = 1 shl 0
    /** Screen-off mode: no VIDEO_CONFIG/VIDEO_FRAME will arrive. Drop the
     *  decoder and hide the rendering surface. Pen + touch still flow. */
    const val CLIENT_CFG_FLAG_SCREEN_OFF = 1 shl 1

    // Android -> PC
    const val MSG_HELLO_ANDROID: Byte = 0x81.toByte()
    const val MSG_PEN_EVENT: Byte = 0x82.toByte()
    const val MSG_TOUCH_EVENT: Byte = 0x83.toByte()
    const val MSG_TIME_SYNC_REQ: Byte = 0x84.toByte()
    /** Ask the PC for a keyframe (empty payload). Every PC version handles it. */
    const val MSG_REQUEST_IDR: Byte = 0x85.toByte()
    const val MSG_ANDROID_GOODBYE: Byte = 0xFF.toByte()

    // Codec ids in HELLO_PC.codec
    const val CODEC_H264: Byte = 1
    const val CODEC_HEVC: Byte = 2
    const val CODEC_AV1: Byte = 3

    // Frame flags in MSG_VIDEO_FRAME.flags
    const val FRAME_FLAG_KEYFRAME = 0x01
    const val FRAME_FLAG_EXTENDED = 0x80

    // codec_caps bitmask in HELLO_ANDROID
    const val CODEC_CAPS_H264 = 1 shl 0
    const val CODEC_CAPS_HEVC = 1 shl 1
    const val CODEC_CAPS_AV1 = 1 shl 2

    /** One message, header included, ready to write. */
    fun frame(type: Byte, payload: ByteArray): ByteArray {
        val buf = ByteBuffer.allocate(5 + payload.size).order(ByteOrder.BIG_ENDIAN)
        buf.put(type)
        buf.putInt(payload.size)
        buf.put(payload)
        return buf.array()
    }

    /** Send one message in a single write (the socket is unbuffered, so
     *  header and payload written apart were separate packets). */
    fun sendMsg(out: DataOutputStream, type: Byte, payload: ByteArray) {
        out.write(frame(type, payload))
        out.flush()
    }

    const val MAX_MSG_LENGTH = 64 * 1024 * 1024
    const val PEN_EVENT_PAYLOAD_SIZE = 31
    const val PEN_EVENT_FRAME_SIZE = 5 + PEN_EVENT_PAYLOAD_SIZE

    /** Reusable scratch buffer for non-video messages so control packets
     *  don't allocate a fresh ByteArray on every read. */
    class PacketBuffer(initialCapacity: Int = 4096) {
        var type: Byte = 0
            internal set
        var length: Int = 0
            internal set
        var data: ByteArray = ByteArray(initialCapacity)
            internal set

        fun ensureCapacity(minSize: Int) {
            require(minSize in 0..MAX_MSG_LENGTH) { "invalid buffer size: $minSize" }
            if (data.size >= minSize) return
            var next = data.size.coerceAtLeast(1024)
            while (next < minSize) {
                next = minOf(next.toLong() * 2L, MAX_MSG_LENGTH.toLong()).toInt()
            }
            data = ByteArray(next)
        }

        /** Reclaim an oversized scratch buffer after a large control packet. */
        fun trimIfOversized(maxRetained: Int = 65_536) {
            if (data.size > maxRetained && length <= maxRetained) {
                val shrunk = ByteArray(maxRetained)
                if (length > 0) System.arraycopy(data, 0, shrunk, 0, length)
                data = shrunk
            }
        }
    }

    /** Reads only the 5-byte message framing header `(type, length)`. */
    fun readMsgHeader(input: DataInputStream): Pair<Byte, Int> {
        val type = input.readByte()
        val len = input.readInt()
        require(len in 0..MAX_MSG_LENGTH) { "absurd message length: $len" }
        return type to len
    }

    /** Reads [len] payload bytes into [out] without reallocating when it fits. */
    fun readPayloadInto(input: DataInputStream, type: Byte, len: Int, out: PacketBuffer): PacketBuffer {
        require(len in 0..MAX_MSG_LENGTH) { "absurd message length: $len" }
        out.type = type
        out.length = len
        out.ensureCapacity(len)
        if (len > 0) {
            input.readFully(out.data, 0, len)
        }
        if (out.data.size > 1024 * 1024 && len <= 65_536) out.trimIfOversized()
        return out
    }

    /** Skips exactly [len] bytes from [input] (e.g. when dropping video frames
     *  while the display surface is absent) without allocating a payload array. */
    fun skipFully(input: DataInputStream, len: Int) {
        var remaining = len
        while (remaining > 0) {
            val skipped = input.skipBytes(remaining)
            if (skipped > 0) {
                remaining -= skipped
            } else {
                // `skipBytes` returned 0; advance one byte to detect EOF cleanly.
                input.readByte()
                remaining -= 1
            }
        }
    }

    /** Reads a MSG_VIDEO_FRAME payload directly off the stream: parses the
     *  9-byte or 17-byte header inline and allocates the coded access-unit
     *  ByteArray exactly once (eliminating the previous double-alloc + memcpy). */
    fun readVideoFrame(input: DataInputStream, len: Int): VideoFrameHeader {
        if (len < 9) {
            if (len > 0) skipFully(input, len)
            throw IllegalArgumentException("frame payload too short: $len")
        }
        val pts = input.readLong()
        val flags = input.readUnsignedByte()
        return if (flags and FRAME_FLAG_EXTENDED != 0) {
            if (len < 17) {
                skipFully(input, len - 9)
                throw IllegalArgumentException("extended header truncated: $len")
            }
            val capture = input.readInt()
            val encode = input.readInt()
            val data = ByteArray(len - 17)
            input.readFully(data)
            VideoFrameHeader(pts, flags, capture, encode, data)
        } else {
            val data = ByteArray(len - 9)
            input.readFully(data)
            VideoFrameHeader(pts, flags, null, null, data)
        }
    }

    fun recvMsg(input: DataInputStream): Pair<Byte, ByteArray> {
        val (type, len) = readMsgHeader(input)
        val payload = ByteArray(len)
        input.readFully(payload)
        return type to payload
    }

    /** Encodes the HELLO_ANDROID payload reporting device capabilities. */
    fun encodeHelloAndroid(
        protocolVersion: Int,
        displayWidth: Int,
        displayHeight: Int,
        penMaxPressure: Int,
        penTiltMinDeg: Int,
        penTiltMaxDeg: Int,
        penButtonsCount: Int,
        codecCaps: Int,
        topInsetPx: Int = 0,
    ): ByteArray {
        val buf = ByteBuffer.allocate(15).order(ByteOrder.BIG_ENDIAN)
        buf.put(protocolVersion.toByte())
        buf.putShort(displayWidth.toShort())
        buf.putShort(displayHeight.toShort())
        buf.putShort(penMaxPressure.toShort())
        buf.putShort(penTiltMinDeg.toShort())
        buf.putShort(penTiltMaxDeg.toShort())
        buf.put(penButtonsCount.toByte())
        buf.put(codecCaps.toByte())
        buf.putShort(topInsetPx.coerceIn(0, 0xFFFF).toShort())
        return buf.array()
    }

    /** Parses the HELLO_PC payload sent by the PC server. */
    data class HelloPc(
        val protocolVersion: Int,
        val width: Int,
        val height: Int,
        val codec: Byte,
        val bitrate: Int,
        val fps: Int,
        val cropRight: Int = 0,
        val cropBottom: Int = 0,
    ) {
        val activeWidth: Int get() = (width - cropRight).coerceAtLeast(1)
        val activeHeight: Int get() = (height - cropBottom).coerceAtLeast(1)
    }

    /** Lenient on trailing bytes (`>= 11`) for forward compatibility; rejects
     *  truncated payloads, unknown codecs, and zero dimensions/fps. */
    fun decodeHelloPc(payload: ByteArray, length: Int = payload.size): HelloPc {
        require(length in 11..payload.size) {
            "HELLO_PC length $length invalid (expected 11..${payload.size})"
        }
        val buf = ByteBuffer.wrap(payload, 0, length).order(ByteOrder.BIG_ENDIAN)
        val protocolVersion = buf.get().toInt() and 0xFF
        val width = buf.short.toInt() and 0xFFFF
        val height = buf.short.toInt() and 0xFFFF
        val codec = buf.get()
        val bitrate = buf.int
        val fps = buf.get().toInt() and 0xFF
        val cropRight: Int
        val cropBottom: Int
        if (buf.remaining() >= 2) {
            cropRight = buf.get().toInt() and 0xFF
            cropBottom = buf.get().toInt() and 0xFF
        } else {
            cropRight = 0
            cropBottom = 0
        }
        require(width > 0 && height > 0) { "HELLO_PC invalid dimensions: ${width}x${height}" }
        require(cropRight < width && cropBottom < height) {
            "HELLO_PC invalid crop: ${cropRight}x${cropBottom} for ${width}x${height}"
        }
        require(fps > 0) { "HELLO_PC invalid fps: $fps" }
        require(codec == CODEC_H264 || codec == CODEC_HEVC || codec == CODEC_AV1) {
            "HELLO_PC unknown codec: $codec"
        }
        return HelloPc(
            protocolVersion = protocolVersion,
            width = width,
            height = height,
            codec = codec,
            bitrate = bitrate,
            fps = fps,
            cropRight = cropRight,
            cropBottom = cropBottom,
        )
    }

    /** Decoded MSG_CLIENT_CONFIG payload (server-issued client preferences). */
    data class ClientConfig(val flags: Int) {
        val hudEnabled: Boolean get() = (flags and CLIENT_CFG_FLAG_HUD) != 0
        val screenOff: Boolean get() = (flags and CLIENT_CFG_FLAG_SCREEN_OFF) != 0
    }

    /** Lenient: accepts any payload >= 4 bytes; ignores trailing bytes so a
     *  newer server with extra fields keeps talking to this client. */
    fun decodeClientConfig(payload: ByteArray, length: Int = payload.size): ClientConfig {
        require(length in 4..payload.size) {
            "CLIENT_CONFIG length $length invalid (expected 4..${payload.size})"
        }
        val buf = ByteBuffer.wrap(payload, 0, 4).order(ByteOrder.BIG_ENDIAN)
        return ClientConfig(flags = buf.int)
    }

    /** Decoded MSG_VIDEO_FRAME header + coded payload. */
    data class VideoFrameHeader(
        val ptsNs: Long,
        val flags: Int,
        val captureUs: Int?,   // null when extended bit not set
        val encodeUs: Int?,
        val coded: ByteArray,
    ) {
        override fun equals(other: Any?): Boolean {
            if (this === other) return true
            if (other !is VideoFrameHeader) return false
            return ptsNs == other.ptsNs &&
                flags == other.flags &&
                captureUs == other.captureUs &&
                encodeUs == other.encodeUs &&
                coded.contentEquals(other.coded)
        }

        override fun hashCode(): Int {
            var result = ptsNs.hashCode()
            result = 31 * result + flags
            result = 31 * result + (captureUs ?: 0)
            result = 31 * result + (encodeUs ?: 0)
            result = 31 * result + coded.contentHashCode()
            return result
        }
    }

    fun decodeVideoFrame(payload: ByteArray): VideoFrameHeader {
        require(payload.size >= 9) { "frame payload too short: ${payload.size}" }
        val buf = ByteBuffer.wrap(payload).order(ByteOrder.BIG_ENDIAN)
        val pts = buf.long
        val flags = buf.get().toInt() and 0xFF
        return if (flags and FRAME_FLAG_EXTENDED != 0) {
            require(payload.size >= 17) { "extended header truncated: ${payload.size}" }
            val capture = buf.int
            val encode = buf.int
            val data = ByteArray(payload.size - 17)
            buf.get(data)
            VideoFrameHeader(pts, flags, capture, encode, data)
        } else {
            val data = ByteArray(payload.size - 9)
            buf.get(data)
            VideoFrameHeader(pts, flags, null, null, data)
        }
    }

    /** Encodes a PEN_EVENT payload. */
    fun encodePenEvent(
        tsNs: Long,
        phase: Int,
        x: Float,
        y: Float,
        pressure: Float,
        tiltX: Float,
        tiltY: Float,
        buttonsBitmask: Int,
        tool: Int
    ): ByteArray {
        // 8 + 1 + 4*5 + 1 + 1 = 31 bytes
        val buf = ByteBuffer.allocate(PEN_EVENT_PAYLOAD_SIZE).order(ByteOrder.BIG_ENDIAN)
        buf.putLong(tsNs)
        buf.put(phase.toByte())
        buf.putFloat(x)
        buf.putFloat(y)
        buf.putFloat(pressure)
        buf.putFloat(tiltX)
        buf.putFloat(tiltY)
        buf.put(buttonsBitmask.toByte())
        buf.put(tool.toByte())
        return buf.array()
    }

    /** Appends one framed MSG_PEN_EVENT (5-byte header + 31-byte payload = 36 bytes)
     *  directly into a reusable big-endian [ByteBuffer], with zero heap allocations. */
    fun writePenEventFrame(
        buf: ByteBuffer,
        tsNs: Long,
        phase: Int,
        x: Float,
        y: Float,
        pressure: Float,
        tiltX: Float,
        tiltY: Float,
        buttonsBitmask: Int,
        tool: Int,
    ) {
        require(buf.order() == ByteOrder.BIG_ENDIAN) {
            "pen event buffer must be BIG_ENDIAN"
        }
        require(buf.remaining() >= PEN_EVENT_FRAME_SIZE) {
            "pen event buffer remaining ${buf.remaining()} < $PEN_EVENT_FRAME_SIZE"
        }
        buf.put(MSG_PEN_EVENT)
        buf.putInt(PEN_EVENT_PAYLOAD_SIZE)
        buf.putLong(tsNs)
        buf.put(phase.toByte())
        buf.putFloat(x)
        buf.putFloat(y)
        buf.putFloat(pressure)
        buf.putFloat(tiltX)
        buf.putFloat(tiltY)
        buf.put(buttonsBitmask.toByte())
        buf.put(tool.toByte())
    }

    /** MSG_TELEMETRY payload from the server (Phase 0+). */
    data class Telemetry(
        val frames: Int,
        val dropped: Int,
        val captureUsAvg: Int,
        val encodeUsAvg: Int,
        val encodeUsP99: Int,
        val queueDepth: Int,
    )

    fun decodeTelemetry(payload: ByteArray, length: Int = payload.size): Telemetry {
        require(length == 21 && payload.size >= 21) {
            "TELEMETRY length $length != 21 (payload=${payload.size})"
        }
        val buf = ByteBuffer.wrap(payload, 0, length).order(ByteOrder.BIG_ENDIAN)
        return Telemetry(
            frames = buf.int,
            dropped = buf.int,
            captureUsAvg = buf.int,
            encodeUsAvg = buf.int,
            encodeUsP99 = buf.int,
            queueDepth = buf.get().toInt() and 0xFF,
        )
    }

    /** MSG_TIME_SYNC_REQ payload: u64 android nanoTime() at send. */
    fun encodeTimeSyncReq(androidT1Ns: Long): ByteArray =
        ByteBuffer.allocate(8).order(ByteOrder.BIG_ENDIAN).putLong(androidT1Ns).array()

    /** MSG_TIME_SYNC_RESP payload: echoed t1 + PC monotonic_ns at recv (t2) and send (t3). */
    data class TimeSyncResp(val androidT1Ns: Long, val pcT2Ns: Long, val pcT3Ns: Long)

    fun decodeTimeSyncResp(payload: ByteArray, length: Int = payload.size): TimeSyncResp {
        require(length == 24 && payload.size >= 24) {
            "TIME_SYNC_RESP length $length != 24 (payload=${payload.size})"
        }
        val buf = ByteBuffer.wrap(payload, 0, length).order(ByteOrder.BIG_ENDIAN)
        return TimeSyncResp(buf.long, buf.long, buf.long)
    }

    /** One contact in a multi-finger touch snapshot. */
    data class TouchContact(
        val pointerId: Int,
        val xNorm: Float,
        val yNorm: Float,
        val pressure: Float,
    )

    /** Encodes a MSG_TOUCH_EVENT payload: u64 ts + u8 count + N * (u8 id + 3*f32). */
    fun encodeTouchEvent(tsNs: Long, contacts: List<TouchContact>): ByteArray {
        val maxContacts = contacts.size.coerceAtMost(255)
        val seen = LongArray(4)
        val unique = ArrayList<TouchContact>(maxContacts)
        for (i in 0 until maxContacts) {
            val c = contacts[i]
            val wireId = c.pointerId and 0xFF
            val bucket = wireId ushr 6
            val mask = 1L shl (wireId and 63)
            if ((seen[bucket] and mask) != 0L) continue
            seen[bucket] = seen[bucket] or mask
            unique.add(c)
        }
        val n = unique.size
        val buf = ByteBuffer.allocate(9 + n * 13).order(ByteOrder.BIG_ENDIAN)
        buf.putLong(tsNs)
        buf.put(n.toByte())
        for (i in 0 until n) {
            val c = unique[i]
            buf.put((c.pointerId and 0xFF).toByte())
            buf.putFloat(c.xNorm)
            buf.putFloat(c.yNorm)
            buf.putFloat(c.pressure)
        }
        return buf.array()
    }
}
