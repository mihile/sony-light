package com.sonylight.app

import android.annotation.SuppressLint
import android.app.Instrumentation
import android.bluetooth.*
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Explicit opt-in hardware test only. Never packaged into the application. */
@SuppressLint("MissingPermission", "NewApi")
class BudDropTest : Instrumentation() {
    private val tag = "SonyLightDrop"
    private var command = ""
    private var expectedSuffix = ""
    private var inspectXm4 = false
    private var inspectAnc = false
    private var watchAnc = false
    private var simulateStream = false
    private var repairDetached = false
    private var checkDump = false
    private var le: BluetoothLeAudio? = null

    override fun onCreate(arguments: Bundle?) {
        super.onCreate(arguments)
        command = arguments?.getString("disconnect") ?: ""
        expectedSuffix = arguments?.getString("suffix") ?: ""
        inspectXm4 = arguments?.getString("scenario") == "xm4-inspect"
        inspectAnc = arguments?.getString("scenario") == "xm4-anc-read"
        watchAnc = arguments?.getString("scenario") == "xm4-watch-anc"
        simulateStream = arguments?.getString("scenario") == "one-stream"
        repairDetached = arguments?.getString("scenario") == "repair-detached"
        checkDump = arguments?.getString("scenario") == "read-only-dump"
        start()
    }

    override fun onStart() {
        val result = Bundle()
        val outcome = runCatching { exercise() }.getOrElse {
            Log.e(tag, "Probe failure", it)
            "not tested: " + it.message
        }
        Log.i(tag, outcome)
        result.putString("observation", outcome)
        le?.close()
        finish(if (outcome.startsWith("not tested")) 0 else -1, result)
    }

    // Read-only preflight. Does not initiate Bluetooth connections or drop any link.
    private fun inspectXm4Links(): String {
        check(Build.VERSION.SDK_INT >= 33)
        val ctx = targetContext.applicationContext
        BluetoothBridge.init(ctx)
        val adapter = ctx.getSystemService(BluetoothManager::class.java).adapter!!
        val devices = adapter.bondedDevices
        val buds = devices.filter { it.name.orEmpty().startsWith("WF-1000XM4(LE Audio)", true) }
        val classic = devices.single { it.name == "WF-1000XM4" }
        val paired = BluetoothBridge.listPairedDevices().lines()
        val primary = paired.any { it.startsWith("WF-1000XM4|${classic.address}|") }
        val mdr = classic.uuids.orEmpty().any { it.uuid.toString().startsWith("956c7b26") }
        val route = Xm4Live.routed(ctx, buds)
        val acl = runCatching { classic.javaClass.getMethod("isConnected").invoke(classic) }.getOrNull()
        val visible = BluetoothBridge.findLeAudioBridgeTarget(classic.address).isNotEmpty()
        val allRouted = Xm4Live.routed(ctx, devices.toList())
        return "primary=$primary mdrV2=$mdr classicACL=$acl buds=${buds.size} " +
            "anyLeRoute=$allRouted xm4Route=$route " +
            "bridge=$visible"
    }

