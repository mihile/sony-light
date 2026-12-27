package com.sonylight.xm4keep

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothLeAudio
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.content.BroadcastReceiver
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.database.Cursor
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.view.WindowManager

internal object KeepContract {
    const val TAG = "SonyLightXm4Keep"
    const val ACTION_KEEP = "com.sonylight.xm4keep.action.KEEP"
    const val ACTION_RELEASE = "com.sonylight.xm4keep.action.RELEASE"
    const val ACTION_REQUEST_RELEASE = "com.sonylight.xm4keep.action.REQUEST_RELEASE"
    const val ACTION_CONFIRM_RELEASE = "com.sonylight.xm4keep.action.CONFIRM_RELEASE"
    const val ACTION_CANCEL_RELEASE = "com.sonylight.xm4keep.action.CANCEL_RELEASE"
    const val EXTRA_CODEC_75MS = "codec_75ms"
    const val EXTRA_PENDING_CONNECT = "pending_connect"
    const val EXTRA_RELEASE_REASON = "release_reason"
    const val EXTRA_XM4_MACS = "xm4_macs"
    const val CHANNEL_KEEP = "xm4_le_keep"
    const val NOTIF_KEEP_ID = 4101
    const val RELEASE_CONFIRM_TIMEOUT_MS = 8_000L
    const val DISCONNECT_GRACE_MS = 15_000L
    const val PENDING_CONNECT_GRACE_MS = 30_000L
    const val STEADY_CHECK_MS = 60_000L
    const val GRACE_CHECK_MAX_MS = 5_000L

    fun nextCheckDelayMs(xm4Connected: Boolean, disconnectedForMs: Long, graceMs: Long): Long =
        if (xm4Connected) STEADY_CHECK_MS
        else (graceMs - disconnectedForMs).coerceIn(500L, GRACE_CHECK_MAX_MS)

    private val xm4LePattern = Regex("""^WF-1000XM4\s*\(LE Audio\)(?:_[LR])?$""", RegexOption.IGNORE_CASE)

    fun isXm4LeName(name: String?): Boolean =
        !name.isNullOrBlank() && xm4LePattern.matches(name.trim())

    fun isXm6Name(name: String?): Boolean {
        val cleaned = name?.trim()?.replace(Regex("""^LE_""", RegexOption.IGNORE_CASE), "") ?: return false
        return cleaned.equals("WF-1000XM6", ignoreCase = true)
    }

    fun releaseReason(
        btEnabled: Boolean,
        xm4Connected: Boolean,
        xm6Connected: Boolean,
        disconnectedForMs: Long,
        graceMs: Long
    ): String? = when {
        !btEnabled -> "bluetooth_off"
        xm4Connected -> null
        xm6Connected -> "xm6_active"
        disconnectedForMs >= graceMs -> "xm4_disconnected"
        else -> null
    }

    enum class ReleaseStep { KEEP_NORMAL, ASK_CONFIRM, RELEASE_NOW }

    fun nextReleaseStep(action: String?, codec75ms: Boolean): ReleaseStep = when {
        action == ACTION_RELEASE -> ReleaseStep.RELEASE_NOW
        codec75ms -> ReleaseStep.KEEP_NORMAL
        action == ACTION_REQUEST_RELEASE -> ReleaseStep.ASK_CONFIRM
        action == ACTION_CONFIRM_RELEASE -> ReleaseStep.RELEASE_NOW
        else -> ReleaseStep.KEEP_NORMAL
    }

    fun resolveReleaseReason(action: String?, requestedReason: String?): String = when {
        action == ACTION_RELEASE -> requestedReason?.takeIf { it.isNotBlank() } ?: "auto_release"
        else -> "manual_release"
    }

    fun matchesXm4Bud(name: String?, address: String?, targetMacs: Set<String>): Boolean =
        isXm4LeName(name) || (!address.isNullOrBlank() && address.trim().uppercase() in targetMacs)

    fun startKeepService(
        context: Context,
        pendingConnect: Boolean,
        codec75ms: Boolean,
        xm4Macs: ArrayList<String> = arrayListOf()
    ) {
        val intent = Intent(context, KeepService::class.java)
            .setAction(ACTION_KEEP)
            .putExtra(EXTRA_PENDING_CONNECT, pendingConnect)
            .putExtra(EXTRA_CODEC_75MS, codec75ms)
        if (xm4Macs.isNotEmpty()) {
            intent.putStringArrayListExtra(EXTRA_XM4_MACS, xm4Macs)
        }
        runCatching { context.startForegroundService(intent) }
            .onFailure { Log.w(TAG, "startForegroundService failed: ${it.javaClass.simpleName}") }
    }

