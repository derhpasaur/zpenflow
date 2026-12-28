package dev.penflow

import android.app.Activity
import android.app.ActivityManager
import android.app.AlertDialog
import android.app.NotificationManager
import android.app.admin.DevicePolicyManager
import android.content.DialogInterface
import android.content.Intent
import android.graphics.Color
import android.graphics.Point
import android.graphics.Rect
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.TextView
import android.widget.Toast
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import androidx.core.content.edit

/**
 * Top-level entry. Wires the Surface, the network client, and the pen
 * capture together. Phase 1 is intentionally minimal — connect on launch,
 * forward pen events, render incoming video.
 */
class MainActivity : Activity() {

    private lateinit var rootView: View
    private lateinit var surfaceView: SurfaceView
    private lateinit var statusView: TextView
    private lateinit var client: PenflowClient
    private lateinit var penCapture: PenInputCapture
    private lateinit var touchCapture: TouchInputCapture

    private val activityManager by lazy(LazyThreadSafetyMode.NONE) {
        getSystemService(ACTIVITY_SERVICE) as ActivityManager
    }
    private val dpm by lazy(LazyThreadSafetyMode.NONE) {
        getSystemService(DEVICE_POLICY_SERVICE) as DevicePolicyManager
    }
    private val notificationManager by lazy(LazyThreadSafetyMode.NONE) {
        getSystemService(NOTIFICATION_SERVICE) as NotificationManager
    }
    private val audioManager by lazy(LazyThreadSafetyMode.NONE) {
        getSystemService(AUDIO_SERVICE) as AudioManager
    }
    private val adminComponent by lazy(LazyThreadSafetyMode.NONE) {
        PenflowAdminReceiver.componentName(this)
    }

    @Volatile
    private var currentSurface: Surface? = null

    /** Rect (window pixels) the SurfaceView covers; smaller than the
     *  window when inset below the status bar or source aspect ≠ panel. */
    @Volatile
    private var activeRect: Rect = Rect()

    /** Mirrors the PC's CLIENT_CONFIG SCREEN_OFF bit. Sticky per
     *  session; re-evaluated on reconnect. */
    @Volatile
    private var screenOff: Boolean = false
    private var lastClientState: PenflowClient.State = PenflowClient.State.Disconnected

    private var statusBarInsetTop = 0
    private var hasWindowInsets = false

    private data class LayoutSpec(
        val encW: Int,
        val encH: Int,
        val cropRight: Int,
        val cropBottom: Int,
    )

    private var lastLayoutSpec: LayoutSpec? = null
    private var lastAppliedLayout: Triple<Rect, Int, Int>? = null

    private var previousInterruptionFilter: Int? = null
    private val mutedStreams = mutableListOf<Int>()
    private var backCallback: OnBackInvokedCallback? = null
    private var activeDialog: AlertDialog? = null
    private var volDownPresses = 0
    private var lastVolDownMs = 0L
    private var isActivityResumed = false
    private var isConnected = false
    private var autoLocked = false
    private var pendingAutoUnlock = false

    private val reapplyImmersiveRunnable = Runnable {
        if (!isFinishing && !isDestroyed) applyImmersiveMode()
    }

