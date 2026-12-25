package com.sonylight.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.ActivityManager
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
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import android.view.WindowManager
import androidx.annotation.RequiresApi

private const val TAG = "SonyLightXm4LL"

/**
 * Keeps Android's LE Audio context in low-latency (10 ms, BN=1) mode while
 * WF-1000XM4 LE Audio is connected.
 *
 * On Galaxy / Qualcomm Hamilton + WF-1000XM4 (2.3.1), Media High_Reliability
 * negotiates max_transport_latency=100 ms, rtn=13, which causes the controller
 * to schedule 20 ms ISO intervals with BN=2 and produces robotic LC3 distortion.
 * Android's LeAudioService switches to 48 kHz sink-only Low_Latency (10 ms, BN=1)
 * when a CATEGORY_GAME UID crosses importance <= 200 at IMPORTANCE_FOREGROUND (100)
 * and remains <= 200 (e.g. via a minimal :le_keep foreground service at 125).
 */
internal object Xm4LowLatency {
    internal const val ACTION_KEEP = "com.sonylight.app.action.XM4_LL_KEEP"
    internal const val ACTION_UPDATE_PREFS = "com.sonylight.app.action.XM4_LL_UPDATE_PREFS"
    internal const val ACTION_REQUEST_RELEASE = "com.sonylight.app.action.XM4_LL_REQUEST_RELEASE"
    internal const val ACTION_CANCEL_RELEASE = "com.sonylight.app.action.XM4_LL_CANCEL_RELEASE"
    internal const val ACTION_RELEASE = "com.sonylight.app.action.XM4_LL_RELEASE"
    internal const val EXTRA_PENDING_CONNECT = "pending_connect"
    internal const val EXTRA_AUTO_PRIME = "auto_prime"
    internal const val EXTRA_SKIP_AUTO_PRIME = "skip_auto_prime"
    internal const val EXTRA_LEFT_FIRST = "left_first"
    internal const val RELEASE_CONFIRM_TIMEOUT_MS = 8_000L

    private const val PREFS_NAME = "sony_light_prefs"
    private const val KEY_LOW_LATENCY = "xm4_le_low_latency"
    private const val KEY_LEFT_FIRST = "xm4_le_left_first"

    private const val CHANNEL_KEEP = "xm4_le_keep"
    private const val CHANNEL_PROMPT = "xm4_le_arm"
    internal const val NOTIF_KEEP_ID = 4101
    private const val NOTIF_PROMPT_ID = 4102

    private const val KEEPER_PROCESS_SUFFIX = ":le_keep"
    private const val FOREGROUND_SETTLE_MS = 220L
    private const val DISCONNECT_GRACE_MS = 15_000L
    private const val PENDING_CONNECT_GRACE_MS = 30_000L

    private val xm4LePattern = Regex("""^WF-1000XM4\s*\(LE Audio\)(?:_[LR])?$""", RegexOption.IGNORE_CASE)
    private val mainHandler by lazy { Handler(Looper.getMainLooper()) }

    fun isXm4LeName(name: String?): Boolean =
        !name.isNullOrBlank() && xm4LePattern.matches(name.trim())

    fun isXm6Name(name: String?): Boolean =
        BluetoothBridge.normalizeSonyName(name.orEmpty()).equals("WF-1000XM6", true)

