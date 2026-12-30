package com.sonylight.app

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.*
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioDeviceCallback
import android.media.AudioManager
import android.media.AudioPlaybackConfiguration
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import androidx.annotation.RequiresApi

private const val TAG = "SonyLightStereo"

@SuppressLint("MissingPermission")
private fun BluetoothDevice.isXm6() =
    BluetoothBridge.normalizeSonyName(name.orEmpty()).equals("WF-1000XM6", true)

class EarbudLinkReceiver : BroadcastReceiver() {
    companion object {
        // Access on the main thread only. Never hold the NativeActivity here.
        @Volatile private var monitor: StereoMonitor? = null

        @RequiresApi(33)
        internal fun streams() = monitor?.streams

        @RequiresApi(33)
        internal fun leConnected(device: BluetoothDevice) =
            monitor?.profile?.getConnectionState(device) == BluetoothProfile.STATE_CONNECTED

        @RequiresApi(33)
        internal fun leConnecting(device: BluetoothDevice) =
            monitor?.profile?.getConnectionState(device) == BluetoothProfile.STATE_CONNECTING

        @RequiresApi(33)
        internal fun leDisconnected(device: BluetoothDevice) =
            monitor?.profile?.getConnectionState(device) == BluetoothProfile.STATE_DISCONNECTED

        fun chargingChanged() {
            if (Build.VERSION.SDK_INT >= 33) monitor?.refresh()
        }

        fun startIfPermitted(context: Context) {
            if (Build.VERSION.SDK_INT >= 33 && allowed(context)) start(context).refresh()
        }

        private fun allowed(context: Context) =
            context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) ==
                PackageManager.PERMISSION_GRANTED

        @RequiresApi(33)
        private fun start(context: Context): StereoMonitor =
            monitor ?: StereoMonitor(context.applicationContext).also { monitor = it }
    }

    override fun onReceive(context: Context, intent: Intent) {
        if (Build.VERSION.SDK_INT < 33 || !allowed(context)) return
        if (intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            // Updating the APK also kills the playback callback. Resume the
            // existing monitor without opening the UI or taking MDR control.
            val recoveryOn = context.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
                .getBoolean("stream_recovery", true)
            val connectedGatt = runCatching {
                context.getSystemService(BluetoothManager::class.java)
                    ?.getConnectedDevices(BluetoothProfile.GATT).orEmpty()
            }.getOrDefault(emptyList())
            val xm6Live = connectedGatt.any { it.isXm6() }
            val xm4Live = connectedGatt.any {
                Xm4LowLatency.isXm4LeName(it.name) || BluetoothBridge.isKnownXm4LeMac(context, it.address)
            }
            var keepAlive = false
            if (recoveryOn && (context.getSystemService(AudioManager::class.java).isMusicActive || xm6Live)) {
                start(context).refresh()
                keepAlive = true
            }
            if (xm4Live) {
                Xm4LowLatency.scheduleAclTune(context, "replaced", delayMs = 1_500L)
                keepAlive = true
            }
            if (keepAlive) {
                val pending = goAsync()
                Handler(context.mainLooper).postDelayed({ pending.finish() }, 8500)
            }
            return
        }
        if (intent.action != BluetoothDevice.ACTION_ACL_CONNECTED &&
            intent.action != BluetoothDevice.ACTION_ACL_DISCONNECTED) return
        if (intent.getIntExtra(BluetoothDevice.EXTRA_TRANSPORT, BluetoothDevice.TRANSPORT_AUTO)
            == BluetoothDevice.TRANSPORT_BREDR) return
        val bud = intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE, BluetoothDevice::class.java)
            ?: return
        if (runCatching { Xm4LowLatency.isXm4LeName(bud.name) }.getOrDefault(false)
            || BluetoothBridge.isKnownXm4LeMac(context, bud.address)
        ) {
            if (intent.action == BluetoothDevice.ACTION_ACL_CONNECTED) {
                Xm4LowLatency.onXm4AclConnected(context)
                val pending = goAsync()
                Handler(context.mainLooper).postDelayed({ pending.finish() }, 8500)
            } else {
                BluetoothBridge.markLeBridgeDirty()
                Xm4LowLatency.onXm4AclDisconnected(context)
                Xm4AutoReconnect.syncWatcher(context)
            }
            return
        }
        if (!runCatching { bud.isXm6() }.getOrDefault(false)) return
        if (intent.action == BluetoothDevice.ACTION_ACL_CONNECTED) {
            Xm4LowLatency.release(context, "xm6_connected")
        }
        val cold = monitor == null
        val watcher = start(context)
        watcher.aclChanged(bud.address, intent.action == BluetoothDevice.ACTION_ACL_CONNECTED)
        watcher.refresh()
        if (cold) {
            // Give a cold process a bounded window for the other bud to join.
            val pending = goAsync()
            Handler(context.mainLooper).postDelayed({ pending.finish() }, 8500)
        }
    }
}

/** App-scoped, event driven. No Bluetooth scans, media commands or control socket changes. */
@RequiresApi(33)
@SuppressLint("MissingPermission")
private class StereoMonitor(private val context: Context) {
    private val worker = Handler(HandlerThread("SonyLE").apply { start() }.looper)
    private val audio = context.getSystemService(AudioManager::class.java)
    private val adapter = context.getSystemService(BluetoothManager::class.java).adapter
    private val media = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()
    private val policy = StereoRecovery()
    val streams = StreamRecovery(context, worker, audio, ::refresh)
    @Volatile var profile: BluetoothLeAudio? = null
        private set
    private var probe: BluetoothGatt? = null
    private var lastSummary = ""
    private var lastPlaying: Boolean? = null
    private val inspect = Runnable {
        try {
            checkPair()
        } catch (e: RuntimeException) {
            Log.w(TAG, "LE Audio state unavailable", e)
            reset()
        }
    }
    private val settled = Runnable { inspect.run() }
    private val event = Runnable {
        inspect.run()
        worker.removeCallbacks(settled)
        worker.postDelayed(settled, 1500)
    }
    private val timeout = Runnable {
        closeProbe()
        inspect.run()
    }

