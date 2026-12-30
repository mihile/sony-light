package com.sonylight.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothLeAudio
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.provider.Settings
import android.os.SystemClock
import android.util.Log
import androidx.annotation.RequiresApi

private const val TAG = "SonyLightXm4LL"

/**
 * Coordinates the dedicated CATEGORY_GAME helper package (`com.sonylight.xm4keep`)
 * so WF-1000XM4 gets Samsung LeAudioService Game mode (48_3_Low_Latency / 48_2_Low_Latency)
 * while `com.sonylight.app` itself remains `appCategory="audio"` and never forces
 * WF-1000XM6 into Game mode.
 */
internal object Xm4LowLatency {
    internal const val HELPER_PKG = "com.sonylight.xm4keep"
    private const val HELPER_ARM_ACTIVITY = "com.sonylight.xm4keep.ArmActivity"
    private const val HELPER_KEEP_SERVICE = "com.sonylight.xm4keep.KeepService"
    private const val HELPER_STATUS_URI = "content://com.sonylight.xm4keep.status"

    internal const val ACTION_KEEP = "com.sonylight.xm4keep.action.KEEP"
    internal const val EXTRA_PENDING_CONNECT = "pending_connect"
    internal const val EXTRA_CODEC_75MS = "codec_75ms"
    internal const val EXTRA_XM4_MACS = "xm4_macs"

    private const val CHANNEL_PROMPT = "xm4_le_arm"
    private const val NOTIF_PROMPT_ID = 4102
    private const val FOREGROUND_SETTLE_MS = 220L
    internal const val ACL_BURST_DEBOUNCE_MS = 3_000L
    // Exact 95.0 ms (76 * 1.25 ms), latency=0, supervision=5000 ms:
    // non-harmonic with 7.5 ms, 10.0 ms, and 15.0 ms CIS (5.0 ms phase shift on all three)
    // and cuts ACL frequency 3.16x vs Android's 30.0 ms lock so XM4's Partner->Agent
    // inter-bud link (left-touch ANC/Ambient) is not starved during 7.5 ms Low Latency streaming.
    internal const val XM4_ACL_INTERVAL_UNITS = 76
    internal const val XM4_ACL_LATENCY = 0
    internal const val XM4_ACL_SUPERVISION_UNITS = 500
    internal const val ACL_TUNE_DELAY_MS = 2_500L
    internal const val ACL_TUNE_FOLLOWUP_DELAY_MS = 10_500L
    internal const val ACL_TUNE_SPACING_MS = 1_800L
    internal const val ACL_TUNE_COOLDOWN_MS = 15_000L

    @Volatile private var lastAclHandledMs: Long = 0L
    private var activeAclGatt: BluetoothGatt? = null
    private val pendingAclTasks = mutableListOf<Runnable>()
    private val lastAclTunedAt = mutableMapOf<String, Long>()
    private val stopAclGatt = Runnable { closeAclGatt() }

    private val xm4LePattern = Regex("""^WF-1000XM4\s*\(LE Audio\)(?:_[LR])?$""", RegexOption.IGNORE_CASE)
    private val mainHandler by lazy { Handler(Looper.getMainLooper()) }

    fun isXm4LeName(name: String?): Boolean =
        !name.isNullOrBlank() && xm4LePattern.matches(name.trim())

    fun isXm6Name(name: String?): Boolean =
        BluetoothBridge.normalizeSonyName(name.orEmpty()).equals("WF-1000XM6", true)

    internal enum class ColdAction {
        ALREADY_LOCKED,
        HELPER_MISSING,
        START_ACTIVITY_NOW,
        POST_NOTIFICATION
    }

    // `am start` via Shizuku runs as uid 2000 (shell), which cannot hold the signature
    // permission `com.sonylight.permission.XM4_KEEP`, so fall back to POST_NOTIFICATION.
    internal fun decideArmAction(
        helperInstalled: Boolean,
        keeperRunning: Boolean,
        uidImportance: Int,
        canDrawOverlays: Boolean
    ): ColdAction = when {
        !helperInstalled -> ColdAction.HELPER_MISSING
        keeperRunning -> ColdAction.ALREADY_LOCKED
        uidImportance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND ||
            uidImportance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_VISIBLE ||
            canDrawOverlays -> ColdAction.START_ACTIVITY_NOW
        else -> ColdAction.POST_NOTIFICATION
    }