    /**
     * Pure decision helper for whether the :le_keep service should stay alive.
     * Returns null to keep running, or a non-null reason string to release.
     */
    internal fun releaseReason(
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

    internal enum class ColdAction { ALREADY_LOCKED, START_SERVICE_NOW, LAUNCH_ARM_ACTIVITY, POST_NOTIFICATION }

    /**
     * Pure decision helper for cold/event arming respecting the cutpoint-200 rule:
     * NEVER start the FGS (125) before the UID has reached IMPORTANCE_FOREGROUND (100),
     * because LeAudioService's OnUidImportanceListener(cutpoint=200) ignores 125 and
     * will not re-fire on 125 -> 100.
     */
    internal fun decideArmAction(
        keeperRunning: Boolean,
        uidImportance: Int,
        canDrawOverlays: Boolean
    ): ColdAction = when {
        keeperRunning -> ColdAction.ALREADY_LOCKED
        uidImportance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND ||
            uidImportance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_VISIBLE ->
            ColdAction.START_SERVICE_NOW
        canDrawOverlays -> ColdAction.LAUNCH_ARM_ACTIVITY
        else -> ColdAction.POST_NOTIFICATION
    }

    internal fun graceWindowMs(pendingConnect: Boolean): Long =
        if (pendingConnect) PENDING_CONNECT_GRACE_MS else DISCONNECT_GRACE_MS

    internal fun presetSummary(lowLatency: Boolean, leftFirst: Boolean): String {
        val mode = if (lowLatency) "저지연 (10ms)" else "고신뢰도 (20ms)"
        val order = if (leftFirst) "L→R" else "기본"
        return "$mode · $order"
    }

    /** Encodes (lowLatency, leftFirst) into a compact 0..3 profile code for Rust UI. */
    internal fun profileCode(lowLatency: Boolean, leftFirst: Boolean): Int = when {
        lowLatency && leftFirst -> 0
        lowLatency && !leftFirst -> 1
        !lowLatency && leftFirst -> 2
        else -> 3
    }

    internal fun decodeProfileCode(code: Int): Pair<Boolean, Boolean> = when (code) {
        0 -> true to true
        1 -> true to false
        2 -> false to true
        3 -> false to false
        else -> true to true
    }

    internal fun isLowLatencyEnabled(context: Context): Boolean = runCatching {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_LOW_LATENCY, true)
    }.getOrDefault(true)

