package com.sonylight.app

import android.annotation.SuppressLint
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothSocket
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Build
import android.os.SystemClock
import android.util.Log
import androidx.annotation.RequiresApi
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/**
 * Minimal Kotlin Bluetooth transport bridge (BLE GATT + Classic RFCOMM)
 * called via JNI from Rust `sony-android`.
 * 100% of Sony MDR protocol & UI run in Rust.
 */
object BluetoothBridge {
    private const val TAG = "SonyLightBT"

    private val UUID_MDR_V2: UUID = UUID.fromString("956C7B26-D49A-4BA8-B03F-B17D393CB6E2")
    private val UUID_MDR_V1: UUID = UUID.fromString("96CC203E-5068-46AD-B32D-E316F5E069BA")

    // Sony BLE GATT MDR service (used by WF-1000XM6 / LE Audio models)
    private val UUID_BLE_MDR_SERVICE: UUID = UUID.fromString("5B833E20-6BC7-4802-8E9A-723CECA4BD8F")
    private val UUID_BLE_MDR_WRITE_XM6: UUID = UUID.fromString("5B833C60-6BC7-4802-8E9A-723CECA4BD8F")
    private val UUID_BLE_MDR_NOTIFY_XM6: UUID = UUID.fromString("5B833C61-6BC7-4802-8E9A-723CECA4BD8F")
    private val UUID_BLE_MDR_WRITE: UUID = UUID.fromString("5B833E21-6BC7-4802-8E9A-723CECA4BD8F")
    private val UUID_BLE_MDR_NOTIFY: UUID = UUID.fromString("5B833E22-6BC7-4802-8E9A-723CECA4BD8F")
    private val UUID_CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805F9B34FB")
    private val UUID_LE_AUDIO: UUID = UUID.fromString("0000184E-0000-1000-8000-00805F9B34FB")
    private val UUID_BATTERY_SVC: UUID = UUID.fromString("0000180F-0000-1000-8000-00805F9B34FB")
    private val UUID_BATTERY_LEVEL: UUID = UUID.fromString("00002A19-0000-1000-8000-00805F9B34FB")
    private val UUID_DEVICE_INFO_SVC: UUID = UUID.fromString("0000180A-0000-1000-8000-00805F9B34FB")
    private val UUID_MODEL_NUMBER: UUID = UUID.fromString("00002A24-0000-1000-8000-00805F9B34FB")
    private val UUID_FW_REVISION: UUID = UUID.fromString("00002A26-0000-1000-8000-00805F9B34FB")

    // Private firmware extension. No writes to Sony pairing, audio or vendor services.
    private val ncService = UUID.fromString("55359092-b200-44af-bd68-eed97120a909")
    private val ncValue = UUID.fromString("07b23e0e-bcd4-4260-9027-8f5ec0a84be0")

    private class NcOp(val writing: Boolean) {
        val done = CountDownLatch(1)
        @Volatile var result: ByteArray? = null
    }

    private class LeMonitorEntry(
        @Volatile var nc: BluetoothGattCharacteristic? = null,
        @Volatile var ncOp: NcOp? = null,
        val side: String,
        val device: BluetoothDevice,
        @Volatile var gatt: BluetoothGatt? = null,
        @Volatile var batteryChar: BluetoothGattCharacteristic? = null,
        @Volatile var battery: Int = -1,
        @Volatile var connected: Boolean = false,
        @Volatile var refreshLatch: CountDownLatch? = null
    )

    private val leMonitorEntries = ArrayList<LeMonitorEntry>()
    private val leMonitorLock = Any()
    @Volatile private var leMonitorModel: String = ""
    @Volatile private var leMonitorFw: String = ""

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var socket: BluetoothSocket? = null

    @Volatile
    private var gatt: BluetoothGatt? = null

    // Late events from the previous bud must not mark its replacement disconnected.
    @Volatile
    private var activeCallback: BluetoothGattCallback? = null

    @Volatile
    private var gattWriteChar: BluetoothGattCharacteristic? = null

    @Volatile
    private var gattConnected: Boolean = false

    @Volatile
    private var connectedMac: String = ""

    @Volatile
    private var gattMtu: Int = 247

    @Volatile
    private var writeLatch: CountDownLatch? = null

    @Volatile
    private var writeSuccess: Boolean = false

    @Volatile
    private var lastBleWriteMs: Long = 0L

    @Volatile
    private var rfcommClosed: Boolean = false

    private val rfcommRxQueue = ConcurrentLinkedQueue<ByteArray>()
    private val bleRxQueue = ConcurrentLinkedQueue<ByteArray>()
    private val lock = Any()
    private val rxSignal = Object()
    @Volatile private var wakePending: Boolean = false
    @Volatile private var appInForeground: Boolean = true

    @JvmStatic
    fun isAppInForeground(): Boolean = appInForeground

    @JvmStatic
    fun setAppForeground(foreground: Boolean) {
        appInForeground = foreground
        wakeReader()
    }

    @JvmStatic
    fun wakeReader() {
        synchronized(rxSignal) {
            wakePending = true
            rxSignal.notifyAll()
        }
    }

    @Volatile private var a2dp: BluetoothProfile? = null
    private val a2dpListener = object : BluetoothProfile.ServiceListener {
        override fun onServiceConnected(profile: Int, proxy: BluetoothProfile) { a2dp = proxy }
        override fun onServiceDisconnected(profile: Int) { a2dp = null }
    }

    // Some Android builds expose the negotiated A2DP codec only on the profile proxy.
    @JvmStatic
    @SuppressLint("MissingPermission")
    fun mediaCodec(): String {
        return runCatching {
            val ctx = appContext ?: return ""
            val bt = adapter() ?: return ""
            val address = connectedMac
            val control = bt.getRemoteDevice(address)
            val xm6 = normalizeSonyName(control.name.orEmpty()).equals("WF-1000XM6", true)
            val pair = if (xm6) bt.bondedDevices.filter {
                normalizeSonyName(it.name.orEmpty()).equals("WF-1000XM6", true)
            }.takeIf { it.size == 2 && control in it } ?: listOf(control) else listOf(control)
            if (xm6 && Build.VERSION.SDK_INT >= 33 && Xm4Live.routed(ctx, pair)) return "LC3 (LE Audio)"
            val proxy = a2dp ?: return ""
            val device = proxy.connectedDevices.firstOrNull { it in pair } ?: return ""
            negotiatedCodec(proxy, device)
        }.getOrDefault("")
    }

    @SuppressLint("MissingPermission")
    private fun negotiatedCodec(proxy: BluetoothProfile, device: BluetoothDevice): String {
        return runCatching {
            if (Build.VERSION.SDK_INT >= 37) {
                val manager = appContext?.getSystemService(android.companion.CompanionDeviceManager::class.java)
                if (manager?.myAssociations.orEmpty().none {
                        it.deviceMacAddress?.toString().equals(device.address, true)
                    }) return ""
            }
            val status = proxy.javaClass.getMethod("getCodecStatus", BluetoothDevice::class.java)
                .invoke(proxy, device) ?: return ""
            val config = status.javaClass.getMethod("getCodecConfig").invoke(status) ?: return ""
            val kind = config.javaClass.getMethod("getCodecType").invoke(config)
            when (kind) {
                0 -> "SBC"
                1 -> "AAC"
                2 -> "aptX"
                3 -> "aptX HD"
                4 -> "LDAC"
                else -> ""
            }
        }.getOrDefault("")
    }

    // Standby has no MDR socket. Match the OS media output to a bonded
    // address before reading a codec, including a secondary LE bud.
    @JvmStatic
    @SuppressLint("MissingPermission")
    fun standbyAudio(): String = runCatching {
        val ctx = appContext ?: return ""
        val bonded = adapter()?.bondedDevices ?: return ""
        val proxy = a2dp
        val classic = proxy?.connectedDevices.orEmpty()
        val device: BluetoothDevice
        val le: Boolean
        if (Build.VERSION.SDK_INT >= 33) {
            val media = android.media.AudioAttributes.Builder()
                .setUsage(android.media.AudioAttributes.USAGE_MEDIA).build()
            val output = ctx.getSystemService(android.media.AudioManager::class.java)
                .getAudioDevicesForAttributes(media).singleOrNull {
                    it.type == android.media.AudioDeviceInfo.TYPE_BLE_HEADSET ||
                        it.type == android.media.AudioDeviceInfo.TYPE_BLUETOOTH_A2DP
                } ?: return ""
            device = bonded.firstOrNull { it.address.equals(output.address, true) } ?: return ""
            le = output.type == android.media.AudioDeviceInfo.TYPE_BLE_HEADSET
        } else {
            device = classic.singleOrNull() ?: return ""
            le = false
        }
        val model = normalizeSonyName(resolvedDeviceName(device))
        if (!isLikelySony(model) || '|' in model) return ""
        val codec = when {
            le -> "LC3 (LE Audio)"
            proxy != null && device in classic -> negotiatedCodec(proxy, device)
            else -> ""
        }
        "$model|${device.address}|$codec"
    }.getOrDefault("")

    fun init(context: Context) {
        appContext = context.applicationContext
        runCatching { adapter()?.getProfileProxy(context.applicationContext, a2dpListener, BluetoothProfile.A2DP) }
        ShizukuCodec.init(context.applicationContext) { wakeReader() }
        // Migrate the previous dual-link experiment. The phone address is no longer needed.
        context.deleteFile("xm4_local_bt")
    }

    @JvmStatic
    fun getShizukuState(): String =
        appContext?.let { ShizukuCodec.stateString(it) } ?: "0|0|0|0|0|0|0"

    @JvmStatic
    fun setShizukuEnabled(enabled: Boolean): String =
        appContext?.let { ShizukuCodec.setUserEnabled(it, enabled) } ?: "ERR:앱을 다시 열어 주세요."

    @JvmStatic
    fun requestShizukuPermission(): String =
        appContext?.let { ShizukuCodec.requestPermission(it) } ?: "ERR:앱을 다시 열어 주세요."

    @JvmStatic
    fun applyXm4Codec75ms(enabled: Boolean): String =
        appContext?.let { ShizukuCodec.applyXm4Codec75ms(it, enabled) } ?: "ERR:앱을 다시 열어 주세요."

    @JvmStatic
    fun takeOpenStreamRecovery(): Boolean = MainActivity.takeOpenRecoveryRequest()

    @JvmStatic
    fun getStreamRecoveryState(): String =
        if (Build.VERSION.SDK_INT >= 33) {
            appContext?.let { RecoverySettings.stateString(it) } ?: "0|0|0|0|0|||0|대기 중"
        } else {
            "0|0|0|0|0|||0|Android 13 이상 지원"
        }

    @JvmStatic
    fun setStreamRecoveryAuto(enabled: Boolean): Boolean =
        Build.VERSION.SDK_INT >= 33 && (appContext?.let { RecoverySettings.setAutoEnabled(it, enabled) } == true)

    @JvmStatic
    fun associateStreamRecovery(): String {
        if (Build.VERSION.SDK_INT < 33) return "ERR:Android 13 이상에서 지원합니다."
        val out = java.util.concurrent.CompletableFuture<String>()
        MainActivity.associateStreamRecovery { out.complete(it) }
        return runCatching { out.get(90, TimeUnit.SECONDS) }.getOrElse { "ERR:연동 시간이 초과되었습니다." }
    }

    @JvmStatic
    fun reconnectStreamBud(mac: String): String {
        if (Build.VERSION.SDK_INT < 33) return "ERR:Android 13 이상에서 지원합니다."
        val ctx = appContext ?: return "ERR:앱을 다시 열어 주세요."
        val out = java.util.concurrent.CompletableFuture<String>()
        RecoverySettings.manualReconnect(ctx, mac) { out.complete(it) }
        return runCatching { out.get(15, TimeUnit.SECONDS) }.getOrElse { "ERR:재연결 요청 시간이 초과되었습니다." }
    }

