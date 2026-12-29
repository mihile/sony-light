package com.sonylight.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean

/** Keeps the existing MDR reader schedulable during a user-selected XM6 lock.
 * No audio track, wake lock, connection creation or automatic takeover. */
class Xm6LockService : Service() {
    companion object {
        private const val TAG = "SonyLightLock"
        private const val CHANNEL = "xm6_playback_lock"
        private val main = Handler(Looper.getMainLooper())
        private val refresh = AtomicBoolean()
        @Volatile private var requested = false
        private var started = false
        private val check = Runnable {
            if (requested) {
                refresh.set(true)
                BluetoothBridge.wakeReader()
            }
        }

        fun setEnabled(context: Context, enabled: Boolean) {
            requested = enabled && !BluetoothBridge.isActivityDestroying()
            val update = Runnable {
                val intent = Intent(context, Xm6LockService::class.java)
                if (!requested) {
                    main.removeCallbacks(check)
                    refresh.set(false)
                    if (started) context.stopService(intent)
                    started = false
                } else if (!started && BluetoothBridge.isAppInForeground()) {
                    runCatching { context.startForegroundService(intent) }
                        .onSuccess { started = true }
                        .onFailure { Log.w(TAG, "Cannot start lock monitor", it) }
                }
            }
            // During NativeActivity teardown the main queue cannot process a
            // posted stop until super.onDestroy returns. Stop the service now.
            if (Looper.myLooper() == Looper.getMainLooper()) update.run() else main.post(update)
        }

        fun onForeground(context: Context) {
            refresh.set(false)
            if (requested) setEnabled(context, true)
        }

        fun playbackChanged() {
            if (!requested || main.hasCallbacks(check)) return
            main.postDelayed(check, 450)
        }

        fun takeRefresh() = refresh.getAndSet(false).also { if (it) Log.d(TAG, "Checking lock after playback change") }
        fun monitoring() = requested
    }

    private val screen = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = playbackChanged()
    }
    private var registered = false

    override fun onCreate() {
        super.onCreate()
        // A service restarted after process death has no surviving MDR reader.
        if (!requested) {
            stopSelf()
            return
        }
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(
            CHANNEL,
            AppLocale.tr("XM6 재생 잠금", "XM6 Playback Lock", this),
            NotificationManager.IMPORTANCE_LOW
        ))
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        startForeground(1006, Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentTitle(AppLocale.tr("WF-1000XM6 재생 잠금 확인 중", "Monitoring WF-1000XM6 playback lock", this))
            .setContentText(AppLocale.tr("잠금이나 기기 제어를 해제하면 종료됩니다.", "Stops when you unlock or release control.", this))
            .setContentIntent(open).setOngoing(true).setOnlyAlertOnce(true).build())
        val filter = IntentFilter(Intent.ACTION_SCREEN_OFF)
        if (Build.VERSION.SDK_INT >= 33) registerReceiver(screen, filter, RECEIVER_NOT_EXPORTED)
        else registerReceiver(screen, filter)
        registered = true
        Log.i(TAG, "Monitoring active XM6 control session")
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!requested) stopSelf(startId)
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        if (registered) unregisterReceiver(screen)
        main.removeCallbacks(check)
        started = false
        Log.i(TAG, "Lock monitor stopped")
        super.onDestroy()
    }

    override fun onBind(intent: Intent?) = null
}
