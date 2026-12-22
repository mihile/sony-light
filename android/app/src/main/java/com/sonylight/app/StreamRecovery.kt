package com.sonylight.app

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothLeAudio
import android.bluetooth.BluetoothProfile
import android.companion.CompanionDeviceManager
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.SystemClock
import android.util.Log
import androidx.annotation.RequiresApi
import java.util.concurrent.TimeUnit

private const val TAG = "SonyLightStream"

@RequiresApi(33)
@SuppressLint("MissingPermission")
internal class StreamRecovery(
    private val context: Context,
    private val worker: Handler,
    private val audio: AudioManager,
    private val refresh: () -> Unit
) {
    private val prefs = context.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
    private val policy = StreamPolicy()
    private var nextCheck = 0L
    private var wasPlaying = false
    private var lastRead = 0L
    private val check = Runnable { refresh() }
    private var current: List<BluetoothDevice> = emptyList()
    private var profile: BluetoothLeAudio? = null
    private var group = -1
    var busy = false
        private set
    @Volatile var snapshot: StreamHealth? = null
        private set
    @Volatile var status = "휴대폰 재생 대기 중"
        private set

    var enabled: Boolean
        get() = prefs.getBoolean("stream_recovery", true)
        set(value) {
            prefs.edit().putBoolean("stream_recovery", value).apply()
            worker.post { nextCheck = 0; refresh() }
        }

    fun hasDiagnostics() = context.checkSelfPermission(Manifest.permission.DUMP) ==
        PackageManager.PERMISSION_GRANTED

    fun associated(address: String) = runCatching {
        context.getSystemService(CompanionDeviceManager::class.java)?.myAssociations.orEmpty()
            .any { it.deviceMacAddress?.toString().equals(address, true) }
    }.getOrDefault(false)

    // Build against SDK 35, invoke only the public API 37 methods on Android 17+.
    fun supported() = Build.VERSION.SDK_INT >= 37 && runCatching {
        BluetoothDevice::class.java.getMethod("connect")
        BluetoothDevice::class.java.getMethod("disconnect")
    }.isSuccess

    private fun request(device: BluetoothDevice, method: String) = runCatching {
        BluetoothDevice::class.java.getMethod(method).invoke(device) as Int
    }.getOrElse {
        Log.w(TAG, "$method failed: ${it.cause?.javaClass?.simpleName ?: it.javaClass.simpleName}")
        -1
    }

    /** No dump is saved or logged. Use only current LE Audio rows and drain the rest as bytes. */
    private fun read(pair: List<Bud>): StreamHealth? {
        if (!hasDiagnostics()) return null
        val started = SystemClock.elapsedRealtime()
        return runCatching {
            val proc = ProcessBuilder("/system/bin/dumpsys", "-t", "3", "bluetooth_manager")
                .redirectErrorStream(true).start()
            try {
                val result = proc.inputStream.use { stream ->
                    val parsed = StreamHealth.parse(stream.bufferedReader().lineSequence(), pair)
                    val buffer = ByteArray(32768)
                    while (stream.read(buffer) >= 0) { /* discard */ }
                    parsed
                }
                if (!proc.waitFor(1, TimeUnit.SECONDS) || proc.exitValue() != 0) null else result
            } finally {
                proc.destroy()
            }
        }.onFailure { Log.w(TAG, "Bluetooth diagnostics unavailable: ${it.javaClass.simpleName}") }
            .getOrNull().also {
                Log.i(TAG, "ASE left=${it?.leftPlaying} right=${it?.rightPlaying} media=${it?.media} ms=${SystemClock.elapsedRealtime()-started}")
            }
    }

    private fun cancelDetection() {
        worker.removeCallbacks(check)
        policy.observe(SystemClock.elapsedRealtime(), null)
        wasPlaying = false
        nextCheck = 0L
    }

    fun reset() {
        cancelDetection()
        snapshot = null
        if (!busy) status = "양쪽 이어버드 연결 대기 중"
        current = emptyList()
        profile = null
        group = -1
    }

    fun inspect(le: BluetoothLeAudio, devices: List<BluetoothDevice>, pair: List<Bud>,
                playing: Boolean, charging: Boolean, stillPlaying: () -> Boolean) {
        if (pair.size != 2 || pair[0].group < 0 || pair.any { it.group != pair[0].group || it.connected != true }) {
            reset()
            return
        }
        if (current.toSet() != devices.toSet() || group != pair[0].group) reset()
        current = devices
        group = pair[0].group
        profile = le
        if (busy) return
        val now = SystemClock.elapsedRealtime()
        val allowed = playing && !charging && enabled && hasDiagnostics()
        if (!allowed) {
            cancelDetection()
            // Keep manual controls usable after a rapid reconnect, even with auto repair off.
            if (!charging && snapshot == null && hasDiagnostics() && audio.mode == AudioManager.MODE_NORMAL) {
                val wait = lastRead + 3000L - now
                if (lastRead != 0L && wait > 0) {
                    worker.postDelayed(check, wait)
                } else {
                    lastRead = now
                    snapshot = read(pair)
                }
            }
            status = when {
                !enabled -> "자동 복구 꺼짐"
                !hasDiagnostics() -> "진단 권한 필요"
                charging -> "충전 중"
                policy.verifying -> "재생 시 양쪽 전송 재확인"
                else -> "휴대폰 재생 대기 중"
            }
            return
        }
        if (!wasPlaying) {
            wasPlaying = true
            nextCheck = now + 900
        }
        if (now < nextCheck) {
            if (!worker.hasCallbacks(check)) worker.postDelayed(check, nextCheck - now)
            return
        }
        worker.removeCallbacks(check)
        lastRead = now
        val health = read(pair)
        val time = SystemClock.elapsedRealtime()
        if (!stillPlaying() || !enabled || BluetoothBridge.budCharging) {
            cancelDetection()
            return
        }
        if (health != null) snapshot = health
        val missing = health?.missing
        val verifying = policy.verifying
        val target = policy.observe(time, health)
        val alreadyTried = missing != null && policy.alreadyTried(missing)
        val elapsed = time - prefs.getLong("stream_attempt", -90000L)
        val coolingDown = elapsed in 0L..89999L
        status = when {
            health == null -> "연결 상태 확인 대기 중"
            health.stereo -> if (verifying) "양쪽 연결 복구 완료" else "양쪽 연결 정상"
            missing == null -> "휴대폰 재생 대기 중"
            alreadyTried -> "한쪽 소리 끊김 지속 · 수동 재연결 가능"
            !associated(missing) -> "한쪽 소리 끊김 감지 · 기기 연동 필요"
            coolingDown -> "연속 재연결 방지 중"
            else -> "한쪽 소리 끊김 확인 중"
        }
        if (target != null && !coolingDown && associated(target) && supported()) {
            if (reconnect(target, true)) return
        }
        // Fast confirmation on a mismatch. Avoid frequent system dumps in steady playback.
        val delay = when {
            health?.stereo == true && policy.verifying -> 4000L
            missing != null && coolingDown && !alreadyTried -> (90000L - elapsed).coerceIn(1000L, 30000L)
            missing != null && !alreadyTried && target == null -> 2000L
            health?.leftPlaying == true && health.rightPlaying == true -> 30000L
            health == null || alreadyTried -> 30000L
            !health.media -> 20000L
            else -> 30000L
        }
        nextCheck = time + delay
        worker.postDelayed(check, delay)
    }

    fun manual(address: String, done: (Boolean) -> Unit) {
        worker.post { done(runCatching { reconnect(address, false) }.getOrDefault(false)) }
    }

    private fun reconnect(address: String, automatic: Boolean): Boolean {
        val le = profile ?: return false
        val device = current.singleOrNull { it.address == address } ?: return false
        if (busy || audio.mode != AudioManager.MODE_NORMAL || BluetoothBridge.budCharging ||
            !supported() || !associated(address) || group < 0 ||
            current.any { le.getGroupId(it) != group || le.getConnectionState(it) != BluetoothProfile.STATE_CONNECTED }
        ) return false
        if (automatic && (!enabled || !audio.isMusicActive)) return false
        prefs.edit().putLong("stream_attempt", SystemClock.elapsedRealtime()).apply()
        val code = request(device, "disconnect")
        Log.i(TAG, "Profile disconnect requested automatic=$automatic result=$code")
        if (code != 0) {
            status = "재연결 요청 실패 · 수동 재연결 가능"
            return false
        }
        policy.markAttempted(address)
        busy = true
        status = "이어버드 재연결 중"
        cancelDetection()
        // Once disconnected, finish reconnecting even when playback pauses on route loss.
        val deadline = SystemClock.elapsedRealtime() + 4500
        worker.postDelayed(object : Runnable {
            override fun run() {
                val state = runCatching { le.getConnectionState(device) }.getOrNull()
                if (state != BluetoothProfile.STATE_DISCONNECTED && SystemClock.elapsedRealtime() < deadline) {
                    worker.postDelayed(this, 250)
                    return
                }
                val result = request(device, "connect")
                Log.i(TAG, "Profile connect requested result=$result")
                status = if (result == 0) "재생 시 양쪽 전송 재확인" else "재연결 실패 · 블루투스 설정 확인"
                worker.postDelayed({
                    busy = false
                    refresh()
                }, 2500)
            }
        }, 250)
        return true
    }
}
