package com.sonylight.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.PendingIntent
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.le.BluetoothLeScanner
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanSettings
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.ParcelUuid
import android.os.SystemClock
import android.util.Log

private const val TAG = "SonyLightXm4Auto"

/**
 * Reconnects bonded WF-1000XM4 LE Audio buds when they emit General Announcements
 * (CAS 0x1853 service data 0x00), which Android's Targeted Announcements-only
 * reconnection scanner ignores.
 */
internal object Xm4AutoReconnect {
    internal const val ACTION_GENERAL_ADV = "com.sonylight.app.action.XM4_GENERAL_ADV"
    private const val PREFS_NAME = "sony_light_prefs"
    private const val KEY_CLASSIC_PREFERRED = "xm4_classic_preferred"
    private const val KEY_WATCHING_KEY = "xm4_auto_adv_watching_key"
    private const val KEY_LAST_ATTEMPT_MS = "xm4_auto_adv_last_ms"
    private const val PENDING_REQUEST_CODE = 4210
    internal const val COOLDOWN_MS = 15_000L

    private val UUID_CAS: ParcelUuid by lazy {
        ParcelUuid.fromString("00001853-0000-1000-8000-00805f9b34fb")
    }
    private val GENERAL_ANNOUNCEMENT = byteArrayOf(0x00)
    private val ANNOUNCEMENT_MASK = byteArrayOf(0xFF.toByte())

    internal fun shouldAttemptReconnect(
        sdkInt: Int,
        btEnabled: Boolean,
        hasBtConnect: Boolean,
        bothBudsBonded: Boolean,
        bothBudsAssociated: Boolean,
        classicPreferred: Boolean,
        classicConnected: Boolean,
        xm4LeConnected: Boolean,
        xm6Connected: Boolean,
        nowMs: Long,
        lastAttemptMs: Long,
        cooldownMs: Long = COOLDOWN_MS
    ): Boolean = sdkInt >= 37 &&
        btEnabled &&
        hasBtConnect &&
        bothBudsBonded &&
        bothBudsAssociated &&
        !classicPreferred &&
        !classicConnected &&
        !xm4LeConnected &&
        !xm6Connected &&
        (lastAttemptMs <= 0L || nowMs < lastAttemptMs || nowMs - lastAttemptMs >= cooldownMs)

    internal fun shouldFollowUpPeer(
        initialBudStillAlive: Boolean,
        peerConnected: Boolean,
        peerWasConnected: Boolean
    ): Boolean = initialBudStillAlive && !peerConnected && !peerWasConnected

    internal fun hasBtScan(context: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.S ||
            context.checkSelfPermission(Manifest.permission.BLUETOOTH_SCAN) ==
            PackageManager.PERMISSION_GRANTED

    internal fun isClassicPreferred(context: Context): Boolean = runCatching {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_CLASSIC_PREFERRED, false)
    }.getOrDefault(false)

    internal fun setClassicPreferred(context: Context, classic: Boolean) {
        runCatching {
            context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(KEY_CLASSIC_PREFERRED, classic)
                .apply()
        }
        syncWatcher(context)
    }