    fun buildKeepNotification(
        context: Context,
        codec75ms: Boolean,
        confirmingRelease: Boolean = false
    ): Notification {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_KEEP, "XM4 LE 오디오 안정화", NotificationManager.IMPORTANCE_MIN).apply {
                setShowBadge(false)
                description = "WF-1000XM4 LE 오디오를 저지연 모드로 유지합니다."
            }
        )
        if (codec75ms) {
            return Notification.Builder(context, CHANNEL_KEEP)
                .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
                .setContentTitle("WF-1000XM4 저지연 유지 중")
                .setContentText("7.5ms 설정 사용 중 · 연결 해제 시 자동 종료")
                .setOngoing(true)
                .build()
        }
        if (confirmingRelease) {
            val cancelIntent = PendingIntent.getService(
                context,
                3,
                Intent(context, KeepService::class.java).setAction(ACTION_CANCEL_RELEASE),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
            val confirmIntent = PendingIntent.getService(
                context,
                4,
                Intent(context, KeepService::class.java).setAction(ACTION_CONFIRM_RELEASE),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
            return Notification.Builder(context, CHANNEL_KEEP)
                .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
                .setContentTitle("저지연 모드를 해제할까요?")
                .setContentText("해제하면 소리가 왜곡될 수 있습니다.")
                .setOngoing(true)
                .addAction(Notification.Action.Builder(null, "유지", cancelIntent).build())
                .addAction(Notification.Action.Builder(null, "해제 확인", confirmIntent).build())
                .build()
        }
        val requestReleaseIntent = PendingIntent.getService(
            context,
            1,
            Intent(context, KeepService::class.java).setAction(ACTION_REQUEST_RELEASE),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return Notification.Builder(context, CHANNEL_KEEP)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentTitle("WF-1000XM4 저지연 유지 중")
            .setContentText("LE 오디오 연결 해제 시 자동 종료")
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "해제", requestReleaseIntent).build())
            .build()
    }
}

/**
 * 1-frame translucent activity in the dedicated CATEGORY_GAME UID.
 * Elevates UID importance to IMPORTANCE_FOREGROUND (100) so Samsung LeAudioService's
 * OnUidImportanceListener(cutpoint=200) enables Game mode, hands off to KeepService
 * (importance 125), then immediately finishes.
 */
class ArmActivity : Activity() {
    private val handler = Handler(Looper.getMainLooper())
    private var armed = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            setShowWhenLocked(true)
        }
        window.addFlags(
            WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
        )
    }

    override fun onResume() {
        super.onResume()
        if (armed) return
        armed = true
        val codec75ms = intent?.getBooleanExtra(KeepContract.EXTRA_CODEC_75MS, false) ?: false
        val pending = intent?.getBooleanExtra(KeepContract.EXTRA_PENDING_CONNECT, false) ?: false
        val macs = intent?.getStringArrayListExtra(KeepContract.EXTRA_XM4_MACS) ?: arrayListOf()
        if (KeepService.isRunning) {
            KeepContract.startKeepService(applicationContext, pending, codec75ms, macs)
            finishSilently()
            return
        }
        // Let ActivityManager deliver IMPORTANCE_FOREGROUND (100) to LeAudioService first,
        // then start KeepService (125) so this UID never drops above cutpoint 200.
        handler.postDelayed({
            KeepContract.startKeepService(applicationContext, pending, codec75ms, macs)
            handler.postDelayed({ finishSilently() }, 120L)
        }, 220L)
    }

    override fun onDestroy() {
        handler.removeCallbacksAndMessages(null)
        super.onDestroy()
    }

    @Suppress("DEPRECATION")
    private fun finishSilently() {
        finish()
        if (Build.VERSION.SDK_INT >= 34) {
            overrideActivityTransition(OVERRIDE_TRANSITION_CLOSE, 0, 0)
        } else {
            overridePendingTransition(0, 0)
        }
    }
}

/**
 * Minimal connectedDevice foreground service holding the dedicated CATEGORY_GAME UID
 * at importance 125 strictly while WF-1000XM4 LE Audio is connected.
 */
class KeepService : Service() {
    companion object {
        @Volatile internal var isRunning: Boolean = false
    }

    private val handler = Handler(Looper.getMainLooper())
    @Volatile private var leProxy: BluetoothLeAudio? = null
    private var btAdapter: BluetoothAdapter? = null
    private var disconnectedSinceMs: Long = 0L
    private var graceMs: Long = KeepContract.DISCONNECT_GRACE_MS
    private var stopping = false
    private var codec75ms = false
    private var confirmingRelease = false
    private var btReceiverRegistered = false
    private var targetMacs: Set<String> = emptySet()