    @JvmStatic
    fun getXm4LeProfile(): Int {
        val ctx = appContext ?: return 0
        return Xm4LowLatency.profileCode(
            Xm4LowLatency.isLowLatencyEnabled(ctx),
            Xm4LowLatency.isLeftFirstEnabled(ctx)
        )
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun applyXm4LeProfile(code: Int): String {
        val ctx = appContext ?: return "ERR:앱을 다시 열어 주세요."
        val (lowLatency, leftFirst) = Xm4LowLatency.decodeProfileCode(code)
        val summary = Xm4LowLatency.presetSummary(lowLatency, leftFirst)
        if (!lowLatency && !ShizukuCodec.prepareHighReliability(ctx)) {
            return "ERR:Shizuku 연동 후 7.5ms를 해제해야 고신뢰도로 전환할 수 있습니다."
        }
        Xm4LowLatency.setLowLatencyEnabled(ctx, lowLatency)
        Xm4LowLatency.setLeftFirstEnabled(ctx, leftFirst)
        Xm4LowLatency.notifyPrefsChanged(ctx)
        if (Build.VERSION.SDK_INT >= 33) {
            if (lowLatency && Xm4LowLatency.isXm4LeConnected(ctx)) {
                Xm4LowLatency.armFromForeground(ctx, pendingConnect = true)
            } else if (!lowLatency) {
                Xm4LowLatency.release(ctx)
            }
        }
        if (Build.VERSION.SDK_INT < 37 || !Xm4LowLatency.hasBtConnect(ctx)) {
            return "SAVED:저장됨: $summary"
        }
        val bt = ctx.getSystemService(BluetoothManager::class.java)?.adapter
            ?: return "SAVED:저장됨: $summary"
        val resolved = resolvedXm4LeBuds(bt, ctx)
        val buds = resolved.map { it.second }
        if (buds.size < 2 || !Xm4LowLatency.isXm4LeConnected(ctx)) {
            return "SAVED:저장됨: $summary (다음 연결 시 적용)"
        }
        val errRef = java.util.concurrent.CompletableFuture<String?>()
        val ok = bt.getProfileProxy(ctx, object : BluetoothProfile.ServiceListener {
            override fun onServiceConnected(profile: Int, proxy: BluetoothProfile) {
                val le = proxy as? android.bluetooth.BluetoothLeAudio
                Thread({
                    try {
                        val err = if (le != null) {
                            reapplyXm4LeMode(ctx, le, leftFirst)
                        } else {
                            "LE 오디오 서비스를 열지 못했습니다."
                        }
                        errRef.complete(err)
                    } finally {
                        le?.let { runCatching { bt.closeProfileProxy(BluetoothProfile.LE_AUDIO, it) } }
                    }
                }, "SonyLight-XM4LeApply").start()
            }

            override fun onServiceDisconnected(profile: Int) {
                errRef.complete("LE 오디오 서비스가 중단되었습니다.")
            }
        }, BluetoothProfile.LE_AUDIO)
        if (!ok) return "SAVED:저장됨: $summary"
        val err = runCatching { errRef.get(25, TimeUnit.SECONDS) }.getOrElse { "전환 확인 시간이 초과되었습니다." }
        return if (err == null) "OK:적용됨: $summary" else "ERR:$err"
    }

    @JvmStatic
    fun openBluetoothSettings() = MainActivity.showBluetoothSettings()

    @JvmStatic
    fun getLockedPlaybackMac(headset: String): String {
        val ctx = appContext ?: return ""
        return try {
            ctx.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
                .getString("locked_playback_mac_${headset.uppercase()}", "") ?: ""
        } catch (_: Throwable) {
            ""
        }
    }

    @JvmStatic
    fun setLockedPlaybackMac(headset: String, mac: String) {
        val ctx = appContext ?: return
        try {
            val prefs = ctx.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
            val key = "locked_playback_mac_${headset.uppercase()}"
            if (mac.isBlank()) {
                prefs.edit().remove(key).apply()
            } else {
                prefs.edit().putString(key, mac.trim()).apply()
            }
        } catch (_: Throwable) {
        }
    }

    @JvmStatic
    fun getLeBridgeCache(mac: String): String {
        val ctx = appContext ?: return ""
        return try {
            ctx.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
                .getString("le_bridge_cache_${mac.uppercase()}", "") ?: ""
        } catch (_: Throwable) {
            ""
        }
    }

    @JvmStatic
    fun setLeBridgeCache(mac: String, body: String) {
        val ctx = appContext ?: return
        try {
            ctx.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
                .edit()
                .putString("le_bridge_cache_${mac.uppercase()}", body)
                .apply()
        } catch (_: Throwable) {
        }
    }

    @JvmStatic
    fun getNoticeFlags(): Int {
        val ctx = appContext ?: return 0
        return try {
            ctx.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
                .getInt("xm4_notice_flags", 0)
        } catch (_: Throwable) {
            0
        }
    }

    @JvmStatic
    fun setNoticeFlags(mask: Int) {
        val ctx = appContext ?: return
        try {
            ctx.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
                .edit()
                .putInt("xm4_notice_flags", mask)
                .apply()
        } catch (_: Throwable) {
        }
    }

    private fun adapter(): BluetoothAdapter? {
        val ctx = appContext ?: return null
        val mgr = ctx.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager
        return mgr?.adapter
    }

    private val LE_AUDIO_SUFFIX = Regex("""(?i)\s*\(LE\s*Audio\)(?:_[LR])?$""")

    internal fun normalizeSonyName(raw: String): String {
        val trimmed = raw.trim()
        val noPrefix = if (trimmed.startsWith("LE_", ignoreCase = true) || trimmed.startsWith("LE-", ignoreCase = true)) {
            trimmed.substring(3).trim()
        } else {
            trimmed
        }
        return noPrefix.replace(LE_AUDIO_SUFFIX, "").trim()
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun listPairedDevices(): String {
        val bt = adapter() ?: return ""
        return try {
            val bonded = bt.bondedDevices ?: return ""

            // Collapse duplicate Sony TWS entries (e.g. WF-1000XM6 L/R dual bonded MACs)
            // Keep (displayName, mac, connected, hasMdrUuid) so primary bud MAC is always preferred.
            data class BudEntry(val name: String, val mac: String, val connected: Boolean, val primary: Boolean)
            val grouped = LinkedHashMap<String, BudEntry>()

            for (dev in bonded) {
                val rawName = (resolvedDeviceName(dev).ifEmpty { dev.address })
                    .replace("|", " ").replace("\n", " ").trim()
                if (isLikelySony(rawName)) {
                    val conn = isDeviceConnected(dev)
                    val norm = normalizeSonyName(rawName)
                    val key = norm.uppercase()
                    val isPrim = hasMdrUuid(dev)
                    val existing = grouped[key]
                    if (existing == null) {
                        grouped[key] = BudEntry(norm, dev.address, conn, isPrim)
                    } else {
                        val mergedConn = existing.connected || conn
                        // Audio may be connected to a secondary or LE-Audio-only bud entry.
                        // Always retain the MDR control endpoint MAC when present.
                        val takeNew = (isPrim && !existing.primary) ||
                            (isPrim == existing.primary && conn && !existing.connected)
                        grouped[key] = BudEntry(
                            norm,
                            if (takeNew) dev.address else existing.mac,
                            mergedConn,
                            if (takeNew) isPrim else existing.primary
                        )
                    }
                }
            }

            val all = ArrayList<Triple<String, String, Boolean>>()
            all.addAll(
                grouped.values.map { Triple(it.name, it.mac, it.connected) }.sortedWith(
                    compareByDescending<Triple<String, String, Boolean>> { it.third }
                        .thenBy { it.first }
                )
            )

            all.joinToString("\n") { (name, mac, connected) ->
                val c = if (connected) "1" else "0"
                "$name|$mac|$c"
            }
        } catch (_: SecurityException) {
            ""
        }
    }

    private fun isLikelySony(name: String): Boolean {
        val model = normalizeSonyName(name.trim().uppercase().removePrefix("SONY ")).removePrefix("SONY ")
        return listOf("WH-", "WF-", "WI-", "MDR-", "LINKBUDS", "ULT WEAR", "INZONE", "FLOAT RUN")
            .any { model.startsWith(it) }
    }

    private fun isDeviceConnected(dev: BluetoothDevice) = connectionState(dev) == true

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun headsetOffline(address: String): Boolean = runCatching {
        val devices = adapter()?.bondedDevices ?: return false
        val selected = devices.firstOrNull { it.address.equals(address, true) } ?: return false
        val name = normalizeSonyName(resolvedDeviceName(selected).ifEmpty { return false })
        val peers = devices.filter { normalizeSonyName(resolvedDeviceName(it)).equals(name, true) }
        peers.isNotEmpty() && peers.all { connectionState(it) == false }
    }.getOrDefault(false)

    private fun connectionState(dev: BluetoothDevice): Boolean? = try {
        dev.javaClass.getMethod("isConnected").invoke(dev) as? Boolean
    } catch (_: Throwable) {
        null
    }

    @SuppressLint("MissingPermission")
    private fun hasMdrUuid(dev: BluetoothDevice): Boolean {
        val uuids = try {
            dev.uuids
        } catch (_: Throwable) {
            null
        } ?: return false
        return uuids.any { it.uuid == UUID_MDR_V2 || it.uuid == UUID_MDR_V1 }
    }

    @SuppressLint("MissingPermission")
    private fun hasLeAudioUuid(dev: BluetoothDevice): Boolean {
        val uuids = try {
            dev.uuids
        } catch (_: Throwable) {
            null
        } ?: return false
        return uuids.any { it.uuid == UUID_LE_AUDIO }
    }

    @SuppressLint("MissingPermission")
    private fun prefersBleFirst(candidates: List<BluetoothDevice>): Boolean {
        val mdrEndpoints = candidates.filter { hasMdrUuid(it) }
        if (mdrEndpoints.isNotEmpty()) {
            // Dual-mode BLE-MDR headsets (e.g. WF-1000XM6) expose LE Audio on the primary MDR
            // device itself. Models like WF-1000XM4 pair separate LE-only "(LE Audio)_L/_R" buds
            // without Sony BLE MDR GATT; those must keep using Classic RFCOMM on the primary MAC.
            return mdrEndpoints.any {
                it.type == BluetoothDevice.DEVICE_TYPE_LE || hasLeAudioUuid(it)
            }
        }
        return candidates.any {
            it.type == BluetoothDevice.DEVICE_TYPE_LE || hasLeAudioUuid(it)
        }
    }

    @JvmStatic
    fun getConnectedMac(): String = connectedMac

    private val xm4LeBudRegex = Regex("^WF-1000XM4\\(LE Audio\\)_([LR])$", RegexOption.IGNORE_CASE)

    @JvmStatic
    fun rememberXm4LeMacs(rMac: String, lMac: String) {
        val ctx = appContext ?: return
        val r = rMac.trim().uppercase()
        val l = lMac.trim().uppercase()
        if (r.isEmpty() && l.isEmpty()) return
        runCatching {
            val ed = ctx.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE).edit()
            if (r.isNotEmpty()) ed.putString("xm4_le_mac_r", r)
            if (l.isNotEmpty()) ed.putString("xm4_le_mac_l", l)
            ed.apply()
        }
    }

    private fun savedXm4LeMacs(ctx: Context? = appContext): Pair<String, String> {
        val c = ctx ?: return "" to ""
        return runCatching {
            val prefs = c.getSharedPreferences("sony_light_prefs", Context.MODE_PRIVATE)
            (prefs.getString("xm4_le_mac_r", "") ?: "").uppercase() to
                (prefs.getString("xm4_le_mac_l", "") ?: "").uppercase()
        }.getOrDefault("" to "")
    }

    @SuppressLint("MissingPermission")
    internal fun isKnownXm4LeMac(ctx: Context, mac: String?): Boolean {
        if (mac.isNullOrBlank()) return false
        val up = mac.trim().uppercase()
        val (r, l) = savedXm4LeMacs(ctx)
        if (up == r || up == l) return true
        if (Build.VERSION.SDK_INT >= 33) {
            val cdmHit = runCatching {
                ctx.getSystemService(android.companion.CompanionDeviceManager::class.java)
                    ?.myAssociations.orEmpty().any { assoc ->
                        assoc.deviceMacAddress?.toString().equals(up, true) &&
                            assoc.displayName?.toString().orEmpty().contains("WF-1000XM4(LE Audio)", true)
                    }
            }.getOrDefault(false)
            if (cdmHit) return true
        }
        return false
    }

    @SuppressLint("MissingPermission")
    internal fun resolvedDeviceName(dev: BluetoothDevice, ctx: Context? = appContext): String {
        val raw = runCatching { dev.name }.getOrNull().orEmpty().trim()
        if (raw.isNotEmpty()) return raw
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val alias = runCatching { dev.alias }.getOrNull().orEmpty().trim()
            if (alias.isNotEmpty()) return alias
        }
        val up = dev.address.uppercase()
        val (savedR, savedL) = savedXm4LeMacs(ctx)
        if (savedR.isNotEmpty() && up == savedR) return "WF-1000XM4(LE Audio)_R"
        if (savedL.isNotEmpty() && up == savedL) return "WF-1000XM4(LE Audio)_L"
        if (Build.VERSION.SDK_INT >= 33) {
            val cdmName = runCatching {
                ctx?.getSystemService(android.companion.CompanionDeviceManager::class.java)
                    ?.myAssociations.orEmpty()
                    .firstOrNull { it.deviceMacAddress?.toString().equals(up, true) }
                    ?.displayName?.toString().orEmpty().trim()
            }.getOrDefault("")
            if (cdmName.isNotEmpty()) return cdmName
        }
        return ""
    }

