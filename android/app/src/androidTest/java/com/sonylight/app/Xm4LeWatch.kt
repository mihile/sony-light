package com.sonylight.app

import android.annotation.SuppressLint
import android.bluetooth.*
import android.content.Context
import android.media.AudioManager
import android.os.Build
import android.os.SystemClock
import android.util.Log
import java.util.UUID
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** Listen to existing status notifications only. Never write any characteristic. */
@SuppressLint("MissingPermission", "NewApi")
internal object Xm4LeWatch {
    private const val TAG = "Xm4LeWatch"
    private fun standard(code: String) = UUID.fromString("0000$code-0000-1000-8000-00805f9b34fb")
    private fun sony(code: String) = UUID.fromString("5b83$code-6bc7-4802-8e9a-723ceca4bd8f")
    private val cccd = standard("2902")
    private val revision = standard("2a26")
    private val vendor = UUID.fromString("dc405470-a351-4a59-97d8-2e2e3b207fbb")
    private val state = UUID.fromString("43484152-2dab-3041-6972-6f6861424c45")
    private val receive = UUID.fromString("2a6b6575-faf6-418c-923f-ccd63a56d955")
    private val psm = UUID.fromString("fe2c1239-8366-4814-8eb0-01de32100bea")
    private val listeners = listOf(sony("3e06") to sony("3c12"), sony("3e0a") to sony("3c12"),
        vendor to state, vendor to receive)

    private class Watch(val bud: BluetoothDevice) : BluetoothGattCallback() {
        val side = bud.name.takeLast(1)
        val events = LinkedBlockingQueue<String>()
        val notices = AtomicInteger()
        val subscriptions = mutableListOf<Pair<BluetoothGattCharacteristic, Boolean>>()
        var gatt: BluetoothGatt? = null
        var previous = -1
        var samples = 0
        fun log(s: String) { Log.i(TAG, "$side $s") }
        fun id(c: BluetoothGattCharacteristic) = "${c.service.uuid.toString().take(8)}/${c.uuid.toString().take(8)}"
        fun next() = events.poll(3000, TimeUnit.MILLISECONDS) ?: error("operation timeout")
        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            events.offer("connect $status $newState")
        }
        override fun onServicesDiscovered(g: BluetoothGatt, status: Int) { events.offer("services $status") }
        override fun onCharacteristicRead(g: BluetoothGatt, ch: BluetoothGattCharacteristic,
                                          value: ByteArray, status: Int) {
            if (ch.uuid == revision) events.offer("revision $status ${value.decodeToString().trimEnd('\u0000')}")
            if (ch.uuid == state) events.offer("state $status ${value.singleOrNull()?.toInt()}")
        }
        override fun onDescriptorRead(g: BluetoothGatt, d: BluetoothGattDescriptor,
                                      status: Int, value: ByteArray) {
            events.offer("read ${id(d.characteristic)} $status ${value.joinToString()}")
        }
        override fun onDescriptorWrite(g: BluetoothGatt, d: BluetoothGattDescriptor, status: Int) {
            events.offer("write ${id(d.characteristic)} $status")
        }
        override fun onCharacteristicChanged(g: BluetoothGatt, ch: BluetoothGattCharacteristic, value: ByteArray) {
            notices.incrementAndGet()
            log("notification ${id(ch)} length=${value.size}")
        }
        fun descriptor(g: BluetoothGatt, ch: BluetoothGattCharacteristic): Boolean {
            check(g.readDescriptor(ch.getDescriptor(cccd)))
            return when (val reply = next()) {
                "read ${id(ch)} 0 1, 0" -> true
                "read ${id(ch)} 0 0, 0" -> false
                else -> error("unexpected CCCD $reply")
            }
        }
        fun set(g: BluetoothGatt, ch: BluetoothGattCharacteristic, on: Boolean) {
            val v = if (on) BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE else BluetoothGattDescriptor.DISABLE_NOTIFICATION_VALUE
            check(g.writeDescriptor(ch.getDescriptor(cccd), v) == 0)
            check(next() == "write ${id(ch)} 0")
        }
        fun open(ctx: Context) {
            val g = checkNotNull(bud.connectGatt(ctx, false, this, BluetoothDevice.TRANSPORT_LE))
            gatt = g
            check(next() == "connect 0 2" && g.discoverServices() && next() == "services 0")
            check(g.readCharacteristic(g.getService(standard("180a")).getCharacteristic(revision)))
            check(next() == "revision 0 2.3.1")
            log("services=" + g.services.joinToString(",") { it.uuid.toString().take(8) })
            val all = g.services.flatMap { it.characteristics }
            log("psm=${all.any { it.uuid == psm }} has=${g.getService(standard("1854")) != null} " +
                "aics=${g.getService(standard("1843")) != null} mdr=${g.getService(sony("3e20")) != null}")
            log("vendor=" + all.filter { it.service.uuid == vendor || it.service.uuid.toString().startsWith("5b83") }
                .joinToString(",") { "${id(it)}:${it.properties}" })
            for ((svc, attr) in listeners) {
                val ch = g.getService(svc)?.getCharacteristic(attr) ?: continue
                if (ch.properties and BluetoothGattCharacteristic.PROPERTY_NOTIFY == 0 || ch.getDescriptor(cccd) == null) continue
                val was = descriptor(g, ch)
                check(g.setCharacteristicNotification(ch, true))
                subscriptions.add(ch to was)
                if (!was) set(g, ch, true)
                check(descriptor(g, ch))
                log("watch ${id(ch)} prior=$was")
            }
            sample()
        }
        fun sample() {
            val g = checkNotNull(gatt)
            check(g.readCharacteristic(g.getService(vendor).getCharacteristic(state)))
            val value = next().removePrefix("state 0 ").toInt()
            if (previous != value) log("state=$value")
            previous = value
            samples++
        }
        fun close(): Boolean {
            val g = gatt ?: return true
            var ok = true
            for ((ch, was) in subscriptions.asReversed()) {
                runCatching {
                    if (!was) set(g, ch, false)
                    check(descriptor(g, ch) == was)
                }.onFailure { log("restore failed ${id(ch)} ${it.message}"); ok = false }
                runCatching { g.setCharacteristicNotification(ch, false) }
            }
            g.close()
            log("restored=$ok samples=$samples notifications=${notices.get()}")
            return ok
        }
    }

    fun run(ctx: Context): String {
        check(Build.VERSION.SDK_INT >= 33)
        val mgr = ctx.getSystemService(BluetoothManager::class.java)
        val audio = ctx.getSystemService(AudioManager::class.java)
        val buds = mgr.getConnectedDevices(BluetoothProfile.GATT).filter {
            it.bondState == BluetoothDevice.BOND_BONDED &&
                it.name in listOf("WF-1000XM4(LE Audio)_L", "WF-1000XM4(LE Audio)_R")
        }
        fun active() = audio.mode == AudioManager.MODE_NORMAL && Xm4Live.routed(ctx, buds)
        check(buds.size == 2 && buds.map { it.name }.distinct().size == 2 && active())
        val pair = buds.map { Watch(it) }
        try {
            pair.forEach { it.open(ctx) }
            Log.i(TAG, "READY")
            val until = SystemClock.elapsedRealtime() + 95000
            while (SystemClock.elapsedRealtime() < until && active()) {
                Thread.sleep(1650)
                pair.forEach { it.sample() }
            }
        } finally {
            check(pair.map { it.close() }.all { it })
        }
        return "route=${active()} " + pair.joinToString { "${it.side} samples=${it.samples} events=${it.notices.get()}" }
    }
}
