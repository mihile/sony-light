package com.sonylight.app

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothLeAudio
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.companion.CompanionDeviceManager
import android.content.AttributionSource
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioManager
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.IInterface
import android.os.SystemClock
import android.util.Log
import androidx.annotation.RequiresApi
import org.lsposed.hiddenapibypass.HiddenApiBypass
import rikka.shizuku.Shizuku
import rikka.shizuku.ShizukuBinderWrapper
import java.util.concurrent.TimeoutException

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
    private val intervalGuard = IntervalGuard()
    private var nextCheck = 0L
    private var wasPlaying = false
    private var lastRead = 0L
    private var blockedUntil = 0L
    private var lateSide: String? = null
    private var rejoining: String? = null
    private var rejoinConfirmed = false
    private var interruptedSince = 0L
    private var assist: BluetoothGatt? = null
    private val stopAssist = Runnable { closeAssist() }
    private var intervalGatt: BluetoothGatt? = null
    private val stopIntervalGatt = Runnable { closeIntervalGatt() }
    private val pendingIntervalTasks = mutableListOf<Runnable>()
    private var hiddenApiExempted = false
    private var earlyCheck = false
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
    @Volatile var status = AppLocale.tr("휴대폰 재생 대기 중", "Waiting for phone playback", context)
        private set

    fun refreshStatusLanguage() {
        worker.post { refresh() }
    }
    private var unavailableServices: String? = null
    private fun coolingOff() = SystemClock.elapsedRealtime() < blockedUntil
    val allowLinkProbe get() = enabled && !busy && unavailableServices == null && !coolingOff() &&
        rejoining == null && assist == null

    fun pairAddresses(): Pair<String, String>? =
        snapshot?.let { it.left to it.right } ?: knownPair

    var enabled: Boolean
        get() = prefs.getBoolean("stream_recovery", true)
        set(value) {
            prefs.edit().putBoolean("stream_recovery", value).apply()
            worker.post {
                if (!value) cancelIntervalUnlock()
                nextCheck = 0
                refresh()
            }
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

    private val history = LinkHistory(java.io.File(context.noBackupFilesDir, "xm6-links.log"))
    @Volatile private var failedLink: Pair<String, Long>? = null
    @Volatile private var syncFailedLink: Pair<String, Long>? = null
    fun recentFailure(): String? = failedLink?.takeIf { SystemClock.elapsedRealtime() < it.second }?.first
    private fun recentSyncFailure(): String? = syncFailedLink?.takeIf { SystemClock.elapsedRealtime() < it.second }?.first

    // Samsung can keep both Java profiles CONNECTED for the entire radio loss.
    // An ACL broadcast must invalidate the 30 s steady-playback timer too.
    fun aclChanged(address: String, connected: Boolean) {
        if (busy || current.none { it.address.equals(address, true) }) return
        if (!connected) {
            closeIntervalGatt()
        } else if (enabled) {
            intervalGuard.onSingleAcl(address, observedLinks)?.let { scheduleIntervalUnlock(it) }
        }
        if (!wasPlaying) return
        snapshot = null
        closeAssist()
        if (!enabled || !hasDiagnostics() || coolingOff()) return
        val now = SystemClock.elapsedRealtime()
        nextCheck = maxOf(lastRead + 1000, now + 350)
        worker.removeCallbacks(check)
        worker.postDelayed(check, nextCheck - now)
    }

    // A Java-only one-sided dropout is handled separately from StreamPolicy.
    // Recheck at the point of action, since its 4 s timer can beat settledLinks.
    fun allowTemporaryProbe(target: String, pair: List<Bud>): Boolean {
        if (!allowLinkProbe) return false
        val health = if (hasDiagnostics()) read(pair).first else null
        if (!allowTemporaryLink(target, recentFailure(), health)) {
            if (health?.stereo != true) {
                status = AppLocale.tr("LE 오디오 연결 실패 · 시스템 재연결 대기 중", "LE Audio link failed · waiting for system reconnect", context)
                Log.i(TAG, "Skipping temporary link after LE failure")
            }
            return false
        }
        return allowLinkProbe && !BluetoothBridge.budCharging &&
            audio.mode == AudioManager.MODE_NORMAL && audio.isMusicActive
    }

    // The player may already have stopped by the time the controller reports a failed retry.
    private var observedLinks = emptySet<String>()
    private val settledLinks = Runnable {
        val le = profile ?: return@Runnable
        if (busy || group < 0 || current.size != 2 || !hasDiagnostics()) return@Runnable
        runCatching {
            val pair = current.map { Bud(it.address, le.getGroupId(it),
                le.getConnectionState(it) == BluetoothProfile.STATE_CONNECTED) }
            if (pair.all { it.group == group } && pair.any { it.connected == true }) read(pair)
        }.onFailure { Log.w(TAG, "Link history unavailable") }
    }

    /** No raw dump is saved. Parse the active table separately from the event history. */
    private fun read(pair: List<Bud>): Pair<StreamHealth?, Pair<String, String>?> {
        rejoining = null
        rejoinConfirmed = false
        if (!hasDiagnostics() || coolingOff()) return null to null
        val started = SystemClock.elapsedRealtime()
        return runCatching {
            BluetoothDump.read { reader ->
                val lines = reader.lineSequence()
                    .dropWhile { !it.contains("== Active Groups:") }
                    .take(1200)
                    .toList()
                if (lines.isEmpty() && SystemClock.elapsedRealtime() - started >= 3000) throw TimeoutException()
                val health = StreamHealth.parse(lines.asSequence(), pair)
                val sides = health?.let { it.left to it.right }
                    ?: StreamHealth.parsePairSides(lines.asSequence(), pair)
                val mapping = sides ?: knownPair
                if (mapping != null) {
                    runCatching {
                        val failed = history.collect(reader.lineSequence(), mapping, pair.first().group)
                        val expiry = SystemClock.elapsedRealtime() + 30000
                        failedLink = failed?.let { it to expiry }
                        syncFailedLink = history.syncFailed?.let { it to expiry }
                        if (lateSide != history.lateSide) Log.i(TAG, "Late join side=${history.lateSide}")
                        lateSide = history.lateSide
                        if (health == null && sides != null) {
                            rejoining = history.rejoining
                            rejoinConfirmed = rejoining?.let { StreamHealth.rejoiningLink(lines, pair, it) } == true
                        }
                        if (enabled && !busy && observedLinks.size == 2) {
                            intervalGuard.observeDrift(
                                observedLinks,
                                history.latestHarmonicParam,
                                history.latestGmsConnect
                            )?.let { scheduleIntervalUnlock(it) }
                        }
                    }.onFailure { Log.w(TAG, "Link history unavailable: ${it.javaClass.simpleName}") }
                }
                if (SystemClock.elapsedRealtime() - started >= 3500) throw TimeoutException()
                health to sides
            }
        }.onFailure {
            if (it is TimeoutException || SystemClock.elapsedRealtime() - started >= 3000) {
                // A Samsung dumpPerm timeout blocked the phone service for 120 s.
                blockedUntil = started + 125000
                snapshot = null
                Log.w(TAG, "ASE sample deadline")
            } else Log.w(TAG, "Bluetooth diagnostics unavailable: ${it.javaClass.simpleName}")
        }
            .getOrElse {
                rejoining = null
                rejoinConfirmed = false
                null to null
            }.also { (health, sides) ->
                Log.i(TAG, "ASE left=${health?.leftPlaying} right=${health?.rightPlaying} media=${health?.media} pair=${sides != null} ms=${SystemClock.elapsedRealtime()-started}")
            }
    }

    private fun cancelDetection() {
        closeAssist()
        interruptedSince = 0L
        rejoining = null
        rejoinConfirmed = false
        worker.removeCallbacks(check)
        policy.observe(SystemClock.elapsedRealtime(), null)
        policy.endPlayback()
        wasPlaying = false
        nextCheck = 0L
    }

    fun reset() {
        worker.removeCallbacks(settledLinks)
        cancelIntervalUnlock()
        intervalGuard.reset()
        observedLinks = emptySet()
        lateSide = null
        failedLink = null
        syncFailedLink = null
        unavailableServices = null
        speakerRoute = false
        cancelDetection()
        snapshot = null
        knownPair = null
        if (!busy) status = AppLocale.tr("양쪽 이어버드 연결 대기 중", "Waiting for both earbuds to connect", context)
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
        val links = pair.filter { it.connected == true }.map { it.address }.toSet()
        if (observedLinks != links) {
            lateSide = null
            observedLinks = links
            worker.removeCallbacks(settledLinks)
            worker.postDelayed(settledLinks, 8000)
            if (links.size < 2) cancelIntervalUnlock()
            intervalGuard.onLinksChanged(links)?.let { plan ->
                if (enabled) scheduleIntervalUnlock(plan)
            }
        }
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
                    !lUp && rUp -> AppLocale.tr("왼쪽", "Left", context)
                    lUp && !rUp -> AppLocale.tr("오른쪽", "Right", context)
                    else -> null
                }
            }
            status = when {
                unavailableServices != null -> serviceWarning()
                !hasDiagnostics() -> AppLocale.tr("진단 권한 필요", "Diagnostics permission required", context)
                disconnectedSide != null -> if (AppLocale.isKorean(context)) "$disconnectedSide 미연결 · 수동 재연결 가능" else "$disconnectedSide disconnected · manual reconnect available"
                sides != null -> AppLocale.tr("한쪽 이어버드 미연결 · 수동 재연결 가능", "One earbud disconnected · manual reconnect available", context)
                else -> AppLocale.tr("양쪽 이어버드 연결 대기 중", "Waiting for both earbuds to connect", context)
            }
            return
        }
        val allowed = playing && !charging && hasDiagnostics()
        if (!allowed) {
            cancelDetection()
            snapshot = null
            // Keep manual controls usable after a rapid reconnect, even with auto repair off.
            if (!charging && knownPair == null && hasDiagnostics() && audio.mode == AudioManager.MODE_NORMAL) {
                val wait = lastRead + 3000L - now
                if (lastRead != 0L && wait > 0) {
                    worker.postDelayed(check, wait)
                } else {
                    lastRead = now
                    val (_, sides) = read(pair)
                    if (sides != null) knownPair = sides
                }
            }
            status = when {
                unavailableServices != null -> serviceWarning()
                !enabled -> AppLocale.tr("자동 복구 꺼짐", "Auto recovery off", context)
                !hasDiagnostics() -> AppLocale.tr("진단 권한 필요", "Diagnostics permission required", context)
                charging -> AppLocale.tr("충전 중", "Charging", context)
                lateSide != null -> delayedJoinStatus()
                policy.verifying -> AppLocale.tr("재생 시 양쪽 전송 재확인", "Will recheck stereo on playback", context)
                else -> AppLocale.tr("휴대폰 재생 대기 중", "Waiting for phone playback", context)
            }
            return
        }
        if (!wasPlaying) {
            wasPlaying = true
            earlyCheck = true
            status = AppLocale.tr("휴대폰 LE 오디오 전송 확인 중", "Checking phone LE Audio stream", context)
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
        if (!stillPlaying() || BluetoothBridge.budCharging) {
            snapshot = null
            status = AppLocale.tr("휴대폰 재생 대기 중", "Waiting for phone playback", context)
            cancelDetection()
            return
        }
        snapshot = health
        if (sides != null) knownPair = sides
        if (health?.stereo == true) unavailableServices = null
        val interrupted = rejoining
        if (interrupted == null || !enabled) {
            interruptedSince = 0L
            closeAssist()
        } else {
            if (interruptedSince == 0L) {
                interruptedSince = time
                Log.i(TAG, "CIS lost to link timeout side=${if (interrupted == knownPair?.first) "L" else "R"}")
            }
            if (rejoinConfirmed && time - interruptedSince >= 1500L && unavailableServices == null) {
                runCatching { assistRejoin(interrupted) }
                    .onFailure { Log.w(TAG, "Rejoin assist unavailable: ${it.javaClass.simpleName}") }
            }
        }
        val missing = health?.missing
        val target = policy.observe(time, health.takeIf { enabled && interrupted == null })
        val alreadyTried = missing != null && policy.alreadyTried(missing)
        val elapsed = time - prefs.getLong("stream_attempt", -90000L)
        val coolingDown = elapsed in 0L..89999L
        status = when {
            unavailableServices != null -> serviceWarning()
            coolingOff() -> AppLocale.tr("블루투스 응답 지연 · 자동 복구 대기 중", "Bluetooth response delayed · auto recovery paused", context)
            interrupted != null && enabled -> if (interrupted == knownPair?.first)
                AppLocale.tr("왼쪽 무선 연결 끊김 · 오디오 복귀 확인 중", "Left link lost · checking audio recovery", context)
                else AppLocale.tr("오른쪽 무선 연결 끊김 · 오디오 복귀 확인 중", "Right link lost · checking audio recovery", context)
            health == null -> AppLocale.tr("연결 상태 확인 대기 중", "Waiting to verify link state", context)
            health.stereo && lateSide != null -> delayedJoinStatus()
            health.stereo -> AppLocale.tr("휴대폰에서 양쪽 전송 중", "Phone streaming stereo", context)
            health.detachedProfile != null -> if (AppLocale.isKorean(context)) "${health.missingSide} LE 오디오 연결 끊김 · 재연결 필요" else "${health.missingSide} LE Audio detached · reconnect needed"
            health.absentLink != null -> if (AppLocale.isKorean(context)) "${health.missingSide} LE 오디오 자동 연결 대기 중" else "Waiting for ${health.missingSide} LE Audio auto-connect"
            missing == null -> AppLocale.tr("LE 오디오 전송 미확인", "LE Audio stream unconfirmed", context)
            !enabled -> if (AppLocale.isKorean(context)) "${health.missingSide} 전송 없음 · 자동 복구 꺼짐" else "${health.missingSide} not streaming · auto recovery off"
            alreadyTried -> AppLocale.tr("한쪽 소리 끊김 지속 · 수동 재연결 가능", "One-sided dropout persists · manual reconnect available", context)
            !associated(missing) -> AppLocale.tr("한쪽 소리 끊김 감지 · 기기 연동 필요", "One-sided dropout detected · association needed", context)
            coolingDown -> AppLocale.tr("연속 재연결 방지 중", "Preventing repeated reconnects", context)
            else -> AppLocale.tr("한쪽 소리 끊김 확인 중", "Confirming one-sided dropout", context)
        }
        if (target != null && unavailableServices == null && !coolingDown && associated(target) && supported()) {
            if (reconnect(target, true)) return
        }
        // Fast confirmation on a mismatch. Avoid frequent system dumps in steady playback.
        val delay = when {
            coolingOff() -> (blockedUntil - time).coerceIn(1000L, 30000L)
            interrupted != null && enabled -> if (time - interruptedSince < 9000L) 2000L else 4500L
            policy.recheckSetup(health) -> 1500L
            health?.detachedProfile != null || health?.absentLink != null || !enabled || unavailableServices != null -> 30000L
            health?.stereo == true && policy.verifying -> 4000L
            health?.stereo == true && earlyCheck -> 7000L
            missing != null && coolingDown && !alreadyTried -> (90000L - elapsed).coerceIn(1000L, 30000L)
            missing != null && !alreadyTried && target == null -> 2000L
            health?.leftPlaying == true && health.rightPlaying == true -> 30000L
            health == null || alreadyTried -> 30000L
            !health.media -> 20000L
            else -> 30000L
        }
        if (health?.stereo == true) earlyCheck = false
        nextCheck = time + delay
        worker.postDelayed(check, delay)
    }

    private fun closeAssist() {
        worker.removeCallbacks(stopAssist)
        val old = assist ?: return
        assist = null
        runCatching { old.close() }
    }

    private fun closeIntervalGatt() {
        worker.removeCallbacks(stopIntervalGatt)
        val old = intervalGatt ?: return
        intervalGatt = null
        runCatching { old.close() }
    }

    private fun cancelIntervalUnlock() {
        for (task in pendingIntervalTasks) worker.removeCallbacks(task)
        pendingIntervalTasks.clear()
        closeIntervalGatt()
    }

    private fun scheduleIntervalUnlock(plan: IntervalGuard.Plan) {
        if (plan.reason == "connect") {
            for (task in pendingIntervalTasks) worker.removeCallbacks(task)
            pendingIntervalTasks.clear()
        }
        val spacingMs = 1900L
        plan.targets.forEachIndexed { idx, address ->
            lateinit var task: Runnable
            task = Runnable {
                pendingIntervalTasks.remove(task)
                requestBalancedPreventive(address, plan.reason)
                if (idx == plan.targets.lastIndex && plan.reason == "connect") {
                    intervalGuard.nextFollowUp(observedLinks)?.let { followUp ->
                        if (enabled) scheduleIntervalUnlock(followUp)
                    }
                }
            }
            pendingIntervalTasks.add(task)
            worker.postDelayed(task, plan.delayMs + idx * spacingMs)
        }
    }

    private fun ensureBluetoothHiddenApi() {
        if (!hiddenApiExempted && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            hiddenApiExempted = true
            runCatching { HiddenApiBypass.addHiddenApiExemptions("Landroid/bluetooth/") }
                .onFailure { Log.w(TAG, "HiddenApiBypass failed: ${it.message}") }
        }
    }

    /**
     * Request exact 50 ms (40 * 1.25 ms), latency=0, supervision=5000 ms on an
     * already-live ACL. Avoids Samsung's CONNECTION_PRIORITY_BALANCED preset
     * (30-50 ms, latency=5) which lets the controller pick 30 ms / 45 ms harmonics
     * of Windows' 15 ms CIS interval and adds 5-event peripheral latency.
     */
    private fun requestExactInterval50ms(g: BluetoothGatt, address: String, reason: String): Boolean {
        ensureBluetoothHiddenApi()
        val intType = Int::class.javaPrimitiveType
        // 1. Direct hidden API call (works on builds requiring only BLUETOOTH_CONNECT).
        val direct = runCatching {
            val m = BluetoothGatt::class.java.getDeclaredMethod(
                "requestLeConnectionUpdate",
                intType, intType, intType, intType, intType, intType
            ).apply { isAccessible = true }
            m.invoke(g, 40, 40, 0, 500, 0, 0) as? Boolean ?: false
        }
        if (direct.getOrDefault(false)) {
            intervalGuard.markEnforced(history.formatStamp())
            Log.i(TAG, "Exact 50ms request via=direct reason=$reason bud=${address.takeLast(5)} sent=true")
            return true
        }
        val directErr = direct.exceptionOrNull()?.let { it.cause ?: it }
        Log.i(TAG, "Exact 50ms direct unavailable reason=$reason bud=${address.takeLast(5)} err=${directErr?.javaClass?.simpleName}:${directErr?.message}")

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
                9 -> arrayOf(clientIf, address, 40, 40, 0, 500, 0, 0, attr)
                8 -> arrayOf(clientIf, address, 40, 40, 0, 500, 0, 0)
                else -> error("unexpected leConnectionUpdate arity=${params.size}")
            }
            method.invoke(privSvc, *args)
            true
        }
        if (viaShizuku.getOrDefault(false)) {
            intervalGuard.markEnforced(history.formatStamp())
            Log.i(TAG, "Exact 50ms request via=shizuku reason=$reason bud=${address.takeLast(5)} sent=true")
            return true
        }
        val shizukuErr = viaShizuku.exceptionOrNull()?.let { it.cause ?: it }
        Log.w(TAG, "Exact 50ms shizuku failed reason=$reason bud=${address.takeLast(5)} err=${shizukuErr?.javaClass?.simpleName}:${shizukuErr?.message}")
        return false
    }

    // Attach briefly to an already-live ACL and request exact 50 ms (latency=0)
    // to break harmonic phase-lock with Windows' 15 ms CIS (30 = 2x15, 45 = 3x15)
    // and clear GMS's latency=5 override. Never discover services, refresh cache,
    // disconnect, or page an offline bud.
    private fun requestBalancedPreventive(address: String, reason: String) {
        val now = SystemClock.elapsedRealtime()
        if (assist != null || audio.mode != AudioManager.MODE_NORMAL ||
            !intervalGuard.shouldSend(
                address, now, enabled, busy, BluetoothBridge.budCharging,
                rejoining != null, unavailableServices, recentSyncFailure(), reason
            )) return
        val device = current.singleOrNull { it.address.equals(address, true) } ?: return
        val manager = context.getSystemService(BluetoothManager::class.java)
        if (manager.getConnectionState(device, BluetoothProfile.GATT) != BluetoothProfile.STATE_CONNECTED) return
        closeIntervalGatt()
        intervalGuard.markSent(address, now)
        val callback = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                worker.post {
                    if (intervalGatt !== g) return@post
                    if (status != BluetoothGatt.GATT_SUCCESS || newState != BluetoothProfile.STATE_CONNECTED ||
                        !enabled || busy || BluetoothBridge.budCharging ||
                        (rejoining != null && reason != "acl") ||
                        unavailableServices != null || audio.mode != AudioManager.MODE_NORMAL) {
                        closeIntervalGatt()
                        return@post
                    }
                    val sent = requestExactInterval50ms(g, address, reason)
                    worker.removeCallbacks(stopIntervalGatt)
                    if (sent) worker.postDelayed(stopIntervalGatt, 1500) else closeIntervalGatt()
                }
            }
        }
        intervalGatt = runCatching {
            device.connectGatt(context, true, callback, BluetoothDevice.TRANSPORT_LE)
        }.getOrNull()
        if (intervalGatt != null) worker.postDelayed(stopIntervalGatt, 3000)
    }

    // Attach only to an already encrypted, returning ACL. Never disconnect the
    // working ear, discover services, refresh the cache or send a media command.
    private fun assistRejoin(address: String) {
        cancelIntervalUnlock()
        val now = SystemClock.elapsedRealtime()
        if (assist != null || now - prefs.getLong("stream_rejoin", -90000L) in 0L..89999L ||
            BluetoothBridge.budCharging || busy) return
        val device = current.singleOrNull { it.address == address } ?: return
        val manager = context.getSystemService(BluetoothManager::class.java)
        if (manager.getConnectionState(device, BluetoothProfile.GATT) != BluetoothProfile.STATE_CONNECTED) return
        prefs.edit().putLong("stream_rejoin", now).apply()
        val callback = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                worker.post {
                    if (assist !== g) return@post
                    if (status != BluetoothGatt.GATT_SUCCESS || newState != BluetoothProfile.STATE_CONNECTED ||
                        !enabled || busy || BluetoothBridge.budCharging || rejoining != address ||
                        !rejoinConfirmed || SystemClock.elapsedRealtime() - now > 1500 ||
                        !audio.isMusicActive || audio.mode != AudioManager.MODE_NORMAL ||
                        audio.getAudioDevicesForAttributes(media).none { out ->
                            out.type == AudioDeviceInfo.TYPE_BLE_HEADSET &&
                                current.any { it.address.equals(out.address, true) }
                        }) {
                        closeAssist()
                        return@post
                    }
                    val sent = requestExactInterval50ms(g, address, "rejoin")
                    Log.i(TAG, "Rejoin balanced request sent=$sent")
                    if (!sent) closeAssist()
                }
            }
        }
        assist = runCatching {
            device.connectGatt(context, true, callback, BluetoothDevice.TRANSPORT_LE)
        }.getOrNull()
        if (assist != null) worker.postDelayed(stopAssist, 3500)
    }

    fun manual(address: String, done: (Boolean) -> Unit) {
        worker.post { done(runCatching { reconnect(address, false) }.getOrDefault(false)) }
    }

    private fun delayedJoinStatus(): String {
        val side = if (lateSide == "L") AppLocale.tr("왼쪽", "Left", context) else AppLocale.tr("오른쪽", "Right", context)
        return if (AppLocale.isKorean(context)) "$side 연결 지연 이력 · 한쪽만 들리면 양쪽 재연결"
        else "$side joined late · reconnect both if one side is silent"
    }

    fun manualPair(command: String, done: (String) -> Unit) {
        val submitted = SystemClock.elapsedRealtime()
        worker.post {
            val result = runCatching {
                val sides = pairAddresses()
                when {
                    audio.isMusicActive -> "ERR:" + AppLocale.tr("먼저 휴대폰 재생을 멈춰 주세요.", "Pause phone playback first.", context)
                    !confirmedPair(command, sides, current.map { it.address }) ||
                        SystemClock.elapsedRealtime() - submitted > 4000 ->
                        "ERR:" + AppLocale.tr("양쪽 연결 상태를 다시 확인해 주세요.", "Please recheck both earbuds' connection.", context)
                    reconnect(checkNotNull(sides).first, automatic = false, both = true) ->
                        "OK:" + AppLocale.tr("휴대폰에서 양쪽 재연결을 요청했습니다.", "Requested phone to reconnect both earbuds.", context)
                    else -> "ERR:" + AppLocale.tr("통화, 충전 및 양쪽 기기 연동 상태를 확인하세요.", "Check call state, charging, and both associations.", context)
                }
            }.getOrDefault("ERR:" + AppLocale.tr("양쪽 재연결을 요청하지 못했습니다.", "Could not request pair reconnection.", context))
            done(result)
        }
    }

    private fun serviceWarning(): String {
        val side = if (unavailableServices == knownPair?.first) AppLocale.tr("왼쪽", "Left", context) else AppLocale.tr("오른쪽", "Right", context)
        return if (AppLocale.isKorean(context)) "$side LE 오디오 서비스 없음 · 양쪽을 케이스에 넣고 10초 뒤 다시 착용하세요"
        else "$side missing LE Audio service · place both buds in case for 10s, then wear again"
    }

    private fun reconnect(address: String, automatic: Boolean, both: Boolean = false): Boolean {
        val le = profile ?: return false
        val device = current.singleOrNull { it.address.equals(address, true) } ?: return false
        if (busy || audio.mode != AudioManager.MODE_NORMAL || BluetoothBridge.budCharging ||
            !supported() || !associated(address) || group < 0 ||
            current.any { le.getGroupId(it) != group }
        ) return false
        if (automatic && (!enabled || !audio.isMusicActive ||
                current.any { le.getConnectionState(it) != BluetoothProfile.STATE_CONNECTED })
        ) return false
        // Explicit pair recovery is for a silent channel despite two connected profiles.
        // Leave detached profiles on the existing service discovery path.
        if (both && (automatic || unavailableServices != null || audio.isMusicActive ||
                current.size != 2 || current.any { !associated(it.address) ||
                    le.getConnectionState(it) != BluetoothProfile.STATE_CONNECTED })
        ) return false
        prefs.edit().putLong("stream_attempt", SystemClock.elapsedRealtime()).apply()
        val initialState = runCatching { le.getConnectionState(device) }.getOrNull()
        // When a bud is stuck in DISCONNECTED/CONNECTING (e.g. CONNECTED_AUTOCONNECT_GETTING_READY
        // 0x80 or CONNECTING_BY_USER 0x50), Android's AddToBackgroundConnectCheckGroupConnected
        // immediately re-opens GATT on the same dead ACL if the sibling bud keeps the group active.
        // Drop both buds briefly so the group leaves connected state and flushes the zombie ACL.
        val resetGroup = both || (!automatic &&
            (initialState != BluetoothProfile.STATE_CONNECTED || snapshot?.detachedProfile == address ||
                snapshot?.absentLink == address) &&
            current.all { associated(it.address) })
        val siblings = current.filterNot { it.address.equals(address, true) }
        val targets = if (resetGroup) listOf(device) + siblings else listOf(device)
        if (!resetGroup) {
            val code = request(device, "disconnect")
            Log.i(TAG, "Profile disconnect requested automatic=$automatic bud=${device.address.takeLast(5)} state=$initialState result=$code")
            if (code != 0) {
                status = AppLocale.tr("재연결 요청 실패 · 수동 재연결 가능", "Reconnect request failed · manual reconnect available", context)
                return false
            }
            policy.markAttempted(address)
            busy = true
            status = AppLocale.tr("이어버드 재연결 중", "Reconnecting earbud", context)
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
                    status = if (result == 0) AppLocale.tr("재생 시 양쪽 전송 재확인", "Will recheck stereo on playback", context)
                    else AppLocale.tr("재연결 실패 · 블루투스 설정 확인", "Reconnect failed · check Bluetooth settings", context)
                    worker.postDelayed({
                        busy = false
                        refresh()
                    }, 2500)
                }
            }, 250)
            return true
        }

        // Manual group recovery for a bud stuck in DISCONNECTED/CONNECTING (e.g. GATT_DATABASE_OUT_OF_SYNC
        // -> 0x50/0x70/0x80):
        // Rediscovery can still return a control-only database. Never infer
        // that either audio stream recovered from a GATT or Java result.
        policy.markAttempted(address)
        cancelIntervalUnlock()
        busy = true
        snapshot = null
        status = if (both) AppLocale.tr("휴대폰 양쪽 재연결 중", "Reconnecting both earbuds on phone", context)
        else AppLocale.tr("LE 오디오 서비스 확인 및 양쪽 재연결 중", "Checking LE Audio services and reconnecting both", context)
        cancelDetection()
        fun resumeGroup(available: Boolean?): Boolean {
            if (current.toSet() != targets.toSet() || le !== profile ||
                audio.mode != AudioManager.MODE_NORMAL || BluetoothBridge.budCharging ||
                (both && audio.isMusicActive)) {
                busy = false
                refresh()
                return false
            }
            if (available == false) {
                // An otherwise valid discovery without ASCS/PACS cannot carry
                // audio. Resetting the working ear only interrupts playback.
                unavailableServices = address
                status = serviceWarning()
                busy = false
                refresh()
                return false
            }
            unavailableServices = null
            var accepted = false
            for (bud in siblings + device) {
                val code = request(bud, "disconnect")
                if (code == 0) accepted = true
                Log.i(TAG, "Group reset disconnect bud=${bud.address.takeLast(5)} result=$code")
            }
            if (both && !accepted) {
                busy = false
                status = AppLocale.tr("양쪽 재연결 요청 실패", "Pair reconnect request failed", context)
                refresh()
                return false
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
                            val stuckAfter = targets.any {
                                runCatching { le.getConnectionState(it) }.getOrNull() != BluetoothProfile.STATE_CONNECTED
                            }
                            status = when {
                                !ok -> AppLocale.tr("재연결 실패 · 블루투스 설정 확인", "Reconnect failed · check Bluetooth settings", context)
                                stuckAfter -> AppLocale.tr("양쪽 LE 오디오 연결 미확인", "Both LE Audio links unconfirmed", context)
                                else -> AppLocale.tr("재생 시 양쪽 전송 재확인", "Will recheck stereo on playback", context)
                            }
                            busy = false
                            refresh()
                        }, 3500)
                    }, 800)
                }
            }, 250)
            return true
        }
        // Keep the existing service database. Only a detached profile needs a GATT probe.
        if (both) return resumeGroup(null)
        refreshGattCache(device) { available ->
            Log.i(TAG, "GATT mandatory services available=$available")
            resumeGroup(available)
        }
        return true
    }

    private fun refreshGattCache(device: BluetoothDevice, done: (Boolean?) -> Unit) {
        var finished = false
        var gattRef: BluetoothGatt? = null
        val finish: (Boolean?) -> Unit = { ok ->
            if (!finished) {
                finished = true
                runCatching { gattRef?.close() }
                gattRef = null
                done(ok)
            }
        }
        val guard = Runnable { finish(null) }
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
                            Log.i(TAG, "GATT refresh accepted=$ok")
                            worker.postDelayed({
                                if (!finished && !runCatching { g.discoverServices() }.getOrDefault(false)) {
                                    worker.removeCallbacks(guard)
                                    finish(null)
                                }
                            }, 400)
                        } else if (newState == BluetoothProfile.STATE_DISCONNECTED) {
                            worker.removeCallbacks(guard)
                            finish(null)
                        }
                    }
                }

                override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
                    worker.post {
                        worker.removeCallbacks(guard)
                        if (finished) return@post
                        val services = g.services.map { it.uuid }.toSet()
                        finish(if (status == BluetoothGatt.GATT_SUCCESS && services.isNotEmpty())
                            hasLeAudioServices(services) else null)
                    }
                }
            }, BluetoothDevice.TRANSPORT_LE)
        }.getOrNull()
        if (gattRef == null) {
            worker.removeCallbacks(guard)
            finish(null)
        }
    }
}
