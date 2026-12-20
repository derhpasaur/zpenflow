package dev.penflow

import android.graphics.Rect
import android.view.MotionEvent

/**
 * Translates Android [MotionEvent]s into wire-format pen events.
 *
 * Button decoding for the Wacom Pro Pen 3 thick grip on the MovinkPad:
 *  - btn1 = [MotionEvent.BUTTON_STYLUS_PRIMARY]   (0x20)
 *  - btn2 = [MotionEvent.BUTTON_STYLUS_SECONDARY] (0x40)
 *  - btn3 = [MotionEvent.BUTTON_TERTIARY]         (0x04)
 *
 * Empirically verified via logcat on the MovinkPad: the firmware reports the
 * third barrel button as a distinct BUTTON_TERTIARY bit (not as a chord of
 * the two stylus bits, which is what older Wacom desktop tablets do).
 *
 * The chord-detection fallback is kept as a defensive code path in case we
 * ever encounter older firmware that does encode btn3 as a chord.
 *
 * **Pointer-index handling**: Android merges pen and finger events into the
 * same [MotionEvent] when they happen simultaneously. The "primary pointer"
 * (index 0) is whichever physical contact landed first — if the user's palm
 * touches before the pen tip, the palm becomes index 0 and the pen ends up
 * at a higher index. The earlier `getToolType(0)` check made us drop the
 * entire event in that case (visible symptom: strokes leaving no mark when
 * the palm rests on the screen first). We now scan all pointers, latch on
 * the first STYLUS/ERASER index, and decode phase from the action's
 * `actionIndex` relative to that — preserving correct DOWN/UP transitions
 * when fingers join or leave a gesture mid-stroke. This is the
 * software-side analogue of the firmware-level "pen present → suppress
 * touch" behaviour real Wacom tablets do in hardware.
 */
