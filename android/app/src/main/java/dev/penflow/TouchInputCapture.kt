package dev.penflow

import android.graphics.Rect
import android.util.Log
import android.view.MotionEvent

/**
 * Translates Android multi-finger touch `MotionEvent`s into wire-format
 * touch snapshots.
 *
 * Each consumed event emits a *snapshot* of all currently active fingers.
 * The PC server diffs successive snapshots to compute DOWN / MOVE / UP
 * transitions for the WinRT InputInjector touch API. This avoids encoding
 * Android's per-event action semantics (ACTION_POINTER_DOWN, _UP, etc.) into
 * the wire — server only cares about "what fingers are currently down".
 *
 * Fingers that initially touch down inside `activeRect` are tracked until
 * they lift, clamping their coordinates to `activeRect` if a drag briefly
 * crosses into the top status bar or letterbox bars. Fingers that touch down
 * outside `activeRect` are ignored for their entire lifetime so status-bar
 * touches do not trigger accidental clicks at the top edge.
 *
 * On `ACTION_POINTER_UP` / `ACTION_UP`, the lifted pointer is **excluded**
 * from the snapshot (Android keeps it in the pointer list of that single
 * event for the action-index lookup). On `ACTION_CANCEL` we emit an empty
 * snapshot so the server lifts everything.
 *
 * Stylus / pen events are handled exclusively by `PenInputCapture` — the
 * activity dispatches to it first, so by the time we run the event has no
 * stylus pointers in it. As cheap defence-in-depth we still filter the
 * per-contact loop to `TOOL_TYPE_FINGER`, in case an event slips through
 * with mixed tool types (e.g. a `TOOL_TYPE_PALM` at index 0 plus real
 * fingers at higher indices) and we'd otherwise inject a non-finger
 * coordinate as a touch contact on the PC.
 */
class TouchInputCapture(
    /** Same semantics as `PenInputCapture.activeBounds` — fingers landing in
     *  the status bar or letterbox bars are ignored on initial touchdown,
     *  while active drags clamp to the rect edges. */
    private val activeRect: () -> Rect,
    private val onSnapshot: (TouchSnapshot) -> Unit,
) {
    data class TouchSnapshot(
        val tsNs: Long,
        val contacts: List<Protocol.TouchContact>,
    )

    /** Pointer IDs whose initial touchdown landed inside `activeRect`. */
    private val trackedPointers = HashSet<Int>()

    fun consume(ev: MotionEvent): Boolean {
        val hadTracked = trackedPointers.isNotEmpty()
        val hasFinger = (0 until ev.pointerCount).any {
            ev.getToolType(it) == MotionEvent.TOOL_TYPE_FINGER
        }
        Log.d(
            TAG,
            "ev action=${ev.actionMasked} pointers=${ev.pointerCount} " +
                    "tool0=${ev.getToolType(0)} hasFinger=$hasFinger"
        )
        if (!hasFinger) {
            when (ev.actionMasked) {
                MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_UP -> {
                    trackedPointers.clear()
                    if (hadTracked) {
                        Log.d(TAG, "non-finger ${ev.actionMasked} with tracked contacts -> lifting")
                        onSnapshot(TouchSnapshot(ev.eventTime * 1_000_000L, emptyList()))
                        return true
                    }
                }
                MotionEvent.ACTION_POINTER_UP -> {
                    trackedPointers.remove(ev.getPointerId(ev.actionIndex))
                    if (hadTracked && trackedPointers.isEmpty()) {
                        Log.d(TAG, "non-finger POINTER_UP cleared tracked contacts -> lifting")
                        onSnapshot(TouchSnapshot(ev.eventTime * 1_000_000L, emptyList()))
                        return true
                    }
                }
            }
            return false
        }

        val rect = activeRect()
        val rectW = rect.width().coerceAtLeast(1).toFloat()
        val rectH = rect.height().coerceAtLeast(1).toFloat()
        val rectL = rect.left.toFloat()
        val rectT = rect.top.toFloat()
        val haveRect = rect.width() > 0 && rect.height() > 0

        fun isInsideActiveRect(x: Float, y: Float): Boolean {
            return !haveRect || x >= rectL && x < rectL + rectW && y >= rectT && y < rectT + rectH
        }

        val contacts: List<Protocol.TouchContact> = when (ev.actionMasked) {
            MotionEvent.ACTION_CANCEL -> {
                trackedPointers.clear()
                emptyList()
            }
            else -> {
                when (ev.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        trackedPointers.clear()
                        if (ev.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER &&
                            isInsideActiveRect(ev.getX(0), ev.getY(0))
                        ) {
                            trackedPointers.add(ev.getPointerId(0))
                        }
                    }
                    MotionEvent.ACTION_POINTER_DOWN -> {
                        val idx = ev.actionIndex
                        if (ev.getToolType(idx) == MotionEvent.TOOL_TYPE_FINGER &&
                            isInsideActiveRect(ev.getX(idx), ev.getY(idx))
                        ) {
                            trackedPointers.add(ev.getPointerId(idx))
                        }
                    }
                }

                // The pointer at actionIndex is lifted on POINTER_UP / UP and
                // must not appear in the next "currently active" snapshot.
                val liftedIndex = when (ev.actionMasked) {
                    MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP -> ev.actionIndex
                    else -> -1
                }
                val n = ev.pointerCount
                val list = ArrayList<Protocol.TouchContact>(n)
                for (i in 0 until n) {
                    val pointerId = ev.getPointerId(i)
                    if (i == liftedIndex) {
                        trackedPointers.remove(pointerId)
                        continue
                    }
                    // Only forward genuine finger contacts — drops any
                    // stylus/eraser/palm pointer that managed to coexist
                    // with fingers in this event so we never inject a
                    // non-finger position as a touch on the PC side.
                    if (ev.getToolType(i) != MotionEvent.TOOL_TYPE_FINGER) {
                        trackedPointers.remove(pointerId)
                        continue
                    }
                    if (pointerId !in trackedPointers) continue

                    val fx = ev.getX(i)
                    val fy = ev.getY(i)
                    list.add(
                        Protocol.TouchContact(
                            pointerId = pointerId,
                            xNorm = ((fx - rectL) / rectW).coerceIn(0f, 1f),
                            yNorm = ((fy - rectT) / rectH).coerceIn(0f, 1f),
                            pressure = ev.getPressure(i).coerceIn(0f, 1f),
                        )
                    )
                }
                if (ev.actionMasked == MotionEvent.ACTION_UP) {
                    trackedPointers.clear()
                }
                list
            }
        }

        if (!hadTracked && contacts.isEmpty()) {
            return false
        }

        Log.d(TAG, "snapshot: ${contacts.size} contacts -> sending")
        onSnapshot(TouchSnapshot(ev.eventTime * 1_000_000L, contacts))
        // If an ACTION_DOWN outside activeRect only flushed stale tracked state,
        // let Android still deliver that outside touch normally.
        return contacts.isNotEmpty() || ev.actionMasked != MotionEvent.ACTION_DOWN
    }

    companion object {
        private const val TAG = "TouchInputCapture"
    }
}