    internal fun isLeftFirstEnabled(context: Context): Boolean = runCatching {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_LEFT_FIRST, true)
    }.getOrDefault(true)

    internal fun setLowLatencyEnabled(context: Context, enabled: Boolean) {
        runCatching {
            context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(KEY_LOW_LATENCY, enabled)
                .commit()
        }
    }

    internal fun setLeftFirstEnabled(context: Context, enabled: Boolean) {
        runCatching {
            context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(KEY_LEFT_FIRST, enabled)
                .commit()
        }
    }

    internal fun notifyPrefsChanged(context: Context) {
        if (Build.VERSION.SDK_INT < 33) return
        val appCtx = context.applicationContext
        if (isKeeperProcessRunning(appCtx)) {
            runCatching {
                appCtx.startService(
                    Intent(appCtx, Xm4LowLatencyService::class.java)
                        .setAction(ACTION_UPDATE_PREFS)
                        .putExtra(EXTRA_LEFT_FIRST, isLeftFirstEnabled(appCtx))
                )
            }
        }
    }

    internal fun shouldAutoPrimeXm4Left(
        sdkInt: Int,
        autoPrimeEnabled: Boolean,
        primedThisSession: Boolean,
        lConnected: Boolean,
        rConnected: Boolean,
        routed: Boolean,
        classicConnected: Boolean
    ): Boolean = sdkInt >= 37 &&
        autoPrimeEnabled &&
        !primedThisSession &&
        lConnected &&
        rConnected &&
        routed &&
        !classicConnected

    internal enum class ReleaseStep { KEEP_NORMAL, ASK_CONFIRM, RELEASE_NOW }

    /**
     * Two-step notification release guard so an accidental tap on "해제" cannot
     * silently drop :le_keep and trigger BN=2 (MEDIA) distortion.
     */
    internal fun nextReleaseStep(action: String?): ReleaseStep = when (action) {
        ACTION_REQUEST_RELEASE -> ReleaseStep.ASK_CONFIRM
        ACTION_RELEASE -> ReleaseStep.RELEASE_NOW
        else -> ReleaseStep.KEEP_NORMAL
    }

    @SuppressLint("MissingPermission")
    fun bondedXm4LeBuds(context: Context): List<BluetoothDevice> {
        if (!hasBtConnect(context)) return emptyList()
        val adapter = context.getSystemService(BluetoothManager::class.java)?.adapter ?: return emptyList()
        return runCatching {
            val resolved = BluetoothBridge.resolvedXm4LeBuds(adapter, context).map { it.second }
            if (resolved.isNotEmpty()) resolved
            else adapter.bondedDevices.orEmpty().filter { isXm4LeName(it.name) }
        }.getOrDefault(emptyList())
    }

    @SuppressLint("MissingPermission")
    fun bondedXm6Buds(context: Context): List<BluetoothDevice> {
        if (!hasBtConnect(context)) return emptyList()
        val adapter = context.getSystemService(BluetoothManager::class.java)?.adapter ?: return emptyList()
        return runCatching {
            adapter.bondedDevices.orEmpty().filter { isXm6Name(it.name) }
        }.getOrDefault(emptyList())
    }

    @RequiresApi(33)
    @SuppressLint("MissingPermission")
    fun isXm4LeConnected(context: Context, proxy: BluetoothLeAudio? = null): Boolean {
        val buds = bondedXm4LeBuds(context)
        if (buds.isEmpty()) return false
        if (proxy != null && runCatching {
                buds.any { proxy.getConnectionState(it) == BluetoothProfile.STATE_CONNECTED }
            }.getOrDefault(false)) return true
        if (Xm4Live.connected(context, buds)) return true
        val bm = context.getSystemService(BluetoothManager::class.java)
        val gattConnected = runCatching {
            bm?.getConnectedDevices(BluetoothProfile.GATT).orEmpty()
                .any { dev -> buds.any { it.address.equals(dev.address, true) } }
        }.getOrDefault(false)
        if (gattConnected) return true
        return buds.any { dev ->
            runCatching {
                BluetoothDevice::class.java.getMethod("isConnected").invoke(dev) == true
            }.getOrDefault(false)
        }
    }

    @RequiresApi(33)
    @SuppressLint("MissingPermission")
    fun isXm6LeConnected(context: Context, proxy: BluetoothLeAudio? = null): Boolean {
        val buds = bondedXm6Buds(context)
        if (buds.isEmpty()) return false
        if (proxy != null && runCatching {
                buds.any { proxy.getConnectionState(it) == BluetoothProfile.STATE_CONNECTED }
            }.getOrDefault(false)) return true
        return Xm4Live.routed(context, buds)
    }

    fun hasBtConnect(context: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.S ||
            context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) ==
            PackageManager.PERMISSION_GRANTED

    /** Called from MainActivity.onResume() while our UID is already IMPORTANCE_FOREGROUND (100). */
    fun syncFromForeground(context: Context) {
        if (Build.VERSION.SDK_INT < 33 || !hasBtConnect(context)) return
        val appCtx = context.applicationContext
        if (!isLowLatencyEnabled(appCtx)) return
        mainHandler.postDelayed({
            if (isLowLatencyEnabled(appCtx) && isXm4LeConnected(appCtx)) {
                startKeeperService(appCtx, pendingConnect = false)
            }
        }, FOREGROUND_SETTLE_MS)
    }

    /** Called when user explicitly requests XM4 LC3 while Sony Light is in the foreground. */
    fun armFromForeground(context: Context, pendingConnect: Boolean) {
        if (Build.VERSION.SDK_INT < 33 || !hasBtConnect(context)) return
        val appCtx = context.applicationContext
        if (!isLowLatencyEnabled(appCtx)) return
        // Activity is already in foreground (100); starting keeper locks 125 across backgrounding.
        // selectXm4Route performs its own L-first prime, so skip duplicate auto-prime in :le_keep.
        startKeeperService(appCtx, pendingConnect, autoPrime = false, skipAutoPrime = true)
    }

    /** Called when user switches XM4 back to Classic audio. */
    fun release(context: Context) {
        if (Build.VERSION.SDK_INT < 33) return
        val appCtx = context.applicationContext
        cancelPromptNotification(appCtx)
        if (isKeeperProcessRunning(appCtx)) {
            runCatching {
                appCtx.startService(Intent(appCtx, Xm4LowLatencyService::class.java).setAction(ACTION_RELEASE))
            }
        }
    }

    /** Called from EarbudLinkReceiver when an XM4 LE Audio bud connects via ACL. */
    @RequiresApi(33)
    fun onXm4AclConnected(context: Context) {
        if (!hasBtConnect(context)) return
        val appCtx = context.applicationContext
        ShizukuCodec.refreshLiveCodecAsync(appCtx, applySavedIfNeeded = true)
        if (!isLowLatencyEnabled(appCtx)) {
            Log.i(TAG, "XM4 LE ACL connected -> low-latency disabled by user preference")
            return
        }
        val autoPrime = isLeftFirstEnabled(appCtx)
        val action = decideArmAction(
            keeperRunning = isKeeperProcessRunning(appCtx),
            uidImportance = currentUidImportance(appCtx),
            canDrawOverlays = Settings.canDrawOverlays(appCtx)
        )
        Log.i(TAG, "XM4 LE ACL connected -> action=$action autoPrime=$autoPrime")
        when (action) {
            ColdAction.ALREADY_LOCKED -> cancelPromptNotification(appCtx)
            ColdAction.START_SERVICE_NOW -> {
                cancelPromptNotification(appCtx)
                startKeeperService(appCtx, pendingConnect = true, autoPrime = autoPrime)
            }
            ColdAction.LAUNCH_ARM_ACTIVITY -> {
                cancelPromptNotification(appCtx)
                val launched = runCatching {
                    appCtx.startActivity(armActivityIntent(appCtx, autoPrime = autoPrime))
                    true
                }.getOrElse {
                    Log.w(TAG, "Background arm activity launch failed: ${it.javaClass.simpleName}")
                    false
                }
                if (!launched) postPromptNotification(appCtx)
            }
            ColdAction.POST_NOTIFICATION -> postPromptNotification(appCtx)
        }
    }

    /** Called from EarbudLinkReceiver when an XM4 LE Audio bud disconnects via ACL. */
    @RequiresApi(33)
    fun onXm4AclDisconnected(context: Context) {
        val appCtx = context.applicationContext
        mainHandler.postDelayed({
            if (!isXm4LeConnected(appCtx)) {
                cancelPromptNotification(appCtx)
            }
        }, 1200L)
    }

    internal fun startKeeperService(
        context: Context,
        pendingConnect: Boolean,
        autoPrime: Boolean = false,
        skipAutoPrime: Boolean = false
    ) {
        cancelPromptNotification(context)
        val intent = Intent(context, Xm4LowLatencyService::class.java)
            .setAction(ACTION_KEEP)
            .putExtra(EXTRA_PENDING_CONNECT, pendingConnect)
            .putExtra(EXTRA_AUTO_PRIME, autoPrime)
            .putExtra(EXTRA_SKIP_AUTO_PRIME, skipAutoPrime)
            .putExtra(EXTRA_LEFT_FIRST, isLeftFirstEnabled(context))
        runCatching { context.startForegroundService(intent) }
            .onFailure { Log.w(TAG, "startForegroundService failed: ${it.javaClass.simpleName}") }
    }

    internal fun armActivityIntent(context: Context, autoPrime: Boolean = false): Intent =
        Intent(context, Xm4LowLatencyArmActivity::class.java)
            .putExtra(EXTRA_AUTO_PRIME, autoPrime)
            .addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_NO_ANIMATION or
                    Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS
            )

    internal fun isKeeperProcessRunning(context: Context): Boolean {
        val am = context.getSystemService(ActivityManager::class.java) ?: return false
        val target = context.packageName + KEEPER_PROCESS_SUFFIX
        return am.runningAppProcesses.orEmpty().any {
            it.processName == target &&
                it.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE
        }
    }

    private fun currentUidImportance(context: Context): Int {
        val am = context.getSystemService(ActivityManager::class.java)
            ?: return ActivityManager.RunningAppProcessInfo.IMPORTANCE_GONE
        val uid = Process.myUid()
        return am.runningAppProcesses.orEmpty()
            .filter { it.uid == uid }
            .minOfOrNull { it.importance }
            ?: ActivityManager.RunningAppProcessInfo.IMPORTANCE_GONE
    }

    internal fun buildKeepNotification(context: Context, confirmingRelease: Boolean = false): Notification {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_KEEP, "XM4 LE 오디오 안정화", NotificationManager.IMPORTANCE_MIN).apply {
                setShowBadge(false)
                description = "WF-1000XM4 LE 오디오를 10ms 저지연 모드로 유지합니다."
            }
        )
        if (confirmingRelease) {
            val cancelIntent = PendingIntent.getService(
                context,
                3,
                Intent(context, Xm4LowLatencyService::class.java).setAction(ACTION_CANCEL_RELEASE),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
            val confirmIntent = PendingIntent.getService(
                context,
                4,
                Intent(context, Xm4LowLatencyService::class.java).setAction(ACTION_RELEASE),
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
            Intent(context, Xm4LowLatencyService::class.java).setAction(ACTION_REQUEST_RELEASE),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return Notification.Builder(context, CHANNEL_KEEP)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentTitle("WF-1000XM4 저지연 유지 중")
            .setContentText("10ms 모드 · 연결 해제 시 자동 종료")
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "해제", requestReleaseIntent).build())
            .build()
    }

    private fun postPromptNotification(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_PROMPT, "XM4 안정화 알림", NotificationManager.IMPORTANCE_LOW).apply {
                setShowBadge(false)
            }
        )
        val armPending = PendingIntent.getActivity(
            context,
            2,
            armActivityIntent(context),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val notif = Notification.Builder(context, CHANNEL_PROMPT)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentTitle("WF-1000XM4 LE 오디오 안정화")
            .setContentText("탭하여 10ms 저지연(음질 왜곡 방지) 적용")
            .setAutoCancel(true)
            .setContentIntent(armPending)
            .build()
        runCatching { nm.notify(NOTIF_PROMPT_ID, notif) }
    }

    internal fun cancelPromptNotification(context: Context) {
        runCatching {
            context.getSystemService(NotificationManager::class.java)?.cancel(NOTIF_PROMPT_ID)
        }
    }
}