class PenInputCapture(
    /** Rect (root-view pixels) the decoded video covers. Events outside
     *  the rect are dropped; events inside are normalized against it. */
    private val activeBounds: () -> ActiveRect,
    private val onEvent: (PenSample) -> Unit,
    /** Runs deferred work (the hover-exit grace period) on the input thread. */
    private val scheduler: PenScheduler,
) {
    constructor(activeRect: () -> Rect, onEvent: (PenSample) -> Unit) : this(
        { activeRect().let { ActiveRect(it.left, it.top, it.right, it.bottom) } },
        onEvent,
        MainLooperScheduler()
    )

    /** JVM-testable stand-in for [android.graphics.Rect]. */
    data class ActiveRect(val left: Int, val top: Int, val right: Int, val bottom: Int) {
        fun width() = right - left
        fun height() = bottom - top
    }

    private var lastButtonsRaw = 0  // bitmask straight from MotionEvent

    // Spatial dead zone after stylus lift (HANDOFF §1.3, design §10.7).
    // Without this, fast tap-and-go strokes can register a phantom second
    // contact within ~5px of the lift coordinates as a double-click.
    // Moonlight enforces ~5 px — adopting the same value.
    private var lastUpX: Float = Float.NaN
    private var lastUpY: Float = Float.NaN
    private var lastUpTimeMs: Long = 0L

    /** Cancels the deferred LEAVE of a HOVER_EXIT that may precede a DOWN. */
    private var pendingLeave: (() -> Unit)? = null

    /** Last position sent, so UP / LEAVE over a letterbox bar don't teleport. */
    private var lastSentX: Float = Float.NaN
    private var lastSentY: Float = Float.NaN

    /** Both stylus bits rose together (older chord firmware) and are held. */
    private var chordLatched = false

    /** What the PC currently believes, from the samples actually sent. */
    private var pcInRange = false
    private var pcInContact = false
    private var lastSentButtons = 0

    /** A normalized pen sample ready for wire encoding. */
    data class PenSample(
        val tsNs: Long,
        val phase: Int,         // 0=hover, 1=down, 2=move, 3=up, 4=leave
        val xNorm: Float,
        val yNorm: Float,
        val pressure: Float,
        val tiltX: Float,
        val tiltY: Float,
        val buttons: Int,       // bit0=btn1, bit1=btn2, bit2=btn3 (decoded)
        val tool: Int           // 0=tip, 1=eraser end
    )

    fun consume(ev: MotionEvent): Boolean = consume(MotionEventPenMotion(ev))

    fun consume(ev: PenMotion): Boolean {
        // Find the stylus pointer at any index — not just 0. With palm-first
        // contact, the pen lands at index 1+ and the old `getToolType(0)`
        // check would silently drop the entire stroke.
        val penIndex = findPenIndex(ev)
        if (penIndex < 0) return false

        val tool = if (ev.toolType(penIndex) == MotionEvent.TOOL_TYPE_ERASER) 1 else 0
        val phase = mapPhase(ev, penIndex)

        // Android sends ACTION_HOVER_EXIT immediately before ACTION_DOWN when a
        // hovering stylus touches the screen (the input dispatcher even
        // synthesizes it). That is not the pen leaving proximity, so a
        // HOVER_EXIT is held for LEAVE_GRACE_MS and dropped if any further
        // pen event arrives first.
        val isHoverExit = ev.actionMasked == MotionEvent.ACTION_HOVER_EXIT
        if (!isHoverExit) {
            pendingLeave?.invoke()
            pendingLeave = null
        }

        // Keep raw button / chord edge-tracking synchronized even when this
        // event is dropped by the dead-zone or active-rect bar gate below.
        val rawButtons = ev.buttonState
        val newPrimary = (rawButtons and MotionEvent.BUTTON_STYLUS_PRIMARY) != 0
        val newSecondary = (rawButtons and MotionEvent.BUTTON_STYLUS_SECONDARY) != 0
        val newTertiary = (rawButtons and MotionEvent.BUTTON_TERTIARY) != 0
        val oldPrimary = (lastButtonsRaw and MotionEvent.BUTTON_STYLUS_PRIMARY) != 0
        val oldSecondary = (lastButtonsRaw and MotionEvent.BUTTON_STYLUS_SECONDARY) != 0

        val primaryDown = newPrimary && !oldPrimary
        val secondaryDown = newSecondary && !oldSecondary
        val chordTransition = primaryDown && secondaryDown

        val decodedButtons = decodeButtons(
            newPrimary, newSecondary, newTertiary, chordTransition
        )
        lastButtonsRaw = rawButtons

        // Dead-zone gate: suppress new DOWN/HOVER samples that land within
        // DEAD_ZONE_PX of the last UP, within DEAD_ZONE_MS. Tap-then-tap
        // sequences come through reliably (separated by enough time);
        // accidental "fast lift, finger trembled, brief re-contact" does
        // not (HANDOFF §1.3 / design §10.7).
        val penX = ev.x(penIndex)
        val penY = ev.y(penIndex)
        val isFreshContact = phase == 1 || phase == 0  // DOWN or HOVER_*
        if (isFreshContact && !lastUpX.isNaN()) {
            val dx = penX - lastUpX
            val dy = penY - lastUpY
            val dt = ev.eventTime - lastUpTimeMs
            if (dt < DEAD_ZONE_MS && (dx * dx + dy * dy) < DEAD_ZONE_PX_SQ) {
                return true  // consume but emit nothing
            }
        }

        // Gate new gestures on activeRect so touches/hovers starting inside the
        // status bar or letterbox bars are ignored, while any active hover or
        // contact that started inside activeRect clamps smoothly to its edges.
        val rect = activeBounds()
        val rectW = rect.width().coerceAtLeast(1).toFloat()
        val rectH = rect.height().coerceAtLeast(1).toFloat()
        val rectL = rect.left.toFloat()
        val rectT = rect.top.toFloat()
        val haveRect = rect.width() > 0 && rect.height() > 0
        val inBar = haveRect && (penX < rectL || penX > rectL + rectW
                || penY < rectT || penY > rectT + rectH)

        val allowOutside = when (phase) {
            0 -> pcInRange      // HOVER_ENTER / HOVER_MOVE: clamp if already hovering in-bounds
            1 -> false          // DOWN: must originate inside activeRect
            2 -> pcInContact    // MOVE: clamp while tip is down; drop if DOWN started in a bar
            3 -> pcInContact    // UP: release at clamped edge if tip was down
            4 -> pcInRange      // HOVER_EXIT / CANCEL: leave if PC thinks pen is in range
            else -> pcInContact
        }
        if (inBar && !allowOutside) return true

        if (phase == 3) {  // UP at the pen's index (only arm dead zone for emitted lifts)
            lastUpX = penX
            lastUpY = penY
            lastUpTimeMs = ev.eventTime
        }

        val terminal = phase == 3 || phase == 4
        val (outX, outY) = if (terminal && inBar && !lastSentX.isNaN()) {
            lastSentX to lastSentY
        } else {
            ((penX - rectL) / rectW).coerceIn(0f, 1f) to ((penY - rectT) / rectH).coerceIn(0f, 1f)
        }

        // pressure & orientation/tilt are reported per-pointer
        val pressure = ev.pressure(penIndex).coerceIn(0f, 1f)
        // Android's TouchInputMapper projects kernel ABS_TILT_X / ABS_TILT_Y
        // into polar (AXIS_TILT, AXIS_ORIENTATION) using the 3D tangent cone:
        //   tilt   = atan(hypot(tan(tiltX), tan(tiltY)))
        //   orient = atan2(-tan(tiltX), tan(tiltY))
        // Invert that projection back into signed Windows HID /
        // POINTER_PEN_INFO degrees (±90 max).
        val (tiltX, tiltY) = decomposeTilt(
            ev.tilt(penIndex),
            ev.orientation(penIndex)
        )

        // Emit historical samples first (Android batches at high rates),
        // clamping coordinates to activeRect so strokes crossing into the
        // status bar or letterbox edge reach 0.0 / 1.0 cleanly.
        val historySize = if (isHoverExit) 0 else ev.historySize
        for (i in 0 until historySize) {
            val hx = ev.historicalX(penIndex, i)
            val hy = ev.historicalY(penIndex, i)
            emit(
                PenSample(
                    tsNs = ev.historicalEventTime(i) * 1_000_000L,
                    phase = phase,
                    xNorm = ((hx - rectL) / rectW).coerceIn(0f, 1f),
                    yNorm = ((hy - rectT) / rectH).coerceIn(0f, 1f),
                    pressure = ev.historicalPressure(penIndex, i).coerceIn(0f, 1f),
                    tiltX = tiltX,
                    tiltY = tiltY,
                    buttons = if (inBar) (decodedButtons and lastSentButtons) else decodedButtons,
                    tool = tool
                )
            )
        }

        val sample = PenSample(
            tsNs = ev.eventTime * 1_000_000L,
            phase = phase,
            xNorm = outX,
            yNorm = outY,
            pressure = pressure,
            tiltX = tiltX,
            tiltY = tiltY,
            // While clamped in a bar, keep already-held buttons active (and allow
            // releases) without starting new button bindings out of bounds.
            buttons = if (inBar) (decodedButtons and lastSentButtons) else decodedButtons,
            tool = tool
        )
        if (isHoverExit) {
            pendingLeave?.invoke()
            pendingLeave = scheduler.schedule(LEAVE_GRACE_MS) {
                pendingLeave = null
                emit(sample)
            }
        } else {
            emit(sample)
        }
        return true
    }

    private fun emit(sample: PenSample) {
        lastSentX = sample.xNorm
        lastSentY = sample.yNorm
        lastSentButtons = sample.buttons
        pcInRange = sample.phase != 4
        pcInContact = sample.phase == 1 || sample.phase == 2
        onEvent(sample)
    }

    /** First pointer index whose toolType is STYLUS or ERASER, or -1. */
    private fun findPenIndex(ev: PenMotion): Int {
        for (i in 0 until ev.pointerCount) {
            if (ev.toolType(i) in TOOL_TYPES) return i
        }
        return -1
    }

    /**
     * Map an Android action to our wire phase, considering whether the
     * action is about the pen pointer or about another (finger) pointer
     * coexisting with it.
     *
     * `ACTION_POINTER_DOWN` / `ACTION_POINTER_UP` carry an [actionIndex];
     * if it matches `penIndex`, the pen itself is going down/up. If it
     * doesn't, a non-pen pointer joined or left a gesture and the pen
     * state is unchanged — we emit `move` so the PC keeps tracking the
     * pen's coordinates without spurious DOWN/UP transitions.
     */
    private fun mapPhase(ev: PenMotion, penIndex: Int): Int {
        val action = ev.actionMasked
        val isPenAction = ev.actionIndex == penIndex
        return when (action) {
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> 0
            MotionEvent.ACTION_DOWN -> if (isPenAction) 1 else 2
            MotionEvent.ACTION_POINTER_DOWN -> if (isPenAction) 1 else 2
            MotionEvent.ACTION_MOVE -> 2
            MotionEvent.ACTION_UP -> if (isPenAction) 3 else 2
            MotionEvent.ACTION_POINTER_UP -> if (isPenAction) 3 else 2
            MotionEvent.ACTION_HOVER_EXIT, MotionEvent.ACTION_CANCEL -> 4
            else -> 2
        }
    }

    /**
     * Returns a 3-bit mask: bit0=btn1, bit1=btn2, bit2=btn3.
     *
     * Primary path (MovinkPad firmware): btn3 = BUTTON_TERTIARY set.
     * Defensive chord fallback (older Wacom desktop firmware): both stylus bits
     * transitioned 0→1 in the same event ⇒ btn3, with stylus bits suppressed
     * so the PC doesn't see a phantom btn1+btn2 combo.
     */
    private fun decodeButtons(
        nowPrimary: Boolean,
        nowSecondary: Boolean,
        nowTertiary: Boolean,
        chordTransition: Boolean,
    ): Int {
        if (chordTransition) chordLatched = true
        if (chordLatched) {
            // Older firmware: both stylus bits flipped at once = btn3, until
            // both are released (a staggered release must not surface as a
            // phantom btn1 / btn2 press).
            if (nowPrimary || nowSecondary) return 0b100
            chordLatched = false
        }
        var bits = 0
        if (nowPrimary)  bits = bits or 0b001
        if (nowSecondary) bits = bits or 0b010
        if (nowTertiary)  bits = bits or 0b100
        return bits
    }

    companion object {
        private val TOOL_TYPES = intArrayOf(
            MotionEvent.TOOL_TYPE_STYLUS,
            MotionEvent.TOOL_TYPE_ERASER
        )

        /** Spatial dead zone radius in view pixels (squared for cheap compare). */
        private const val DEAD_ZONE_PX_SQ = 5f * 5f
        /** Time window in ms during which the dead zone applies after ACTION_UP. */
        private const val DEAD_ZONE_MS = 80L
        /** How long a HOVER_EXIT waits for a DOWN before it counts as a leave. */
        const val LEAVE_GRACE_MS = 50L

        /**
         * Cap just below π/2 (89.99°) so `cos(tilt)` never hits zero and
         * single-precision float rounding of `orient = ±π/2` cannot flip the
         * perpendicular axis to ±90° at the 90° singularity.
         */
        private val MAX_TILT_RAD = Math.toRadians(89.99)

        /**
         * Exact inverse of Android's 3D tangent tilt projection using `atan2`
         * (avoids `tan(π/2) = ∞` hazards):
         *   tiltX = atan2(-sin(tilt) * sin(orient), cos(tilt))
         *   tiltY = atan2( sin(tilt) * cos(orient), cos(tilt))
         */
        internal fun decomposeTilt(tiltRad: Float, orientRad: Float): Pair<Float, Float> {
            if (!tiltRad.isFinite() || !orientRad.isFinite() || tiltRad <= 0f) {
                return 0f to 0f
            }
            val clampedTilt = tiltRad.toDouble().coerceIn(0.0, MAX_TILT_RAD)
            val orient = orientRad.toDouble()
            val sinTilt = Math.sin(clampedTilt)
            val cosTilt = Math.cos(clampedTilt)
            val tx = Math.toDegrees(Math.atan2(-sinTilt * Math.sin(orient), cosTilt)).toFloat()
            val ty = Math.toDegrees(Math.atan2(sinTilt * Math.cos(orient), cosTilt)).toFloat()
            return (if (tx == 0f) 0f else tx) to (if (ty == 0f) 0f else ty)
        }
    }
}