    internal fun shouldHandleAclBurst(
        nowMs: Long,
        lastHandledMs: Long,
        debounceMs: Long = ACL_BURST_DEBOUNCE_MS
    ): Boolean = lastHandledMs <= 0L || nowMs < lastHandledMs || nowMs - lastHandledMs >= debounceMs

    internal fun shouldTuneAcl(
        nowMs: Long,
        lastTunedMs: Long,
        inNormalAudioMode: Boolean,
        cooldownMs: Long = ACL_TUNE_COOLDOWN_MS
    ): Boolean = inNormalAudioMode &&
        (lastTunedMs <= 0L || nowMs < lastTunedMs || nowMs - lastTunedMs >= cooldownMs)

    internal fun isHelperInstalled(context: Context): Boolean = runCatching {
        context.packageManager.getPackageInfo(HELPER_PKG, 0)
        true
    }.getOrDefault(false)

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

    /** Called from MainActivity.onResume() when XM4 LE Audio is already connected. */
    fun syncFromForeground(context: Context) {
        if (Build.VERSION.SDK_INT < 33 || !hasBtConnect(context)) return
        val appCtx = context.applicationContext
        mainHandler.postDelayed({
            if (isXm4LeConnected(appCtx)) {
                armFromForeground(appCtx, pendingConnect = false)
                scheduleAclTune(appCtx, "foreground", delayMs = 1_000L)
            } else if (isXm6LeConnected(appCtx)) {
                release(appCtx, "xm6_connected")
            }
        }, FOREGROUND_SETTLE_MS)
    }

    /** Called when user explicitly requests XM4 LC3 or 7.5 ms codec while Sony Light is in the foreground. */
    fun armFromForeground(context: Context, pendingConnect: Boolean) {
        if (Build.VERSION.SDK_INT < 33 || !hasBtConnect(context)) return
        val appCtx = context.applicationContext
        if (!isHelperInstalled(appCtx)) {
            Log.w(TAG, "Helper package $HELPER_PKG is not installed")
            return
        }
        cancelPromptNotification(appCtx)
        if (isKeeperProcessRunning(appCtx)) {
            startKeeperService(appCtx, pendingConnect)
            return
        }
        val launched = launchArmActivity(appCtx, pendingConnect)
        if (!launched) {
            postPromptNotification(appCtx, pendingConnect)
        }
    }

    /** Called when user switches XM4 back to Classic audio or when XM6 connects. */
    fun release(context: Context, reason: String = "auto_release") {
        if (Build.VERSION.SDK_INT < 33) return
        val appCtx = context.applicationContext
        cancelAclTune(clearCooldown = true)
        cancelPromptNotification(appCtx)
        // Even a read-only StatusProvider.call promotes the GAME UID while the
        // caller is foreground. Stopping an absent service must never wake it.
        runCatching {
            val stopped = appCtx.stopService(
                Intent().setComponent(ComponentName(HELPER_PKG, HELPER_KEEP_SERVICE))
            )
            Log.i(TAG, "Release XM4 helper reason=$reason stopped=$stopped")
        }.onFailure { Log.w(TAG, "Release helper failed: ${it.javaClass.simpleName}") }
    }

    /** Called from EarbudLinkReceiver when an XM4 LE Audio bud connects via ACL. */
    @RequiresApi(33)
    fun onXm4AclConnected(context: Context) {
        if (!hasBtConnect(context)) return
        val appCtx = context.applicationContext
        scheduleAclTune(appCtx, "acl", delayMs = ACL_TUNE_DELAY_MS, withFollowUp = true)
        val nowMs = SystemClock.elapsedRealtime()
        if (!shouldHandleAclBurst(nowMs, lastAclHandledMs)) {
            Log.d(TAG, "XM4 LE ACL burst debounced")
            return
        }
        lastAclHandledMs = nowMs
        val action = decideArmAction(
            helperInstalled = isHelperInstalled(appCtx),
            keeperRunning = isKeeperProcessRunning(appCtx),
            uidImportance = currentUidImportance(appCtx),
            canDrawOverlays = Settings.canDrawOverlays(appCtx)
        )
        Log.i(TAG, "XM4 LE ACL connected -> action=$action")
        when (action) {
            ColdAction.HELPER_MISSING -> Log.w(TAG, "Helper package $HELPER_PKG not installed")
            ColdAction.ALREADY_LOCKED -> {
                cancelPromptNotification(appCtx)
                startKeeperService(appCtx, pendingConnect = true)
            }
            ColdAction.START_ACTIVITY_NOW -> {
                cancelPromptNotification(appCtx)
                if (!launchArmActivity(appCtx, pendingConnect = true)) {
                    postPromptNotification(appCtx, pendingConnect = true)
                }
            }
            ColdAction.POST_NOTIFICATION -> postPromptNotification(appCtx, pendingConnect = true)
        }
        mainHandler.postDelayed({
            if (isXm4LeConnected(appCtx) && isKeeperProcessRunning(appCtx)) {
                ShizukuCodec.refreshLiveCodecAsync(appCtx, applySavedIfNeeded = true)
            }
        }, 1200L)
    }