/**
 * Invisible 1-frame translucent activity in :le_keep that briefly elevates UID
 * importance to IMPORTANCE_FOREGROUND (100) so LeAudioService enables low-latency
 * Game mode, then hands off to Xm4LowLatencyService (125) and immediately finishes.
 */
class Xm4LowLatencyArmActivity : Activity() {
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
        if (Build.VERSION.SDK_INT < 33 || !Xm4LowLatency.hasBtConnect(this)) {
            finishSilently()
            return
        }
        if (Xm4LowLatencyService.isRunning) {
            finishSilently()
            return
        }
        val autoPrime = intent?.getBooleanExtra(Xm4LowLatency.EXTRA_AUTO_PRIME, false) == true
        // Let ActivityManager deliver IMPORTANCE_FOREGROUND (100) to LeAudioService first,
        // then start the FGS (125) so UID never crosses back above cutpoint 200.
        handler.postDelayed({
            Xm4LowLatency.startKeeperService(applicationContext, pendingConnect = true, autoPrime = autoPrime)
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
 * Lightweight connectedDevice foreground service running in :le_keep.
 * Holds UID importance at 125 (<= 200) while WF-1000XM4 LE Audio is connected
 * and exits cleanly when XM4 disconnects, XM6 takes over, or Bluetooth turns off.
 */
@RequiresApi(33)
class Xm4LowLatencyService : Service() {
    companion object {
        // Tracks whether the service itself is active inside :le_keep so
        // Xm4LowLatencyArmActivity (same process) does not mistake its own
        // foreground importance for an already-running keeper service.
        @Volatile internal var isRunning: Boolean = false
    }

    private val handler = Handler(Looper.getMainLooper())
    @Volatile private var leProxy: BluetoothLeAudio? = null
    private var btAdapter: BluetoothAdapter? = null
    private var disconnectedSinceMs: Long = 0L
    private var graceMs: Long = Xm4LowLatency.graceWindowMs(false)
    private var stopping = false
    @Volatile private var autoPrimeEnabled = false
    @Volatile private var leftFirstEnabled = true
    @Volatile private var primedThisSession = false
    @Volatile private var priming = false
    private var confirmingRelease = false

    private val cancelReleaseTask = Runnable {
        if (!stopping && confirmingRelease) {
            setConfirmingRelease(false)
        }
    }

    private val checkTask = object : Runnable {
        override fun run() {
            if (stopping) return
            evaluate()
            if (!stopping) {
                val waitingForAutoPrime = autoPrimeEnabled && !primedThisSession
                handler.postDelayed(this, if (waitingForAutoPrime) 700L else 5000L)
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
            leProxy = proxy as? BluetoothLeAudio
            handler.post { evaluate() }
        }
        override fun onServiceDisconnected(profile: Int) {
            leProxy = null
        }
    }

    @SuppressLint("MissingPermission")
    override fun onCreate() {
        super.onCreate()
        startForeground(
            Xm4LowLatency.NOTIF_KEEP_ID,
            Xm4LowLatency.buildKeepNotification(this),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
        )
        isRunning = true
        btAdapter = getSystemService(BluetoothManager::class.java)?.adapter
        val filter = IntentFilter().apply {
            addAction(BluetoothLeAudio.ACTION_LE_AUDIO_CONNECTION_STATE_CHANGED)
            addAction(BluetoothDevice.ACTION_ACL_CONNECTED)
            addAction(BluetoothDevice.ACTION_ACL_DISCONNECTED)
            addAction(BluetoothAdapter.ACTION_STATE_CHANGED)
        }
        registerReceiver(btReceiver, filter, Context.RECEIVER_EXPORTED)
        if (Xm4LowLatency.hasBtConnect(this)) {
            runCatching { btAdapter?.getProfileProxy(this, proxyListener, BluetoothProfile.LE_AUDIO) }
        }
        Log.i(TAG, "Xm4LowLatencyService started")
    }

    private fun setConfirmingRelease(confirm: Boolean) {
        confirmingRelease = confirm
        handler.removeCallbacks(cancelReleaseTask)
        runCatching {
            getSystemService(NotificationManager::class.java)
                ?.notify(Xm4LowLatency.NOTIF_KEEP_ID, Xm4LowLatency.buildKeepNotification(this, confirm))
        }
        if (confirm) {
            handler.postDelayed(cancelReleaseTask, Xm4LowLatency.RELEASE_CONFIRM_TIMEOUT_MS)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            Xm4LowLatency.ACTION_UPDATE_PREFS -> {
                leftFirstEnabled = intent.getBooleanExtra(
                    Xm4LowLatency.EXTRA_LEFT_FIRST,
                    Xm4LowLatency.isLeftFirstEnabled(this)
                )
                if (!leftFirstEnabled) autoPrimeEnabled = false
                return START_NOT_STICKY
            }
            Xm4LowLatency.ACTION_REQUEST_RELEASE,
            Xm4LowLatency.ACTION_CANCEL_RELEASE,
            Xm4LowLatency.ACTION_RELEASE -> {
                when (Xm4LowLatency.nextReleaseStep(intent.action)) {
                    Xm4LowLatency.ReleaseStep.ASK_CONFIRM -> setConfirmingRelease(true)
                    Xm4LowLatency.ReleaseStep.KEEP_NORMAL -> setConfirmingRelease(false)
                    Xm4LowLatency.ReleaseStep.RELEASE_NOW -> stopAndExit("manual_release")
                }
                return START_NOT_STICKY
            }
        }
        leftFirstEnabled = intent?.getBooleanExtra(
            Xm4LowLatency.EXTRA_LEFT_FIRST,
            Xm4LowLatency.isLeftFirstEnabled(this)
        ) ?: Xm4LowLatency.isLeftFirstEnabled(this)
        val skipAutoPrime = intent?.getBooleanExtra(Xm4LowLatency.EXTRA_SKIP_AUTO_PRIME, false) == true
        val reqAutoPrime = intent?.getBooleanExtra(Xm4LowLatency.EXTRA_AUTO_PRIME, false) == true
        if (skipAutoPrime || !leftFirstEnabled) {
            autoPrimeEnabled = false
            if (skipAutoPrime) primedThisSession = true
        } else if (reqAutoPrime && !primedThisSession) {
            autoPrimeEnabled = true
        }
        val pending = intent?.getBooleanExtra(Xm4LowLatency.EXTRA_PENDING_CONNECT, false) == true
        graceMs = Xm4LowLatency.graceWindowMs(pending)
        disconnectedSinceMs = 0L
        handler.removeCallbacks(checkTask)
        handler.postDelayed(checkTask, if (autoPrimeEnabled && !primedThisSession) 600L else 2000L)
        return START_NOT_STICKY
    }

    @SuppressLint("MissingPermission")
    private fun maybeAutoPrime(proxy: BluetoothLeAudio?) {
        if (Build.VERSION.SDK_INT < 37 || proxy == null || priming || !autoPrimeEnabled || primedThisSession) return
        val adapter = btAdapter ?: return
        val resolved = BluetoothBridge.resolvedXm4LeBuds(adapter, this)
        val budL = resolved.firstOrNull { it.first == "L" }?.second ?: return
        val budR = resolved.firstOrNull { it.first == "R" }?.second ?: return
        val buds = listOf(budL, budR)
        val lUp = runCatching { proxy.getConnectionState(budL) == BluetoothProfile.STATE_CONNECTED }.getOrDefault(false)
        val rUp = runCatching { proxy.getConnectionState(budR) == BluetoothProfile.STATE_CONNECTED }.getOrDefault(false)
        val routed = runCatching { Xm4Live.routed(this, buds) }.getOrDefault(false)
        if (!Xm4LowLatency.shouldAutoPrimeXm4Left(
                Build.VERSION.SDK_INT,
                autoPrimeEnabled && leftFirstEnabled,
                primedThisSession,
                lUp,
                rUp,
                routed,
                false
            )
        ) {
            return
        }
        priming = true
        primedThisSession = true
        autoPrimeEnabled = false
        Thread({
            try {
                val ok = BluetoothBridge.primeXm4AutoConnect(applicationContext, proxy)
                Log.i(TAG, "XM4 OS auto-connect L-first prime -> $ok")
            } finally {
                priming = false
                handler.post {
                    if (!stopping) {
                        disconnectedSinceMs = 0L
                        evaluate()
                    }
                }
            }
        }, "SonyLight-XM4AutoPrime").start()
    }

    private fun evaluate() {
        if (stopping || priming) return
        val btEnabled = btAdapter?.isEnabled == true
        val xm4Connected = btEnabled && Xm4LowLatency.isXm4LeConnected(this, leProxy)
        val xm6Connected = btEnabled && !xm4Connected && Xm4LowLatency.isXm6LeConnected(this, leProxy)
        val now = SystemClock.elapsedRealtime()
        if (xm4Connected) {
            disconnectedSinceMs = 0L
            graceMs = Xm4LowLatency.graceWindowMs(false)
            maybeAutoPrime(leProxy)
        } else {
            if (disconnectedSinceMs == 0L) disconnectedSinceMs = now
            // If XM4 stayed disconnected long enough outside our own prime, allow the next reconnect to auto-prime.
            if (now - disconnectedSinceMs >= 3_000L) {
                primedThisSession = false
            }
        }
        val elapsed = if (disconnectedSinceMs == 0L) 0L else now - disconnectedSinceMs
        val reason = Xm4LowLatency.releaseReason(btEnabled, xm4Connected, xm6Connected, elapsed, graceMs)
        if (reason != null) {
            stopAndExit(reason)
        }
    }

    private val exitTask = Runnable { Process.killProcess(Process.myPid()) }

    private fun stopAndExit(reason: String) {
        if (stopping) return
        stopping = true
        isRunning = false
        Log.i(TAG, "Xm4LowLatencyService releasing ($reason)")
        handler.removeCallbacks(cancelReleaseTask)
        handler.removeCallbacks(checkTask)
        runCatching { unregisterReceiver(btReceiver) }
        leProxy?.let { p -> runCatching { btAdapter?.closeProfileProxy(BluetoothProfile.LE_AUDIO, p) } }
        leProxy = null
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        stopSelf()
        // Exit :le_keep cleanly so UID importance drops to GONE immediately when MainActivity is closed.
        // Do not wipe exitTask in onDestroy(), which stopSelf() can invoke before 150 ms elapses.
        handler.postDelayed(exitTask, 150L)
    }

    override fun onDestroy() {
        handler.removeCallbacks(cancelReleaseTask)
        handler.removeCallbacks(checkTask)
        if (!stopping) {
            isRunning = false
            runCatching { unregisterReceiver(btReceiver) }
            leProxy?.let { p -> runCatching { btAdapter?.closeProfileProxy(BluetoothProfile.LE_AUDIO, p) } }
            leProxy = null
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