    /**
     * Locate bonded WF-1000XM4 LE Audio buds even when Android clears BluetoothDevice.name
     * to null for disconnected LE-only bonds. Returns R-first pairs of (side, device).
     */
    @SuppressLint("MissingPermission")
    internal fun resolvedXm4LeBuds(bt: BluetoothAdapter, ctx: Context? = appContext): List<Pair<String, BluetoothDevice>> {
        val bonded = runCatching { bt.bondedDevices }.getOrNull().orEmpty()
        if (bonded.isEmpty()) return emptyList()
        val byAddr = bonded.associateBy { it.address.uppercase() }
        var budR: BluetoothDevice? = null
        var budL: BluetoothDevice? = null

        // 1. Authoritative R/L MACs learned from MDR T1 40 00 or previous pairing
        val (savedR, savedL) = savedXm4LeMacs(ctx)
        if (savedR.isNotEmpty()) budR = byAddr[savedR]
        if (savedL.isNotEmpty()) budL = byAddr[savedL]

        // 2. Match by BluetoothDevice.name or alias and persist newly seen MACs
        for (dev in bonded) {
            val n = runCatching { dev.name }.getOrNull().orEmpty().trim().ifEmpty {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    runCatching { dev.alias }.getOrNull().orEmpty().trim()
                } else ""
            }
            val m = xm4LeBudRegex.matchEntire(n) ?: continue
            when (m.groupValues[1].uppercase()) {
                "R" -> if (budR == null) budR = dev
                "L" -> if (budL == null) budL = dev
            }
        }
        if (budR != null || budL != null) {
            val rAddr = budR?.address?.uppercase().orEmpty()
            val lAddr = budL?.address?.uppercase().orEmpty()
            if ((rAddr.isNotEmpty() && rAddr != savedR) || (lAddr.isNotEmpty() && lAddr != savedL)) {
                rememberXm4LeMacs(rAddr, lAddr)
            }
        }

        val out = ArrayList<Pair<String, BluetoothDevice>>(2)
        budR?.let { out.add("R" to it) }
        budL?.let { if (it.address.uppercase() != budR?.address?.uppercase()) out.add("L" to it) }
        if (out.size == 2) return out

        // 3. Cold-start fallback: CompanionDeviceManager associations whose MACs are still bonded
        // (Android can store the same CSIP group display name for both L and R buds).
        if (Build.VERSION.SDK_INT >= 33) {
            val cdmDevs = runCatching {
                ctx?.getSystemService(android.companion.CompanionDeviceManager::class.java)
                    ?.myAssociations.orEmpty()
                    .filter { it.displayName?.toString().orEmpty().contains("WF-1000XM4(LE Audio)", true) }
                    .mapNotNull { it.deviceMacAddress?.toString()?.uppercase()?.let { mac -> byAddr[mac] } }
                    .distinctBy { it.address.uppercase() }
            }.getOrDefault(emptyList())
            for (dev in cdmDevs) {
                if (out.any { it.second.address.equals(dev.address, true) }) continue
                val side = if (out.none { it.first == "R" }) "R" else "L"
                out.add(side to dev)
                if (out.size == 2) break
            }
        }
        return out
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun xm4PairRegistered(): Boolean = runCatching {
        val bt = adapter() ?: return false
        resolvedXm4LeBuds(bt).size == 2
    }.getOrDefault(false)

    // Verified on Galaxy S25 Edge + WF-1000XM4 2.3.1: chaining _L.createBond(TRANSPORT_LE)
    // immediately on _R's BOND_BONDED starts _L bonding before CsisActiveObserverSet triggers
    // SMP_SIRK_DEVICE_INVALID, placing both buds in the same CSIP stereo group cleanly.
    @JvmStatic
    @SuppressLint("MissingPermission")
    fun pairXm4LeBuds(rMac: String, lMac: String): Boolean {
        val ctx = appContext ?: return false
        val bt = adapter() ?: return false

        fun remoteLe(mac: String): BluetoothDevice? = runCatching {
            val topByte = mac.take(2).toInt(16)
            // Static random BLE addresses (top 2 bits = 11, e.g. C6:../CF:..) must use
            // ADDRESS_TYPE_RANDOM; getRemoteDevice() defaults to PUBLIC and times out (hciReason 104).
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && (topByte and 0xC0) == 0xC0) {
                bt.getRemoteLeDevice(mac, BluetoothDevice.ADDRESS_TYPE_RANDOM)
            } else {
                bt.getRemoteDevice(mac)
            }
        }.getOrNull()

        val rDev = remoteLe(rMac) ?: return false
        val lDev = remoteLe(lMac) ?: return false
        rememberXm4LeMacs(rMac, lMac)
        if (rDev.bondState == BluetoothDevice.BOND_BONDED && lDev.bondState == BluetoothDevice.BOND_BONDED) {
            return true
        }
        if (rDev.bondState != BluetoothDevice.BOND_NONE || lDev.bondState != BluetoothDevice.BOND_NONE) {
            return false
        }

        val done = CountDownLatch(1)
        val success = java.util.concurrent.atomic.AtomicBoolean(false)
        val startedL = java.util.concurrent.atomic.AtomicBoolean(false)
        val retriedR = java.util.concurrent.atomic.AtomicBoolean(false)
        val retriedL = java.util.concurrent.atomic.AtomicBoolean(false)

        fun bondLe(dev: BluetoothDevice): Boolean = runCatching {
            val m = dev.javaClass.getMethod("createBond", Int::class.javaPrimitiveType)
            m.invoke(dev, BluetoothDevice.TRANSPORT_LE) as? Boolean ?: false
        }.getOrElse {
            runCatching { dev.createBond() }.getOrDefault(false)
        }