    /** Called from EarbudLinkReceiver when an XM4 LE Audio bud disconnects via ACL. */
    @RequiresApi(33)
    fun onXm4AclDisconnected(context: Context) {
        val appCtx = context.applicationContext
        mainHandler.postDelayed({
            if (!isXm4LeConnected(appCtx)) {
                cancelAclTune(clearCooldown = true)
                cancelPromptNotification(appCtx)
                release(appCtx, "xm4_disconnected")
            }
        }, 1200L)
    }

    private fun closeAclGatt() {
        mainHandler.removeCallbacks(stopAclGatt)
        val old = activeAclGatt ?: return
        activeAclGatt = null
        runCatching { old.close() }
    }

    private fun cancelAclTune(clearCooldown: Boolean) {
        mainHandler.post {
            for (task in pendingAclTasks) mainHandler.removeCallbacks(task)
            pendingAclTasks.clear()
            closeAclGatt()
            if (clearCooldown) lastAclTunedAt.clear()
        }
    }

    /**
     * Moves connected WF-1000XM4 LE Audio buds from Android's 30.0 ms harmonic lock
     * to exact 95.0 ms (latency=0) so the Partner->Agent inter-bud link can switch
     * ANC/Ambient instantaneously even during 7.5 ms Low Latency streaming.
     */
    @RequiresApi(33)
    @SuppressLint("MissingPermission")
    fun scheduleAclTune(
        context: Context,
        reason: String,
        delayMs: Long = ACL_TUNE_DELAY_MS,
        withFollowUp: Boolean = false
    ) {
        if (Build.VERSION.SDK_INT < 33 || !hasBtConnect(context)) return
        val appCtx = context.applicationContext
        mainHandler.post {
            if (reason == "acl" || reason == "replaced") {
                for (task in pendingAclTasks) mainHandler.removeCallbacks(task)
                pendingAclTasks.clear()
            }
            fun enqueuePass(passDelayMs: Long, passReason: String) {
                lateinit var starter: Runnable
                starter = Runnable {
                    pendingAclTasks.remove(starter)
                    val buds = bondedXm4LeBuds(appCtx).sortedBy { it.address.uppercase() }
                    buds.forEachIndexed { idx, bud ->
                        lateinit var budTask: Runnable
                        budTask = Runnable {
                            pendingAclTasks.remove(budTask)
                            tuneSingleBud(appCtx, bud, passReason)
                        }
                        pendingAclTasks.add(budTask)
                        mainHandler.postDelayed(budTask, idx * ACL_TUNE_SPACING_MS)
                    }
                }
                pendingAclTasks.add(starter)
                mainHandler.postDelayed(starter, passDelayMs)
            }
            enqueuePass(delayMs, reason)
            if (withFollowUp) enqueuePass(ACL_TUNE_FOLLOWUP_DELAY_MS, "${reason}_followup")
        }
    }

