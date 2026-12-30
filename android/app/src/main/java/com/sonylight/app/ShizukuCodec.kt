package com.sonylight.app

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothLeAudio
import android.bluetooth.BluetoothLeAudioCodecConfig
import android.bluetooth.BluetoothLeAudioCodecStatus
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.content.AttributionSource
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.IBinder
import android.os.IInterface
import android.os.SystemClock
import android.util.Log
import androidx.annotation.RequiresApi
import org.lsposed.hiddenapibypass.HiddenApiBypass
import rikka.shizuku.Shizuku
import rikka.shizuku.ShizukuBinderWrapper
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * Optional Shizuku integration for applying WF-1000XM4's low-latency
 * 48 kHz / 7.5 ms / 90 B (192 kbps stereo) LC3 codec preference via
 * IBluetoothLeAudio.setCodecConfigPreference (which requires BLUETOOTH_PRIVILEGED).
 */
internal object ShizukuCodec {
    private const val TAG = "SonyLightShizuku"
    private const val SHIZUKU_PKG = "moe.shizuku.privileged.api"
    private const val PREFS_NAME = "sony_light_prefs"
    private const val KEY_SHIZUKU_ENABLED = "shizuku_enabled"
    private const val KEY_XM4_75MS_ENABLED = "xm4_le_75ms_enabled"
    private const val REQUEST_CODE_PERMISSION = 4705