    private val cancelReleaseTask = Runnable {
        if (!stopping && confirmingRelease) {
            setConfirmingRelease(false)
        }
    }

    private val checkTask = object : Runnable {
        override fun run() {
            if (stopping) return
            val delay = evaluate()
            if (!stopping && delay != null) {
                handler.postDelayed(this, delay)
            }
        }
    }

    private val btReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (stopping) return
            if (intent.action == BluetoothAdapter.ACTION_STATE_CHANGED) {
                val state = intent.getIntExtra(BluetoothAdapter.EXTRA_STATE, BluetoothAdapter.ERROR)
                if (state == BluetoothAdapter.STATE_OFF || state == BluetoothAdapter.STATE_TURNING_OFF) {
                    stopAndExit("bluetooth_off")
                    return
                }
            }
            handler.removeCallbacks(checkTask)
            handler.postDelayed(checkTask, 500L)
        }
    }

    private val proxyListener = object : BluetoothProfile.ServiceListener {
        override fun onServiceConnected(profile: Int, proxy: BluetoothProfile) {
            if (Build.VERSION.SDK_INT >= 33) {
                leProxy = proxy as? BluetoothLeAudio
            }
            handler.post { evaluate() }
        }
        override fun onServiceDisconnected(profile: Int) {
            leProxy = null
        }
    }

    private fun hasBtConnect(): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.S ||
            checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) == PackageManager.PERMISSION_GRANTED

    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(
                KeepContract.NOTIF_KEEP_ID,
                KeepContract.buildKeepNotification(this, codec75ms),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
            )
        } else {
            startForeground(
                KeepContract.NOTIF_KEEP_ID,
                KeepContract.buildKeepNotification(this, codec75ms)
            )
        }
        isRunning = true
        btAdapter = getSystemService(BluetoothManager::class.java)?.adapter
        val filter = IntentFilter().apply {
            addAction(BluetoothAdapter.ACTION_STATE_CHANGED)
            if (Build.VERSION.SDK_INT >= 33) {
                addAction(BluetoothLeAudio.ACTION_LE_AUDIO_CONNECTION_STATE_CHANGED)
            }
            addAction(BluetoothDevice.ACTION_ACL_CONNECTED)
            addAction(BluetoothDevice.ACTION_ACL_DISCONNECTED)
        }
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(btReceiver, filter, Context.RECEIVER_EXPORTED)
        } else {
            @Suppress("DEPRECATION")
            registerReceiver(btReceiver, filter)
        }
        btReceiverRegistered = true
        if (Build.VERSION.SDK_INT >= 33 && hasBtConnect()) {
            runCatching { btAdapter?.getProfileProxy(this, proxyListener, BluetoothProfile.LE_AUDIO) }
        }
        Log.i(KeepContract.TAG, "KeepService started (CATEGORY_GAME uid=${Process.myUid()})")
    }

    private fun setConfirmingRelease(confirm: Boolean) {
        confirmingRelease = confirm
        handler.removeCallbacks(cancelReleaseTask)
        runCatching {
            getSystemService(NotificationManager::class.java)
                ?.notify(
                    KeepContract.NOTIF_KEEP_ID,
                    KeepContract.buildKeepNotification(this, codec75ms, confirm)
                )
        }
        if (confirm) {
            handler.postDelayed(cancelReleaseTask, KeepContract.RELEASE_CONFIRM_TIMEOUT_MS)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            KeepContract.ACTION_CONFIRM_RELEASE,
            KeepContract.ACTION_REQUEST_RELEASE,
            KeepContract.ACTION_CANCEL_RELEASE,
            KeepContract.ACTION_RELEASE -> {
                when (KeepContract.nextReleaseStep(intent.action, codec75ms)) {
                    KeepContract.ReleaseStep.ASK_CONFIRM -> setConfirmingRelease(true)
                    KeepContract.ReleaseStep.KEEP_NORMAL -> setConfirmingRelease(false)
                    KeepContract.ReleaseStep.RELEASE_NOW -> stopAndExit(
                        KeepContract.resolveReleaseReason(
                            intent.action,
                            intent.getStringExtra(KeepContract.EXTRA_RELEASE_REASON)
                        )
                    )
                }
                return START_NOT_STICKY
            }
        }
        val preferred = intent?.getBooleanExtra(KeepContract.EXTRA_CODEC_75MS, codec75ms) ?: codec75ms
        if (preferred != codec75ms) {
            codec75ms = preferred
            setConfirmingRelease(false)
        }
        val passedMacs = intent?.getStringArrayListExtra(KeepContract.EXTRA_XM4_MACS)
            ?.map { it.trim().uppercase() }
            ?.filter { it.isNotEmpty() }
            ?.toSet()
        if (!passedMacs.isNullOrEmpty()) {
            targetMacs = passedMacs
        }
        val pending = intent?.getBooleanExtra(KeepContract.EXTRA_PENDING_CONNECT, false) == true
        graceMs = if (pending) KeepContract.PENDING_CONNECT_GRACE_MS else KeepContract.DISCONNECT_GRACE_MS
        disconnectedSinceMs = 0L
        handler.removeCallbacks(checkTask)
        handler.postDelayed(checkTask, 2000L)
        return START_NOT_STICKY
    }

    @SuppressLint("MissingPermission")
    private fun evaluate(): Long? {
        if (stopping) return null
        val btEnabled = btAdapter?.isEnabled == true
        if (!btEnabled) {
            stopAndExit("bluetooth_off")
            return null
        }
        // If BLUETOOTH_CONNECT is not granted to the helper itself, rely on main app
        // lifecycle commands (RELEASE on XM4 disconnect / XM6 connect) and BT OFF receiver.
        if (Build.VERSION.SDK_INT < 33 || !hasBtConnect()) return null
        val proxy = leProxy ?: return null
        val bonded = runCatching { btAdapter?.bondedDevices.orEmpty() }.getOrDefault(emptyList())
        val xm4Connected = bonded.any {
            KeepContract.matchesXm4Bud(it.name, it.address, targetMacs) &&
                runCatching { proxy.getConnectionState(it) == BluetoothProfile.STATE_CONNECTED }.getOrDefault(false)
        }
        val xm6Connected = !xm4Connected && bonded.any {
            KeepContract.isXm6Name(it.name) &&
                runCatching { proxy.getConnectionState(it) == BluetoothProfile.STATE_CONNECTED }.getOrDefault(false)
        }
        val now = SystemClock.elapsedRealtime()
        if (xm4Connected) {
            disconnectedSinceMs = 0L
            graceMs = KeepContract.DISCONNECT_GRACE_MS
        } else if (disconnectedSinceMs == 0L) {
            disconnectedSinceMs = now
        }
        val elapsed = if (disconnectedSinceMs == 0L) 0L else now - disconnectedSinceMs
        val reason = KeepContract.releaseReason(btEnabled, xm4Connected, xm6Connected, elapsed, graceMs)
        if (reason != null) {
            stopAndExit(reason)
            return null
        }
        return KeepContract.nextCheckDelayMs(xm4Connected, elapsed, graceMs)
    }

    private val exitTask = Runnable { Process.killProcess(Process.myPid()) }

    private fun stopAndExit(reason: String) {
        if (stopping) return
        stopping = true
        isRunning = false
        Log.i(KeepContract.TAG, "KeepService releasing ($reason)")
        handler.removeCallbacks(cancelReleaseTask)
        handler.removeCallbacks(checkTask)
        if (btReceiverRegistered) {
            btReceiverRegistered = false
            runCatching { unregisterReceiver(btReceiver) }
        }
        if (Build.VERSION.SDK_INT >= 33) {
            leProxy?.let { p -> runCatching { btAdapter?.closeProfileProxy(BluetoothProfile.LE_AUDIO, p) } }
        }
        leProxy = null
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        stopSelf()
        handler.postDelayed(exitTask, 150L)
    }

    override fun onDestroy() {
        if (!stopping) {
            isRunning = false
            handler.removeCallbacks(cancelReleaseTask)
            handler.removeCallbacks(checkTask)
            if (btReceiverRegistered) {
                btReceiverRegistered = false
                runCatching { unregisterReceiver(btReceiver) }
            }
            if (Build.VERSION.SDK_INT >= 33) {
                leProxy?.let { p -> runCatching { btAdapter?.closeProfileProxy(BluetoothProfile.LE_AUDIO, p) } }
            }
            leProxy = null
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}

/** Synchronous signature-protected status query for com.sonylight.app. */
class StatusProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    override fun call(method: String, arg: String?, extras: Bundle?): Bundle? =
        if (method == "status") {
            Bundle().apply { putBoolean("running", KeepService.isRunning) }
        } else {
            null
        }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?
    ): Cursor? = null

    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?): Int = 0
}