        val rx = object : android.content.BroadcastReceiver() {
            override fun onReceive(c: Context, intent: android.content.Intent) {
                if (intent.action != BluetoothDevice.ACTION_BOND_STATE_CHANGED) return
                val dev = if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE, BluetoothDevice::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE)
                } ?: return
                val addr = dev.address
                val prev = intent.getIntExtra(BluetoothDevice.EXTRA_PREVIOUS_BOND_STATE, -1)
                val state = intent.getIntExtra(BluetoothDevice.EXTRA_BOND_STATE, -1)
                if (addr.equals(rMac, true)) {
                    if (state == BluetoothDevice.BOND_BONDED && startedL.compareAndSet(false, true)) {
                        val ok = bondLe(lDev)
                        Log.i(TAG, "XM4 auto-chain _L createBond -> $ok")
                        if (!ok) done.countDown()
                    } else if (state == BluetoothDevice.BOND_NONE && prev == BluetoothDevice.BOND_BONDING) {
                        if (retriedR.compareAndSet(false, true)) {
                            Thread {
                                runCatching { Thread.sleep(1500) }
                                if (done.count > 0) {
                                    val ok = bondLe(rDev)
                                    Log.i(TAG, "XM4 retry _R createBond -> $ok")
                                    if (!ok) done.countDown()
                                }
                            }.start()
                        } else {
                            done.countDown()
                        }
                    }
                } else if (addr.equals(lMac, true)) {
                    if (state == BluetoothDevice.BOND_BONDED) {
                        success.set(true)
                        done.countDown()
                    } else if (state == BluetoothDevice.BOND_NONE && prev == BluetoothDevice.BOND_BONDING) {
                        if (retriedL.compareAndSet(false, true)) {
                            val ok = bondLe(lDev)
                            Log.i(TAG, "XM4 retry _L createBond -> $ok")
                            if (!ok) done.countDown()
                        } else {
                            done.countDown()
                        }
                    }
                }
            }
        }

        val filter = android.content.IntentFilter(BluetoothDevice.ACTION_BOND_STATE_CHANGED)
        try {
            if (Build.VERSION.SDK_INT >= 33) {
                ctx.registerReceiver(rx, filter, Context.RECEIVER_EXPORTED)
            } else {
                ctx.registerReceiver(rx, filter)
            }
            // Wait for both buds to emit AD Flag 0x06 + CSIP RSI after peer closes Classic RFCOMM.
            Thread.sleep(5000)
            val okR = bondLe(rDev)
            Log.i(TAG, "XM4 auto-pair _R (random) createBond -> $okR")
            if (!okR) return false
            done.await(50, TimeUnit.SECONDS)
            return success.get() ||
                (rDev.bondState == BluetoothDevice.BOND_BONDED && lDev.bondState == BluetoothDevice.BOND_BONDED)
        } catch (t: Throwable) {
            Log.w(TAG, "XM4 auto-pair failed", t)
            return false
        } finally {
            runCatching { ctx.unregisterReceiver(rx) }
        }
    }

    @JvmStatic
    fun supportsXm4Routing(): Boolean = Build.VERSION.SDK_INT >= 37

    @SuppressLint("MissingPermission")
    private fun holdTransientAudioFocus(ctx: Context): Pair<AudioManager, AudioFocusRequest>? {
        val am = ctx.getSystemService(AudioManager::class.java) ?: return null
        val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build()
            )
            .setWillPauseWhenDucked(true)
            .setOnAudioFocusChangeListener { }
            .build()
        val granted = runCatching { am.requestAudioFocus(req) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED }
            .getOrDefault(false)
        if (!granted) return null
        // Give active media players a short window to pause before the first LE bud connects,
        // preventing a 1-bud (#dev:1) LC3 start followed by mid-stream stereo reconfiguration.
        repeat(6) {
            if (!am.isMusicActive) return am to req
            runCatching { Thread.sleep(100) }
        }
        return am to req
    }

    private fun releaseTransientAudioFocus(held: Pair<AudioManager, AudioFocusRequest>?) {
        if (held == null) return
        runCatching { held.first.abandonAudioFocusRequest(held.second) }
    }

    internal enum class Xm4LeftPrimeAction { WAIT, PRIME_LEFT, DISCONNECT_R_ONCE }

    internal fun decideXm4LeftPrimeAction(
        lUp: Boolean,
        rUp: Boolean,
        routed: Boolean,
        primedLeft: Boolean,
        retriedLeftFirst: Boolean
    ): Xm4LeftPrimeAction = when {
        primedLeft -> Xm4LeftPrimeAction.WAIT
        lUp && !rUp && routed -> Xm4LeftPrimeAction.PRIME_LEFT
        rUp && !retriedLeftFirst -> Xm4LeftPrimeAction.DISCONNECT_R_ONCE
        else -> Xm4LeftPrimeAction.WAIT
    }

    /**
     * Reads who currently owns CIS ID 0 ("L", "R", or null) from dumpsys bluetooth_manager.
     * Requires Manifest.permission.DUMP; drains the rest of the stream cleanly so dumpsys never blocks.
     */
    private fun readCis0Owner(
        ctx: Context, budL: BluetoothDevice, budR: BluetoothDevice, requireStereo: Boolean = false
    ): String? {
        if (ctx.checkSelfPermission(android.Manifest.permission.DUMP) !=
            android.content.pm.PackageManager.PERMISSION_GRANTED
        ) return null
        return runCatching {
            val proc = ProcessBuilder("/system/bin/dumpsys", "-t", "3", "bluetooth_manager")
                .redirectErrorStream(true).start()
            try {
                val owner = proc.inputStream.use { stream ->
                    val parsed = StreamHealth.parseCis0Owner(
                        stream.bufferedReader().lineSequence(),
                        budL.address,
                        budR.address,
                        requireStereo
                    )
                    val buf = ByteArray(32768)
                    while (stream.read(buf) >= 0) { /* discard */ }
                    parsed
                }
                if (!proc.waitFor(1, TimeUnit.SECONDS) || proc.exitValue() != 0) null else owner
            } finally {
                proc.destroy()
            }
        }.getOrNull()
    }

    internal fun xm4PrimeSucceeded(
        joined: Boolean, canVerify: Boolean, before: String?, after: String?
    ): Boolean = joined && (!canVerify || (before == "L" && after == "L"))

    /** Establish the requested L then R order at connection time. Order alone cannot predict distortion. */
    @SuppressLint("MissingPermission")
    private fun primeXm4LeftCis0(
        ctx: Context,
        budR: BluetoothDevice,
        budL: BluetoothDevice,
        isRConnected: () -> Boolean = { EarbudLinkReceiver.leConnected(budR) },
        connectR: () -> Unit
    ): Long {
        val canVerifyCis0 = ctx.checkSelfPermission(android.Manifest.permission.DUMP) ==
            android.content.pm.PackageManager.PERMISSION_GRANTED
        val sampleRate = 48_000
        // Keep ~250 ms buffer so periodic dumpsys verification never causes an underrun.
        val minBuf = AudioTrack.getMinBufferSize(
            sampleRate,
            AudioFormat.CHANNEL_OUT_STEREO,
            AudioFormat.ENCODING_PCM_16BIT
        ).coerceAtLeast(48_000)
        val track = runCatching {
            AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                        .build()
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(sampleRate)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                        .build()
                )
                .setBufferSizeInBytes(minBuf)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()
        }.getOrNull() ?: run {
            runCatching { connectR() }
            return 0L
        }
        return try {
            // 1 LSB (-90 dBFS) is inaudible while guaranteeing AudioFlinger wakes the BLE output.
            val chunk = ShortArray(960 * 2) { 1 } // 20 ms stereo at 48 kHz
            track.play()
            // Phase 1: wait by wall clock until Left ACTUALLY owns CIS ID 0 (verified via dumpsys
            // when DUMP permission is granted, otherwise a safe 1.4 s wall-clock fallback).
            val phase1StartMs = SystemClock.elapsedRealtime()
            val phase1DeadlineMs = phase1StartMs + if (canVerifyCis0) 3_500L else 1_400L
            var lastCisCheckMs = 0L
            var cis0BeforeR: String? = null
            while (SystemClock.elapsedRealtime() < phase1DeadlineMs) {
                track.write(chunk, 0, chunk.size)
                val now = SystemClock.elapsedRealtime()
                if (canVerifyCis0 && now - phase1StartMs >= 250L && now - lastCisCheckMs >= 250L) {
                    lastCisCheckMs = now
                    cis0BeforeR = readCis0Owner(ctx, budL, budR)
                    if (cis0BeforeR == "L") break
                }
            }
            Log.i(TAG, "XM4 L-first phase1 done elapsed=${SystemClock.elapsedRealtime() - phase1StartMs}ms cis0=$cis0BeforeR")

            // Phase 2: connect Right while still streaming so Right's ASE claims CIS ID 1.
            var lastConnectMs = 0L
            var rJoinedMs = 0L
            var lastVerifyMs = 0L
            var cis0AfterR: String? = null
            var joinDeadlineMs = SystemClock.elapsedRealtime() + 6_500L
            while (SystemClock.elapsedRealtime() < joinDeadlineMs) {
                val now = SystemClock.elapsedRealtime()
                if (isRConnected()) {
                    if (rJoinedMs == 0L) {
                        rJoinedMs = now
                        // Give stereo CIG setup (ConfigCodec/QoS/Enable/CreateCIS) up to 3.5 s to settle.
                        joinDeadlineMs = maxOf(joinDeadlineMs, rJoinedMs + 3_500L)
                    }
                    val sinceJoin = now - rJoinedMs
                    if (!canVerifyCis0) {
                        if (sinceJoin >= 900L) break
                    } else if (sinceJoin >= 600L && now - lastVerifyMs >= 300L) {
                        lastVerifyMs = now
                        cis0AfterR = readCis0Owner(ctx, budL, budR, requireStereo = true)
                        if (cis0AfterR == "L") break
                        if (sinceJoin >= 3_500L) break
                    }
                } else {
                    rJoinedMs = 0L
                    cis0AfterR = null
                    if (now - lastConnectMs >= 2_500L) {
                        lastConnectMs = now
                        runCatching { connectR() }
                    }
                }
                track.write(chunk, 0, chunk.size)
            }
            val settled = rJoinedMs != 0L && (
                cis0AfterR == "L" || SystemClock.elapsedRealtime() - rJoinedMs >= 900L
            )
            if (canVerifyCis0 && settled && cis0AfterR == null) {
                cis0AfterR = readCis0Owner(ctx, budL, budR, requireStereo = true)
            }
            val joined = settled && isRConnected()
            val ok = xm4PrimeSucceeded(joined, canVerifyCis0, cis0BeforeR, cis0AfterR)
            Log.i(TAG, "XM4 L-first prime ok=$ok rJoined=$joined verify=$canVerifyCis0 cis0Before=$cis0BeforeR cis0After=$cis0AfterR")
            if (ok) SystemClock.elapsedRealtime() else 0L
        } catch (t: Throwable) {
            Log.w(TAG, "XM4 L-first CIS 0/1 prime failed", t)
            0L
        } finally {
            runCatching { track.stop() }
            runCatching { track.release() }
            runCatching { if (!isRConnected()) connectR() }
        }
    }

    /**
     * Used by :le_keep when the OS auto-connects WF-1000XM4 LE Audio (e.g., case open or
     * PC -> phone handoff) so Left claims CIS ID 0 and Right joins as CIS ID 1 without
     * needing the user to tap "LE 오디오로 연결" inside Sony Light.
     */
    @RequiresApi(37)
    @SuppressLint("MissingPermission")
    internal fun primeXm4AutoConnect(ctx: Context, leProxy: android.bluetooth.BluetoothLeAudio): Boolean {
        if (Build.VERSION.SDK_INT < 37 || !Xm4LowLatency.hasBtConnect(ctx)) return false
        val bt = ctx.getSystemService(BluetoothManager::class.java)?.adapter ?: return false
        val resolved = resolvedXm4LeBuds(bt, ctx)
        val budL = resolved.firstOrNull { it.first == "L" }?.second ?: return false
        val budR = resolved.firstOrNull { it.first == "R" }?.second ?: return false
        val buds = listOf(budL, budR)
        val manager = ctx.getSystemService(android.companion.CompanionDeviceManager::class.java) ?: return false
        val linked = manager.myAssociations.mapNotNull { it.deviceMacAddress?.toString()?.uppercase() }.toSet()
        if (budL.address.uppercase() !in linked || budR.address.uppercase() !in linked) return false
        val classicUp = bt.bondedDevices.orEmpty().any {
            normalizeSonyName(resolvedDeviceName(it, ctx)).equals("WF-1000XM4", true) &&
                !Xm4LowLatency.isXm4LeName(resolvedDeviceName(it, ctx)) &&
                isDeviceConnected(it)
        }
        val lUpNow = leProxy.getConnectionState(budL) == BluetoothProfile.STATE_CONNECTED
        val rUpNow = leProxy.getConnectionState(budR) == BluetoothProfile.STATE_CONNECTED
        if (!Xm4LowLatency.shouldAutoPrimeXm4Left(
                sdkInt = Build.VERSION.SDK_INT,
                autoPrimeEnabled = true,
                primedThisSession = false,
                lConnected = lUpNow,
                rConnected = rUpNow,
                routed = Xm4Live.routed(ctx, buds),
                classicConnected = classicUp
            )
        ) return false

        fun invokeBud(dev: BluetoothDevice, cmd: String) {
            val res = BluetoothDevice::class.java.getMethod(cmd).invoke(dev)
            Log.i(TAG, "XM4 auto-prime $cmd result=$res")
        }

        val heldFocus = holdTransientAudioFocus(ctx)
        var primeDoneMs = 0L
        try {
            Log.i(TAG, "XM4 auto-prime starting: disconnecting R once so L claims CIS 0")
            runCatching { invokeBud(budR, "disconnect") }
            val waitDeadline = SystemClock.elapsedRealtime() + 5_000L
            var readyForPrime = false
            while (SystemClock.elapsedRealtime() < waitDeadline) {
                val lUp = leProxy.getConnectionState(budL) == BluetoothProfile.STATE_CONNECTED
                val rUp = leProxy.getConnectionState(budR) == BluetoothProfile.STATE_CONNECTED
                if (!lUp) {
                    Log.i(TAG, "XM4 auto-prime aborted: L disconnected")
                    return false
                }
                if (!rUp && Xm4Live.routed(ctx, buds)) {
                    readyForPrime = true
                    break
                }
                runCatching { Thread.sleep(100) }
            }
            if (!readyForPrime) {
                Log.w(TAG, "XM4 auto-prime timed out waiting for R disconnect")
                if (leProxy.getConnectionState(budR) != BluetoothProfile.STATE_CONNECTED) {
                    runCatching { invokeBud(budR, "connect") }
                }
                return false
            }
            primeDoneMs = primeXm4LeftCis0(
                ctx = ctx,
                budR = budR,
                budL = budL,
                isRConnected = { leProxy.getConnectionState(budR) == BluetoothProfile.STATE_CONNECTED },
                connectR = { invokeBud(budR, "connect") }
            )
            if (primeDoneMs > 0L) {
                val settleMs = 2_500L - (SystemClock.elapsedRealtime() - primeDoneMs)
                if (settleMs > 0L) runCatching { Thread.sleep(settleMs) }
            }
            return primeDoneMs > 0L && buds.all {
                leProxy.getConnectionState(it) == BluetoothProfile.STATE_CONNECTED
            }
        } catch (t: Throwable) {
            Log.w(TAG, "XM4 auto-prime failed", t)
            if (leProxy.getConnectionState(budL) == BluetoothProfile.STATE_CONNECTED &&
                leProxy.getConnectionState(budR) != BluetoothProfile.STATE_CONNECTED
            ) {
                runCatching { invokeBud(budR, "connect") }
            }
            return false
        } finally {
            releaseTransientAudioFocus(heldFocus)
        }
    }

    /**
     * Re-opens the WF-1000XM4 LE Audio link immediately so a changed low-latency
     * (GAME/BN=1 vs MEDIA/BN=2) or L->R vs OS-default order setting takes effect.
     * Returns null on success or a Korean error message.
     */
    @RequiresApi(37)
    @SuppressLint("MissingPermission")
    internal fun reapplyXm4LeMode(
        ctx: Context,
        leProxy: android.bluetooth.BluetoothLeAudio,
        leftFirst: Boolean
    ): String? {
        if (Build.VERSION.SDK_INT < 37 || !Xm4LowLatency.hasBtConnect(ctx)) {
            return "블루투스 권한을 확인하세요."
        }
        val bt = ctx.getSystemService(BluetoothManager::class.java)?.adapter
            ?: return "블루투스를 켜 주세요."
        val resolved = resolvedXm4LeBuds(bt, ctx)
        val budL = resolved.firstOrNull { it.first == "L" }?.second
            ?: return "WF-1000XM4(LE Audio)_L을 먼저 등록하세요."
        val budR = resolved.firstOrNull { it.first == "R" }?.second
            ?: return "WF-1000XM4(LE Audio)_R을 먼저 등록하세요."
        val manager = ctx.getSystemService(android.companion.CompanionDeviceManager::class.java)
            ?: return "기기 연동 정보를 확인할 수 없습니다."
        val linked = manager.myAssociations.mapNotNull { it.deviceMacAddress?.toString()?.uppercase() }.toSet()
        if (budL.address.uppercase() !in linked || budR.address.uppercase() !in linked) {
            return "LE 오디오로 연결 버튼을 한 번 눌러 양쪽 기기 연동을 먼저 승인해 주세요."
        }
        fun invokeBud(dev: BluetoothDevice, cmd: String) {
            val res = BluetoothDevice::class.java.getMethod(cmd).invoke(dev)
            Log.i(TAG, "XM4 reapply(leftFirst=$leftFirst) $cmd result=$res")
        }
        val heldFocus = holdTransientAudioFocus(ctx)
        return try {
            // Always tear down both buds first so any existing CIG (e.g. R=CIS 0) or
            // CSIP active-lead group disconnect cannot abort L-first reordering.
            runCatching { invokeBud(budR, "disconnect") }
            runCatching { invokeBud(budL, "disconnect") }
            val downDeadline = SystemClock.elapsedRealtime() + 4_500L
            while (SystemClock.elapsedRealtime() < downDeadline) {
                val lDown = leProxy.getConnectionState(budL) == BluetoothProfile.STATE_DISCONNECTED
                val rDown = leProxy.getConnectionState(budR) == BluetoothProfile.STATE_DISCONNECTED
                if (lDown && rDown) break
                runCatching { Thread.sleep(150) }
            }
            runCatching { Thread.sleep(500) }
            if (leftFirst) {
                runCatching { invokeBud(budL, "connect") }
                val buds = listOf(budL, budR)
                val lDeadline = SystemClock.elapsedRealtime() + 6_000L
                var retriedDisconnectR = false
                var readyForPrime = false
                while (SystemClock.elapsedRealtime() < lDeadline) {
                    val lUp = leProxy.getConnectionState(budL) == BluetoothProfile.STATE_CONNECTED
                    val rUp = leProxy.getConnectionState(budR) == BluetoothProfile.STATE_CONNECTED
                    val routed = Xm4Live.routed(ctx, buds)
                    when (decideXm4LeftPrimeAction(lUp, rUp, routed, false, retriedDisconnectR)) {
                        Xm4LeftPrimeAction.PRIME_LEFT -> {
                            readyForPrime = true
                            break
                        }
                        Xm4LeftPrimeAction.DISCONNECT_R_ONCE -> {
                            retriedDisconnectR = true
                            runCatching { invokeBud(budR, "disconnect") }
                        }
                        Xm4LeftPrimeAction.WAIT -> {}
                    }
                    runCatching { Thread.sleep(120) }
                }
                if (!readyForPrime) {
                    Log.w(TAG, "XM4 reapply(leftFirst=true) timed out waiting for solo L route")
                    return "L→R 재정렬을 완료하지 못했습니다. 다시 시도해 주세요."
                }
                val primeDoneMs = primeXm4LeftCis0(
                    ctx = ctx,
                    budR = budR,
                    budL = budL,
                    isRConnected = { leProxy.getConnectionState(budR) == BluetoothProfile.STATE_CONNECTED },
                    connectR = { invokeBud(budR, "connect") }
                )
                return if (primeDoneMs > 0L && buds.all {
                        leProxy.getConnectionState(it) == BluetoothProfile.STATE_CONNECTED
                    }
                ) {
                    null
                } else {
                    "L→R 재정렬을 완료하지 못했습니다. 다시 시도해 주세요."
                }
            }
            // Reconnect in OS-default R-then-L order without L-first silent priming.
            runCatching { invokeBud(budR, "connect") }
            runCatching { Thread.sleep(350) }
            runCatching { invokeBud(budL, "connect") }
            val upDeadline = SystemClock.elapsedRealtime() + 8_000L
            while (SystemClock.elapsedRealtime() < upDeadline) {
                val lUp = leProxy.getConnectionState(budL) == BluetoothProfile.STATE_CONNECTED
                val rUp = leProxy.getConnectionState(budR) == BluetoothProfile.STATE_CONNECTED
                if (lUp && rUp) return null
                runCatching { Thread.sleep(200) }
            }
            "양쪽 이어버드 재연결을 확인하지 못했습니다."
        } finally {
            if (leProxy.getConnectionState(budL) != BluetoothProfile.STATE_CONNECTED) {
                runCatching { invokeBud(budL, "connect") }
            }
            if (leProxy.getConnectionState(budR) != BluetoothProfile.STATE_CONNECTED) {
                runCatching { invokeBud(budR, "connect") }
            }
            releaseTransientAudioFocus(heldFocus)
        }
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun selectXm4Route(mac: String, le: Boolean, prepare: Boolean): String {
        val ctx = appContext ?: return "앱을 다시 열어 주세요."
        val bt = adapter() ?: return "블루투스를 켜 주세요."
        if (Build.VERSION.SDK_INT < 37) return "블루투스 설정에서 연결할 기기를 선택하세요."
        return try {
            val classic = bt.bondedDevices.singleOrNull {
                it.address.equals(mac, true) && normalizeSonyName(resolvedDeviceName(it)).equals("WF-1000XM4", true)
            } ?: return "WF-1000XM4를 먼저 등록하세요."
            val resolvedBuds = resolvedXm4LeBuds(bt, ctx)
            val buds = resolvedBuds.map { it.second }
            if (le && buds.size != 2) {
                return if (resolvedBuds.any { it.first == "R" }) {
                    "블루투스 설정에서 WF-1000XM4(LE Audio)_L을 등록하세요. 계속 실패하면 블루투스를 껐다 켠 뒤 다시 시도하세요."
                } else {
                    "블루투스 설정에서 WF-1000XM4(LE Audio)_R을 먼저 등록한 뒤 _L을 등록하세요."
                }
            }
            fun classicUp() = a2dp?.connectedDevices?.contains(classic) == true
            fun liveBuds() = buds.filter { EarbudLinkReceiver.leConnected(it) }
            fun leDown() = buds.all { EarbudLinkReceiver.leDisconnected(it) } && !Xm4Live.routed(ctx, buds)
            fun ready() = if (le) liveBuds().size == 2 && !classicUp() &&
                !isDeviceConnected(classic) && Xm4Live.routed(ctx, buds)
                else classicUp() && leDown()
            val manager = ctx.getSystemService(android.companion.CompanionDeviceManager::class.java)
            fun linked() = manager.myAssociations.mapNotNull { it.deviceMacAddress?.toString()?.uppercase() }
            fun request(dev: BluetoothDevice, command: String) {
                val result = BluetoothDevice::class.java.getMethod(command).invoke(dev)
                Log.i(TAG, "XM4 route le=$le $command result=$result")
            }
            if (prepare) {
                Xm4AutoReconnect.setClassicPreferred(ctx, !le)
                if (le && ready()) return ""
                val known = linked()
                val missing = (listOf(classic) + if (le) buds else liveBuds()).filterNot {
                    it.address.uppercase() in known
                }.map { resolvedDeviceName(it, ctx).ifEmpty { it.address } to it.address }
                MainActivity.approveRoute(missing)?.let { return it }
                if (le && liveBuds().isNotEmpty()) return ""
                if (!le) {
                    Xm4LowLatency.release(ctx)
                    // A group disconnect is asynchronous. DISCONNECTING is not
                    // permission to start A2DP, even if both buds left CONNECTED.
                    if (!leDown()) {
                        liveBuds().forEach { request(it, "disconnect") }
                        var stable = 0
                        for (tick in 0 until 48) {
                            Thread.sleep(250)
                            if (tick == 12) liveBuds().forEach { request(it, "disconnect") }
                            stable = if (leDown()) stable + 1 else 0
                            if (stable >= 4) break
                        }
                        if (stable < 4) return "양쪽 LE 오디오 연결이 종료되지 않아 전환을 중단했습니다."
                    }
                }
                // The mode command requires a temporary Classic control path.
                if (!classicUp()) {
                    request(classic, "connect")
                    repeat(40) {
                        if (classicUp()) {
                            // Sound Connect competes for channel 9 just after A2DP comes up.
                            Thread.sleep(1500)
                            return "MODE"
                        }
                        Thread.sleep(250)
                    }
                    return "일반 블루투스 제어 연결을 열지 못했습니다."
                }
                return "MODE"
            }
            if (ready()) return ""
            val lowLatency = Xm4LowLatency.isLowLatencyEnabled(ctx)
            val leftFirst = Xm4LowLatency.isLeftFirstEnabled(ctx)
            if (le && lowLatency) Xm4LowLatency.armFromForeground(ctx, pendingConnect = true)
            else Xm4LowLatency.release(ctx)
            Xm4AutoReconnect.setClassicPreferred(ctx, !le)
            val heldFocus = if (le) holdTransientAudioFocus(ctx) else null
            try {
                val budL = resolvedBuds.firstOrNull { it.first == "L" }?.second
                val budR = resolvedBuds.firstOrNull { it.first == "R" }?.second
                val connectOrder = if (le && leftFirst) listOfNotNull(budL, budR) else buds
                var stable = 0
                var lastRequest = ""
                var lastRequestMs = 0L
                var primedLeft = false
                var primeDoneMs = 0L
                var retriedLeftFirst = false
                val deadlineMs = SystemClock.elapsedRealtime() + 24_000L
                while (SystemClock.elapsedRealtime() < deadlineMs) {
                    val now = SystemClock.elapsedRealtime()
                    val classicActive = classicUp() || isDeviceConnected(classic)
                    val next = if (le) {
                        if (classicActive) "dropClassic" else "joinLe"
                    } else if (liveBuds().isNotEmpty()) "dropLe" else "joinClassic"

                    if (le && leftFirst && !classicActive && !primedLeft && budL != null && budR != null) {
                        val lUp = EarbudLinkReceiver.leConnected(budL)
                        val rUp = EarbudLinkReceiver.leConnected(budR)
                        when (decideXm4LeftPrimeAction(lUp, rUp, Xm4Live.routed(ctx, buds), primedLeft, retriedLeftFirst)) {
                            Xm4LeftPrimeAction.PRIME_LEFT -> {
                                primedLeft = true
                                primeDoneMs = primeXm4LeftCis0(ctx, budR, budL) { request(budR, "connect") }
                                lastRequestMs = SystemClock.elapsedRealtime()
                                continue
                            }
                            Xm4LeftPrimeAction.DISCONNECT_R_ONCE -> {
                                retriedLeftFirst = true
                                Log.i(TAG, "XM4 R connected before L prime (lUp=$lUp); disconnecting R once so L claims CIS 0")
                                request(budR, "disconnect")
                                lastRequestMs = now
                                Thread.sleep(250)
                                continue
                            }
                            Xm4LeftPrimeAction.WAIT -> {}
                        }
                    }

                    if (next != lastRequest || now - lastRequestMs >= 4000L) {
                        lastRequest = next
                        lastRequestMs = now
                        if (le) {
                            if (classicActive) request(classic, "disconnect")
                            else {
                                val target = if (leftFirst && !primedLeft && budL != null && !EarbudLinkReceiver.leConnected(budL)) {
                                    budL
                                } else {
                                    connectOrder.firstOrNull { !EarbudLinkReceiver.leConnected(it) }
                                }
                                target?.let { request(it, "connect") }
                            }
                        } else {
                            val remaining = liveBuds()
                            if (remaining.isNotEmpty()) remaining.forEach { request(it, "disconnect") }
                            else if (!classicUp() && leDown()) request(classic, "connect")
                        }
                    }
                    val fastPoll = le && leftFirst && !classicActive && !primedLeft && budL != null && budR != null
                    Thread.sleep(if (fastPoll) 60L else 250L)
                    stable = if (ready()) stable + 1 else 0
                    val primeSettled = primeDoneMs == 0L || SystemClock.elapsedRealtime() - primeDoneMs >= 2500L
                    if (stable >= 5 && primeSettled) return ""
                }
                if (le) Xm4LowLatency.release(ctx)
                return if (le) "LE 오디오 연결을 확인하지 못했습니다. LE 오디오 설정과 양쪽 등록을 확인하세요."
                else "일반 블루투스 연결을 확인하지 못했습니다."
            } finally {
                releaseTransientAudioFocus(heldFocus)
            }
        } catch (e: Exception) {
            Log.w(TAG, "XM4 route failed", e)
            "XM4 연결 전환에 실패했습니다. 다시 시도해 주세요."
        }
    }

    @Volatile
    internal var budCharging = false
        private set

    @JvmStatic
    fun reportBudCharging(charging: Boolean) {
        if (budCharging == charging) return
        budCharging = charging
        EarbudLinkReceiver.chargingChanged()
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun connect(mac: String): String = connectWithExclude(mac, "")

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun connectWithExclude(mac: String, excludeMac: String): String {
        disconnect()
        val bt = adapter() ?: return "ERR:블루투스 어댑터를 찾을 수 없습니다."
        return try {
            val primary = bt.getRemoteDevice(mac)
            try {
                bt.cancelDiscovery()
            } catch (_: Throwable) {
            }

            // Collect primary + any bonded sibling MACs for the same Sony TWS pair (L/R buds)
            val candidates = ArrayList<BluetoothDevice>()
            candidates.add(primary)
            val targetNorm = normalizeSonyName(primary.name ?: "").uppercase()
            if (targetNorm.isNotEmpty() && isLikelySony(targetNorm)) {
                val bonded = bt.bondedDevices ?: emptySet()
                for (dev in bonded) {
                    if (dev.address.equals(mac, ignoreCase = true)) continue
                    val dn = normalizeSonyName(dev.name ?: "").uppercase()
                    if (dn == targetNorm) {
                        candidates.add(dev)
                    }
                }
            }
            // An unresponsive GATT endpoint can still report a connected audio profile.
            // Try the other bud first on failover, retaining the original as a fallback.
            candidates.sortWith(
                compareBy<BluetoothDevice> { excludeMac.isNotEmpty() && it.address.equals(excludeMac, ignoreCase = true) }
                    .thenByDescending { hasMdrUuid(it) }
                    .thenByDescending { isDeviceConnected(it) }
            )

            // In classic-only mode the two XM6 GATT attempts each time out after 5s.
            val classicXm6 = targetNorm == "WF-1000XM6" && runCatching {
                val proxy = a2dp ?: return@runCatching false
                candidates.any {
                    val st = proxy.getConnectionState(it)
                    st == BluetoothProfile.STATE_CONNECTED || st == BluetoothProfile.STATE_CONNECTING
                }
            }.getOrDefault(false)
            if (targetNorm == "WF-1000XM4") {
                val classic = candidates.filter { it.type != BluetoothDevice.DEVICE_TYPE_LE }
                val rf = tryRfcommAll(classic, retryV2 = true)
                return rf.first?.let { "OK:$it" }
                    ?: "ERR:제어 연결에 실패했습니다. Sony Sound Connect의 연결을 해제한 뒤 다시 시도하세요."
            }
            val bleFirst = !classicXm6 && prefersBleFirst(candidates)
            Log.i(TAG, "Connecting to ${primary.name} candidates=${candidates.map { it.address }} exclude=$excludeMac bleFirst=$bleFirst")

            if (bleFirst) {
                // 1. Try BLE GATT across all sibling buds first (fast for WF-1000XM6 / LE Audio)
                var lastBleErr = ""
                for (dev in candidates) {
                    val err = connectBleGatt(dev)
                    if (err == null) {
                        return "OK:Android BLE GATT"
                    }
                    Log.w(TAG, "BLE GATT failed on ${dev.address}: $err")
                    lastBleErr = err
                }
                // 2. Fallback to Classic RFCOMM
                val rf = tryRfcommAll(candidates)
                if (rf.first != null) {
                    return "OK:${rf.first}"
                }
                return "ERR:연결할 수 없습니다 (BLE: $lastBleErr)"
            } else {
                // 1. Classic devices (e.g. WF-1000XM4): try RFCOMM first
                val rf = tryRfcommAll(candidates)
                if (rf.first != null) {
                    return "OK:${rf.first}"
                }
                // 2. Fallback to BLE GATT (only on currently connected LE/DUAL endpoints to avoid 5s timeouts on offline companion buds)
                var lastBleErr = ""
                for (dev in candidates) {
                    if (dev.type == BluetoothDevice.DEVICE_TYPE_CLASSIC) continue
                    if (!isDeviceConnected(dev)) continue
                    val err = connectBleGatt(dev)
                    if (err == null) {
                        return "OK:Android BLE GATT"
                    }
                    lastBleErr = err
                }
                return if (lastBleErr.isNotEmpty()) {
                    "ERR:연결할 수 없습니다 (${rf.second} / BLE: $lastBleErr)"
                } else {
                    "ERR:${rf.second}"
                }
            }
        } catch (se: SecurityException) {
            "ERR:블루투스 권한(BLUETOOTH_CONNECT)이 필요합니다."
        } catch (t: Throwable) {
            "ERR:${t.message ?: "연결 실패"}"
        }
    }

    private var transportEpoch = 0L

    @SuppressLint("MissingPermission")
    private fun tryRfcommAll(candidates: List<BluetoothDevice>, retryV2: Boolean = false): Pair<String?, String> {
        val epoch = synchronized(lock) { transportEpoch }
        val started = android.os.SystemClock.elapsedRealtime()
        for (dev in candidates) {
            // Pure-LE devices (e.g. WF-1000XM4(LE Audio)_L/_R) cannot accept Classic RFCOMM;
            // skipping them avoids 13s of futile BR/EDR SDP PAGE_TIMEOUTs.
            if (dev.type == BluetoothDevice.DEVICE_TYPE_LE) continue
            val services = if (retryV2) listOf(UUID_MDR_V2, UUID_MDR_V2, UUID_MDR_V2)
                else listOf(UUID_MDR_V2, UUID_MDR_V1)
            for ((attempt, uuid) in services.withIndex()) {
                if (retryV2 && attempt > 0) {
                    if (android.os.SystemClock.elapsedRealtime() - started > 6000) break
                    Thread.sleep(if (attempt == 1) 450L else 1200L)
                }
                synchronized(lock) { if (transportEpoch != epoch) return null to "연결 취소" }
                var candidate: BluetoothSocket? = null
                try {
                    candidate = dev.createRfcommSocketToServiceRecord(uuid)
                    candidate.connect()
                    synchronized(lock) {
                        if (transportEpoch != epoch) {
                            candidate.close()
                            return null to "연결 취소"
                        }
                        socket = candidate
                        connectedMac = dev.address
                        rfcommRxQueue.clear()
                        rfcommClosed = false
                    }
                    startRfcommReader(candidate)
                    return (if (uuid == UUID_MDR_V2) "Android RFCOMM v2" else "Android RFCOMM v1") to ""
                } catch (e: Exception) {
                    Log.w(TAG, "RFCOMM attempt ${attempt + 1}: ${e.message}")
                    runCatching { candidate?.close() }
                }
            }
        }
        return null to "RFCOMM 연결 실패"
    }

    private fun startRfcommReader(sock: BluetoothSocket) {
        val thread = Thread({
            val buf = ByteArray(2048)
            try {
                val input = sock.inputStream
                while (socket === sock) {
                    val n = input.read(buf)
                    if (n < 0) break
                    if (n > 0) {
                        var added = false
                        synchronized(lock) {
                            if (socket === sock) {
                                rfcommRxQueue.add(buf.copyOf(n))
                                added = true
                            }
                        }
                        if (added) wakeReader()
                    }
                }
            } catch (_: IOException) {
            } finally {
                synchronized(lock) { if (socket === sock) rfcommClosed = true }
                wakeReader()
            }
        }, "SonyLight-RFCOMM-RX")
        thread.isDaemon = true
        thread.start()
    }

    @SuppressLint("MissingPermission")
    private fun connectBleGatt(device: BluetoothDevice): String? {
        val ctx = appContext ?: return "Context 미초기화"
        bleRxQueue.clear()
        gattMtu = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) 247 else 23
        gattConnected = false
        gattWriteChar = null

        val readyLatch = CountDownLatch(1)
        val mtuLatch = CountDownLatch(1)
        val setupError = AtomicReference<String?>(null)

        val callback = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                if (activeCallback !== this) return
                if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                    gattConnected = true
                    Log.i(TAG, "GATT connected to ${device.address}, discovering services")
                    if (!g.discoverServices()) {
                        setupError.compareAndSet(null, "GATT 서비스 탐색 시작 실패")
                        readyLatch.countDown()
                    }
                } else {
                    Log.i(TAG, "GATT disconnected from ${device.address} status=$status state=$newState")
                    gattConnected = false
                    writeLatch?.countDown()
                    mtuLatch.countDown()
                    if (readyLatch.count > 0) {
                        setupError.compareAndSet(null, "GATT 연결 종료 (status=$status)")
                        readyLatch.countDown()
                    }
                    wakeReader()
                }
            }

            override fun onMtuChanged(g: BluetoothGatt, mtu: Int, status: Int) {
                if (activeCallback !== this) return
                Log.i(TAG, "GATT onMtuChanged mtu=$mtu status=$status")
                if (status == BluetoothGatt.GATT_SUCCESS && mtu > 23) {
                    gattMtu = mtu
                }
                mtuLatch.countDown()
            }

            override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
                if (activeCallback !== this) return
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    setupError.compareAndSet(null, "GATT 서비스 탐색 실패 (status=$status)")
                    readyLatch.countDown()
                    return
                }
                val svc = g.getService(UUID_BLE_MDR_SERVICE)
                if (svc == null) {
                    setupError.compareAndSet(null, "Sony BLE MDR 서비스 없음")
                    readyLatch.countDown()
                    return
                }
                val chars = svc.characteristics ?: emptyList()
                Log.i(
                    TAG,
                    "BLE MDR chars on ${device.address}: " +
                        chars.joinToString { "${it.uuid}(prop=0x${it.properties.toString(16)})" }
                )
                val wChar = svc.getCharacteristic(UUID_BLE_MDR_WRITE_XM6)
                    ?: svc.getCharacteristic(UUID_BLE_MDR_WRITE)
                    ?: chars.firstOrNull {
                        (it.properties and (BluetoothGattCharacteristic.PROPERTY_WRITE or BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE)) != 0
                    }
                val nChar = svc.getCharacteristic(UUID_BLE_MDR_NOTIFY_XM6)
                    ?: svc.getCharacteristic(UUID_BLE_MDR_NOTIFY)
                    ?: chars.firstOrNull {
                        (it.properties and (BluetoothGattCharacteristic.PROPERTY_NOTIFY or BluetoothGattCharacteristic.PROPERTY_INDICATE)) != 0
                    }

                if (wChar == null || nChar == null) {
                    setupError.compareAndSet(null, "BLE MDR 특성 누락")
                    readyLatch.countDown()
                    return
                }

                gattWriteChar = wChar
                g.setCharacteristicNotification(nChar, true)
                val cccd = nChar.getDescriptor(UUID_CCCD)
                if (cccd == null) {
                    readyLatch.countDown()
                    return
                }
                val ok = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    g.writeDescriptor(cccd, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE) == BluetoothGatt.GATT_SUCCESS
                } else {
                    @Suppress("DEPRECATION")
                    cccd.value = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                    @Suppress("DEPRECATION")
                    g.writeDescriptor(cccd)
                }
                if (!ok) {
                    setupError.compareAndSet(null, "BLE 알림 구독 실패")
                    readyLatch.countDown()
                }
            }

            override fun onDescriptorWrite(
                g: BluetoothGatt,
                descriptor: BluetoothGattDescriptor,
                status: Int
            ) {
                if (activeCallback !== this) return
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    setupError.compareAndSet(null, "CCCD 쓰기 실패 (status=$status)")
                }
                readyLatch.countDown()
            }

            override fun onCharacteristicWrite(
                g: BluetoothGatt,
                characteristic: BluetoothGattCharacteristic,
                status: Int
            ) {
                if (activeCallback !== this) return
                writeSuccess = (status == BluetoothGatt.GATT_SUCCESS)
                writeLatch?.countDown()
            }

            override fun onCharacteristicChanged(
                g: BluetoothGatt,
                characteristic: BluetoothGattCharacteristic,
                value: ByteArray
            ) {
                if (activeCallback !== this) return
                if (value.isNotEmpty()) {
                    bleRxQueue.add(value.copyOf())
                    wakeReader()
                }
            }

            @Deprecated("Deprecated in Android 13")
            @Suppress("DEPRECATION")
            override fun onCharacteristicChanged(
                g: BluetoothGatt,
                characteristic: BluetoothGattCharacteristic
            ) {
                if (activeCallback !== this) return
                val value = characteristic.value
                if (value != null && value.isNotEmpty()) {
                    bleRxQueue.add(value.copyOf())
                    wakeReader()
                }
            }
        }

        activeCallback = callback
        val g = device.connectGatt(ctx, false, callback, BluetoothDevice.TRANSPORT_LE)
            ?: return "connectGatt 실패"
        synchronized(lock) {
            gatt = g
        }

        val completed = try {
            readyLatch.await(5, TimeUnit.SECONDS)
        } catch (_: InterruptedException) {
            false
        }

        val err = setupError.get()
        if (!completed || err != null || !gattConnected || gattWriteChar == null) {
            disconnect()
            return err ?: "BLE 연결 시간 초과"
        }
        // Best-effort MTU negotiation so 29-30B PERI_SET_EXTENDED_PARAM (0x3C) frames transmit cleanly in 1 write.
        try {
            if (g.requestMtu(247)) {
                mtuLatch.await(600, TimeUnit.MILLISECONDS)
            }
        } catch (_: Throwable) {
        }
        connectedMac = device.address
        Log.i(TAG, "GATT ready on ${device.address} mtu=$gattMtu")
        return null
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun disconnect() {
        synchronized(lock) {
            transportEpoch++
            activeCallback = null
            connectedMac = ""
            reportBudCharging(false)
            rfcommClosed = true
            try {
                socket?.close()
            } catch (_: Throwable) {
            }
            socket = null
            rfcommRxQueue.clear()

            gattConnected = false
            gattWriteChar = null
            writeLatch?.countDown()
            writeLatch = null
            try {
                gatt?.disconnect()
            } catch (_: Throwable) {
            }
            try {
                gatt?.close()
            } catch (_: Throwable) {
            }
            gatt = null
            bleRxQueue.clear()
        }
        wakeReader()
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun writeBytes(data: ByteArray): Boolean {
        val s = socket
        if (s != null) {
            return try {
                s.outputStream.write(data)
                s.outputStream.flush()
                true
            } catch (_: IOException) {
                false
            }
        }

        val g = gatt ?: return false
        val ch = gattWriteChar ?: return false
        if (!gattConnected) return false

        val chunkMax = (gattMtu - 3).coerceAtLeast(20)
        var offset = 0
        while (offset < data.size) {
            val end = minOf(offset + chunkMax, data.size)
            val chunk = data.copyOfRange(offset, end)
            val writeType =
                if ((ch.properties and BluetoothGattCharacteristic.PROPERTY_WRITE) != 0) {
                    BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
                } else {
                    BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
                }
            // WF-1000XM6 BLE GATT uses WRITE_TYPE_NO_RESPONSE; back-to-back writes <35ms apart
            // can collide inside the same BLE connection interval and drop the preceding ACK/frame.
            if (writeType == BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE) {
                val gap = System.currentTimeMillis() - lastBleWriteMs
                if (gap in 0 until 35) {
                    try {
                        Thread.sleep(35 - gap)
                    } catch (_: InterruptedException) {
                    }
                }
            }
            val latch = CountDownLatch(1)
            writeSuccess = false
            writeLatch = latch

            val started = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                g.writeCharacteristic(ch, chunk, writeType) == BluetoothGatt.GATT_SUCCESS
            } else {
                @Suppress("DEPRECATION")
                ch.writeType = writeType
                @Suppress("DEPRECATION")
                ch.value = chunk
                @Suppress("DEPRECATION")
                g.writeCharacteristic(ch)
            }
            if (!started) {
                writeLatch = null
                return false
            }
            val ok = try {
                latch.await(3, TimeUnit.SECONDS) && writeSuccess
            } catch (_: InterruptedException) {
                false
            }
            writeLatch = null
            if (!ok) {
                Log.w(TAG, "GATT write failed (${data.size}B chunk=${chunk.size}B mtu=$gattMtu)")
                return false
            }
            lastBleWriteMs = System.currentTimeMillis()
            offset = end
        }
        return true
    }

    /**
     * Non-blocking check + read: returns empty ByteArray if idle, non-empty on data, null on disconnect/error.
     */
    @JvmStatic
    fun readBytes(): ByteArray? {
        val s = socket
        if (s != null) {
            if (!rfcommRxQueue.isEmpty()) {
                val out = ByteArrayOutputStream()
                while (true) {
                    val pkt = rfcommRxQueue.poll() ?: break
                    out.write(pkt)
                }
                return out.toByteArray()
            }
            if (rfcommClosed || !s.isConnected) {
                return null
            }
            return ByteArray(0)
        }

        if (gatt == null || !gattConnected) {
            return null
        }
        if (bleRxQueue.isEmpty()) {
            return ByteArray(0)
        }
        val out = ByteArrayOutputStream()
        while (true) {
            val pkt = bleRxQueue.poll() ?: break
            out.write(pkt)
        }
        return out.toByteArray()
    }

    /**
     * Event-driven read: returns immediately if bytes or disconnect are ready,
     * otherwise blocks up to timeoutMs until RX data, disconnect, or wakeReader().
     */
    @JvmStatic
    fun readBytesWait(timeoutMs: Int): ByteArray? {
        val first = readBytes()
        if (first == null || first.isNotEmpty() || timeoutMs <= 0) return first
        val deadline = android.os.SystemClock.elapsedRealtime() + timeoutMs
        synchronized(rxSignal) {
            while (true) {
                val next = readBytes()
                if (next == null || next.isNotEmpty()) {
                    wakePending = false
                    return next
                }
                if (wakePending) {
                    wakePending = false
                    return ByteArray(0)
                }
                val remain = deadline - android.os.SystemClock.elapsedRealtime()
                if (remain <= 0L) return ByteArray(0)
                try {
                    rxSignal.wait(remain)
                } catch (_: InterruptedException) {
                    return ByteArray(0)
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // LE Audio Bridge helpers (passive 180F/180A monitor + LE Audio restore)
    // -------------------------------------------------------------------------

    private fun budSideLabel(rawName: String): String {
        val up = rawName.trim().uppercase()
        return when {
            up.endsWith("_L") || up.contains(")_L") -> "L"
            up.endsWith("_R") || up.contains(")_R") -> "R"
            else -> "U"
        }
    }

    private fun parseBudSpec(spec: String): List<Pair<String, String>> =
        spec.split(";").mapNotNull { part ->
            val idx = part.lastIndexOf('=')
            if (idx <= 0 || idx + 1 >= part.length) null
            else part.substring(0, idx).trim() to part.substring(idx + 1).trim()
        }

    @SuppressLint("MissingPermission")
    private fun formatLeMonitorSnapshot(): String {
        val parts = ArrayList<String>()
        var anyAlive = false
        val devices = synchronized(leMonitorLock) {
            if (leMonitorEntries.any { it.connected && it.nc != null }) parts.add("nc_ext=1")
            for (entry in leMonitorEntries) {
                val alive = entry.connected || isDeviceConnected(entry.device)
                if (alive) anyAlive = true
                if (entry.battery in 0..100) {
                    parts.add("${entry.side}=${entry.battery}")
                }
            }
            if (leMonitorModel.isNotEmpty()) parts.add("model=${leMonitorModel.replace("|", " ")}")
            if (leMonitorFw.isNotEmpty()) parts.add("fw=${leMonitorFw.replace("|", " ")}")
            leMonitorEntries.map { it.device }
        }
        // A battery GATT session can survive a switch back to Classic.
        if (anyAlive && Build.VERSION.SDK_INT >= 33 && devices.any {
                normalizeSonyName(resolvedDeviceName(it)).equals("WF-1000XM4", true)
            }) {
            anyAlive = Xm4Live.connected(appContext, devices)
            if (appContext?.let { Xm4Live.routed(it, devices) } == true) parts.add("lc3=1")
        }
        return (if (anyAlive) "1" else "0") + if (parts.isEmpty()) "" else "|" + parts.joinToString("|")
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun findLeAudioBridgeTarget(mac: String): String {
        val bt = adapter() ?: return ""
        return try {
            val primary = bt.getRemoteDevice(mac)
            val targetNorm = normalizeSonyName(resolvedDeviceName(primary)).uppercase()
            if (targetNorm.isEmpty() || !isLikelySony(targetNorm)) return ""
            val candidates = ArrayList<BluetoothDevice>()
            candidates.add(primary)
            val bonded = bt.bondedDevices ?: emptySet()
            for (dev in bonded) {
                if (dev.address.equals(mac, ignoreCase = true)) continue
                if (normalizeSonyName(resolvedDeviceName(dev)).uppercase() == targetNorm) {
                    candidates.add(dev)
                }
            }
            if (prefersBleFirst(candidates)) return ""
            val classic = candidates.firstOrNull { hasMdrUuid(it) } ?: return ""
            val xm4 = targetNorm == "WF-1000XM4" && Build.VERSION.SDK_INT >= 33
            if (isDeviceConnected(classic) && !xm4) return ""
            val leaBuds: List<Pair<String, BluetoothDevice>> = if (xm4) {
                resolvedXm4LeBuds(bt).map { (side, dev) ->
                    "WF-1000XM4(LE Audio)_$side" to dev
                }
            } else {
                candidates.filter {
                    resolvedDeviceName(it).lowercase().contains("(le audio)")
                }.sortedBy { it.address }.map { dev ->
                    resolvedDeviceName(dev).ifEmpty { dev.address } to dev
                }
            }
            val budDevs = leaBuds.map { it.second }
            if (budDevs.isEmpty() || budDevs.none { isDeviceConnected(it) }) return ""
            if (xm4 && a2dp?.connectedDevices?.contains(classic) == true &&
                appContext?.let { Xm4Live.routed(it, budDevs) } != true) return ""
            if (xm4 && !Xm4Live.connected(appContext, budDevs)) return ""
            val spec = leaBuds.joinToString(";") { (label, dev) ->
                val safeName = label.replace("|", " ").replace(";", " ").replace("=", " ")
                "$safeName=${dev.address}"
            }
            "${classic.address}|$spec"
        } catch (_: Throwable) {
            ""
        }
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun openLeBridgeMonitor(budsSpec: String): String {
        closeLeBridgeMonitor()
        val ctx = appContext ?: return "0"
        val bt = adapter() ?: return "0"
        val targets = parseBudSpec(budsSpec)
        synchronized(leMonitorLock) {
            leMonitorModel = ""
            leMonitorFw = ""
        }
        for ((rawName, bmac) in targets) {
            val dev = runCatching { bt.getRemoteDevice(bmac) }.getOrNull() ?: continue
            if (!isDeviceConnected(dev)) continue
            val entry = LeMonitorEntry(side = budSideLabel(rawName), device = dev)
            val doneLatch = CountDownLatch(1)
            val opLock = Any()
            val opQueue = ArrayDeque<() -> Unit>()
            var opInFlight = false

            fun runNextOp(g: BluetoothGatt) {
                val next = synchronized(opLock) {
                    if (opInFlight) return
                    val fn = opQueue.removeFirstOrNull()
                    if (fn != null) opInFlight = true
                    fn
                }
                if (next != null) {
                    next()
                } else {
                    doneLatch.countDown()
                }
            }

            fun finishOp(g: BluetoothGatt) {
                synchronized(opLock) { opInFlight = false }
                runNextOp(g)
            }

            fun handleRead(ch: BluetoothGattCharacteristic, value: ByteArray) {
                when (ch.uuid) {
                    UUID_BATTERY_LEVEL -> {
                        if (value.isNotEmpty()) {
                            entry.battery = value[0].toInt() and 0xFF
                        }
                        entry.refreshLatch?.countDown()
                    }
                    UUID_MODEL_NUMBER -> {
                        val s = String(value, Charsets.UTF_8).trim('\u0000', ' ')
                        if (s.isNotEmpty() && leMonitorModel.isEmpty()) leMonitorModel = s
                    }
                    UUID_FW_REVISION -> {
                        val s = String(value, Charsets.UTF_8).trim('\u0000', ' ')
                        if (s.isNotEmpty() && leMonitorFw.isEmpty()) leMonitorFw = s
                    }
                }
            }

            val cb = object : BluetoothGattCallback() {
                override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                    if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                        entry.connected = true
                        if (!g.discoverServices()) doneLatch.countDown()
                    } else {
                        entry.connected = false
                        entry.nc = null
                        entry.ncOp?.done?.countDown()
                        entry.refreshLatch?.countDown()
                        doneLatch.countDown()
                    }
                }

                override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
                    if (status != BluetoothGatt.GATT_SUCCESS) {
                        doneLatch.countDown()
                        return
                    }
                    if (Build.VERSION.SDK_INT >= 33 && dev.bondState == BluetoothDevice.BOND_BONDED) {
                        val flags = BluetoothGattCharacteristic.PROPERTY_READ or
                            BluetoothGattCharacteristic.PROPERTY_WRITE
                        entry.nc = g.getService(ncService)?.getCharacteristic(ncValue)
                            ?.takeIf { (it.properties and flags) == flags }
                    }
                    val dis = g.getService(UUID_DEVICE_INFO_SVC)
                    if (dis != null) {
                        dis.getCharacteristic(UUID_MODEL_NUMBER)?.let { ch ->
                            if (leMonitorModel.isEmpty()) {
                                synchronized(opLock) {
                                    opQueue.addLast {
                                        if (!g.readCharacteristic(ch)) finishOp(g)
                                    }
                                }
                            }
                        }
                        dis.getCharacteristic(UUID_FW_REVISION)?.let { ch ->
                            if (leMonitorFw.isEmpty()) {
                                synchronized(opLock) {
                                    opQueue.addLast {
                                        if (!g.readCharacteristic(ch)) finishOp(g)
                                    }
                                }
                            }
                        }
                    }
                    val bas = g.getService(UUID_BATTERY_SVC)
                    val bch = bas?.getCharacteristic(UUID_BATTERY_LEVEL)
                    if (bch != null) {
                        entry.batteryChar = bch
                        synchronized(opLock) {
                            opQueue.addLast {
                                if (!g.readCharacteristic(bch)) finishOp(g)
                            }
                        }
                        val cccd = bch.getDescriptor(UUID_CCCD)
                        if (cccd != null && (bch.properties and BluetoothGattCharacteristic.PROPERTY_NOTIFY) != 0) {
                            g.setCharacteristicNotification(bch, true)
                            synchronized(opLock) {
                                opQueue.addLast {
                                    val ok = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                        g.writeDescriptor(cccd, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE) == BluetoothGatt.GATT_SUCCESS
                                    } else {
                                        @Suppress("DEPRECATION")
                                        cccd.value = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                                        @Suppress("DEPRECATION")
                                        g.writeDescriptor(cccd)
                                    }
                                    if (!ok) finishOp(g)
                                }
                            }
                        }
                    }
                    runNextOp(g)
                }

                override fun onCharacteristicWrite(
                    g: BluetoothGatt, ch: BluetoothGattCharacteristic, status: Int
                ) {
                    if (ch !== entry.nc) return
                    val op = entry.ncOp?.takeIf { it.writing } ?: return
                    if (status == BluetoothGatt.GATT_SUCCESS) op.result = ByteArray(0)
                    op.done.countDown()
                }

                override fun onCharacteristicRead(
                    g: BluetoothGatt,
                    ch: BluetoothGattCharacteristic,
                    value: ByteArray,
                    status: Int
                ) {
                    if (ch.uuid == ncValue) {
                        val op = entry.ncOp?.takeIf { !it.writing && ch === entry.nc } ?: return
                        if (status == BluetoothGatt.GATT_SUCCESS && value.size == 8) {
                            op.result = value.copyOf()
                        }
                        op.done.countDown()
                        return
                    }
                    if (status == BluetoothGatt.GATT_SUCCESS) handleRead(ch, value)
                    else if (ch.uuid == UUID_BATTERY_LEVEL) entry.refreshLatch?.countDown()
                    finishOp(g)
                }

                @Deprecated("Deprecated in Java")
                override fun onCharacteristicRead(
                    g: BluetoothGatt,
                    ch: BluetoothGattCharacteristic,
                    status: Int
                ) {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) return
                    @Suppress("DEPRECATION")
                    if (status == BluetoothGatt.GATT_SUCCESS) handleRead(ch, ch.value ?: ByteArray(0))
                    else if (ch.uuid == UUID_BATTERY_LEVEL) entry.refreshLatch?.countDown()
                    finishOp(g)
                }

                override fun onDescriptorWrite(
                    g: BluetoothGatt,
                    descriptor: BluetoothGattDescriptor,
                    status: Int
                ) {
                    finishOp(g)
                }

                override fun onCharacteristicChanged(
                    g: BluetoothGatt,
                    ch: BluetoothGattCharacteristic,
                    value: ByteArray
                ) {
                    if (ch.uuid == UUID_BATTERY_LEVEL && value.isNotEmpty()) {
                        entry.battery = value[0].toInt() and 0xFF
                    }
                }

                @Deprecated("Deprecated in Java")
                override fun onCharacteristicChanged(
                    g: BluetoothGatt,
                    ch: BluetoothGattCharacteristic
                ) {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) return
                    @Suppress("DEPRECATION")
                    val value = ch.value ?: return
                    if (ch.uuid == UUID_BATTERY_LEVEL && value.isNotEmpty()) {
                        entry.battery = value[0].toInt() and 0xFF
                    }
                }
            }

            try {
                entry.gatt = dev.connectGatt(ctx, false, cb, BluetoothDevice.TRANSPORT_LE)
                synchronized(leMonitorLock) { leMonitorEntries.add(entry) }
                if (!doneLatch.await(3, TimeUnit.SECONDS)) entry.nc = null
            } catch (t: Throwable) {
                Log.w(TAG, "LE bridge monitor open failed on $bmac: ${t.message}")
            }
        }
        return formatLeMonitorSnapshot()
    }

    // Invoked serially on the same Rust worker as the battery reads. A timeout
    // retires this characteristic so late callbacks cannot confirm a newer write.
    @JvmStatic
    @SuppressLint("MissingPermission")
    fun xm4Nc(request: ByteArray): ByteArray {
        if (Build.VERSION.SDK_INT < 33) return byteArrayOf()
        if (request.isNotEmpty() && (request.size != 8 || request[0].toInt() != 0x68 ||
                request[1].toInt() != 0x15)) return byteArrayOf()
        val entries = synchronized(leMonitorLock) { leMonitorEntries.toList() }
        for (entry in entries) {
            val g = entry.gatt ?: continue
            val ch = entry.nc ?: continue
            if (!entry.connected || entry.device.bondState != BluetoothDevice.BOND_BONDED) continue
            val op = NcOp(request.isNotEmpty())
            entry.ncOp = op
            try {
                val started = if (op.writing) {
                    g.writeCharacteristic(ch, request, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) ==
                        BluetoothGatt.GATT_SUCCESS
                } else g.readCharacteristic(ch)
                if (started && !op.done.await(650, TimeUnit.MILLISECONDS)) entry.nc = null
                if (entry.connected) op.result?.let { return if (op.writing) byteArrayOf(1) else it }
            } catch (_: SecurityException) {
                entry.nc = null
            } finally {
                entry.ncOp = null
            }
            // Only reads may try the other bud. Never replay a write.
            if (op.writing) break
            entry.nc = null
        }
        return byteArrayOf()
    }

    @JvmStatic
    fun pollLeBridgeMonitor(): String = formatLeMonitorSnapshot()

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun refreshLeBridgeBattery(): String {
        val snapshot = synchronized(leMonitorLock) { leMonitorEntries.toList() }
        for (entry in snapshot) {
            val g = entry.gatt ?: continue
            val ch = entry.batteryChar ?: continue
            if (!entry.connected) continue
            val latch = CountDownLatch(1)
            entry.refreshLatch = latch
            if (runCatching { g.readCharacteristic(ch) }.getOrDefault(false)) {
                latch.await(1500, TimeUnit.MILLISECONDS)
            }
            entry.refreshLatch = null
        }
        return formatLeMonitorSnapshot()
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun closeLeBridgeMonitor() {
        val old = synchronized(leMonitorLock) {
            val copy = leMonitorEntries.toList()
            leMonitorEntries.clear()
            copy
        }
        for (entry in old) {
            entry.connected = false
            entry.refreshLatch?.countDown()
            runCatching { entry.gatt?.disconnect() }
            runCatching { entry.gatt?.close() }
            entry.gatt = null
            entry.batteryChar = null
        }
    }

    @JvmStatic
    @SuppressLint("MissingPermission")
    fun restoreLeAudioBuds(budsSpec: String): Boolean {
        val ctx = appContext ?: return false
        val bt = adapter() ?: return false
        val targets = parseBudSpec(budsSpec)
        var anyConnected = false
        for ((_, bmac) in targets) {
            val dev = runCatching { bt.getRemoteDevice(bmac) }.getOrNull() ?: continue
            if (isDeviceConnected(dev)) {
                anyConnected = true
                continue
            }
            if (Build.VERSION.SDK_INT >= 37) {
                runCatching { BluetoothDevice::class.java.getMethod("connect").invoke(dev) }
                    .onFailure { Log.w(TAG, "BluetoothDevice.connect() unavailable on $bmac") }
            }
            val latch = CountDownLatch(1)
            var tempGatt: BluetoothGatt? = null
            try {
                tempGatt = dev.connectGatt(
                    ctx,
                    false,
                    object : BluetoothGattCallback() {
                        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                            if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                                g.discoverServices()
                            } else {
                                latch.countDown()
                            }
                        }

                        override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
                            latch.countDown()
                        }
                    },
                    BluetoothDevice.TRANSPORT_LE
                )
                latch.await(3, TimeUnit.SECONDS)
            } catch (_: Throwable) {
            } finally {
                runCatching { tempGatt?.disconnect() }
                runCatching { tempGatt?.close() }
            }
            if (isDeviceConnected(dev)) anyConnected = true
        }
        if (anyConnected) {
            try {
                Thread.sleep(300)
            } catch (_: InterruptedException) {
            }
        }
        return anyConnected
    }
}