    internal data class Snapshot(
        val supported: Boolean = false,
        val userEnabled: Boolean = false,
        val installed: Boolean = false,
        val binderAlive: Boolean = false,
        val permissionGranted: Boolean = false,
        val xm4Codec75ms: Boolean = false,
        val xm4Live75ms: Boolean = false
    ) {
        val isReady: Boolean
            get() = supported && userEnabled && binderAlive && permissionGranted

        fun canWriteCodec(enable75ms: Boolean, keeperRunning: Boolean): Boolean =
            isReady && (!enable75ms || keeperRunning)

        fun encode(): String = listOf(
            supported,
            userEnabled,
            installed,
            binderAlive,
            permissionGranted,
            xm4Codec75ms,
            xm4Live75ms
        ).joinToString("|") { if (it) "1" else "0" }
    }

    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "SonyShizuku").apply { isDaemon = true }
    }
    private val listenersRegistered = AtomicBoolean(false)
    private val bypassApplied = AtomicBoolean(false)
    @Volatile private var appCtx: Context? = null
    @Volatile private var live75msCached: Boolean = false
    @Volatile private var onChangedCallback: (() -> Unit)? = null

    private val binderReceivedListener = Shizuku.OnBinderReceivedListener {
        Log.i(TAG, "Shizuku binder received")
        val ctx = appCtx
        if (ctx != null) refreshLiveCodecAsync(ctx)
        notifyChanged()
    }

    private val binderDeadListener = Shizuku.OnBinderDeadListener {
        Log.i(TAG, "Shizuku binder dead")
        live75msCached = false
        notifyChanged()
    }

    private val permissionResultListener =
        Shizuku.OnRequestPermissionResultListener { requestCode, grantResult ->
            if (requestCode != REQUEST_CODE_PERMISSION) return@OnRequestPermissionResultListener
            val granted = grantResult == PackageManager.PERMISSION_GRANTED
            Log.i(TAG, "Shizuku permission result: granted=$granted")
            val ctx = appCtx
            if (granted && ctx != null) {
                refreshLiveCodecAsync(ctx, applySavedIfNeeded = true)
            }
            notifyChanged()
        }

    fun init(context: Context, onChanged: () -> Unit = {}) {
        appCtx = context.applicationContext
        onChangedCallback = onChanged
        if (Build.VERSION.SDK_INT < 33) return
        if (listenersRegistered.compareAndSet(false, true)) {
            runCatching {
                Shizuku.addBinderReceivedListenerSticky(binderReceivedListener)
                Shizuku.addBinderDeadListener(binderDeadListener)
                Shizuku.addRequestPermissionResultListener(permissionResultListener)
            }.onFailure {
                Log.w(TAG, "Failed to register Shizuku listeners: ${it.message}")
            }
        }
        refreshLiveCodecAsync(context.applicationContext)
    }

    private fun notifyChanged() {
        onChangedCallback?.invoke()
    }

    internal fun isSupportedSdk(sdkInt: Int = Build.VERSION.SDK_INT): Boolean = sdkInt >= 33

    fun isUserEnabled(context: Context): Boolean = runCatching {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_SHIZUKU_ENABLED, false)
    }.getOrDefault(false)

    private fun saveUserEnabled(context: Context, enabled: Boolean) {
        runCatching {
            context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(KEY_SHIZUKU_ENABLED, enabled)
                .commit()
        }
    }

    fun is75msPreferred(context: Context): Boolean = runCatching {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_XM4_75MS_ENABLED, false)
    }.getOrDefault(false)

    private fun save75msPreferred(context: Context, enabled: Boolean) {
        runCatching {
            context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(KEY_XM4_75MS_ENABLED, enabled)
                .commit()
        }
        // The notification runs in a different process and cannot rely on cached preferences.
        if (Xm4LowLatency.isKeeperProcessRunning(context)) {
            Xm4LowLatency.startKeeperService(context, pendingConnect = false)
        }
    }

    private fun isShizukuInstalled(context: Context): Boolean = runCatching {
        if (Build.VERSION.SDK_INT >= 33) {
            context.packageManager.getPackageInfo(
                SHIZUKU_PKG,
                PackageManager.PackageInfoFlags.of(0)
            )
        } else {
            @Suppress("DEPRECATION")
            context.packageManager.getPackageInfo(SHIZUKU_PKG, 0)
        }
        true
    }.getOrDefault(false)

    private fun queryBinderAndPermission(): Pair<Boolean, Boolean> {
        val alive = runCatching { Shizuku.pingBinder() }.getOrDefault(false)
        if (!alive) return false to false
        if (runCatching { Shizuku.isPreV11() }.getOrDefault(true)) return true to false
        val granted = runCatching {
            Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
        }.getOrDefault(false)
        return true to granted
    }

    fun snapshot(context: Context): Snapshot {
        if (!isSupportedSdk()) return Snapshot(supported = false)
        val userEnabled = isUserEnabled(context)
        val (alive, granted) = queryBinderAndPermission()
        val installed = alive || isShizukuInstalled(context)
        val live75 = userEnabled && alive && granted && live75msCached
        val pref75 = is75msPreferred(context) || live75
        return Snapshot(
            supported = true,
            userEnabled = userEnabled,
            installed = installed,
            binderAlive = alive,
            permissionGranted = granted,
            xm4Codec75ms = pref75,
            xm4Live75ms = live75
        )
    }

    fun stateString(context: Context): String = snapshot(context).encode()

    fun setUserEnabled(context: Context, enabled: Boolean): String {
        val app = context.applicationContext
        saveUserEnabled(app, enabled)
        if (!enabled) {
            live75msCached = false
            notifyChanged()
            return "OK:" + AppLocale.tr("Shizuku 연동을 껐습니다.", "Shizuku integration disabled.", app)
        }
        val (alive, granted) = queryBinderAndPermission()
        if (!alive) {
            notifyChanged()
            return if (isShizukuInstalled(app)) {
                "ERR:" + AppLocale.tr("Shizuku 서비스가 실행 중이지 않습니다. Shizuku 앱에서 시작해 주세요.", "Shizuku service is not running. Start it in the Shizuku app.", app)
            } else {
                "ERR:" + AppLocale.tr("Shizuku 앱이 설치되어 있지 않습니다.", "Shizuku app is not installed.", app)
            }
        }
        if (!granted) {
            val requested = requestPermissionInternal()
            notifyChanged()
            return if (requested) "OK:" + AppLocale.tr("Shizuku 권한 승인 창을 요청했습니다.", "Requested Shizuku permission prompt.", app)
            else "ERR:" + AppLocale.tr("Shizuku 앱에서 직접 Sony Light 권한을 허용해 주세요.", "Allow Sony Light in the Shizuku app manually.", app)
        }
        refreshLiveCodecAsync(app, applySavedIfNeeded = true)
        notifyChanged()
        return "OK:" + AppLocale.tr("Shizuku 연동이 활성화되었습니다.", "Shizuku integration enabled.", app)
    }

    fun requestPermission(context: Context): String {
        val app = context.applicationContext
        if (!isUserEnabled(app)) return "ERR:" + AppLocale.tr("설정에서 Shizuku 사용을 먼저 켜 주세요.", "Enable 'Use Shizuku' in Settings first.", app)
        val (alive, granted) = queryBinderAndPermission()
        if (!alive) {
            return if (isShizukuInstalled(app)) {
                "ERR:" + AppLocale.tr("Shizuku 서비스가 실행 중이지 않습니다.", "Shizuku service is not running.", app)
            } else {
                "ERR:" + AppLocale.tr("Shizuku 앱이 설치되어 있지 않습니다.", "Shizuku app is not installed.", app)
            }
        }
        if (granted) {
            refreshLiveCodecAsync(app, applySavedIfNeeded = true)
            notifyChanged()
            return "OK:" + AppLocale.tr("이미 Shizuku 권한이 승인되어 있습니다.", "Shizuku permission is already granted.", app)
        }
        return if (requestPermissionInternal()) {
            "OK:" + AppLocale.tr("Shizuku 권한 승인 창을 열었습니다.", "Opened Shizuku permission prompt.", app)
        } else {
            "ERR:" + AppLocale.tr("Shizuku 앱에서 직접 Sony Light 권한을 허용해 주세요.", "Allow Sony Light in the Shizuku app manually.", app)
        }
    }

    private fun requestPermissionInternal(): Boolean = runCatching {
        if (Shizuku.shouldShowRequestPermissionRationale()) {
            // User previously selected "Deny & don't ask again" in Shizuku.
            false
        } else {
            Shizuku.requestPermission(REQUEST_CODE_PERMISSION)
            true
        }
    }.getOrDefault(false)

    internal fun is48k75msOutput(
        sampleRate: Int,
        frameDuration: Int,
        octetsPerFrame: Int
    ): Boolean = sampleRate == BluetoothLeAudioCodecConfig.SAMPLE_RATE_48000 &&
        frameDuration == BluetoothLeAudioCodecConfig.FRAME_DURATION_7500 &&
        (octetsPerFrame == 0 || octetsPerFrame == 90)

    internal fun attributionPackageForUid(uid: Int): String =
        if (uid == 0) "root" else "com.android.shell"

    private fun ensureHiddenApiExemptions() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && bypassApplied.compareAndSet(false, true)) {
            runCatching {
                HiddenApiBypass.addHiddenApiExemptions("Landroid/bluetooth/")
            }.onFailure {
                Log.w(TAG, "HiddenApiBypass failed: ${it.message}")
            }
        }
    }

    @RequiresApi(33)
    private fun buildCodecConfig(
        codecType: Int,
        priority: Int,
        sampleRate: Int,
        bitsPerSample: Int,
        channelCount: Int,
        frameDuration: Int,
        octetsPerFrame: Int
    ): BluetoothLeAudioCodecConfig {
        val builder = BluetoothLeAudioCodecConfig.Builder()
            .setCodecType(codecType)
            .setCodecPriority(priority)
            .setSampleRate(sampleRate)
            .setBitsPerSample(bitsPerSample)
            .setChannelCount(channelCount)
            .setFrameDuration(frameDuration)
        if (octetsPerFrame > 0) {
            builder.setOctetsPerFrame(octetsPerFrame)
        }
        return builder.build()
    }

    @RequiresApi(33)
    @SuppressLint("MissingPermission")
    private fun <T> withPrivilegedLeAudio(
        context: Context,
        block: (
            leProxy: BluetoothLeAudio,
            privilegedService: Any,
            attr: AttributionSource,
            buds: List<BluetoothDevice>,
            groupId: Int
        ) -> T
    ): Result<T> = runCatching {
        check(snapshot(context).isReady) { AppLocale.tr("Shizuku 연동 상태를 확인해 주세요.", "Check Shizuku status.", context) }
        ensureHiddenApiExemptions()
        val bm = context.getSystemService(BluetoothManager::class.java)
            ?: error(AppLocale.tr("블루투스 서비스를 찾을 수 없습니다.", "Bluetooth service not found.", context))
        val adapter = bm.adapter ?: error(AppLocale.tr("블루투스를 켜 주세요.", "Please turn on Bluetooth.", context))
        if (!adapter.isEnabled) error(AppLocale.tr("블루투스를 켜 주세요.", "Please turn on Bluetooth.", context))

        val latch = CountDownLatch(1)
        val proxyRef = AtomicReference<BluetoothLeAudio?>()
        val opened = adapter.getProfileProxy(context, object : BluetoothProfile.ServiceListener {
            override fun onServiceConnected(profile: Int, proxy: BluetoothProfile) {
                proxyRef.set(proxy as? BluetoothLeAudio)
                latch.countDown()
            }
            override fun onServiceDisconnected(profile: Int) {}
        }, BluetoothProfile.LE_AUDIO)
        if (!opened || !latch.await(4, TimeUnit.SECONDS)) {
            error(AppLocale.tr("LE 오디오 서비스 연결 시간이 초과되었습니다.", "Timed out connecting to LE Audio service.", context))
        }
        val leProxy = proxyRef.get() ?: error(AppLocale.tr("LE 오디오 프록시를 열지 못했습니다.", "Could not open LE Audio proxy.", context))
        try {
            // The user can disable integration while waiting for the profile proxy.
            check(isUserEnabled(context)) { AppLocale.tr("Shizuku 사용이 꺼져 있습니다.", "Shizuku is turned off.", context) }
            val getService = BluetoothLeAudio::class.java.getDeclaredMethod("getService").apply {
                isAccessible = true
            }
            val rawService = getService.invoke(leProxy) as? IInterface
                ?: error(AppLocale.tr("IBluetoothLeAudio 바인더를 가져오지 못했습니다.", "Failed to get IBluetoothLeAudio binder.", context))
            val wrappedBinder: IBinder = ShizukuBinderWrapper(rawService.asBinder())
            val stubCls = Class.forName("android.bluetooth.IBluetoothLeAudio\$Stub")
            val privilegedService = stubCls.getMethod("asInterface", IBinder::class.java)
                .invoke(null, wrappedBinder)
                ?: error(AppLocale.tr("Shizuku 바인더 래핑에 실패했습니다.", "Failed to wrap Shizuku binder.", context))

            val uid = Shizuku.getUid()
            val attr = AttributionSource.Builder(uid)
                .setPackageName(attributionPackageForUid(uid))
                .build()

            val buds = Xm4LowLatency.bondedXm4LeBuds(context)
            val getGroupId = privilegedService.javaClass.getMethod(
                "getGroupId",
                BluetoothDevice::class.java,
                AttributionSource::class.java
            )
            var groupId = -1
            for (bud in buds) {
                val g = (getGroupId.invoke(privilegedService, bud, attr) as? Int) ?: -1
                if (g >= 0) {
                    groupId = g
                    break
                }
            }
            block(leProxy, privilegedService, attr, buds, groupId)
        } finally {
            runCatching { adapter.closeProfileProxy(BluetoothProfile.LE_AUDIO, leProxy) }
        }
    }

    @RequiresApi(33)
    private fun readCodecStatus(
        privilegedService: Any,
        groupId: Int,
        attr: AttributionSource
    ): BluetoothLeAudioCodecStatus? {
        if (groupId < 0) return null
        val m = privilegedService.javaClass.getMethod(
            "getCodecStatus",
            Int::class.javaPrimitiveType,
            AttributionSource::class.java
        )
        return m.invoke(privilegedService, groupId, attr) as? BluetoothLeAudioCodecStatus
    }

    @RequiresApi(33)
    private fun writeCodecPreference(
        privilegedService: Any,
        groupId: Int,
        inCfg: BluetoothLeAudioCodecConfig,
        outCfg: BluetoothLeAudioCodecConfig,
        attr: AttributionSource
    ) {
        val m = privilegedService.javaClass.getMethod(
            "setCodecConfigPreference",
            Int::class.javaPrimitiveType,
            BluetoothLeAudioCodecConfig::class.java,
            BluetoothLeAudioCodecConfig::class.java,
            AttributionSource::class.java
        )
        m.invoke(privilegedService, groupId, inCfg, outCfg, attr)
    }

    fun refreshLiveCodecAsync(context: Context, applySavedIfNeeded: Boolean = false) {
        if (Build.VERSION.SDK_INT < 33 || !isUserEnabled(context)) return
        val app = context.applicationContext
        worker.execute { refreshLiveCodec(app, applySavedIfNeeded) }
    }

    // Serialize reconnects with manual writes so a stale read cannot undo a reset.
    @RequiresApi(33)
    @Synchronized
    private fun refreshLiveCodec(app: Context, applySavedIfNeeded: Boolean) {
        if (!snapshot(app).isReady) {
            if (live75msCached) {
                live75msCached = false
                notifyChanged()
            }
            return
        }
        withPrivilegedLeAudio(app) { _, svc, attr, buds, groupId ->
            if (buds.isEmpty() || groupId < 0) {
                live75msCached = false
                return@withPrivilegedLeAudio
            }
            val st = readCodecStatus(svc, groupId, attr)
            val out = st?.outputCodecConfig
            val isLive75 = out != null && is48k75msOutput(
                out.sampleRate,
                out.frameDuration,
                out.octetsPerFrame
            )
            if (!isUserEnabled(app)) return@withPrivilegedLeAudio
            live75msCached = isLive75
            if (isLive75 && !is75msPreferred(app)) {
                // Adopt already-active 48kHz/7.5ms/90B setting into app preference.
                save75msPreferred(app, true)
            } else if (!isLive75 && applySavedIfNeeded && is75msPreferred(app) &&
                Xm4LowLatency.isXm4LeConnected(app) && awaitKeeper(app)
            ) {
                applyInternal(app, svc, attr, groupId, enable75ms = true)
            }
        }.onFailure {
            Log.w(TAG, "refreshLiveCodecAsync failed: ${it.message}")
        }
        notifyChanged()
    }

    @RequiresApi(33)
    private fun applyInternal(
        app: Context,
        svc: Any,
        attr: AttributionSource,
        groupId: Int,
        enable75ms: Boolean
    ): Boolean {
        val st = readCodecStatus(svc, groupId, attr)
        val inCur = st?.inputCodecConfig
        val inCfg: BluetoothLeAudioCodecConfig
        val outCfg: BluetoothLeAudioCodecConfig
        if (enable75ms) {
            inCfg = if (inCur != null && inCur.codecType == BluetoothLeAudioCodecConfig.SOURCE_CODEC_TYPE_LC3) {
                inCur
            } else {
                buildCodecConfig(
                    BluetoothLeAudioCodecConfig.SOURCE_CODEC_TYPE_LC3,
                    BluetoothLeAudioCodecConfig.CODEC_PRIORITY_HIGHEST,
                    BluetoothLeAudioCodecConfig.SAMPLE_RATE_16000,
                    BluetoothLeAudioCodecConfig.BITS_PER_SAMPLE_16,
                    BluetoothLeAudioCodecConfig.CHANNEL_COUNT_1,
                    BluetoothLeAudioCodecConfig.FRAME_DURATION_7500,
                    0
                )
            }
            outCfg = buildCodecConfig(
                BluetoothLeAudioCodecConfig.SOURCE_CODEC_TYPE_LC3,
                BluetoothLeAudioCodecConfig.CODEC_PRIORITY_HIGHEST,
                BluetoothLeAudioCodecConfig.SAMPLE_RATE_48000,
                BluetoothLeAudioCodecConfig.BITS_PER_SAMPLE_16,
                BluetoothLeAudioCodecConfig.CHANNEL_COUNT_1,
                BluetoothLeAudioCodecConfig.FRAME_DURATION_7500,
                90
            )
        } else {
            inCfg = buildCodecConfig(
                BluetoothLeAudioCodecConfig.SOURCE_CODEC_TYPE_LC3,
                BluetoothLeAudioCodecConfig.CODEC_PRIORITY_DISABLED,
                0, 0, 0, 0, 0
            )
            outCfg = buildCodecConfig(
                BluetoothLeAudioCodecConfig.SOURCE_CODEC_TYPE_LC3,
                BluetoothLeAudioCodecConfig.CODEC_PRIORITY_DISABLED,
                0, 0, 0, 0, 0
            )
        }
        check(snapshot(app).canWriteCodec(enable75ms, Xm4LowLatency.isKeeperProcessRunning(app))) {
            AppLocale.tr("Shizuku 연동과 저지연 서비스 상태를 확인해 주세요.", "Check Shizuku and low-latency service status.", app)
        }
        writeCodecPreference(svc, groupId, inCfg, outCfg, attr)
        if (Xm4LowLatency.isXm4LeConnected(app)) {
            SystemClock.sleep(900)
            check(snapshot(app).isReady) { AppLocale.tr("Shizuku 연동 상태를 확인해 주세요.", "Check Shizuku status.", app) }
            val after = readCodecStatus(svc, groupId, attr)?.outputCodecConfig
            live75msCached = after != null && is48k75msOutput(
                after.sampleRate,
                after.frameDuration,
                after.octetsPerFrame
            )
            return if (enable75ms) live75msCached
            else after?.frameDuration == BluetoothLeAudioCodecConfig.FRAME_DURATION_10000
        }
        live75msCached = false
        return true
    }

    // A foreground launch arms :le_keep asynchronously. Do not request 7.5 ms
    // on a cold connection until the low-latency process is running.
    private fun awaitKeeper(app: Context): Boolean {
        repeat(15) {
            if (Xm4LowLatency.isKeeperProcessRunning(app)) return true
            SystemClock.sleep(100)
        }
        return Xm4LowLatency.isKeeperProcessRunning(app)
    }

    /**
     * Synchronous worker entrypoint (called from Rust background thread) to
     * apply or reset the WF-1000XM4 48 kHz / 7.5 ms / 90 B LC3 codec preference.
     */
    @Synchronized
    fun applyXm4Codec75ms(context: Context, enable75ms: Boolean): String {
        if (Build.VERSION.SDK_INT < 33) return "ERR:" + AppLocale.tr("Android 13 이상에서 지원합니다.", "Requires Android 13 or higher.", context)
        val app = context.applicationContext
        if (!isUserEnabled(app)) {
            return "ERR:" + AppLocale.tr("상단 설정에서 'Shizuku 사용'을 먼저 켜 주세요.", "Enable 'Use Shizuku' in App Settings first.", app)
        }
        val (alive, granted) = queryBinderAndPermission()
        if (!alive) return "ERR:" + AppLocale.tr("Shizuku 서비스가 연결되어 있지 않습니다.", "Shizuku service is not connected.", app)
        if (!granted) {
            requestPermissionInternal()
            return "ERR:" + AppLocale.tr("Shizuku 권한을 먼저 승인해 주세요.", "Approve Shizuku permission first.", app)
        }

        if (enable75ms) {
            if (!Xm4LowLatency.isXm4LeConnected(app)) {
                save75msPreferred(app, true)
                notifyChanged()
                return "OK:" + AppLocale.tr("저장됨 · WF-1000XM4 LE 연결 시 7.5ms(192kbps)가 적용됩니다.", "Saved · 7.5ms (192kbps) will apply when WF-1000XM4 LE connects.", app)
            }
            Xm4LowLatency.armFromForeground(app, pendingConnect = false)
            if (!awaitKeeper(app)) return "ERR:" + AppLocale.tr("저지연 서비스가 시작되지 않아 7.5ms를 적용하지 않았습니다.", "Low-latency service did not start; 7.5ms was not applied.", app)
        }

        val res = withPrivilegedLeAudio(app) { _, svc, attr, buds, groupId ->
            if (buds.isEmpty() || groupId < 0) {
                return@withPrivilegedLeAudio if (enable75ms) {
                    save75msPreferred(app, true)
                    "OK:" + AppLocale.tr("저장됨 · WF-1000XM4 LE 연결 시 7.5ms(192kbps)가 적용됩니다.", "Saved · 7.5ms (192kbps) will apply when WF-1000XM4 LE connects.", app)
                } else {
                    "ERR:" + AppLocale.tr("WF-1000XM4 LE 연결 후 7.5ms를 해제해 주세요.", "Connect WF-1000XM4 LE first to disable 7.5ms.", app)
                }
            }
            val ok = applyInternal(app, svc, attr, groupId, enable75ms)
            if (!enable75ms && !ok) {
                return@withPrivilegedLeAudio "ERR:" + AppLocale.tr("기본 코덱(10ms) 복원을 확인하지 못했습니다.", "Could not confirm default codec (10ms) restore.", app)
            }
            save75msPreferred(app, enable75ms)
            if (enable75ms) {
                Xm4LowLatency.scheduleAclTune(app, "codec_75ms", delayMs = 1_500L)
                if (ok || !Xm4LowLatency.isXm4LeConnected(app)) {
                    "OK:" + AppLocale.tr("7.5ms 왜곡 방지 코덱 적용됨 (48kHz · 192kbps)", "7.5ms anti-distortion codec applied (48kHz · 192kbps)", app)
                } else {
                    "OK:" + AppLocale.tr("7.5ms 코덱 선호 설정됨 · 재연결 시 반영됩니다.", "7.5ms codec preference saved · applies on reconnect.", app)
                }
            } else {
                "OK:" + AppLocale.tr("기본 코덱(10ms)으로 복원되었습니다.", "Restored to default codec (10ms).", app)
            }
        }
        notifyChanged()
        return res.getOrElse { e ->
            Log.w(TAG, "applyXm4Codec75ms($enable75ms) failed", e)
            val err = e.message ?: e.javaClass.simpleName
            if (AppLocale.isKorean(app)) "ERR:코덱 설정 실패: $err" else "ERR:Codec update failed: $err"
        }
    }
}
