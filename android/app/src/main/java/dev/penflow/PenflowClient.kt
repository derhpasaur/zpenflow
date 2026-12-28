package dev.penflow

import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.util.Log
import android.view.Surface
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Owns the local-abstract socket to the PC server and pumps:
 *
 *  Inbound:  HELLO_PC, CLIENT_CONFIG, VIDEO_CONFIG, VIDEO_FRAME → MediaCodec,
 *            TELEMETRY, TIME_SYNC_RESP, PC_GOODBYE
 *  Outbound: HELLO_ANDROID once, then PEN_EVENT, TOUCH_EVENT, TIME_SYNC_REQ,
 *            REQUEST_IDR, ANDROID_GOODBYE
 */
class PenflowClient(
    private val abstractName: String = "penflow",
    private val onState: (State) -> Unit,
    private val surfaceProvider: () -> Surface?,
    private val hud: HudView? = null,
    /** Called from the network thread when the server sends MSG_CLIENT_CONFIG.
     *  Implementations should marshal to the UI thread before touching views. */
    private val onClientConfig: ((Protocol.ClientConfig) -> Unit)? = null,
) {

    sealed class State {
        object Disconnected : State()
        object Connecting : State()
        data class Connected(
            val width: Int,
            val height: Int,
            val fps: Int,
            val cropRight: Int = 0,
            val cropBottom: Int = 0,
        ) : State() {
            val activeWidth: Int get() = (width - cropRight).coerceAtLeast(1)
            val activeHeight: Int get() = (height - cropBottom).coerceAtLeast(1)
        }
        data class Error(val message: String) : State()
    }

    // Backstop: an exception escaping any session coroutine must end that
    // session, never the process (the default handler kills the app).
    private val scope = CoroutineScope(
        SupervisorJob() + Dispatchers.IO +
            CoroutineExceptionHandler { _, t -> Log.e(TAG, "uncaught in client scope", t) }
    )

    private val decoderLock = Any()
    private val stateLock = Any()
    /** What a new decoder for the current session needs; null while in
     *  screen-off (PenOnly) mode. Kept so the decoder can be recreated when
     *  the surface comes back after the tablet's screen was off or when
     *  leaving screen-off mode mid-session. */
    private class VideoParams(
        val width: Int, val height: Int, val fps: Int, val codec: Byte,
        val csd0: ByteArray, val out: DataOutputStream,
        val cropRight: Int = 0, val cropBottom: Int = 0,
    )
    private class Session(
        val id: Long,
        val socket: LocalSocket,
        val output: DataOutputStream,
        val deviceCaps: DeviceCaps,
        val sendMutex: Mutex = Mutex(),
        val live: AtomicBoolean = AtomicBoolean(false),
        val keyframePending: AtomicBoolean = AtomicBoolean(false),
        val fatalSent: AtomicBoolean = AtomicBoolean(false),
        val capsRefreshRequested: AtomicBoolean = AtomicBoolean(false),
        @Volatile var hasKeyframeRequest: Boolean = false,
        @Volatile var lastKeyframeRequestNs: Long = 0L,
        @Volatile var streamStartMs: Long = 0L,
        @Volatile var screenOff: Boolean = false,
        @Volatile var videoParams: VideoParams? = null,
        @Volatile var decoder: VideoDecoder? = null,
        @Volatile var readerJob: Job? = null,
        @Volatile var timeSyncJob: Job? = null,
        @Volatile var penSendJob: Job? = null,
        @Volatile var touchSendJob: Job? = null,
        @Volatile var keyframeJob: Job? = null,
    )
    private val sessionSeq = AtomicLong(0L)
    private val connectGen = AtomicLong(0L)
    @Volatile private var activeSession: Session? = null
    private var desiredDeviceCaps: DeviceCaps? = null
    private var disconnectedEmitted = true
    /** Pending [disconnectAfter]. */
    private var idleDisconnectJob: Job? = null

    private var connectJob: Job? = null
    private val timeSync = TimeSync()
    /** Set to true by the public `disconnect()` so the reconnect loop
     *  in `connect()` knows to bail out of its retry cycle. Reset by a
     *  fresh `connect()` call. */
    @Volatile private var stopRequested = false

    // FIFO queue from MotionEvent dispatch (UI thread) to a single consumer
    // coroutine that performs the actual socket send. Replaces the previous
    // per-event `scope.launch { ... }` pattern, which delivered events out of
    // order whenever the IO dispatcher scheduled them across multiple cores.
    //
    // UNLIMITED capacity: at 240 Hz × 31 bytes/event = 7.5 KB/s, even seconds
    // of consumer lag fits comfortably in memory. Dropping samples on
    // back-pressure would cause the same "flying line" artefact the channel
    // is meant to fix.
    private val penChannel: Channel<PenInputCapture.PenSample> =
        Channel(Channel.UNLIMITED)

    // Same FIFO discipline as pen events. Touch state is order-sensitive (a
    // late-arriving "down" after a "move" would confuse the server-side
    // diff that derives DOWN/UP transitions).
    private val touchChannel: Channel<TouchInputCapture.TouchSnapshot> =
        Channel(Channel.UNLIMITED)

    private data class PendingSample(
        val ptsNs: Long, val captureUs: Int?, val encodeUs: Int?, val recvNs: Long,
    )

    // Matched by presentation time, not FIFO order: MediaCodec on the
    // MovinkPad sometimes returns no output for an input (long runs of
    // identical keepalive frames), and FIFO matching then paired every
    // later frame with an older sample, so `dec_us` only ever grew.
    // See FrameSamples for why the key is in microseconds.
    private val pendingFrameSamples = FrameSamples<PendingSample>()

    private fun onDecoderFrameDone(presentationTimeUs: Long, decodedNs: Long) {
        val s = pendingFrameSamples.take(presentationTimeUs) ?: return
        // Approximate displayedNs as decodedNs + 1 vsync (8.33 ms @ 120 Hz).
        val displayedNs = decodedNs + 8_333_333L
        hud?.recordFrameSample(
            s.ptsNs, s.captureUs, s.encodeUs, s.recvNs, decodedNs, displayedNs,
            timeSync.pcMinusAndroidNs, timeSync.isReady(),
        )
        hud?.recordTimeSyncState(
            windowSamples = timeSync.windowSampleCount,
            bestRttNs = timeSync.bestRttNs,
            oldestSampleAgeNs = timeSync.oldestSampleAgeNs(System.nanoTime()),
        )
    }

    /**
     * Connect via the ADB localabstract socket and keep retrying on
     * disconnect / error until [disconnect] is called. The PC service
     * may stop and resume freely (e.g. when the user toggles Pause/Resume
     * in the GUI); the Android side just keeps probing the abstract
     * socket with exponential backoff and re-handshakes whenever the PC
     * comes back.
     */
    fun connect(deviceCaps: DeviceCaps) {
        val myGen: Long
        val oldJob: Job?
        synchronized(stateLock) {
            myGen = connectGen.incrementAndGet()
            stopRequested = false
            desiredDeviceCaps = deviceCaps
            oldJob = connectJob
            connectJob = null
        }
        oldJob?.cancel()
        val newJob = scope.launch {
            var backoffMs = 500L
            while (!stopRequested && connectGen.get() == myGen) {
                var sock: LocalSocket? = null
                var session: Session? = null
                try {
                    emitState(myGen, State.Connecting)
                    val s = LocalSocket()
                    sock = s
                    s.apply {
                        connect(
                            LocalSocketAddress(abstractName, LocalSocketAddress.Namespace.ABSTRACT)
                        )
                        // Large kernel receive buffer absorbs high-bitrate IDR bursts
                        // over ADB USB without back-pressuring the PC sender.
                        runCatching { receiveBufferSize = SOCKET_RECV_BUF_BYTES }
                        runCatching { sendBufferSize = SOCKET_SEND_BUF_BYTES }
                    }
                    val out = DataOutputStream(s.outputStream)
                    // BufferedInputStream collapses tiny header reads (1B type, 4B len,
                    // 8B pts, etc.) into bulk kernel reads off the LocalSocket.
                    val input = DataInputStream(BufferedInputStream(s.inputStream, STREAM_READ_BUF_BYTES))
                    val created = synchronized(stateLock) {
                        if (stopRequested || connectGen.get() != myGen) {
                            null
                        } else {
                            val caps = desiredDeviceCaps ?: deviceCaps
                            Session(sessionSeq.incrementAndGet(), s, out, caps).also {
                                activeSession = it
                            }
                        }
                    }
                    if (created == null) {
                        runCatching { s.close() }
                        break
                    }
                    session = created
                    sock = null
                    // handshakeAndPump returns when the session ends
                    // (clean disconnect or read-loop EOF/error).
                    handshakeAndPump(created, myGen, input, created.deviceCaps)
                    // Steady stream → reset backoff; rapid <3 s drops (or
                    // handshake failures before a stream starts) keep
                    // exponential backoff so fatal decoder loops don't churn.
                    val startedAt = created.streamStartMs
                    if (startedAt != 0L &&
                        android.os.SystemClock.elapsedRealtime() - startedAt >= 3_000L
                    ) {
                        backoffMs = 500L
                    }
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (t: Throwable) {
                    if (session?.capsRefreshRequested?.get() == true) {
                        Log.i(TAG, "session ended for device-caps refresh; reconnecting")
                    } else {
                        Log.w(TAG, "session ended (${t.javaClass.simpleName}: ${t.message}); will retry")
                    }
                } finally {
                    runCatching { sock?.close() }
                    if (session != null) {
                        cleanupSessionState(session)
                    }
                }
                if (stopRequested || connectGen.get() != myGen) break
                val immediateReconnect = session?.capsRefreshRequested?.get() == true
                if (immediateReconnect) {
                    backoffMs = 500L
                    kotlinx.coroutines.delay(CAPS_REFRESH_DELAY_MS)
                } else {
                    emitDisconnectedOnce(myGen)
                    kotlinx.coroutines.delay(backoffMs)
                    backoffMs = (backoffMs * 2).coerceAtMost(5000L)
                }
            }
            emitDisconnectedOnce(myGen)
        }
        synchronized(stateLock) {
            if (connectGen.get() == myGen) {
                connectJob = newJob
            } else {
                newJob.cancel()
            }
        }
    }

    /**
     * Updates the [DeviceCaps] advertised in HELLO_ANDROID (e.g. when the
     * real status-bar top inset arrives via WindowInsets after [connect],
     * or display bounds/orientation change).
     *
     * If a session is already active with different caps, sends a clean
     * empty ANDROID_GOODBYE and closes its socket so the reconnect loop
     * immediately re-handshakes with the updated caps.
     */
    fun updateDeviceCaps(deviceCaps: DeviceCaps) {
        val sessionToRestart = synchronized(stateLock) {
            if (desiredDeviceCaps == deviceCaps) return
            desiredDeviceCaps = deviceCaps
            val cur = activeSession
            if (cur != null && cur.deviceCaps != deviceCaps) cur else null
        }
        if (sessionToRestart != null && sessionToRestart.capsRefreshRequested.compareAndSet(false, true)) {
            Log.i(
                TAG,
                "device caps changed (${sessionToRestart.deviceCaps.displayWidth}x${sessionToRestart.deviceCaps.displayHeight} " +
                    "topInset=${sessionToRestart.deviceCaps.topInsetPx} -> " +
                    "${deviceCaps.displayWidth}x${deviceCaps.displayHeight} topInset=${deviceCaps.topInsetPx}); reconnecting",
            )
            scope.launch {
                try {
                    sessionToRestart.sendMutex.withLock {
                        if (activeSession === sessionToRestart && !sessionToRestart.fatalSent.get()) {
                            Protocol.sendMsg(
                                sessionToRestart.output,
                                Protocol.MSG_ANDROID_GOODBYE,
                                ByteArray(0),
                            )
                        }
                    }
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (_: Throwable) {
                } finally {
                    closeSessionSocket(sessionToRestart)
                }
            }
        }
    }

    /** Tear down per-session jobs / streams without exiting the
     *  reconnect loop. Safe to call multiple times. */
    private fun cleanupSessionState(session: Session) {
        session.live.set(false)
        val isCurrent = synchronized(stateLock) {
            if (activeSession === session) {
                activeSession = null
                true
            } else {
                false
            }
        }
        session.keyframeJob?.cancel(); session.keyframeJob = null
        session.touchSendJob?.cancel(); session.touchSendJob = null
        session.penSendJob?.cancel(); session.penSendJob = null
        session.timeSyncJob?.cancel(); session.timeSyncJob = null
        session.readerJob?.cancel(); session.readerJob = null
        try { session.socket.close() } catch (_: Throwable) {}
        synchronized(decoderLock) {
            session.videoParams = null
            session.decoder?.stop()
            session.decoder = null
        }
        if (isCurrent) {
            pendingFrameSamples.clear()
        }
    }

    private fun closeSessionSocket(session: Session) {
        try { session.socket.close() } catch (_: Throwable) {}
    }

    private fun emitState(gen: Long, state: State) {
        val emit = synchronized(stateLock) {
            if (connectGen.get() != gen) {
                false
            } else {
                disconnectedEmitted = state is State.Disconnected
                true
            }
        }
        if (emit) onState(state)
    }

    private fun emitDisconnectedOnce(gen: Long? = null) {
        val emit = synchronized(stateLock) {
            if (gen != null && connectGen.get() != gen) {
                false
            } else if (disconnectedEmitted) {
                false
            } else {
                disconnectedEmitted = true
                true
            }
        }
        if (emit) onState(State.Disconnected)
    }

    private suspend fun handshakeAndPump(
        session: Session,
        gen: Long,
        input: DataInputStream,
        deviceCaps: DeviceCaps,
    ) {
        val out = session.output
        // Drop any sliding-window state from the previous session. The
        // PC-side server may be a fresh process with a rebased monotonic
        // clock, in which case carrying over offsets from before would
        // make `net` metrics wildly wrong until the old samples aged
        // out of the window.
        timeSync.reset()
        pendingFrameSamples.clear()

        // 1. send HELLO_ANDROID
        session.sendMutex.withLock {
                Protocol.sendMsg(
                    out,
                    Protocol.MSG_HELLO_ANDROID,
                    Protocol.encodeHelloAndroid(
                        // 1 = our pen LEAVE is a real proximity exit (the
                        // HOVER_EXIT before each touch-down is filtered), so
                        // the PC may release held barrel bindings on leave.
                        // 2 = we also take a new stream mid-session
                        // (HELLO_PC + VIDEO_CONFIG again), so the PC can
                        // restart capture without dropping the connection.
                        // 3 = we support live CLIENT_CONFIG screen_off toggles
                        // (entering and leaving PenOnly mid-session without reconnect).
                        // 4 = we understand trailing crop_right / crop_bottom bytes
                        // in HELLO_PC and hardware-crop mod-8 padded frames.
                        protocolVersion = 4,
                        displayWidth = deviceCaps.displayWidth,
                        displayHeight = deviceCaps.displayHeight,
                        penMaxPressure = deviceCaps.penMaxPressure,
                        penTiltMinDeg = deviceCaps.penTiltMinDeg,
                        penTiltMaxDeg = deviceCaps.penTiltMaxDeg,
                        penButtonsCount = deviceCaps.penButtonsCount,
                        codecCaps = deviceCaps.codecCaps,
                        topInsetPx = deviceCaps.topInsetPx,
                    )
                )
        }

                // 2. wait for HELLO_PC. CLIENT_CONFIG may arrive either before
                //    HELLO_PC (Phase 1 session.rs) or after it (legacy / PenOnly).
                var screenOff = false
                var hello: Protocol.HelloPc? = null
                while (hello == null) {
                    val (type, payload) = Protocol.recvMsg(input)
                    when (type) {
                        Protocol.MSG_HELLO_PC -> {
                            hello = Protocol.decodeHelloPc(payload)
                        }
                        Protocol.MSG_CLIENT_CONFIG -> {
                            try {
                                val cfg = Protocol.decodeClientConfig(payload)
                                Log.i(TAG, "CLIENT_CONFIG (handshake) flags=0x${"%08x".format(cfg.flags)} hud=${cfg.hudEnabled} screen_off=${cfg.screenOff}")
                                screenOff = cfg.screenOff
                                onClientConfig?.invoke(cfg)
                            } catch (e: Exception) {
                                Log.w(TAG, "CLIENT_CONFIG decode failed: $e (ignoring)")
                            }
                        }
                        else -> throw IllegalArgumentException(
                            "expected HELLO_PC, got 0x${"%02x".format(type.toInt() and 0xFF)}"
                        )
                    }
                }
                Log.i(
                    TAG,
                    "HELLO_PC ${hello.width}x${hello.height}@${hello.fps} " +
                        "crop=${hello.cropRight}x${hello.cropBottom} codec=${hello.codec}",
                )

                // 3. wait for VIDEO_CONFIG (csd-0). CLIENT_CONFIG may
                //    interleave; SCREEN_OFF means no VIDEO_CONFIG is coming.
                var csd0: ByteArray? = null
                while (csd0 == null && !screenOff) {
                    val (type, payload) = Protocol.recvMsg(input)
                    when (type) {
                        Protocol.MSG_VIDEO_CONFIG -> {
                            csd0 = payload
                        }
                        Protocol.MSG_CLIENT_CONFIG -> {
                            try {
                                val cfg = Protocol.decodeClientConfig(payload)
                                Log.i(TAG, "CLIENT_CONFIG (handshake) flags=0x${"%08x".format(cfg.flags)} hud=${cfg.hudEnabled} screen_off=${cfg.screenOff}")
                                screenOff = cfg.screenOff
                                onClientConfig?.invoke(cfg)
                            } catch (e: Exception) {
                                Log.w(TAG, "CLIENT_CONFIG decode failed: $e (ignoring)")
                            }
                        }
                        else -> {
                            Log.w(TAG, "expected VIDEO_CONFIG, got 0x${"%02x".format(type.toInt() and 0xFF)}; dropping")
                        }
                    }
                }

                // 4. start the decoder, unless screen_off (no video coming).
                //    If no surface is ready yet, proceed immediately so we
                //    don't stall the handshake/idle timer; onSurfaceReady
                //    (or the post-live recheck below) attaches it.
                session.screenOff = screenOff
                if (screenOff) {
                    Log.i(TAG, "screen_off — skipping decoder, panel is input-only")
                } else {
                    val params = VideoParams(
                        width = hello.width,
                        height = hello.height,
                        fps = hello.fps,
                        codec = hello.codec,
                        csd0 = csd0!!,
                        out = out,
                        cropRight = hello.cropRight,
                        cropBottom = hello.cropBottom,
                    )
                    session.videoParams = params
                    val surface = surfaceProvider()
                    if (surface == null || !surface.isValid) {
                        Log.i(TAG, "no surface yet; the decoder starts when it appears")
                    } else {
                        val created = try {
                            makeDecoder(session, params, surface)
                        } catch (t: Throwable) {
                            val reason = t.message?.takeIf { it.isNotBlank() } ?: t.javaClass.simpleName
                            Log.w(TAG, "starting the decoder failed: $t; reporting fatal goodbye")
                            // Await the write before returning so connect()'s
                            // finally block does not close the socket first.
                            sendFatalGoodbyeAndClose(session, "decoder init failed: $reason")
                            return
                        }
                        val installed = synchronized(decoderLock) {
                            if (activeSession === session && session.videoParams === params && session.decoder == null) {
                                session.decoder = created
                                true
                            } else {
                                false
                            }
                        }
                        if (!installed) created.stop()
                    }
                }
                // Anything queued before this session (e.g. strokes drawn
                // while disconnected) must not be replayed into it.
                while (penChannel.tryReceive().isSuccess) { }
                while (touchChannel.tryReceive().isSuccess) { }
                session.live.set(true)
                // Close the race where a surface became ready right before live=true.
                val paramsAfterLive = session.videoParams
                if (!screenOff && paramsAfterLive != null && session.decoder == null) {
                    val lateSurface = surfaceProvider()
                    if (lateSurface != null && lateSurface.isValid) {
                        attachDecoderIfMissing(session, paramsAfterLive, lateSurface)
                    }
                }
                session.streamStartMs = android.os.SystemClock.elapsedRealtime()
                emitState(
                    gen,
                    State.Connected(
                        hello.width,
                        hello.height,
                        hello.fps,
                        cropRight = hello.cropRight,
                        cropBottom = hello.cropBottom,
                    ),
                )

                // 5. read frames forever (this is the session lifetime —
                //    we await the read loop so handshakeAndPump only
                //    returns when the session genuinely ends; see the
                //    reconnect loop in `connect()` which expects exactly
                //    that semantic).
                val rJob = scope.launch {
                    // EOF / socket errors end the session (the reconnect
                    // loop takes over); they must not escape the coroutine.
                    try {
                        readLoop(session, gen, input)
                    } catch (e: kotlinx.coroutines.CancellationException) {
                        throw e
                    } catch (t: Throwable) {
                        Log.i(TAG, "read loop ended: ${t.javaClass.simpleName}: ${t.message}")
                    }
                }
                session.readerJob = rJob

                // 6. start periodic time-sync ping (1 Hz)
                session.timeSyncJob = scope.launch { timeSyncLoop(session) }

                // 7. single-consumer pen-event sender (preserves FIFO order)
                session.penSendJob = scope.launch { penSendLoop(session) }

                // 8. single-consumer touch sender
                session.touchSendJob = scope.launch { touchSendLoop(session) }

                // Block until the read loop ends (PC closed connection,
                // EOF, decode error, or it was canceled). The auxiliary
                // jobs get torn down by `cleanupSessionState()` in the
                // outer reconnect loop.
                rJob.join()
    }

    /** The PC restarted capture (the display changed, capture/encoder failed,
     *  or the session left screen-off/PenOnly mode) and sends a new stream on
     *  the same connection: install/replace the decoder. A keyframe follows.
     *  Returns false if decoder init failed fatally and the session was closed. */
    private suspend fun startNewStream(
        session: Session,
        gen: Long,
        hello: Protocol.HelloPc?,
        csd0: ByteArray,
    ): Boolean {
        if (csd0.isEmpty()) {
            Log.w(TAG, "VIDEO_CONFIG had empty csd-0; ignoring")
            return true
        }
        if (session.screenOff) {
            Log.w(TAG, "VIDEO_CONFIG in a screen-off session; ignoring")
            return true
        }
        val old = session.videoParams
        val width = hello?.width ?: old?.width
        val height = hello?.height ?: old?.height
        val fps = hello?.fps ?: old?.fps
        val codec = hello?.codec ?: old?.codec
        val cropRight = hello?.cropRight ?: old?.cropRight ?: 0
        val cropBottom = hello?.cropBottom ?: old?.cropBottom ?: 0
        if (width == null || height == null || fps == null || codec == null) {
            Log.w(TAG, "VIDEO_CONFIG arrived with incomplete stream params (hello=$hello old=${old != null}); ignoring")
            return true
        }
        val params = VideoParams(
            width = width, height = height,
            fps = fps, codec = codec,
            csd0 = csd0, out = session.output,
            cropRight = cropRight, cropBottom = cropBottom,
        )
        Log.i(
            TAG,
            "new stream ${params.width}x${params.height}@${params.fps} " +
                "crop=${params.cropRight}x${params.cropBottom} codec=${params.codec}",
        )
        session.streamStartMs = android.os.SystemClock.elapsedRealtime()
        pendingFrameSamples.clear()
        synchronized(decoderLock) {
            session.videoParams = params
            session.decoder?.stop()
            session.decoder = null
        }
        val surface = surfaceProvider()
        if (surface != null && surface.isValid) {
            val created = try {
                makeDecoder(session, params, surface)
            } catch (t: Throwable) {
                val reason = t.message?.takeIf { it.isNotBlank() } ?: t.javaClass.simpleName
                Log.w(TAG, "starting the decoder for the new stream failed: $t; reconnecting")
                sendFatalGoodbyeAndClose(session, "decoder init failed: $reason")
                return false
            }
            val installed = synchronized(decoderLock) {
                if (activeSession === session && session.videoParams === params && session.decoder == null) {
                    session.decoder = created
                    true
                } else {
                    false
                }
            }
            if (!installed) created.stop()
        }
        emitState(
            gen,
            State.Connected(
                params.width,
                params.height,
                params.fps,
                cropRight = params.cropRight,
                cropBottom = params.cropBottom,
            ),
        )
        return true
    }

    private fun attachDecoderIfMissing(session: Session, p: VideoParams, surface: Surface) {
        synchronized(decoderLock) {
            if (activeSession !== session || session.decoder != null || session.videoParams !== p || !session.live.get()) {
                return
            }
        }
        val created = try {
            makeDecoder(session, p, surface)
        } catch (t: Throwable) {
            // If the session ended, switched stream/screenOff, or the surface
            // became invalid mid-init, ignore the stale error.
            if (activeSession !== session || session.videoParams !== p || !session.live.get() || !surface.isValid) {
                Log.w(TAG, "restarting the decoder failed (stale): $t")
                return
            }
            val reason = t.message?.takeIf { it.isNotBlank() } ?: t.javaClass.simpleName
            Log.w(TAG, "restarting the decoder failed: $t; reporting fatal goodbye")
            failSessionWithReason(session, "decoder init failed: $reason")
            return
        }
        val started = synchronized(decoderLock) {
            if (activeSession !== session || session.decoder != null || session.videoParams !== p || !session.live.get()) {
                false
            } else {
                session.decoder = created
                true
            }
        }
        if (started) {
            Log.i(TAG, "surface back; video resumed")
            session.hasKeyframeRequest = false
            requestKeyframe(session)
        } else {
            created.stop()
        }
    }

    private fun makeDecoder(session: Session, p: VideoParams, surface: Surface): VideoDecoder =
        VideoDecoder(
            p.width, p.height, p.fps, p.codec, surface, p.csd0,
            onDecoded = { presentationTimeUs, decodedNs -> onDecoderFrameDone(presentationTimeUs, decodedNs) },
            onNeedKeyframe = { requestKeyframe(session) },
            onFatal = { reason ->
                // Report the fatal decoder reason to the PC before closing
                // the socket so the host GUI banner shows the exact error.
                Log.w(TAG, "ending session after decoder failure: $reason")
                failSessionWithReason(session, reason)
            },
        ).also { it.start() }

    private suspend fun sendFatalGoodbyeAndClose(session: Session, reason: String) {
        if (!session.fatalSent.compareAndSet(false, true)) return
        val msg = reason.trim().take(256)
        try {
            if (msg.isNotEmpty()) {
                session.sendMutex.withLock {
                    Protocol.sendMsg(
                        session.output,
                        Protocol.MSG_ANDROID_GOODBYE,
                        msg.toByteArray(Charsets.UTF_8),
                    )
                }
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (_: Throwable) {
        } finally {
            closeSessionSocket(session)
        }
    }

    private fun failSessionWithReason(session: Session, reason: String) {
        scope.launch {
            sendFatalGoodbyeAndClose(session, reason)
        }
    }

    /** The video surface is gone (the tablet's screen turned off). Stop the
     *  decoder but keep the session; video arriving meanwhile is dropped. */
    fun onSurfaceLost() {
        val session = activeSession ?: return
        synchronized(decoderLock) {
            session.decoder?.let {
                Log.i(TAG, "surface gone; pausing video")
                it.stop()
            }
            session.decoder = null
        }
    }

    /** The video surface is back: restart the decoder for the running
     *  session and ask the PC for a keyframe to start from. */
    fun onSurfaceReady(surface: Surface) {
        val session = activeSession ?: return
        val p = session.videoParams ?: return
        scope.launch {
            if (!surface.isValid) return@launch
            attachDecoderIfMissing(session, p, surface)
        }
    }

    /** True from [connect] until [disconnect]. */
    val isRunning: Boolean get() = !stopRequested && connectJob?.isActive == true

    /** Disconnect after [delayMs] unless [cancelPendingDisconnect] comes
     *  first. Used while the tablet's screen is off: a short sleep keeps
     *  the session (and the PC's virtual display, so windows stay put). */
    fun disconnectAfter(delayMs: Long) {
        idleDisconnectJob?.cancel()
        idleDisconnectJob = scope.launch {
            kotlinx.coroutines.delay(delayMs)
            Log.i(TAG, "screen off for ${delayMs / 1000} s; disconnecting")
            disconnect()
        }
    }

    fun cancelPendingDisconnect() {
        idleDisconnectJob?.cancel()
        idleDisconnectJob = null
    }

    private suspend fun readLoop(session: Session, gen: Long, input: DataInputStream) {
        // A HELLO_PC after the handshake announces a new stream; its
        // VIDEO_CONFIG follows.
        var nextStream: Protocol.HelloPc? = null
        val ctrlBuf = Protocol.PacketBuffer()
        while (true) {
            val (type, len) = Protocol.readMsgHeader(input)
            when (type) {
                Protocol.MSG_VIDEO_FRAME -> {
                    if (session.videoParams == null) {
                        if (session.screenOff) {
                            // Trailing in-flight frame during a live switch to screen_off.
                            Log.d(TAG, "VIDEO_FRAME arrived in screen_off mode; dropping ($len bytes)")
                        } else {
                            Log.w(TAG, "VIDEO_FRAME arrived without videoParams; dropping ($len bytes)")
                        }
                        Protocol.skipFully(input, len)
                        continue
                    }
                    // The tablet's screen is off: skip without allocating.
                    if (session.decoder == null) {
                        Protocol.skipFully(input, len)
                        continue
                    }
                    val header = Protocol.readVideoFrame(input, len)
                    val recvNs = System.nanoTime()
                    // Record sample BEFORE feeding the decoder — the codec
                    // callback can fire as soon as feed() returns, and we
                    // want the matching entry already in the map.
                    if (hud != null) {
                        pendingFrameSamples.put(
                            header.ptsNs,
                            PendingSample(header.ptsNs, header.captureUs, header.encodeUs, recvNs),
                        )
                    }
                    val isKeyframe = (header.flags and Protocol.FRAME_FLAG_KEYFRAME) != 0
                    synchronized(decoderLock) {
                        session.decoder?.feed(header.ptsNs, header.coded, isKeyframe)
                    }
                }
                Protocol.MSG_TELEMETRY -> {
                    Protocol.readPayloadInto(input, type, len, ctrlBuf)
                    hud?.recordServerTelemetry(Protocol.decodeTelemetry(ctrlBuf.data, ctrlBuf.length))
                }
                Protocol.MSG_CLIENT_CONFIG -> {
                    Protocol.readPayloadInto(input, type, len, ctrlBuf)
                    try {
                        val cfg = Protocol.decodeClientConfig(ctrlBuf.data, ctrlBuf.length)
                        Log.i(TAG, "CLIENT_CONFIG flags=0x${"%08x".format(cfg.flags)} hud=${cfg.hudEnabled} screen_off=${cfg.screenOff}")
                        session.screenOff = cfg.screenOff
                        if (cfg.screenOff) {
                            synchronized(decoderLock) {
                                session.videoParams = null
                                session.decoder?.stop()
                                session.decoder = null
                            }
                            pendingFrameSamples.clear()
                        }
                        onClientConfig?.invoke(cfg)
                        if (cfg.screenOff) {
                            val pendingHello = nextStream
                            if (pendingHello != null) {
                                nextStream = null
                                emitState(
                                    gen,
                                    State.Connected(
                                        pendingHello.width,
                                        pendingHello.height,
                                        pendingHello.fps,
                                        cropRight = pendingHello.cropRight,
                                        cropBottom = pendingHello.cropBottom,
                                    ),
                                )
                            }
                        }
                    } catch (e: Exception) {
                        Log.w(TAG, "CLIENT_CONFIG decode failed: $e (ignoring)")
                    }
                }
                Protocol.MSG_TIME_SYNC_RESP -> {
                    Protocol.readPayloadInto(input, type, len, ctrlBuf)
                    val t4 = System.nanoTime()
                    val resp = Protocol.decodeTimeSyncResp(ctrlBuf.data, ctrlBuf.length)
                    timeSync.observe(resp.androidT1Ns, resp.pcT2Ns, resp.pcT3Ns, t4)
                }
                Protocol.MSG_HELLO_PC -> {
                    Protocol.readPayloadInto(input, type, len, ctrlBuf)
                    nextStream = Protocol.decodeHelloPc(ctrlBuf.data, ctrlBuf.length)
                }
                Protocol.MSG_VIDEO_CONFIG -> {
                    val csd0 = ByteArray(len)
                    if (len > 0) input.readFully(csd0)
                    val hello = nextStream
                    nextStream = null
                    if (!startNewStream(session, gen, hello, csd0)) return
                }
                Protocol.MSG_PC_GOODBYE -> {
                    if (len > 0) Protocol.skipFully(input, len)
                    Log.i(TAG, "PC sent goodbye")
                    return
                }
                else -> {
                    if (len > 0) Protocol.skipFully(input, len)
                    Log.d(TAG, "unhandled msg 0x${"%02x".format(type.toInt() and 0xFF)} len=$len")
                }
            }
        }
    }

    private suspend fun timeSyncLoop(session: Session) {
        // Burst 5 pings at startup to converge offset quickly, then 1 Hz forever.
        repeat(5) {
            if (!sendOneSync(session)) return
            kotlinx.coroutines.delay(50)
        }
        while (true) {
            if (!sendOneSync(session)) return
            kotlinx.coroutines.delay(1000)
        }
    }

    /** Ask the PC for a keyframe, at most every 500 ms. A request inside
     *  that window is sent when it ends instead of being dropped: the
     *  earlier one may have been answered by a keyframe the decoder lost
     *  too, and waiting for the next natural one can take a whole GOP. */
    private fun requestKeyframe(session: Session) {
        if (!session.live.get()) return
        if (!session.keyframePending.compareAndSet(false, true)) return
        val waitNs = if (session.hasKeyframeRequest) {
            500_000_000L - (System.nanoTime() - session.lastKeyframeRequestNs)
        } else {
            0L
        }
        session.keyframeJob = scope.launch {
            try {
                if (waitNs > 0) kotlinx.coroutines.delay((waitNs + 999_999L) / 1_000_000L)
                if (!session.live.get() || activeSession !== session) return@launch
                session.lastKeyframeRequestNs = System.nanoTime()
                session.hasKeyframeRequest = true
                session.sendMutex.withLock {
                    Protocol.sendMsg(session.output, Protocol.MSG_REQUEST_IDR, ByteArray(0))
                }
                Log.i(TAG, "requested a keyframe")
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: IOException) {
                Log.w(TAG, "keyframe request failed: ${e.message}; closing session")
                closeSessionSocket(session)
            } catch (t: Throwable) {
                Log.w(TAG, "keyframe request failed: ${t.message}")
            } finally {
                session.keyframePending.set(false)
            }
        }
    }

    private suspend fun sendOneSync(session: Session): Boolean {
        try {
            val t1 = System.nanoTime()
            val payload = Protocol.encodeTimeSyncReq(t1)
            session.sendMutex.withLock {
                Protocol.sendMsg(session.output, Protocol.MSG_TIME_SYNC_REQ, payload)
            }
            return true
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: IOException) {
            Log.w(TAG, "time-sync send failed; closing session", e)
            closeSessionSocket(session)
            return false
        } catch (t: Throwable) {
            Log.w(TAG, "time-sync send failed", t)
            return true
        }
    }

    /**
     * Called from the MotionEvent dispatch thread (UI thread) for every pen
     * sample, including high-rate historical batches. Just enqueues the sample;
     * the actual socket send happens in [penSendLoop] on a dedicated coroutine
     * to preserve FIFO order on the wire.
     */
    fun sendPenEvent(s: PenInputCapture.PenSample) {
        if (activeSession?.live?.get() != true) return
        val r = penChannel.trySend(s)
        if (r.isFailure) Log.w(TAG, "pen channel rejected sample (closed?)")
    }

    /** Called from MotionEvent dispatch thread; just enqueues. */
    fun sendTouchSnapshot(snap: TouchInputCapture.TouchSnapshot) {
        if (activeSession?.live?.get() != true) return
        val r = touchChannel.trySend(snap)
        if (r.isFailure) Log.w(TAG, "touch channel rejected snapshot (closed?)")
    }

    private suspend fun touchSendLoop(session: Session) {
        for (snap in touchChannel) {
            try {
                val payload = Protocol.encodeTouchEvent(snap.tsNs, snap.contacts)
                session.sendMutex.withLock {
                    Protocol.sendMsg(session.output, Protocol.MSG_TOUCH_EVENT, payload)
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: IOException) {
                Log.w(TAG, "touch send failed; closing session", e)
                closeSessionSocket(session)
                return
            } catch (t: Throwable) {
                Log.w(TAG, "touch send failed", t)
            }
        }
    }

    private suspend fun penSendLoop(session: Session) {
        // Single reusable batch buffer: 0 heap allocations per 240 Hz pen sample.
        val batchBuf = ByteBuffer.allocate(MAX_PEN_BATCH * Protocol.PEN_EVENT_FRAME_SIZE)
            .order(ByteOrder.BIG_ENDIAN)
        val batchBytes = batchBuf.array()
        for (first in penChannel) {
            // Everything already waiting goes out in the same write.
            batchBuf.clear()
            var s: PenInputCapture.PenSample? = first
            var n = 0
            while (s != null && n < MAX_PEN_BATCH) {
                val posBefore = batchBuf.position()
                try {
                    Protocol.writePenEventFrame(
                        buf = batchBuf,
                        tsNs = s.tsNs,
                        phase = s.phase,
                        x = s.xNorm,
                        y = s.yNorm,
                        pressure = s.pressure,
                        tiltX = s.tiltX,
                        tiltY = s.tiltY,
                        buttonsBitmask = s.buttons,
                        tool = s.tool,
                    )
                } catch (t: Throwable) {
                    batchBuf.position(posBefore)
                    Log.w(TAG, "pen encode failed", t)
                }
                n++
                s = if (n < MAX_PEN_BATCH) penChannel.tryReceive().getOrNull() else null
            }
            val totalBytes = batchBuf.position()
            if (totalBytes == 0) continue
            try {
                session.sendMutex.withLock {
                    session.output.write(batchBytes, 0, totalBytes)
                    session.output.flush()
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: IOException) {
                Log.w(TAG, "pen send failed; closing session", e)
                closeSessionSocket(session)
                return
            } catch (t: Throwable) {
                Log.w(TAG, "pen send failed", t)
            }
        }
    }

    fun disconnect() {
        disconnectInternal(sendGoodbyeAsync = true)
    }

    private fun disconnectInternal(sendGoodbyeAsync: Boolean) {
        cancelPendingDisconnect()
        val oldJob: Job?
        val oldSession: Session?
        synchronized(stateLock) {
            connectGen.incrementAndGet()
            stopRequested = true
            oldJob = connectJob
            connectJob = null
            oldSession = activeSession
            activeSession = null
            desiredDeviceCaps = null
        }
        oldJob?.cancel()
        if (oldSession != null) {
            oldSession.live.set(false)
            oldSession.keyframeJob?.cancel(); oldSession.keyframeJob = null
            oldSession.touchSendJob?.cancel(); oldSession.touchSendJob = null
            oldSession.penSendJob?.cancel(); oldSession.penSendJob = null
            oldSession.timeSyncJob?.cancel(); oldSession.timeSyncJob = null
            oldSession.readerJob?.cancel(); oldSession.readerJob = null
            if (sendGoodbyeAsync) {
                scope.launch {
                    try {
                        oldSession.sendMutex.withLock {
                            Protocol.sendMsg(oldSession.output, Protocol.MSG_ANDROID_GOODBYE, ByteArray(0))
                        }
                    } catch (_: Throwable) {
                    } finally {
                        cleanupSessionState(oldSession)
                    }
                }
            } else {
                cleanupSessionState(oldSession)
            }
            pendingFrameSamples.clear()
        }
        emitDisconnectedOnce()
    }

    fun close() {
        disconnectInternal(sendGoodbyeAsync = false)
        scope.cancel()
    }

    /** Static info about this device, sent in HELLO_ANDROID. */
    data class DeviceCaps(
        val displayWidth: Int,
        val displayHeight: Int,
        val penMaxPressure: Int,
        val penTiltMinDeg: Int,
        val penTiltMaxDeg: Int,
        val penButtonsCount: Int,
        val codecCaps: Int,
        val topInsetPx: Int = 0,
    )

    companion object {
        private const val TAG = "PenflowClient"
        /** Pen samples sent in one write at most. */
        private const val MAX_PEN_BATCH = 32
        /** Kernel socket receive buffer target (4 MiB) for IDR bursts. */
        private const val SOCKET_RECV_BUF_BYTES = 4 * 1024 * 1024
        /** Kernel socket send buffer target (256 KiB) for pen/touch streams. */
        private const val SOCKET_SEND_BUF_BYTES = 256 * 1024
        /** User-space read buffer size wrapping the LocalSocket input stream. */
        private const val STREAM_READ_BUF_BYTES = 64 * 1024
        /** Short pause before re-handshaking after a live DeviceCaps/topInset update. */
        private const val CAPS_REFRESH_DELAY_MS = 50L
    }
}
