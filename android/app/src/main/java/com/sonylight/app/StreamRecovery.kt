package com.sonylight.app

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothLeAudio
import android.bluetooth.BluetoothProfile
import android.companion.CompanionDeviceManager
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioManager
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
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
    private val refresh: () -> Unit,
    private val connectMissing: (BluetoothDevice) -> Unit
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
    private val media = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()
    @Volatile var speakerRoute = false
        private set

    private fun onSpeaker(pair: List<Bud>, charging: Boolean): Boolean {
        val output = audio.getAudioDevicesForAttributes(media).singleOrNull()
        return speakerFallback(pair, output?.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER,
            audio.mode == AudioManager.MODE_NORMAL, charging)
    }
    var busy = false
        private set
    @Volatile var snapshot: StreamHealth? = null
        private set
    @Volatile var knownPair: Pair<String, String>? = null
        private set
    @Volatile var status = "휴대폰 재생 대기 중"
        private set

    fun pairAddresses(): Pair<String, String>? =
        snapshot?.let { it.left to it.right } ?: knownPair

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
    private fun read(pair: List<Bud>): Pair<StreamHealth?, Pair<String, String>?> {
        if (!hasDiagnostics()) return null to null
        val started = SystemClock.elapsedRealtime()
        return runCatching {
            val proc = ProcessBuilder("/system/bin/dumpsys", "-t", "3", "bluetooth_manager")
                .redirectErrorStream(true).start()
            try {
                val result = proc.inputStream.use { stream ->
                    val lines = stream.bufferedReader().lineSequence()
                        .dropWhile { !it.contains("== Active Groups:") }
                        .take(1200)
                        .toList()
                    val buffer = ByteArray(32768)
                    while (stream.read(buffer) >= 0) { /* discard */ }
                    val health = StreamHealth.parse(lines.asSequence(), pair)
                    val sides = health?.let { it.left to it.right }
                        ?: StreamHealth.parsePairSides(lines.asSequence(), pair)
                    health to sides
                }
                if (!proc.waitFor(1, TimeUnit.SECONDS) || proc.exitValue() != 0) null to null else result
            } finally {
                proc.destroy()
            }
        }.onFailure { Log.w(TAG, "Bluetooth diagnostics unavailable: ${it.javaClass.simpleName}") }
            .getOrElse { null to null }.also { (health, sides) ->
                Log.i(TAG, "ASE left=${health?.leftPlaying} right=${health?.rightPlaying} media=${health?.media} pair=${sides != null} ms=${SystemClock.elapsedRealtime()-started}")
            }
    }

    private fun cancelDetection() {
        worker.removeCallbacks(check)
        policy.observe(SystemClock.elapsedRealtime(), null)
        wasPlaying = false
        nextCheck = 0L
    }

    fun reset() {
        speakerRoute = false
        cancelDetection()
        snapshot = null
        knownPair = null
        if (!busy) status = "양쪽 이어버드 연결 대기 중"
        current = emptyList()
        profile = null
        group = -1
    }

    fun inspect(le: BluetoothLeAudio, devices: List<BluetoothDevice>, pair: List<Bud>,
                playing: Boolean, charging: Boolean, stillPlaying: () -> Boolean) {
        if (pair.size != 2 || pair[0].group < 0 || pair.any { it.group != pair[0].group } ||
            pair.none { it.connected == true }
        ) {
            reset()
            return
        }
        if (current.toSet() != devices.toSet() || group != pair[0].group) reset()
        current = devices
        group = pair[0].group
        profile = le
        if (busy) return
        speakerRoute = onSpeaker(pair, charging)
        val now = SystemClock.elapsedRealtime()
        if (pair.any { it.connected != true }) {
            cancelDetection()
            snapshot = null
            if (knownPair == null && hasDiagnostics()) {
                val wait = lastRead + 3000L - now
                if (lastRead != 0L && wait > 0) {
                    worker.postDelayed(check, wait)
                } else {
                    lastRead = now
                    val (_, sides) = read(pair)
                    if (sides != null) knownPair = sides
                }
            }
            val sides = knownPair
            val disconnectedSide = sides?.let { (leftMac, rightMac) ->
                val lUp = pair.firstOrNull { it.address.equals(leftMac, true) }?.connected == true
                val rUp = pair.firstOrNull { it.address.equals(rightMac, true) }?.connected == true
                when {
                    !lUp && rUp -> "왼쪽"
                    lUp && !rUp -> "오른쪽"
                    else -> null
                }
            }
            status = when {
                !hasDiagnostics() -> "진단 권한 필요"
                disconnectedSide != null -> "$disconnectedSide 미연결 · 수동 재연결 가능"
                sides != null -> "한쪽 이어버드 미연결 · 수동 재연결 가능"
                else -> "양쪽 이어버드 연결 대기 중"
            }
            return
        }
        val allowed = playing && !charging && enabled && hasDiagnostics()
        if (!allowed) {
            cancelDetection()
            // Keep manual controls usable after a rapid reconnect, even with auto repair off.
            if (!charging && (snapshot == null || knownPair == null) && hasDiagnostics() && audio.mode == AudioManager.MODE_NORMAL) {
                val wait = lastRead + 3000L - now
                if (lastRead != 0L && wait > 0) {
                    worker.postDelayed(check, wait)
                } else {
                    lastRead = now
                    val (health, sides) = read(pair)
                    if (health != null) snapshot = health
                    if (sides != null) knownPair = sides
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
        val (health, sides) = read(pair)
        val time = SystemClock.elapsedRealtime()
        if (!stillPlaying() || !enabled || BluetoothBridge.budCharging) {
            cancelDetection()
            return
        }
        if (health != null) snapshot = health
        if (sides != null) knownPair = sides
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
        if (target != null && !coolingDown && health?.absentLink == target) {
            val bud = devices.singleOrNull { it.address == target } ?: return
            policy.markAttempted(target)
            prefs.edit().putLong("stream_attempt", time).apply()
            status = "끊어진 이어버드 연결 복구 중"
            Log.i(TAG, "Missing native LE link, requesting only ${target.takeLast(5)}")
            connectMissing(bud)
            nextCheck = time + 6000
            worker.postDelayed(check, 6000)
            return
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
        val device = current.singleOrNull { it.address.equals(address, true) } ?: return false
        if (busy || audio.mode != AudioManager.MODE_NORMAL || BluetoothBridge.budCharging ||
            !supported() || !associated(address) || group < 0 ||
            current.any { le.getGroupId(it) != group }
        ) return false
        if (automatic && (!enabled || !audio.isMusicActive ||
                current.any { le.getConnectionState(it) != BluetoothProfile.STATE_CONNECTED })
        ) return false
        prefs.edit().putLong("stream_attempt", SystemClock.elapsedRealtime()).apply()
        val initialState = runCatching { le.getConnectionState(device) }.getOrNull()
        // When a bud is stuck in DISCONNECTED/CONNECTING (e.g. CONNECTED_AUTOCONNECT_GETTING_READY
        // 0x80 or CONNECTING_BY_USER 0x50), Android's AddToBackgroundConnectCheckGroupConnected
        // immediately re-opens GATT on the same dead ACL if the sibling bud keeps the group active.
        // Drop both buds briefly so the group leaves connected state and flushes the zombie ACL.
        val resetGroup = !automatic && initialState != BluetoothProfile.STATE_CONNECTED &&
            current.all { associated(it.address) }
        val siblings = current.filterNot { it.address.equals(address, true) }
        val targets = if (resetGroup) listOf(device) + siblings else listOf(device)
        if (!resetGroup) {
            val code = request(device, "disconnect")
            Log.i(TAG, "Profile disconnect requested automatic=$automatic bud=${device.address.takeLast(5)} state=$initialState result=$code")
            if (code != 0) {
                status = "재연결 요청 실패 · 수동 재연결 가능"
                return false
            }
            policy.markAttempted(address)
            busy = true
            status = "이어버드 재연결 중"
            cancelDetection()
            val deadline = SystemClock.elapsedRealtime() + 4500
            worker.postDelayed(object : Runnable {
                override fun run() {
                    val state = runCatching { le.getConnectionState(device) }.getOrNull()
                    if (state != BluetoothProfile.STATE_DISCONNECTED && SystemClock.elapsedRealtime() < deadline) {
                        worker.postDelayed(this, 250)
                        return
                    }
                    val result = request(device, "connect")
                    Log.i(TAG, "Profile connect requested bud=${device.address.takeLast(5)} result=$result")
                    status = if (result == 0) "재생 시 양쪽 전송 재확인" else "재연결 실패 · 블루투스 설정 확인"
                    worker.postDelayed({
                        busy = false
                        refresh()
                    }, 2500)
                }
            }, 250)
            return true
        }

        // Full recovery for a bud stuck in DISCONNECTED/CONNECTING (e.g. GATT_DATABASE_OUT_OF_SYNC
        // -> 0x50/0x70/0x80):
        // 1. Call BluetoothGatt.refresh() + discoverServices() to repair Android's on-disk GATT cache.
        // 2. Disconnect both buds, settle, then reconnect both.
        // 3. If the Android native LeAudio client still holds a leaked conn_id, instruct the user
        //    to toggle Bluetooth OFF/ON once (which now succeeds cleanly thanks to the refreshed cache).
        policy.markAttempted(address)
        busy = true
        status = "GATT 캐시 복구 및 재연결 중"
        cancelDetection()
        refreshGattCache(device) { refreshed ->
            Log.i(TAG, "GATT cache refresh bud=${device.address.takeLast(5)} ok=$refreshed")
            for (bud in siblings + device) {
                val code = request(bud, "disconnect")
                Log.i(TAG, "Group reset disconnect bud=${bud.address.takeLast(5)} result=$code")
            }
            val deadline = SystemClock.elapsedRealtime() + 4500
            worker.postDelayed(object : Runnable {
                override fun run() {
                    val allDown = targets.all {
                        runCatching { le.getConnectionState(it) }.getOrNull() == BluetoothProfile.STATE_DISCONNECTED
                    }
                    if (!allDown && SystemClock.elapsedRealtime() < deadline) {
                        worker.postDelayed(this, 250)
                        return
                    }
                    worker.postDelayed({
                        var ok = true
                        for (bud in targets) {
                            val result = request(bud, "connect")
                            Log.i(TAG, "Group reset connect bud=${bud.address.takeLast(5)} result=$result")
                            if (result != 0) ok = false
                        }
                        worker.postDelayed({
                            val stuckAfter = runCatching { le.getConnectionState(device) }.getOrNull() !=
                                BluetoothProfile.STATE_CONNECTED
                            status = when {
                                !ok -> "재연결 실패 · 블루투스 설정 확인"
                                stuckAfter && refreshed -> "GATT 캐시 복구 완료 · 블루투스를 껐다 켜 주세요"
                                stuckAfter -> "재연결 대기 중 · 안 붙으면 블루투스를 껐다 켜 주세요"
                                else -> "재생 시 양쪽 전송 재확인"
                            }
                            busy = false
                            refresh()
                        }, 3500)
                    }, 800)
                }
            }, 250)
        }
        return true
    }

    private fun refreshGattCache(device: BluetoothDevice, done: (Boolean) -> Unit) {
        var finished = false
        var gattRef: BluetoothGatt? = null
        val finish: (Boolean) -> Unit = { ok ->
            if (!finished) {
                finished = true
                runCatching { gattRef?.close() }
                gattRef = null
                done(ok)
            }
        }
        val guard = Runnable { finish(false) }
        worker.postDelayed(guard, 4500)
        gattRef = runCatching {
            device.connectGatt(context, false, object : BluetoothGattCallback() {
                override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                    worker.post {
                        if (finished) return@post
                        if (status == BluetoothGatt.GATT_SUCCESS && newState == BluetoothProfile.STATE_CONNECTED) {
                            val ok = runCatching {
                                BluetoothGatt::class.java.getMethod("refresh").invoke(g) as? Boolean ?: false
                            }.getOrDefault(false)
                            worker.postDelayed({
                                if (!finished && !runCatching { g.discoverServices() }.getOrDefault(false)) {
                                    worker.removeCallbacks(guard)
                                    finish(ok)
                                }
                            }, 400)
                        } else if (newState == BluetoothProfile.STATE_DISCONNECTED) {
                            worker.removeCallbacks(guard)
                            finish(false)
                        }
                    }
                }

                override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
                    worker.post {
                        worker.removeCallbacks(guard)
                        finish(status == BluetoothGatt.GATT_SUCCESS && g.services.isNotEmpty())
                    }
                }
            }, BluetoothDevice.TRANSPORT_LE)
        }.getOrNull()
        if (gattRef == null) {
            worker.removeCallbacks(guard)
            finish(false)
        }
    }
}