    private fun exercise(): String {
        if (checkDump) {
            check(Build.VERSION.SDK_INT >= 33)
            val before = SystemClock.elapsedRealtime()
            var parsed = false
            val err = runCatching {
                BluetoothDump.run(ProcessBuilder("/system/bin/sleep", "6"), 250L) { parsed = true }
            }.exceptionOrNull()
            val delay = SystemClock.elapsedRealtime() - before
            check(err is java.util.concurrent.TimeoutException && !parsed && delay < 2000) {
                "deadline reached after ${delay}ms, parser entered=$parsed, error=$err"
            }
            SystemClock.sleep(300) // allow the cancelled child to exit
            val start = SystemClock.elapsedRealtime()
            val result = BluetoothDump.read { reader ->
                var active = false
                var history = false
                var sinks = 0
                for (line in reader.lineSequence()) {
                    if ("== Active Groups:" in line) active = true
                    if ("--LEASM-" in line) history = true
                    if (active && "sink" in line && "STREAMING" in line && "CONNECTED" in line) sinks++
                }
                check(active && history)
                "groups=$active history=$history streamingSinks=$sinks"
            }
            return "deadlineMs=$delay parserEntered=$parsed $result dumpMs=${SystemClock.elapsedRealtime()-start}"
        }
        if (watchAnc) return Xm4LeWatch.run(targetContext.applicationContext)
        if (inspectAnc) return Xm4AncRead.run(targetContext.applicationContext)
        if (inspectXm4) return inspectXm4Links()
        check(Build.VERSION.SDK_INT >= 37 && (command == "left" || repairDetached) && expectedSuffix.length == 5)
        val ctx = targetContext.applicationContext
        val audio = ctx.getSystemService(AudioManager::class.java)
        val adapter = ctx.getSystemService(BluetoothManager::class.java).adapter!!
        val latch = CountDownLatch(1)
        runOnMainSync {
            EarbudLinkReceiver.startIfPermitted(ctx)
            adapter.getProfileProxy(ctx, object : BluetoothProfile.ServiceListener {
                override fun onServiceConnected(p: Int, proxy: BluetoothProfile) {
                    le = proxy as BluetoothLeAudio
                    latch.countDown()
                }
                override fun onServiceDisconnected(p: Int) {}
            }, BluetoothProfile.LE_AUDIO)
        }
        check(latch.await(3, TimeUnit.SECONDS))
        val profile = checkNotNull(le)
        val monitor = checkNotNull(EarbudLinkReceiver.streams())
        if (repairDetached) {
            val limit = SystemClock.elapsedRealtime() + 6000
            while (monitor.snapshot == null && SystemClock.elapsedRealtime() < limit) Thread.sleep(100)
            val target = checkNotNull(monitor.snapshot?.detachedProfile) { "No detached LE profile" }
            check(target.endsWith(expectedSuffix, true) && audio.isMusicActive)
            val requested = CountDownLatch(1)
            var accepted = false
            monitor.manual(target) { accepted = it; requested.countDown() }
            check(requested.await(4, TimeUnit.SECONDS) && accepted)
            Thread.sleep(9000)
            return "rediscovery requested, stereo=${monitor.snapshot?.stereo} status=${monitor.status}"
        }
        val until = SystemClock.elapsedRealtime() + 5500
        while (monitor.snapshot?.stereo != true && SystemClock.elapsedRealtime() < until) Thread.sleep(150)
        val snapshot = checkNotNull(monitor.snapshot) { "No active group" }
        check(snapshot.stereo && audio.isMusicActive && audio.mode == AudioManager.MODE_NORMAL) { "Stereo not playing" }
        val left = adapter.getRemoteDevice(snapshot.left)
        val right = adapter.getRemoteDevice(snapshot.right)
        check(left.address.endsWith(expectedSuffix, true) && monitor.associated(snapshot.left) &&
            monitor.associated(snapshot.right) && monitor.enabled && monitor.supported())
        fun connected(d: BluetoothDevice) = profile.getConnectionState(d) == BluetoothProfile.STATE_CONNECTED
        check(connected(left) && connected(right))
        val connect = BluetoothDevice::class.java.getMethod("connect")
        val drop = BluetoothDevice::class.java.getMethod("disconnect")
        val acl = runCatching { BluetoothDevice::class.java.getMethod("disconnectAcl", Int::class.javaPrimitiveType) }.getOrNull()
        val started = SystemClock.elapsedRealtime()
        if (simulateStream) {
            // Exercise the policy and the real profile operation separately from the live dump.
            // No test hooks or exported commands are added to the installed app.
            val policy = StreamPolicy()
            val missing = snapshot.copy(leftPlaying = false)
            check(policy.observe(started, missing) == null)
            Thread.sleep(2050)
            check(policy.observe(SystemClock.elapsedRealtime(), missing) == null)
            Thread.sleep(2050)
            val target = policy.observe(SystemClock.elapsedRealtime(), missing)
            check(target == left.address && audio.isMusicActive && audio.mode == AudioManager.MODE_NORMAL)
            Log.i(tag, "SIMULATED left stream missing 4.1s, policy selected left, calling real recovery")
            val worker = StreamRecovery::class.java.getDeclaredField("worker").apply { isAccessible = true }
                .get(monitor) as Handler
            val confirmed = CountDownLatch(1)
            var accepted = false
            worker.post {
                try {
                    val method = StreamRecovery::class.java.getDeclaredMethod(
                        "reconnect", String::class.java, Boolean::class.javaPrimitiveType
                    ).apply { isAccessible = true }
                    accepted = method.invoke(monitor, target, true) == true
                } finally {
                    confirmed.countDown()
                }
            }
            check(confirmed.await(5, TimeUnit.SECONDS) && accepted) { "app declined reconnect" }
        } else {
            val code = if (acl != null) acl.invoke(left, BluetoothDevice.TRANSPORT_LE) else drop.invoke(left)
            Log.i(tag, "LEFT ONLY request method=${acl?.name ?: drop.name} result=$code")
            check(code == 0) { "disconnect returned $code" }
        }
        val issued = SystemClock.elapsedRealtime()
        var lost = false
        var both = false
        var restored = 0L
        var previous = ""
        try {
            while (true) {
                val elapsed = SystemClock.elapsedRealtime() - issued
                val l = connected(left)
                val r = connected(right)
                val state = "L=$l R=$r playing=${audio.isMusicActive}"
                if (state != previous) Log.i(tag, "+${elapsed}ms $state")
                previous = state
                if (!l) lost = true
                if (!r) both = true
                if (lost && l && r) {
                    if (restored == 0L) restored = elapsed
                    if (elapsed - restored >= (if (simulateStream) 6000 else 3500)) break
                } else restored = 0L
                if (elapsed > 13500 || (both && elapsed > 2800 && !l && !r) ||
                    (!lost && elapsed > 5000) || audio.mode != AudioManager.MODE_NORMAL) break
                Thread.sleep(125)
            }
        } finally {
            if (audio.mode == AudioManager.MODE_NORMAL) {
                for (bud in listOf(left, right)) {
                    if (!connected(bud)) {
                        Log.i(tag, "CLEANUP ${if (bud == left) "L" else "R"} connect=${connect.invoke(bud)}")
                        Thread.sleep(2500)
                    }
                }
            }
        }
        return "leftLost=$lost rightAffected=$both restoredBeforeCleanupMs=$restored final=${connected(left)}/${connected(right)}"
    }
}
