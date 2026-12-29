package com.sonylight.app

import android.Manifest
import android.app.NativeActivity
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import java.lang.ref.WeakReference
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Minimal NativeActivity host for the Rust `sony_android` library.
 * Handles Android 12+ BLUETOOTH_CONNECT runtime permission and initializes BluetoothBridge.
 */
class MainActivity : NativeActivity() {
    companion object {
        @Volatile private var current = WeakReference<MainActivity>(null)
        private val openRecoveryRequested = AtomicBoolean(false)

        fun takeOpenRecoveryRequest(): Boolean = openRecoveryRequested.getAndSet(false)

        // Only called by the route worker. Android owns the consent UI.
        @androidx.annotation.RequiresApi(33)
        fun approveRoute(missing: List<Pair<String, String>>): String? {
            if (missing.isEmpty()) return null
            val host = current.get() ?: return AppLocale.tr("앱을 다시 열어 주세요.", "Please reopen the app.")
            val result = java.util.concurrent.CompletableFuture<String?>()
            host.runOnUiThread {
                RecoverySettings(host).associate(missing, { result.complete(it) }, { result.isDone })
            }
            return try {
                result.get(120, java.util.concurrent.TimeUnit.SECONDS)
            } catch (_: Exception) {
                result.cancel(false)
                AppLocale.tr("기기 연동 시간이 초과되었습니다.", "Device association timed out.")
            }
        }

        fun showBluetoothSettings() {
            val host = current.get() ?: return
            host.runOnUiThread {
                if (host.isFinishing || host.isDestroyed) return@runOnUiThread
                runCatching {
                    host.startActivity(android.content.Intent(android.provider.Settings.ACTION_BLUETOOTH_SETTINGS))
                }.onFailure {
                    Toast.makeText(
                        host,
                        AppLocale.tr("블루투스 설정을 직접 열어 주세요.", "Please open Bluetooth settings manually.", host),
                        Toast.LENGTH_LONG
                    ).show()
                }
            }
        }

        fun associateStreamRecovery(done: (String) -> Unit) {
            val host = current.get() ?: return done("ERR:" + AppLocale.tr("앱을 다시 열어 주세요.", "Please reopen the app."))
            host.runOnUiThread {
                if (host.isFinishing || host.isDestroyed) {
                    done("ERR:" + AppLocale.tr("앱을 다시 열어 주세요.", "Please reopen the app.", host))
                    return@runOnUiThread
                }
                if (Build.VERSION.SDK_INT >= 33) {
                    RecoverySettings(host).associateMissing(done)
                } else {
                    done("ERR:" + AppLocale.tr("Android 13 이상에서 지원합니다.", "Requires Android 13 or higher.", host))
                }
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        BluetoothBridge.init(applicationContext)
        super.onCreate(savedInstanceState)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val missing = arrayOf(
                Manifest.permission.BLUETOOTH_CONNECT,
                Manifest.permission.BLUETOOTH_SCAN
            ).filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
            if (missing.isNotEmpty()) {
                requestPermissions(missing.toTypedArray(), 1001)
            }
        }
    }

    override fun onResume() {
        super.onResume()
        current = WeakReference(this)
        BluetoothBridge.setAppForeground(true)
        EarbudLinkReceiver.startIfPermitted(applicationContext)
        Xm4LowLatency.syncFromForeground(this)
        Xm4AutoReconnect.syncWatcher(applicationContext)
        ShizukuCodec.refreshLiveCodecAsync(applicationContext, applySavedIfNeeded = true)
        if (intent.getBooleanExtra("show_stream_settings", false)) {
            intent.removeExtra("show_stream_settings")
            openRecoveryRequested.set(true)
        }
    }

    override fun onStop() {
        BluetoothBridge.setAppForeground(false)
        super.onStop()
    }

    override fun onDestroy() {
        val started = android.os.SystemClock.elapsedRealtime()
        if (current.get() === this) current.clear()
        // NativeActivity waits for android_main to return. Set the flag
        // before super sends Destroy, even when the surface is suspended.
        BluetoothBridge.beginActivityDestroy()
        BluetoothBridge.closeLeBridgeMonitor()
        BluetoothBridge.disconnect()
        super.onDestroy()
        android.util.Log.i("SonyLight", "NativeActivity teardown completed in ${android.os.SystemClock.elapsedRealtime() - started}ms")
        // winit/eframe cannot recreate its EventLoop in the same Android process after NativeActivity teardown.
        // Exit cleanly when finishing so the next launch always starts with a fresh EventLoop and BLE session.
        if (isFinishing) {
            android.os.Process.killProcess(android.os.Process.myPid())
        }
    }
}
