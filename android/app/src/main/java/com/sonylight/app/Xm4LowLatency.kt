package com.sonylight.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothLeAudio
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.provider.Settings
import android.util.Log
import androidx.annotation.RequiresApi
import rikka.shizuku.Shizuku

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
    internal const val ACTION_RELEASE = "com.sonylight.xm4keep.action.RELEASE"
    internal const val EXTRA_PENDING_CONNECT = "pending_connect"
    internal const val EXTRA_CODEC_75MS = "codec_75ms"
    internal const val EXTRA_XM4_MACS = "xm4_macs"

    private const val CHANNEL_PROMPT = "xm4_le_arm"
    private const val NOTIF_PROMPT_ID = 4102
    private const val FOREGROUND_SETTLE_MS = 220L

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
        START_VIA_SHIZUKU,
        POST_NOTIFICATION
    }

    internal fun decideArmAction(
        helperInstalled: Boolean,
        keeperRunning: Boolean,
        uidImportance: Int,
        canDrawOverlays: Boolean,
        shizukuReady: Boolean
    ): ColdAction = when {
        !helperInstalled -> ColdAction.HELPER_MISSING
        keeperRunning -> ColdAction.ALREADY_LOCKED
        uidImportance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND ||
            uidImportance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_VISIBLE ||
            canDrawOverlays -> ColdAction.START_ACTIVITY_NOW
        shizukuReady -> ColdAction.START_VIA_SHIZUKU
        else -> ColdAction.POST_NOTIFICATION
    }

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
            } else if (isXm6LeConnected(appCtx)) {
                release(appCtx)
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
    fun release(context: Context) {
        if (Build.VERSION.SDK_INT < 33) return
        val appCtx = context.applicationContext
        cancelPromptNotification(appCtx)
        if (!isHelperInstalled(appCtx)) return
        if (isKeeperProcessRunning(appCtx)) {
            runCatching {
                appCtx.startService(
                    Intent()
                        .setComponent(ComponentName(HELPER_PKG, HELPER_KEEP_SERVICE))
                        .setAction(ACTION_RELEASE)
                )
            }.onFailure { Log.w(TAG, "Release helper failed: ${it.javaClass.simpleName}") }
        }
    }

    /** Called from EarbudLinkReceiver when an XM4 LE Audio bud connects via ACL. */
    @RequiresApi(33)
    fun onXm4AclConnected(context: Context) {
        if (!hasBtConnect(context)) return
        val appCtx = context.applicationContext
        val shizukuReady = runCatching {
            Shizuku.pingBinder() && Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
        }.getOrDefault(false)
        val action = decideArmAction(
            helperInstalled = isHelperInstalled(appCtx),
            keeperRunning = isKeeperProcessRunning(appCtx),
            uidImportance = currentUidImportance(appCtx),
            canDrawOverlays = Settings.canDrawOverlays(appCtx),
            shizukuReady = shizukuReady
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
            ColdAction.START_VIA_SHIZUKU -> {
                cancelPromptNotification(appCtx)
                if (!launchArmActivityViaShizuku(appCtx, pendingConnect = true)) {
                    postPromptNotification(appCtx, pendingConnect = true)
                }
            }
            ColdAction.POST_NOTIFICATION -> postPromptNotification(appCtx, pendingConnect = true)
        }
        mainHandler.postDelayed({
            if (isKeeperProcessRunning(appCtx)) {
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
                cancelPromptNotification(appCtx)
                release(appCtx)
            }
        }, 1200L)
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

    private fun launchArmActivityViaShizuku(context: Context, pendingConnect: Boolean): Boolean =
        runCatching {
            val codec75 = ShizukuCodec.is75msPreferred(context)
            val macsCsv = xm4MacList(context).joinToString(",")
            val method = Shizuku::class.java.getDeclaredMethod(
                "newProcess",
                Array<String>::class.java,
                Array<String>::class.java,
                String::class.java
            )
            method.isAccessible = true
            val cmd = arrayOf(
                "am", "start",
                "-n", "$HELPER_PKG/$HELPER_ARM_ACTIVITY",
                "--ez", EXTRA_PENDING_CONNECT, pendingConnect.toString(),
                "--ez", EXTRA_CODEC_75MS, codec75.toString(),
                "--esal", EXTRA_XM4_MACS, macsCsv
            )
            val proc = method.invoke(null, cmd, null, null) as java.lang.Process
            val rc = proc.waitFor()
            Log.i(TAG, "launchArmActivityViaShizuku exit=$rc")
            rc == 0
        }.getOrElse {
            Log.w(TAG, "launchArmActivityViaShizuku failed: ${it.javaClass.simpleName}")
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
            NotificationChannel(CHANNEL_PROMPT, "XM4 안정화 알림", NotificationManager.IMPORTANCE_LOW).apply {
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
            .setContentTitle("WF-1000XM4 LE 오디오 안정화")
            .setContentText("탭하여 저지연 모드 시작")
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