    init {
        context.registerReceiver(object : BroadcastReceiver() {
            override fun onReceive(c: Context, intent: Intent) = refresh()
        }, IntentFilter(BluetoothLeAudio.ACTION_LE_AUDIO_CONNECTION_STATE_CHANGED),
            Context.RECEIVER_EXPORTED)
        audio.registerAudioPlaybackCallback(object : AudioManager.AudioPlaybackCallback() {
            override fun onPlaybackConfigChanged(configs: MutableList<AudioPlaybackConfiguration>?) {
                // A second player (including a silent track) can keep
                // isMusicActive true across every YouTube pause and resume.
                if (audio.mode == AudioManager.MODE_NORMAL) Xm6LockService.playbackChanged()
                refresh()
            }
        }, worker)
        audio.registerAudioDeviceCallback(object : AudioDeviceCallback() {
            override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) = refresh()
            override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) = refresh()
        }, worker)
        adapter?.getProfileProxy(context, object : BluetoothProfile.ServiceListener {
            override fun onServiceConnected(type: Int, proxy: BluetoothProfile) {
                worker.post {
                    profile = proxy as? BluetoothLeAudio
                    refresh()
                }
            }
            override fun onServiceDisconnected(type: Int) {
                worker.post {
                    profile = null
                    reset()
                }
            }
        }, BluetoothProfile.LE_AUDIO)
    }

    fun refresh() {
        // Coalesce the burst of ACL, profile and player notifications without starvation.
        if (!worker.hasCallbacks(event)) worker.postDelayed(event, 300)
    }

    fun aclChanged(address: String, connected: Boolean) {
        worker.post { streams.aclChanged(address, connected) }
    }

    private fun reset() {
        streams.reset()
        policy.observe(SystemClock.elapsedRealtime(), emptyList(), false)
        worker.removeCallbacks(inspect)
        closeProbe()
    }

    private fun checkPair() {
        val le = profile ?: return
        val devices = adapter?.bondedDevices?.filter { it.isXm6() }.orEmpty()
        if (devices.size != 2) return reset()
        val pair = devices.map { device ->
            val state = when (le.getConnectionState(device)) {
                BluetoothProfile.STATE_CONNECTED -> true
                BluetoothProfile.STATE_DISCONNECTED -> false
                else -> null
            }
            Bud(device.address, le.getGroupId(device), state)
        }
        fun phoneRoute() = audio.getAudioDevicesForAttributes(media).any { out ->
            out.type == AudioDeviceInfo.TYPE_BLE_HEADSET &&
                pair.any { it.address.equals(out.address, true) }
        }
        val routed = phoneRoute()
        val playing = routed && audio.mode == AudioManager.MODE_NORMAL && audio.isMusicActive
        if (lastPlaying != playing) {
            lastPlaying = playing
            if (audio.mode == AudioManager.MODE_NORMAL) Xm6LockService.playbackChanged()
        }
        val charging = BluetoothBridge.budCharging &&
            pair.any { it.address == BluetoothBridge.getConnectedMac() }
        val summary = "group=${pair.map { it.group }} LE=${pair.map { it.connected }} " +
            "phoneRoute=$routed playing=$playing charging=$charging"
        if (summary != lastSummary) {
            Log.i(TAG, summary)
            lastSummary = summary
        }
        streams.inspect(le, devices, pair, playing, charging) {
            audio.mode == AudioManager.MODE_NORMAL && audio.isMusicActive && phoneRoute()
        }
        val allowProbe = playing && streams.allowLinkProbe && !charging
        val decision = policy.observe(SystemClock.elapsedRealtime(), pair, allowProbe, charging)
        worker.removeCallbacks(inspect)
        decision.checkAfterMs?.let { worker.postDelayed(inspect, it) }
        if (!allowProbe || pair.all { it.connected == true } ||
            pair.all { it.connected == false }) closeProbe()
        val target = devices.singleOrNull { it.address == decision.target } ?: return
        if (!streams.allowTemporaryProbe(target.address, pair) || !phoneRoute() ||
            le.getConnectionState(target) != BluetoothProfile.STATE_DISCONNECTED) return
        connectMissing(target)
    }

    // A temporary, separate GATT client brings up only the missing LE link. Android's
    // bonded LE Audio client can then join it to the stream. Do not subscribe to MDR,
    // write a characteristic, toggle LE Audio or disconnect the working bud.
    private fun connectMissing(target: BluetoothDevice) {
        closeProbe()
        Log.i(TAG, "Requesting missing LE link …${target.address.takeLast(5)}")
        probe = target.connectGatt(context, false, object : BluetoothGattCallback() {
            override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                worker.post {
                    if (probe !== g) return@post
                    Log.i(TAG, "Temporary link status=$status state=$newState")
                    if (status != BluetoothGatt.GATT_SUCCESS ||
                        newState == BluetoothProfile.STATE_DISCONNECTED) closeProbe()
                    refresh()
                }
            }
        }, BluetoothDevice.TRANSPORT_LE)
        worker.postDelayed(timeout, 5500)
    }

    private fun closeProbe() {
        worker.removeCallbacks(timeout)
        val old = probe ?: return
        probe = null
        runCatching { old.close() }.onFailure { Log.w(TAG, "GATT cleanup failed", it) }
    }
}
