package com.sonylight.app

import android.annotation.SuppressLint
import android.bluetooth.BluetoothGatt
import android.content.AttributionSource
import android.content.pm.PackageManager
import android.os.Build
import android.os.IBinder
import android.os.IInterface
import android.util.Log
import androidx.annotation.RequiresApi
import org.lsposed.hiddenapibypass.HiddenApiBypass
import rikka.shizuku.Shizuku
import rikka.shizuku.ShizukuBinderWrapper
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Requests exact BLE connection parameters (min == max interval, latency, supervision)
 * on an already-live ACL without discovering services, refreshing GATT cache, or
 * using Samsung's CONNECTION_PRIORITY_BALANCED preset (which maps to 30-50 ms, latency=5).
 */
@RequiresApi(33)
@SuppressLint("MissingPermission")
internal object LeConnectionParams {
    private val hiddenApiExempted = AtomicBoolean(false)

    private fun ensureBluetoothHiddenApi(tag: String) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && hiddenApiExempted.compareAndSet(false, true)) {
            runCatching { HiddenApiBypass.addHiddenApiExemptions("Landroid/bluetooth/") }
                .onFailure { Log.w(tag, "HiddenApiBypass failed: ${it.message}") }
        }
    }

    internal fun formatIntervalMs(intervalUnits: Int): String {
        val hundredths = intervalUnits * 125
        return if (hundredths % 100 == 0) "${hundredths / 100}ms"
        else "${hundredths / 100}.${(hundredths % 100).toString().padStart(2, '0').trimEnd('0')}ms"
    }

    fun requestExact(
        g: BluetoothGatt,
        address: String,
        intervalUnits: Int,
        latency: Int,
        supervisionUnits: Int,
        reason: String,
        tag: String
    ): Boolean {
        ensureBluetoothHiddenApi(tag)
        val label = formatIntervalMs(intervalUnits)
        val intType = Int::class.javaPrimitiveType

        // 1. Direct hidden API call (works on builds requiring only BLUETOOTH_CONNECT).
        val direct = runCatching {
            val m = BluetoothGatt::class.java.getDeclaredMethod(
                "requestLeConnectionUpdate",
                intType, intType, intType, intType, intType, intType
            ).apply { isAccessible = true }
            m.invoke(g, intervalUnits, intervalUnits, latency, supervisionUnits, 0, 0) as? Boolean ?: false
        }
        if (direct.getOrDefault(false)) {
            Log.i(tag, "Exact $label request via=direct reason=$reason bud=${address.takeLast(5)} sent=true")
            return true
        }
        val directErr = direct.exceptionOrNull()?.let { it.cause ?: it }
        Log.i(tag, "Exact $label direct unavailable reason=$reason bud=${address.takeLast(5)} err=${directErr?.javaClass?.simpleName}:${directErr?.message}")

        // 2. Privileged Shizuku fallback (wraps BluetoothGatt's IBluetoothGatt binder).
        val shizukuReady = runCatching {
            Shizuku.pingBinder() && !Shizuku.isPreV11() &&
                Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
        }.getOrDefault(false)
        if (!shizukuReady) return false

        val viaShizuku = runCatching {
            val svcField = BluetoothGatt::class.java.getDeclaredField("mService").apply { isAccessible = true }
            val ifField = BluetoothGatt::class.java.getDeclaredField("mClientIf").apply { isAccessible = true }
            val rawSvc = svcField.get(g) as? IInterface ?: error("mService null")
            val clientIf = ifField.getInt(g)
            if (clientIf <= 0) error("clientIf=$clientIf")
            val wrapped: IBinder = ShizukuBinderWrapper(rawSvc.asBinder())
            val stubCls = Class.forName("android.bluetooth.IBluetoothGatt\$Stub")
            val privSvc = stubCls.getMethod("asInterface", IBinder::class.java).invoke(null, wrapped)
                ?: error("asInterface null")
            val uid = Shizuku.getUid()
            val attr = AttributionSource.Builder(uid)
                .setPackageName(ShizukuCodec.attributionPackageForUid(uid))
                .build()
            val method = privSvc.javaClass.declaredMethods.firstOrNull {
                it.name == "leConnectionUpdate"
            } ?: error("leConnectionUpdate not found")
            method.isAccessible = true
            val params = method.parameterTypes
            val args: Array<Any> = when (params.size) {
                9 -> arrayOf(clientIf, address, intervalUnits, intervalUnits, latency, supervisionUnits, 0, 0, attr)
                8 -> arrayOf(clientIf, address, intervalUnits, intervalUnits, latency, supervisionUnits, 0, 0)
                else -> error("unexpected leConnectionUpdate arity=${params.size}")
            }
            method.invoke(privSvc, *args)
            true
        }
        if (viaShizuku.getOrDefault(false)) {
            Log.i(tag, "Exact $label request via=shizuku reason=$reason bud=${address.takeLast(5)} sent=true")
            return true
        }
        val shizukuErr = viaShizuku.exceptionOrNull()?.let { it.cause ?: it }
        Log.w(tag, "Exact $label shizuku failed reason=$reason bud=${address.takeLast(5)} err=${shizukuErr?.javaClass?.simpleName}:${shizukuErr?.message}")
        return false
    }
}
