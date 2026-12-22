package com.sonylight.app

import android.Manifest
import android.app.NativeActivity
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import java.lang.ref.WeakReference

/**
 * Minimal NativeActivity host for the Rust `sony_android` library.
 * Handles Android 12+ BLUETOOTH_CONNECT runtime permission and initializes BluetoothBridge.
 */
class MainActivity : NativeActivity() {
    companion object {
        @Volatile private var current = WeakReference<MainActivity>(null)

        // Only called by the route worker. Android owns the consent UI.
        @androidx.annotation.RequiresApi(33)
        fun approveRoute(missing: List<Pair<String, String>>): String? {
            if (missing.isEmpty()) return null
            val host = current.get() ?: return "앱을 다시 열어 주세요."
            val result = java.util.concurrent.CompletableFuture<String?>()
            host.runOnUiThread {
                RecoverySettings(host).associate(missing, { result.complete(it) }, { result.isDone })
            }
            return try {
                result.get(120, java.util.concurrent.TimeUnit.SECONDS)
            } catch (_: Exception) {
                result.cancel(false)
                "기기 연동 시간이 초과되었습니다."
            }
        }

        fun showBluetoothSettings() {
            val host = current.get() ?: return
            host.runOnUiThread {
                if (host.isFinishing || host.isDestroyed) return@runOnUiThread
                runCatching {
                    host.startActivity(android.content.Intent(android.provider.Settings.ACTION_BLUETOOTH_SETTINGS))
                }.onFailure {
                    Toast.makeText(host, "블루투스 설정을 직접 열어 주세요.", Toast.LENGTH_LONG).show()
                }
            }
        }

        fun showStreamSettings() {
            val host = current.get() ?: return
            host.runOnUiThread {
                if (host.isFinishing || host.isDestroyed || !host.hasWindowFocus()) return@runOnUiThread
                if (Build.VERSION.SDK_INT >= 33) {
                    RecoverySettings(host).show()
                } else {
                    Toast.makeText(host, "연결 오류 복구는 Android 13 이상에서 지원합니다.", Toast.LENGTH_SHORT).show()
                }
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        BluetoothBridge.init(applicationContext)
        super.onCreate(savedInstanceState)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(
                    arrayOf(Manifest.permission.BLUETOOTH_CONNECT),
                    1001
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        current = WeakReference(this)
        BluetoothBridge.setAppForeground(true)
        EarbudLinkReceiver.startIfPermitted(applicationContext)
        Xm4LowLatency.syncFromForeground(this)
        if (intent.getBooleanExtra("show_stream_settings", false)) {
            intent.removeExtra("show_stream_settings")
            window.decorView.postDelayed({ showStreamSettings() }, 2500)
        }
    }

    override fun onStop() {
        BluetoothBridge.setAppForeground(false)
        super.onStop()
    }

    override fun onDestroy() {
        if (current.get() === this) current.clear()
        BluetoothBridge.closeLeBridgeMonitor()
        BluetoothBridge.disconnect()
        super.onDestroy()
        // winit/eframe cannot recreate its EventLoop in the same Android process after NativeActivity teardown.
        // Exit cleanly when finishing so the next launch always starts with a fresh EventLoop and BLE session.
        if (isFinishing) {
            android.os.Process.killProcess(android.os.Process.myPid())
        }
    }
}