/**
 * The parts of a [MotionEvent] the pen decoder reads. Lets the decoder run
 * in plain JVM unit tests with scripted events.
 */
interface PenMotion {
    val actionMasked: Int
    val actionIndex: Int
    val pointerCount: Int
    val buttonState: Int
    /** Milliseconds, `MotionEvent.getEventTime()` time base. */
    val eventTime: Long
    val historySize: Int
    fun toolType(i: Int): Int
    fun x(i: Int): Float
    fun y(i: Int): Float
    fun pressure(i: Int): Float
    /** `AXIS_TILT`, radians. */
    fun tilt(i: Int): Float
    /** `AXIS_ORIENTATION`, radians. */
    fun orientation(i: Int): Float
    fun historicalX(i: Int, h: Int): Float
    fun historicalY(i: Int, h: Int): Float
    fun historicalPressure(i: Int, h: Int): Float
    fun historicalEventTime(h: Int): Long
}

/** Production adapter. */
class MotionEventPenMotion(private val ev: MotionEvent) : PenMotion {
    override val actionMasked get() = ev.actionMasked
    override val actionIndex get() = ev.actionIndex
    override val pointerCount get() = ev.pointerCount
    override val buttonState get() = ev.buttonState
    override val eventTime get() = ev.eventTime
    override val historySize get() = ev.historySize
    override fun toolType(i: Int) = ev.getToolType(i)
    override fun x(i: Int) = ev.getX(i)
    override fun y(i: Int) = ev.getY(i)
    override fun pressure(i: Int) = ev.getPressure(i)
    override fun tilt(i: Int) = ev.getAxisValue(MotionEvent.AXIS_TILT, i)
    override fun orientation(i: Int) = ev.getAxisValue(MotionEvent.AXIS_ORIENTATION, i)
    override fun historicalX(i: Int, h: Int) = ev.getHistoricalX(i, h)
    override fun historicalY(i: Int, h: Int) = ev.getHistoricalY(i, h)
    override fun historicalPressure(i: Int, h: Int) = ev.getHistoricalPressure(i, h)
    override fun historicalEventTime(h: Int) = ev.getHistoricalEventTime(h)
}

/** Deferred-work hook so the decoder's timers are testable. */
fun interface PenScheduler {
    /** Run [block] after [delayMs]; returns a function that cancels it. */
    fun schedule(delayMs: Long, block: () -> Unit): () -> Unit
}

/** Production scheduler: the main looper, which also delivers input. */
class MainLooperScheduler : PenScheduler {
    private val handler = android.os.Handler(android.os.Looper.getMainLooper())
    override fun schedule(delayMs: Long, block: () -> Unit): () -> Unit {
        val r = Runnable { block() }
        handler.postDelayed(r, delayMs)
        return { handler.removeCallbacks(r) }
    }
}