    @RequiresApi(33)
    @SuppressLint("MissingPermission")
    private fun tuneSingleBud(context: Context, bud: BluetoothDevice, reason: String) {
        val audio = context.getSystemService(AudioManager::class.java)
        val inNormal = audio == null || audio.mode == AudioManager.MODE_NORMAL
        val now = SystemClock.elapsedRealtime()
        val key = bud.address.uppercase()
        if (!shouldTuneAcl(now, lastAclTunedAt[key] ?: 0L, inNormal)) return
        val bm = context.getSystemService(BluetoothManager::class.java) ?: return
        if (bm.getConnectionState(bud, BluetoothProfile.GATT) != BluetoothProfile.STATE_CONNECTED) return
        closeAclGatt()
        lastAclTunedAt[key] = now
        val cb = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                mainHandler.post {
                    if (activeAclGatt !== g) return@post
                    val modeOk = (context.getSystemService(AudioManager::class.java)?.mode
                        ?: AudioManager.MODE_NORMAL) == AudioManager.MODE_NORMAL
                    if (status != BluetoothGatt.GATT_SUCCESS || newState != BluetoothProfile.STATE_CONNECTED || !modeOk) {
                        closeAclGatt()
                        return@post
                    }
                    val sent = LeConnectionParams.requestExact(
                        g,
                        bud.address,
                        XM4_ACL_INTERVAL_UNITS,
                        XM4_ACL_LATENCY,
                        XM4_ACL_SUPERVISION_UNITS,
                        reason,
                        TAG
                    )
                    mainHandler.removeCallbacks(stopAclGatt)
                    if (sent) mainHandler.postDelayed(stopAclGatt, 1500L) else closeAclGatt()
                }
            }
        }
        activeAclGatt = runCatching {
            bud.connectGatt(context, true, cb, BluetoothDevice.TRANSPORT_LE)
        }.getOrNull()
        if (activeAclGatt != null) mainHandler.postDelayed(stopAclGatt, 3000L)
    }

    private fun xm4MacList(context: Context): ArrayList<String> =
        ArrayList(bondedXm4LeBuds(context).map { it.address.trim().uppercase() }.distinct())

    internal fun startKeeperService(context: Context, pendingConnect: Boolean) {
        if (!isHelperInstalled(context)) return
        cancelPromptNotification(context)
        val intent = Intent()
            .setComponent(ComponentName(HELPER_PKG, HELPER_KEEP_SERVICE))
            .setAction(ACTION_KEEP)
            .putExtra(EXTRA_PENDING_CONNECT, pendingConnect)
            .putExtra(EXTRA_CODEC_75MS, ShizukuCodec.is75msPreferred(context))
            .putStringArrayListExtra(EXTRA_XM4_MACS, xm4MacList(context))
        runCatching { context.startForegroundService(intent) }
            .onFailure { Log.w(TAG, "startKeeperService failed: ${it.javaClass.simpleName}") }
    }

    internal fun armActivityIntent(context: Context, pendingConnect: Boolean): Intent =
        Intent()
            .setComponent(ComponentName(HELPER_PKG, HELPER_ARM_ACTIVITY))
            .putExtra(EXTRA_PENDING_CONNECT, pendingConnect)
            .putExtra(EXTRA_CODEC_75MS, ShizukuCodec.is75msPreferred(context))
            .putStringArrayListExtra(EXTRA_XM4_MACS, xm4MacList(context))
            .addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_NO_ANIMATION or
                    Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS
            )

    private fun launchArmActivity(context: Context, pendingConnect: Boolean): Boolean =
        runCatching {
            context.startActivity(armActivityIntent(context, pendingConnect))
            true
        }.getOrElse {
            Log.w(TAG, "launchArmActivity failed: ${it.javaClass.simpleName}")
            false
        }

    internal fun isKeeperProcessRunning(context: Context): Boolean = runCatching {
        context.contentResolver
            .call(Uri.parse(HELPER_STATUS_URI), "status", null, null)
            ?.getBoolean("running", false) == true
    }.getOrDefault(false)

    private fun currentUidImportance(context: Context): Int {
        val am = context.getSystemService(ActivityManager::class.java)
            ?: return ActivityManager.RunningAppProcessInfo.IMPORTANCE_GONE
        val uid = Process.myUid()
        return am.runningAppProcesses.orEmpty()
            .filter { it.uid == uid }
            .minOfOrNull { it.importance }
            ?: ActivityManager.RunningAppProcessInfo.IMPORTANCE_GONE
    }

    private fun postPromptNotification(context: Context, pendingConnect: Boolean) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        nm.createNotificationChannel(
            NotificationChannel(
                CHANNEL_PROMPT,
                AppLocale.tr("XM4 안정화 알림", "XM4 Stability Alert", context),
                NotificationManager.IMPORTANCE_LOW
            ).apply {
                setShowBadge(false)
            }
        )
        val armPending = PendingIntent.getActivity(
            context,
            2,
            armActivityIntent(context, pendingConnect),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val notif = Notification.Builder(context, CHANNEL_PROMPT)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentTitle(AppLocale.tr("WF-1000XM4 LE 오디오 안정화", "WF-1000XM4 LE Audio Stability", context))
            .setContentText(AppLocale.tr("탭하여 저지연 모드 시작", "Tap to start low-latency mode", context))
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