    private val consumeVolumeKeysListener =
        DialogInterface.OnKeyListener { _, keyCode, _ ->
            keyCode == KeyEvent.KEYCODE_VOLUME_DOWN ||
                keyCode == KeyEvent.KEYCODE_VOLUME_UP ||
                keyCode == KeyEvent.KEYCODE_VOLUME_MUTE
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        setContentView(R.layout.activity_main)
        rootView = findViewById(android.R.id.content)
        rootView.setBackgroundColor(Color.BLACK)
        surfaceView = findViewById(R.id.video_surface)
        statusView = findViewById(R.id.status)

        configureWindow()
        maybePromptForDndAccess()

        surfaceView.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {
                currentSurface = holder.surface
                Log.i(TAG, "surface ready ${surfaceView.width}x${surfaceView.height}")
                if (::client.isInitialized) client.onSurfaceReady(holder.surface)
            }

            override fun surfaceChanged(holder: SurfaceHolder, fmt: Int, w: Int, h: Int) {
                currentSurface = holder.surface
            }

            override fun surfaceDestroyed(holder: SurfaceHolder) {
                currentSurface = null
                if (::client.isInitialized) client.onSurfaceLost()
            }
        })

        // Exclude left & right edges below the status bar from Android's Back
        // gesture, and recompute canvas framing if decor dimensions change.
        window.decorView.addOnLayoutChangeListener { v, l, t, r, b, oldL, oldT, oldR, oldB ->
            if (r - l != oldR - oldL || b - t != oldB - oldT) {
                applyGestureExclusions(v)
                lastLayoutSpec?.let {
                    applyContainLayout(it.encW, it.encH, it.cropRight, it.cropBottom)
                }
                if (r - l > 0 && b - t > 0 && ::client.isInitialized && client.isRunning) {
                    client.updateDeviceCaps(detectDeviceCaps())
                }
            }
        }
        registerBackBlocker()

        rootView.isFocusable = true
        rootView.isFocusableInTouchMode = true
        // Deliver pen (and touch) events as they arrive instead of batched to the
        // next vsync: up to a frame less pen latency (Android 11+).
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            rootView.requestUnbufferedDispatch(InputDevice.SOURCE_CLASS_POINTER)
        }

        penCapture = PenInputCapture(
            activeRect = { activeRect },
            onEvent = { sample ->
                client.sendPenEvent(sample)
            }
        )

        touchCapture = TouchInputCapture(
            activeRect = { activeRect },
            onSnapshot = { snap ->
                client.sendTouchSnapshot(snap)
            }
        )

        val hud = findViewById<HudView>(R.id.hud)

        client = PenflowClient(
            abstractName = "penflow",
            onState = { st -> runOnUiThread { renderState(st) } },
            surfaceProvider = { currentSurface },
            hud = hud,
            onClientConfig = { cfg ->
                runOnUiThread {
                    val vis = if (cfg.hudEnabled) View.VISIBLE else View.GONE
                    // The HUD toggle hides BOTH overlays the user sees on the
                    // tablet: the right-side latency panel (HudView) and the
                    // top-left status / resolution readout. They're separate
                    // Views but conceptually one "instrumentation overlay".
                    hud.visibility = vis
                    statusView.visibility = vis

                    // Screen-off (Pen only): hide/show the video surface and dim/restore
                    // the panel. Toggling mid-session fires surfaceDestroyed /
                    // surfaceCreated automatically so PenflowClient pauses or
                    // re-attaches the MediaCodec decoder without reconnecting.
                    val wasScreenOff = screenOff
                    screenOff = cfg.screenOff
                    surfaceView.visibility =
                        if (cfg.screenOff) View.GONE else View.VISIBLE
                    if (isConnected) {
                        applyScreenBrightness(cfg.screenOff)
                    } else if (!cfg.screenOff) {
                        applyScreenBrightness(false)
                    }
                    if (wasScreenOff != cfg.screenOff && isConnected) {
                        if (cfg.screenOff) {
                            // Entering PenOnly: immediately switch label to "pen only".
                            renderState(lastClientState)
                        } else {
                            // Leaving PenOnly: avoid flashing stale target dims before
                            // startNewStream emits the new video dimensions.
                            statusView.text = "connected"
                        }
                    }
                }
            },
        )
    }

    override fun onStart() {
        super.onStart()
        // Back within the grace period: the session never ended.
        client.cancelPendingDisconnect()
        if (!client.isRunning) {
            client.connect(detectDeviceCaps())
        } else {
            client.updateDeviceCaps(detectDeviceCaps())
        }
    }

    override fun onResume() {
        super.onResume()
        isActivityResumed = true
        setSuppressNotifications(true)
        setAudioMuted(true)
        val owner = isDeviceOwner()
        if (isConnected) {
            pendingAutoUnlock = false
            if (autoLocked && owner && isAutoLockEnabled() && !isScreenPinned()) {
                enterKioskLock(true)
            } else {
                applyImmersiveMode()
            }
        } else if (pendingAutoUnlock) {
            pendingAutoUnlock = false
            autoLocked = false
            exitKioskLock()
        } else {
            applyImmersiveMode()
        }
    }

    override fun onPause() {
        isActivityResumed = false
        setSuppressNotifications(false)
        setAudioMuted(false)
        super.onPause()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) applyImmersiveMode()
    }

    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun onBackPressed() {
        // Intentionally ignored so stray edge swipes cannot exit Penflow.
        // Use triple-press Volume Down to open the exit menu.
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        when (keyCode) {
            KeyEvent.KEYCODE_VOLUME_DOWN -> {
                if (event.repeatCount == 0) {
                    val now = SystemClock.uptimeMillis()
                    volDownPresses = if (now - lastVolDownMs <= EXIT_TAP_WINDOW_MS) {
                        volDownPresses + 1
                    } else {
                        1
                    }
                    lastVolDownMs = now

                    if (volDownPresses >= 3) {
                        volDownPresses = 0
                        showExitMenu()
                    }
                }
                return true
            }
            KeyEvent.KEYCODE_VOLUME_UP,
            KeyEvent.KEYCODE_VOLUME_MUTE -> return true
        }
        return super.onKeyDown(keyCode, event)
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        return when (keyCode) {
            KeyEvent.KEYCODE_VOLUME_DOWN,
            KeyEvent.KEYCODE_VOLUME_UP,
            KeyEvent.KEYCODE_VOLUME_MUTE -> true
            else -> super.onKeyUp(keyCode, event)
        }
    }

    override fun onStop() {
        // The tablet's screen turned off (or another app came to the
        // front). Ending the session right away removed the PC's virtual
        // display, and Windows moved its windows to the main screen; a
        // short sleep now keeps the session, and the video resumes with a
        // keyframe when the screen comes back.
        client.disconnectAfter(SLEEP_GRACE_MS)
        super.onStop()
    }

    override fun onDestroy() {
        window.decorView.removeCallbacks(reapplyImmersiveRunnable)
        activeDialog?.dismiss()
        activeDialog = null
        if (isDeviceOwner()) {
            runCatching {
                dpm.setStatusBarDisabled(adminComponent, false)
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            backCallback?.let { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it) }
            backCallback = null
        }
        client.close()
        super.onDestroy()
    }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        // Pen events first (they use a different toolType so don't conflict with
        // touch). If the pen capture rejects the event (toolType=FINGER), fall
        // through to touch capture.
        if (penCapture.consume(ev)) return true
        if (touchCapture.consume(ev)) return true
        return super.dispatchTouchEvent(ev)
    }

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean {
        // Hover events from the pen go through here while not contacting.
        return penCapture.consume(ev) || super.dispatchGenericMotionEvent(ev)
    }

    private fun renderState(st: PenflowClient.State) {
        lastClientState = st
        val wasConnected = isConnected
        val nowConnected = st is PenflowClient.State.Connected
        isConnected = nowConnected
        if (nowConnected) {
            applyScreenBrightness(screenOff)
        } else if (screenOff) {
            // Undo screen-off dimming and restore SurfaceView visibility when
            // disconnected so status is readable and the surface is ready if
            // the next session streams video.
            applyScreenBrightness(false)
            surfaceView.visibility = View.VISIBLE
        }
        statusView.text = when (st) {
            PenflowClient.State.Disconnected -> "disconnected"
            PenflowClient.State.Connecting -> "connecting…"
            is PenflowClient.State.Connected -> if (screenOff)
                "pen only (${st.activeWidth}x${st.activeHeight} target)"
            else
                "connected ${st.activeWidth}x${st.activeHeight}@${st.fps}"
            is PenflowClient.State.Error -> "error: ${st.message}"
        }
        if (st is PenflowClient.State.Connected) {
            // Run the contain layout in both modes so activeRect preserves
            // the target monitor's aspect ratio — otherwise pen strokes
            // would be stretched in screen_off when panel and monitor
            // aspects differ. SurfaceView resize is a no-op when GONE.
            // TODO: expose a "Mapping" setting in the GUI (aspect-fit /
            // stretch / custom rect) so power users can pick.
            applyContainLayout(st.width, st.height, st.cropRight, st.cropBottom)
        }
        syncAutoKioskLock(wasConnected, st)
    }

    private fun syncAutoKioskLock(wasConnected: Boolean, st: PenflowClient.State) {
        when (st) {
            is PenflowClient.State.Connected -> {
                pendingAutoUnlock = false
                if (!wasConnected && isDeviceOwner() && isAutoLockEnabled()) {
                    autoLocked = true
                    if (isActivityResumed && !isScreenPinned()) {
                        enterKioskLock(true)
                    }
                }
            }
            PenflowClient.State.Disconnected -> {
                if (autoLocked) {
                    autoLocked = false
                    if (!isActivityResumed) {
                        // Also retry on next onResume in case stopLockTask() is
                        // ignored while the activity is backgrounded/asleep.
                        pendingAutoUnlock = true
                    }
                    exitKioskLock(reapplyUi = isActivityResumed)
                }
            }
            PenflowClient.State.Connecting,
            is PenflowClient.State.Error -> {
                // Keep the current lock state during transient Connecting/Error states.
            }
        }
    }

    /** One-time static window flags, black status bar, and inset listener. */
    @Suppress("DEPRECATION")
    private fun configureWindow() {
        window.addFlags(
            WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON or
                WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS
        )
        window.clearFlags(
            WindowManager.LayoutParams.FLAG_TRANSLUCENT_STATUS or
                WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION
        )
        window.statusBarColor = Color.BLACK
        window.navigationBarColor = Color.TRANSPARENT
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isStatusBarContrastEnforced = false
            window.isNavigationBarContrastEnforced = false
        }
        window.attributes = window.attributes.apply {
            layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.setDecorFitsSystemWindows(false)
        }
        window.decorView.setOnApplyWindowInsetsListener { v, insets ->
            val topInset = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                insets.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars()).top
            } else {
                insets.stableInsetTop
            }
            updateStatusBarInset(topInset)
            v.onApplyWindowInsets(insets)
        }
        window.decorView.requestApplyInsets()
    }

    private fun updateStatusBarInset(topInset: Int) {
        if (topInset < 0) return
        val firstInsets = !hasWindowInsets
        hasWindowInsets = true
        val changed = topInset != statusBarInsetTop
        if (!changed && !firstInsets) return
        if (changed) {
            statusBarInsetTop = topInset
            rootView.setPadding(0, topInset, 0, 0)
            applyGestureExclusions(window.decorView)
            lastLayoutSpec?.let {
                applyContainLayout(it.encW, it.encH, it.cropRight, it.cropBottom)
            }
        }
        if (::client.isInitialized && client.isRunning) {
            client.updateDeviceCaps(detectDeviceCaps())
        }
    }

    @Suppress("DEPRECATION")
    private fun applyImmersiveMode() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.insetsController?.let { controller ->
                controller.systemBarsBehavior =
                    WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                // Keep statusBars shown permanently so top-edge swipes never trigger
                // transient-bar overlays or stuck auto-hide states. In Kiosk Mode,
                // LOCK_TASK_FEATURE_NONE + setStatusBarDisabled(true) keep it blank
                // and un-pullable, while rootView padding keeps the canvas below it.
                controller.show(WindowInsets.Type.statusBars())
                controller.hide(WindowInsets.Type.navigationBars())
                controller.setSystemBarsAppearance(
                    0,
                    WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS,
                )
            }
        } else {
            window.decorView.systemUiVisibility = (
                View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE or
                    View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                )
        }
    }

    private fun applyGestureExclusions(target: View) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return
        if (!target.isAttachedToWindow) return
        val w = target.width
        val h = target.height
        if (w <= 0 || h <= 0) return

        val edgePx = (48f * resources.displayMetrics.density).toInt().coerceAtMost(w / 4)
        val top = statusBarInsetTop.coerceIn(0, h)
        target.systemGestureExclusionRects = listOf(
            Rect(0, top, edgePx, h),
            Rect(w - edgePx, top, w, h),
        )
    }

    private fun registerBackBlocker() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        val cb = OnBackInvokedCallback {
            // Swallow predictive back gestures while Penflow is open.
        }
        backCallback = cb
        onBackInvokedDispatcher.registerOnBackInvokedCallback(
            OnBackInvokedDispatcher.PRIORITY_DEFAULT,
            cb,
        )
    }

    private fun isScreenPinned(): Boolean =
        activityManager.lockTaskModeState != ActivityManager.LOCK_TASK_MODE_NONE

    private fun isDeviceOwner(): Boolean =
        dpm.isDeviceOwnerApp(packageName)

    private fun isAutoLockEnabled(): Boolean =
        getPreferences(MODE_PRIVATE).getBoolean(PREF_AUTO_LOCK, false)

    private fun setAutoLockEnabled(enabled: Boolean) {
        getPreferences(MODE_PRIVATE)
            .edit {
                putBoolean(PREF_AUTO_LOCK, enabled)
            }
    }

    private fun enterKioskLock(owner: Boolean = isDeviceOwner()) {
        if (owner) {
            runCatching {
                if (!dpm.isLockTaskPermitted(packageName)) {
                    dpm.setLockTaskPackages(adminComponent, arrayOf(packageName))
                }
                if (dpm.getLockTaskFeatures(adminComponent) != DevicePolicyManager.LOCK_TASK_FEATURE_NONE) {
                    dpm.setLockTaskFeatures(adminComponent, DevicePolicyManager.LOCK_TASK_FEATURE_NONE)
                }
            }.onFailure {
                Log.w(TAG, "Unable to configure lock task policies", it)
            }
        }
        runCatching { startLockTask() }
            .onFailure { Log.w(TAG, "Unable to start lock task mode", it) }

        if (owner) {
            runCatching {
                dpm.setStatusBarDisabled(adminComponent, true)
            }.onFailure {
                Log.w(TAG, "Unable to disable status bar", it)
            }
        }
        applyImmersiveMode()
        window.decorView.removeCallbacks(reapplyImmersiveRunnable)
        window.decorView.postDelayed(reapplyImmersiveRunnable, 300L)
    }

    private fun exitKioskLock(reapplyUi: Boolean = true) {
        window.decorView.removeCallbacks(reapplyImmersiveRunnable)
        if (isScreenPinned()) {
            runCatching { stopLockTask() }
                .onFailure { Log.w(TAG, "Unable to stop lock task mode", it) }
        }
        if (isDeviceOwner()) {
            runCatching {
                dpm.setStatusBarDisabled(adminComponent, false)
            }.onFailure {
                Log.w(TAG, "Unable to re-enable status bar", it)
            }
        }
        if (reapplyUi && !isFinishing && !isDestroyed) {
            applyImmersiveMode()
            window.decorView.postDelayed(reapplyImmersiveRunnable, 300L)
        }
    }

    private fun showExitMenu() {
        if (activeDialog?.isShowing == true) return
        val locked = isScreenPinned()
        val owner = isDeviceOwner()

        val items = mutableListOf<Pair<String, () -> Unit>>()

        val lockLabel = when {
            owner && locked -> "Unlock Kiosk Mode"
            owner -> "Enter Kiosk Mode (Lock All Edges)"
            locked -> "Unpin Screen"
            else -> "Pin Screen"
        }
        items += lockLabel to {
            if (locked) {
                autoLocked = false
                pendingAutoUnlock = false
                exitKioskLock()
            } else {
                autoLocked = false
                pendingAutoUnlock = false
                window.decorView.post { enterKioskLock() }
            }
        }

        if (owner) {
            val autoLock = isAutoLockEnabled()
            items += "Auto-lock when connected: ${if (autoLock) "ON" else "OFF"}" to {
                val next = !autoLock
                setAutoLockEnabled(next)
                if (next) {
                    if (isConnected) {
                        autoLocked = true
                        pendingAutoUnlock = false
                        if (!isScreenPinned()) {
                            window.decorView.post { enterKioskLock() }
                        }
                    }
                } else {
                    autoLocked = false
                    pendingAutoUnlock = false
                }
            }
        }

        items += "Exit App" to {
            exitKioskLock(reapplyUi = false)
            finish()
        }

        if (owner) {
            items += "Remove Device Owner…" to {
                confirmRemoveDeviceOwner()
            }
        }

        val labels = items.map { it.first }.toTypedArray()
        activeDialog = AlertDialog.Builder(this)
            .setTitle(if (owner) "Penflow (Device Owner)" else "Penflow")
            .setItems(labels) { _, which ->
                items[which].second.invoke()
            }
            .setNegativeButton("Cancel", null)
            .setOnKeyListener(consumeVolumeKeysListener)
            .setOnDismissListener { d ->
                if (activeDialog === d) activeDialog = null
            }
            .show()
    }

    private fun confirmRemoveDeviceOwner() {
        activeDialog = AlertDialog.Builder(this)
            .setTitle("Remove Device Owner?")
            .setMessage(
                "Penflow will give up Device Owner control so it can be uninstalled normally. " +
                    "Re-enabling it later requires running ADB again with accounts removed."
            )
            .setPositiveButton("Remove") { _, _ ->
                exitKioskLock(reapplyUi = false)
                runCatching {
                    dpm.setLockTaskPackages(adminComponent, emptyArray())
                    @Suppress("DEPRECATION")
                    dpm.clearDeviceOwnerApp(packageName)
                    setAutoLockEnabled(false)
                    Toast.makeText(this, "Device Owner removed", Toast.LENGTH_LONG).show()
                }.onFailure {
                    Log.w(TAG, "Unable to clear Device Owner", it)
                    Toast.makeText(this, "Failed to remove Device Owner", Toast.LENGTH_LONG).show()
                }
            }
            .setNegativeButton("Cancel", null)
            .setOnKeyListener(consumeVolumeKeysListener)
            .setOnDismissListener { d ->
                if (activeDialog === d) activeDialog = null
            }
            .show()
    }

    /**
     * Suppresses floating heads-up notification popups while Penflow is in
     * the foreground (requires one-time Do Not Disturb access in Android
     * Settings). Leaves DND untouched if the user already enabled it manually.
     */
    private fun setSuppressNotifications(suppress: Boolean) {
        if (!notificationManager.isNotificationPolicyAccessGranted) return

        if (suppress) {
            val current = notificationManager.currentInterruptionFilter
            if (current == NotificationManager.INTERRUPTION_FILTER_ALL) {
                previousInterruptionFilter = current
                // Blocks all notification banners/chimes while still allowing alarms.
                // Change to INTERRUPTION_FILTER_NONE to silence alarms too.
                notificationManager.setInterruptionFilter(NotificationManager.INTERRUPTION_FILTER_ALARMS)
            }
        } else {
            previousInterruptionFilter?.let { saved ->
                notificationManager.setInterruptionFilter(saved)
                previousInterruptionFilter = null
            }
        }
    }

    /**
     * Mutes media and system audio while Penflow is in the foreground (without
     * showing the volume UI) and restores the previous state on pause.
     * Notifications and ringtones are handled separately by DND.
     */
    private fun setAudioMuted(mute: Boolean) {
        if (mute) {
            for (stream in AUDIO_STREAMS_TO_MUTE) {
                if (stream !in mutedStreams && !audioManager.isStreamMute(stream)) {
                    runCatching {
                        audioManager.adjustStreamVolume(stream, AudioManager.ADJUST_MUTE, 0)
                        mutedStreams.add(stream)
                    }.onFailure {
                        Log.w(TAG, "Unable to mute audio stream $stream", it)
                    }
                }
            }
        } else {
            for (stream in mutedStreams) {
                runCatching {
                    audioManager.adjustStreamVolume(stream, AudioManager.ADJUST_UNMUTE, 0)
                }.onFailure {
                    Log.w(TAG, "Unable to unmute audio stream $stream", it)
                }
            }
            mutedStreams.clear()
        }
    }

    private fun maybePromptForDndAccess() {
        if (notificationManager.isNotificationPolicyAccessGranted) return

        val prefs = getPreferences(MODE_PRIVATE)
        if (prefs.getBoolean(PREF_DND_PROMPTED, false)) return
        prefs.edit { putBoolean(PREF_DND_PROMPTED, true)}

        activeDialog = AlertDialog.Builder(this)
            .setTitle("Hide notifications while drawing?")
            .setMessage(
                "Grant Penflow Do Not Disturb access so notification popups stay hidden while the app is open."
            )
            .setPositiveButton("Open Settings") { _, _ ->
                runCatching {
                    startActivity(Intent(Settings.ACTION_NOTIFICATION_POLICY_ACCESS_SETTINGS))
                }.onFailure {
                    Log.w(TAG, "Unable to open notification policy settings", it)
                }
            }
            .setNegativeButton("Not now", null)
            .setOnKeyListener(consumeVolumeKeysListener)
            .setOnDismissListener { d ->
                if (activeDialog === d) activeDialog = null
            }
            .show()
    }

    /** Per-window brightness override; no WRITE_SETTINGS needed. */
    private fun applyScreenBrightness(dim: Boolean) {
        val lp = window.attributes
        val target = if (dim) {
            WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_OFF
        } else {
            WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
        }
        if (lp.screenBrightness != target) {
            lp.screenBrightness = target
            window.attributes = lp
            Log.i(TAG, "screen_off=$dim — brightness override = $target")
        }
    }

    /** Contain-fit the SurfaceView inside the usable area below the status bar.
     *  Posted to root so layout has finished — `Connected` can fire before `onLayout`. */
    private fun applyContainLayout(
        encodedWidth: Int,
        encodedHeight: Int,
        cropRight: Int = 0,
        cropBottom: Int = 0,
    ) {
        val activeW = (encodedWidth - cropRight).coerceAtLeast(1)
        val activeH = (encodedHeight - cropBottom).coerceAtLeast(1)
        if (encodedWidth <= 0 || encodedHeight <= 0) return
        lastLayoutSpec = LayoutSpec(encodedWidth, encodedHeight, cropRight, cropBottom)
        rootView.post {
            val padLeft = rootView.paddingLeft
            val padTop = rootView.paddingTop
            val padRight = rootView.paddingRight
            val padBottom = rootView.paddingBottom
            val usableW = rootView.width - padLeft - padRight
            val usableH = rootView.height - padTop - padBottom
            if (usableW <= 0 || usableH <= 0) return@post

            // Fit the ACTIVE content inside the usable area below the status bar.
            val scale = minOf(usableW.toFloat() / activeW, usableH.toFloat() / activeH)
            val activeRectW = (activeW * scale).toInt().coerceAtLeast(1)
            val activeRectH = (activeH * scale).toInt().coerceAtLeast(1)
            val marginLeft = (usableW - activeRectW) / 2
            val marginTop = (usableH - activeRectH) / 2

            val surfaceW = kotlin.math.round(activeRectW.toDouble() * encodedWidth / activeW)
                .toInt().coerceAtLeast(activeRectW)
            val surfaceH = kotlin.math.round(activeRectH.toDouble() * encodedHeight / activeH)
                .toInt().coerceAtLeast(activeRectH)

            val newRect = Rect(
                rootView.left + padLeft + marginLeft,
                rootView.top + padTop + marginTop,
                rootView.left + padLeft + marginLeft + activeRectW,
                rootView.top + padTop + marginTop + activeRectH,
            )
            val layoutKey = Triple(newRect, surfaceW, surfaceH)
            if (layoutKey == lastAppliedLayout) return@post
            lastAppliedLayout = layoutKey
            activeRect = newRect

            val lp = surfaceView.layoutParams as? FrameLayout.LayoutParams
                ?: FrameLayout.LayoutParams(surfaceW, surfaceH)
            lp.width = surfaceW
            lp.height = surfaceH
            // Anchor TOP|START (not CENTER) so all padding stays on the right/bottom.
            lp.gravity = Gravity.TOP or Gravity.START
            lp.leftMargin = marginLeft
            lp.topMargin = marginTop
            surfaceView.layoutParams = lp

            // Hardware-crop the padded overhang in SurfaceFlinger.
            surfaceView.clipBounds = if (cropRight > 0 || cropBottom > 0) {
                Rect(0, 0, activeRectW, activeRectH)
            } else {
                null
            }

            Log.i(
                TAG,
                "contain layout: usable=${usableW}x${usableH} active=${activeW}x${activeH} " +
                    "enc=${encodedWidth}x${encodedHeight} crop=${cropRight}x${cropBottom} " +
                    "surface=${surfaceW}x${surfaceH} activeRect=$activeRect",
            )
        }
    }

    /**
     * Reports our static device capabilities to the PC. These are read
     * from the actual InputDevice when possible, with safe defaults for
     * the Wacom Pro Pen 3 if no device is enumerated yet.
     */
    private fun detectDeviceCaps(): PenflowClient.DeviceCaps {
        val displayWidth: Int
        val displayHeight: Int
        val topInsetPx: Int
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val bounds = windowManager.maximumWindowMetrics.bounds
            displayWidth = bounds.width()
            displayHeight = bounds.height()
            val liveTop = if (hasWindowInsets) {
                statusBarInsetTop
            } else {
                window.decorView.rootWindowInsets
                    ?.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars())
                    ?.top
                    ?: windowManager.currentWindowMetrics.windowInsets
                        .getInsetsIgnoringVisibility(WindowInsets.Type.statusBars())
                        .top
            }
            topInsetPx = liveTop.coerceAtLeast(0)
        } else {
            val size = Point()
            @Suppress("DEPRECATION")
            windowManager.defaultDisplay.getRealSize(size)
            displayWidth = size.x
            displayHeight = size.y
            val liveTop = if (hasWindowInsets) {
                statusBarInsetTop
            } else {
                @Suppress("DEPRECATION")
                window.decorView.rootWindowInsets?.stableInsetTop ?: statusBarInsetTop
            }
            topInsetPx = liveTop.coerceAtLeast(0)
        }

        // Defaults match Wacom Pro Pen 3 specs. Android InputDevice
        // normalizes pressure to 0..1, so reading getMotionRange().max
        // for AXIS_PRESSURE always yields 1.0 — useless. We hardcode the
        // raw resolution because PEN_EVENT carries normalized floats over
        // the wire anyway, and this field is informational for the PC.
        val pressureMax = 8191
        var tiltMin = -90
        var tiltMax = 90
        val buttons = 3

        // Read real tilt range from any present stylus InputDevice.
        for (id in InputDevice.getDeviceIds()) {
            val dev = InputDevice.getDevice(id) ?: continue
            if (dev.sources and InputDevice.SOURCE_STYLUS == 0) continue
            dev.getMotionRange(MotionEvent.AXIS_TILT)?.let {
                // AXIS_TILT in Android is reported in radians.
                tiltMin = Math.toDegrees(it.min.toDouble()).toInt()
                tiltMax = Math.toDegrees(it.max.toDouble()).toInt()
            }
            break
        }

        return PenflowClient.DeviceCaps(
            displayWidth = displayWidth,
            displayHeight = displayHeight,
            penMaxPressure = pressureMax,
            penTiltMinDeg = tiltMin,
            penTiltMaxDeg = tiltMax,
            penButtonsCount = buttons,
            codecCaps = MediaCodecCaps.queryHardwareDecodeBitmask(),
            topInsetPx = topInsetPx,
        )
    }

    companion object {
        private const val TAG = "MainActivity"
        private const val PREF_DND_PROMPTED = "dnd_access_prompted"
        private const val PREF_AUTO_LOCK = "auto_lock_on_open"
        private const val EXIT_TAP_WINDOW_MS = 800L
        /** How long the session survives the screen being off. */
        private const val SLEEP_GRACE_MS = 5 * 60_000L
        private val AUDIO_STREAMS_TO_MUTE = intArrayOf(
            AudioManager.STREAM_MUSIC,
            AudioManager.STREAM_SYSTEM,
        )
    }
}