    private fun pendingIntent(context: Context): PendingIntent {
        val intent = Intent(context.applicationContext, Xm4AutoReconnectReceiver::class.java)
            .setAction(ACTION_GENERAL_ADV)
        val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
        } else {
            PendingIntent.FLAG_UPDATE_CURRENT
        }
        return PendingIntent.getBroadcast(
            context.applicationContext,
            PENDING_REQUEST_CODE,
            intent,
            flags
        )
    }

    @SuppressLint("MissingPermission")
    fun syncWatcher(context: Context, forceRestart: Boolean = false) {
        if (Build.VERSION.SDK_INT < 37) return
        val appCtx = context.applicationContext
        val bm = appCtx.getSystemService(BluetoothManager::class.java) ?: return
        val adapter = bm.adapter ?: return
        val scanner = adapter.bluetoothLeScanner
        val prefs = appCtx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (!adapter.isEnabled || !Xm4LowLatency.hasBtConnect(appCtx) || !hasBtScan(appCtx) || isClassicPreferred(appCtx)) {
            stopWatcher(appCtx, scanner, prefs)
            return
        }
        val resolved = BluetoothBridge.resolvedXm4LeBuds(adapter, appCtx)
        val budL = resolved.firstOrNull { it.first == "L" }?.second
        val budR = resolved.firstOrNull { it.first == "R" }?.second
        if (budL == null || budR == null || !bothAssociated(appCtx, budL, budR)) {
            stopWatcher(appCtx, scanner, prefs)
            return
        }
        val watchKey = "${budL.address.uppercase()},${budR.address.uppercase()}"
        if (!forceRestart && prefs.getString(KEY_WATCHING_KEY, "") == watchKey) {
            return
        }
        if (scanner == null) return
        val filters = listOf(budL, budR).map { dev ->
            ScanFilter.Builder()
                .setDeviceAddress(dev.address)
                .setServiceData(UUID_CAS, GENERAL_ANNOUNCEMENT, ANNOUNCEMENT_MASK)
                .build()
        }
        val settings = ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_LOW_POWER)
            .setCallbackType(ScanSettings.CALLBACK_TYPE_ALL_MATCHES)
            .setLegacy(false)
            .build()
        val pi = pendingIntent(appCtx)
        runCatching { scanner.stopScan(pi) }
        val status = runCatching { scanner.startScan(filters, settings, pi) }
            .onFailure { Log.w(TAG, "Failed to start XM4 General Announcement scan", it) }
            .getOrDefault(-1)
        if (status == 0) {
            prefs.edit().putString(KEY_WATCHING_KEY, watchKey).apply()
            Log.i(TAG, "Registered XM4 General Announcement watcher ($watchKey)")
        } else {
            Log.w(TAG, "XM4 General Announcement startScan status=$status")
        }
    }

    @SuppressLint("MissingPermission")
    private fun stopWatcher(
        context: Context,
        scanner: BluetoothLeScanner?,
        prefs: android.content.SharedPreferences
    ) {
        if (prefs.getString(KEY_WATCHING_KEY, "").isNullOrEmpty()) return
        runCatching { scanner?.stopScan(pendingIntent(context)) }
        prefs.edit().remove(KEY_WATCHING_KEY).apply()
        Log.i(TAG, "Stopped XM4 General Announcement watcher")
    }

    @SuppressLint("MissingPermission")
    internal fun bothAssociated(context: Context, budL: BluetoothDevice, budR: BluetoothDevice): Boolean {
        if (Build.VERSION.SDK_INT < 33) return false
        val linked = runCatching {
            context.getSystemService(android.companion.CompanionDeviceManager::class.java)
                ?.myAssociations
                .orEmpty()
                .mapNotNull { it.deviceMacAddress?.toString()?.uppercase() }
                .toSet()
        }.getOrDefault(emptySet())
        return budL.address.uppercase() in linked && budR.address.uppercase() in linked
    }

    @SuppressLint("MissingPermission")
    internal fun handleGeneralAdv(context: Context, receiver: BroadcastReceiver) {
        if (Build.VERSION.SDK_INT < 37 || !Xm4LowLatency.hasBtConnect(context)) return
        val appCtx = context.applicationContext
        val bm = appCtx.getSystemService(BluetoothManager::class.java) ?: return
        val adapter = bm.adapter ?: return
        val resolved = BluetoothBridge.resolvedXm4LeBuds(adapter, appCtx)
        val budL = resolved.firstOrNull { it.first == "L" }?.second ?: return
        val budR = resolved.firstOrNull { it.first == "R" }?.second ?: return
        val classicConnected = runCatching {
            adapter.bondedDevices.orEmpty().any {
                BluetoothBridge.normalizeSonyName(BluetoothBridge.resolvedDeviceName(it, appCtx))
                    .equals("WF-1000XM4", true) &&
                    !Xm4LowLatency.isXm4LeName(BluetoothBridge.resolvedDeviceName(it, appCtx)) &&
                    runCatching {
                        BluetoothDevice::class.java.getMethod("isConnected").invoke(it) == true
                    }.getOrDefault(false)
            }
        }.getOrDefault(false)
        val prefs = appCtx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val nowMs = SystemClock.elapsedRealtime()
        val lastAttemptMs = prefs.getLong(KEY_LAST_ATTEMPT_MS, 0L)
        val xm4LeConnected = Xm4LowLatency.isXm4LeConnected(appCtx)
        val xm6Connected = !xm4LeConnected && Xm4LowLatency.isXm6LeConnected(appCtx)
        if (!shouldAttemptReconnect(
                sdkInt = Build.VERSION.SDK_INT,
                btEnabled = adapter.isEnabled,
                hasBtConnect = Xm4LowLatency.hasBtConnect(appCtx),
                bothBudsBonded = true,
                bothBudsAssociated = bothAssociated(appCtx, budL, budR),
                classicPreferred = isClassicPreferred(appCtx),
                classicConnected = classicConnected,
                xm4LeConnected = xm4LeConnected,
                xm6Connected = xm6Connected,
                nowMs = nowMs,
                lastAttemptMs = lastAttemptMs
            )
        ) {
            return
        }
        prefs.edit().putLong(KEY_LAST_ATTEMPT_MS, nowMs).apply()
        val pending = receiver.goAsync()
        Thread({
            try {
                // Connecting one bud in a bonded CSIP group wakes Android's LeAudioService
                // to join both buds; follow up with the peer if needed.
                val r1 = runCatching { BluetoothDevice::class.java.getMethod("connect").invoke(budR) }
                    .getOrElse { it.javaClass.simpleName }
                Log.i(TAG, "XM4 General Announcement seen -> initial connect=$r1")
                fun gattConnected(addr: String) = runCatching {
                    bm.getConnectedDevices(BluetoothProfile.GATT).any {
                        it.address.equals(addr, true)
                    }
                }.getOrDefault(false)
                var sawR = false
                var sawL = false
                var rAlive = true
                var lConnected = false
                repeat(6) {
                    runCatching { Thread.sleep(250) }
                    val rNow = gattConnected(budR.address)
                    val lNow = gattConnected(budL.address)
                    sawR = sawR || rNow
                    sawL = sawL || lNow
                    lConnected = lNow
                    rAlive = rNow || !sawR
                }
                if (shouldFollowUpPeer(rAlive, lConnected, sawL)) {
                    val r2 = runCatching { BluetoothDevice::class.java.getMethod("connect").invoke(budL) }
                        .getOrElse { it.javaClass.simpleName }
                    Log.i(TAG, "XM4 peer follow-up connect=$r2")
                } else {
                    Log.i(TAG, "XM4 peer follow-up skipped rAlive=$rAlive lNow=$lConnected sawL=$sawL")
                }
            } finally {
                pending.finish()
            }
        }, "SonyLight-XM4AutoConn").start()
    }
}

class Xm4AutoReconnectReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Xm4AutoReconnect.ACTION_GENERAL_ADV) return
        val err = intent.getIntExtra(BluetoothLeScanner.EXTRA_ERROR_CODE, -1)
        if (err != -1) {
            Log.w(TAG, "XM4 scan PendingIntent error=$err")
            return
        }
        val results = if (Build.VERSION.SDK_INT >= 33) {
            intent.getParcelableArrayListExtra(
                BluetoothLeScanner.EXTRA_LIST_SCAN_RESULT,
                android.bluetooth.le.ScanResult::class.java
            )
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableArrayListExtra(BluetoothLeScanner.EXTRA_LIST_SCAN_RESULT)
        }
        if (results.isNullOrEmpty()) return
        Xm4AutoReconnect.handleGeneralAdv(context, this)
    }
}
